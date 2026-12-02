//! Mappa del Cielo Natale — server locale in un unico eseguibile.
//!
//! - Serve la pagina (inclusa nell'eseguibile) con i dati dei luoghi.
//! - Salva le persone in %APPDATA%\MappaDelCielo\profiles.json.
//! - Chiama OpenCode Go / OpenRouter per l'analisi della personalità.
//!   Le chiavi (OPENCODEGO_API_KEY, OPENROUTER_API_KEY) si leggono da ~/.env
//!   e non arrivano mai al browser.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../../mappa-del-cielo.html");
const PLACES: &str = include_str!("../../places.json");
const TZ: &str = include_str!("../../tz.json");
const DEFAULT_PORT: u16 = 8765;

const GO_URL: &str = "https://opencode.ai/inference/go/openai/v1/chat/completions";
const OR_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const GO_MODELS: &[(&str, &str)] = &[
    ("minimax-m3.1-flash", "MiniMax M3.1 Flash — il più rapido"),
    ("kimi-k3", "Kimi K3 — brillante"),
    ("glm-5.3-flash", "GLM 5.3 Flash"),
    ("deepseek-v4.1-flash", "DeepSeek V4.1 Flash"),
    ("kimi-k3.1-pro", "Kimi K3.1 Pro — il più profondo (lento)"),
    ("deepseek-v4-pro", "DeepSeek V4 Pro — complesso (lento)"),
    ("glm-5.3", "GLM 5.3 — complesso (lento)"),
];
const PRO: &[&str] = &["kimi-k3.1-pro", "deepseek-v4-pro", "glm-5.3"];
const OR_DEFAULT: &str = "google/gemma-4-31b-it:free,nvidia/nemotron-3-ultra-550b-a55b:free,baidu/ernie-5.5-flash-preview:free,google/gemma-4-26b-a4b-it:free";

const SYSTEM_PROMPT: &str = r#"Sei un'astrologa italiana colta, brillante e piena di calore umano, con lo stile di una grande scrittrice.
Ricevi i dati calcolati di un tema natale (posizioni, case, aspetti, equilibrio degli elementi).
Scrivi un'analisi della personalità PERSONALE, vivida e originale, in italiano, dando del tu alla persona e usando il suo nome se presente.

Regole:
- Non elencare le posizioni una per una: intreccia i fattori (Sole, Luna, Ascendente, aspetti stretti, pianeti angolari, elemento dominante) in un ritratto coerente, citando i fattori astrologici tra parentesi solo quando chiariscono.
- Dai priorità agli aspetti con orbita piccola e ai pianeti vicini agli angoli (AC, MC, DC, IC).
- Mostra anche contraddizioni e tensioni interne, trasformandole in risorse. Evita frasi generiche valide per chiunque.
- Usa immagini concrete e qualche metafora felice, ma senza esagerare con l'enfasi. Niente previsioni sul futuro, niente diagnosi mediche.
- Formato Markdown con questi titoli di livello 2, in quest'ordine:
  ## Il tuo ritratto
  ## Mente ed emozioni
  ## Amore e relazioni
  ## Lavoro e vocazione
  ## Le tue sfide, le tue risorse
  ## Un consiglio dalle stelle
- Lunghezza: 600-900 parole."#;

struct Cfg {
    go_key: String,
    or_key: String,
    or_models: Vec<String>,
    data_file: PathBuf,
    env_file: PathBuf,
    page: String,
}

fn load_env(path: &PathBuf) -> HashMap<String, String> {
    let mut env = HashMap::new();
    if let Ok(s) = fs::read_to_string(path) {
        for line in s.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                env.entry(k.trim().to_string()).or_insert_with(|| v.to_string());
            }
        }
    }
    env
}

fn setting(env: &HashMap<String, String>, k: &str) -> String {
    std::env::var(k)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env.get(k).cloned().unwrap_or_default())
}

fn now_str() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

fn new_id() -> String {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let h = format!("{:x}", n ^ (std::process::id() as u128) << 40);
    h[h.len().saturating_sub(10)..].to_string()
}

fn read_profiles(cfg: &Cfg) -> Vec<Value> {
    fs::read_to_string(&cfg.data_file)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .unwrap_or_default()
}

fn write_profiles(cfg: &Cfg, items: &[Value]) -> Result<(), String> {
    let tmp = cfg.data_file.with_extension("json.tmp");
    let s = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    fs::write(&tmp, s).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &cfg.data_file).map_err(|e| e.to_string())
}

fn model_choices(cfg: &Cfg) -> Value {
    let mut out = vec![];
    if !cfg.go_key.is_empty() {
        for (m, l) in GO_MODELS {
            out.push(json!({"id": format!("go:{m}"), "label": l}));
        }
    }
    if !cfg.or_key.is_empty() {
        out.push(json!({"id": "or:auto", "label": "OpenRouter gratuiti (più lenti)"}));
    }
    Value::Array(out)
}

fn messages(name: &str, chart: &str) -> Value {
    let name = if name.is_empty() { "non indicato" } else { name };
    json!([
        {"role": "system", "content": SYSTEM_PROMPT},
        {"role": "user", "content": format!("Nome: {name}\n\nDATI DEL TEMA NATALE\n{chart}")}
    ])
}

fn chat(url: &str, key: &str, extra: &[(&str, &str)], body: &Value, timeout: u64) -> Result<(String, String), String> {
    let mut req = ureq::post(url)
        .timeout(Duration::from_secs(timeout))
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", "application/json");
    for (k, v) in extra {
        req = req.set(k, v);
    }
    match req.send_json(body.clone()) {
        Ok(r) => {
            let v: Value = r.into_json().map_err(|e| e.to_string())?;
            if let Some(e) = v.get("error") {
                return Err(e.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| e.to_string()));
            }
            let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string();
            if text.is_empty() {
                return Err("risposta vuota".into());
            }
            Ok((text, v["model"].as_str().unwrap_or("").to_string()))
        }
        Err(ureq::Error::Status(code, r)) => {
            let t: String = r.into_string().unwrap_or_default().chars().take(300).collect();
            Err(format!("errore {code}: {t}"))
        }
        Err(e) => Err(e.to_string()),
    }
}

fn call_go(cfg: &Cfg, chart: &str, name: &str, first: &str, session: &str) -> Result<(String, String), String> {
    let mut rest: Vec<&str> = GO_MODELS.iter().map(|(m, _)| *m).filter(|m| *m != first).collect();
    if PRO.contains(&first) {
        rest.sort_by_key(|m| !PRO.contains(m));
    }
    let mut order = vec![first];
    order.extend(rest);
    let mut last = String::from("nessun modello disponibile");
    for model in order {
        let pro = PRO.contains(&model);
        let mut body = json!({
            "model": model,
            "messages": messages(name, chart),
            "temperature": 0.85,
            "max_tokens": if pro { 16000 } else { 8000 },
        });
        if !pro {
            body["reasoning_effort"] = json!("low");
        }
        let extra = [("User-Agent", "mappa-del-cielo/1.0"), ("x-opencode-session", session)];
        match chat(GO_URL, &cfg.go_key, &extra, &body, if pro { 400 } else { 150 }) {
            Ok((text, _)) => return Ok((text, format!("OpenCode Go · {model}"))),
            Err(e) => {
                last = format!("{model}: {e}");
                eprintln!("ripiego dopo {last}");
            }
        }
    }
    Err(last)
}

fn call_openrouter(cfg: &Cfg, chart: &str, name: &str) -> Result<(String, String), String> {
    if cfg.or_key.is_empty() {
        return Err(format!("OPENROUTER_API_KEY non trovata in {}", cfg.env_file.display()));
    }
    let mut last = String::new();
    for group in cfg.or_models.chunks(3) {
        let body = json!({"models": group, "messages": messages(name, chart), "temperature": 0.85, "max_tokens": 8000});
        match chat(OR_URL, &cfg.or_key, &[("X-Title", "Mappa del Cielo")], &body, 180) {
            Ok((text, model)) => return Ok((text, format!("OpenRouter · {}", if model.is_empty() { &group[0] } else { &model }))),
            Err(e) => last = format!("OpenRouter: {e}"),
        }
    }
    Err(last)
}

fn call_llm(cfg: &Cfg, chart: &str, name: &str, choice: &str, session: &str) -> Result<(String, String), String> {
    if !cfg.go_key.is_empty() && !choice.starts_with("or:") {
        let first = choice.strip_prefix("go:").unwrap_or(GO_MODELS[0].0);
        match call_go(cfg, chart, name, first, session) {
            Ok(r) => return Ok(r),
            Err(e) if cfg.or_key.is_empty() => return Err(e),
            Err(_) => {}
        }
    }
    if cfg.go_key.is_empty() && cfg.or_key.is_empty() {
        return Err(format!("Nessuna chiave trovata in {}", cfg.env_file.display()));
    }
    call_openrouter(cfg, chart, name)
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

fn send(req: Request, code: u16, ctype: &str, body: Vec<u8>) {
    let r = Response::from_data(body).with_status_code(code).with_header(header("Content-Type", ctype));
    let _ = req.respond(r);
}

fn send_json(req: Request, code: u16, v: &Value) {
    send(req, code, "application/json; charset=utf-8", v.to_string().into_bytes());
}

fn handle(mut req: Request, cfg: &Cfg, lock: &Mutex<()>) {
    let path = req.url().split('?').next().unwrap_or("/").to_string();
    let method = req.method().clone();
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    let data: Value = if body.trim().is_empty() { json!({}) } else {
        match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) => return send_json(req, 400, &json!({"error": "JSON non valido"})),
        }
    };
    match (method, path.as_str()) {
        (Method::Get, "/") | (Method::Get, "/index.html") => send(req, 200, "text/html; charset=utf-8", cfg.page.clone().into_bytes()),
        (Method::Get, "/places.json") => send(req, 200, "application/json; charset=utf-8", PLACES.as_bytes().to_vec()),
        (Method::Get, "/tz.json") => send(req, 200, "application/json; charset=utf-8", TZ.as_bytes().to_vec()),
        (Method::Get, "/api/health") => {
            let ai = !cfg.go_key.is_empty() || !cfg.or_key.is_empty();
            send_json(req, 200, &json!({"ok": true, "ai": ai, "models": model_choices(cfg), "app": "mappa-del-cielo"}))
        }
        (Method::Get, "/api/profiles") => {
            let _g = lock.lock().unwrap();
            send_json(req, 200, &Value::Array(read_profiles(cfg)))
        }
        (Method::Post, "/api/profiles") => {
            let _g = lock.lock().unwrap();
            let mut items = read_profiles(cfg);
            let mut d = data;
            let id = d.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(new_id);
            d["id"] = json!(id);
            d["updated"] = json!(now_str());
            let result = if let Some(old) = items.iter_mut().find(|p| p["id"] == json!(id)) {
                if let (Some(o), Some(n)) = (old.as_object_mut(), d.as_object()) {
                    for (k, v) in n {
                        o.insert(k.clone(), v.clone());
                    }
                }
                old.clone()
            } else {
                items.push(d.clone());
                d
            };
            match write_profiles(cfg, &items) {
                Ok(()) => send_json(req, 200, &result),
                Err(e) => send_json(req, 500, &json!({"error": format!("Non riesco a salvare: {e}")})),
            }
        }
        (Method::Post, "/api/analyze") => {
            let chart = data["chart"].as_str().unwrap_or("");
            let name = data["name"].as_str().unwrap_or("");
            let choice = data["model"].as_str().unwrap_or("");
            let pid = data["id"].as_str().unwrap_or("").to_string();
            let session = format!("mdc-{}", if pid.is_empty() { new_id() } else { pid.clone() });
            match call_llm(cfg, chart, name, choice, &session) {
                Ok((text, model)) => {
                    if !pid.is_empty() {
                        let _g = lock.lock().unwrap();
                        let mut items = read_profiles(cfg);
                        for p in items.iter_mut().filter(|p| p["id"] == json!(pid)) {
                            p["analysis"] = json!(text);
                            p["analysisModel"] = json!(model);
                            p["analysisDate"] = json!(now_str());
                            p["chart"] = json!(chart);
                        }
                        let _ = write_profiles(cfg, &items);
                    }
                    send_json(req, 200, &json!({"text": text, "model": model}))
                }
                Err(e) => send_json(req, 502, &json!({"error": e})),
            }
        }
        (Method::Delete, p) if p.starts_with("/api/profiles/") => {
            let id = p.rsplit('/').next().unwrap_or("").to_string();
            let _g = lock.lock().unwrap();
            let items: Vec<Value> = read_profiles(cfg).into_iter().filter(|x| x["id"] != json!(id)).collect();
            match write_profiles(cfg, &items) {
                Ok(()) => send_json(req, 200, &json!({"ok": true})),
                Err(e) => send_json(req, 500, &json!({"error": e})),
            }
        }
        _ => send_json(req, 404, &json!({"error": "non trovato"})),
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn already_running(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/api/health"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .map(|v| v["app"] == json!("mappa-del-cielo"))
        .unwrap_or(false)
}

fn main() {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let env_file = home.join(".env");
    let env = load_env(&env_file);
    let data_dir = dirs::data_dir().unwrap_or_else(|| home.clone()).join("MappaDelCielo");
    let _ = fs::create_dir_all(&data_dir);
    let or_models: Vec<String> = {
        let s = setting(&env, "OROSCOPO_MODELS");
        let s = if s.is_empty() { OR_DEFAULT.to_string() } else { s };
        s.split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect()
    };
    let page = format!(
        "<!doctype html><html lang=\"it\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\"><style>body{{margin:0}}[hidden]{{display:none!important}}</style></head><body>{PAGE}</body></html>"
    );
    let cfg = Arc::new(Cfg {
        go_key: setting(&env, "OPENCODEGO_API_KEY"),
        or_key: setting(&env, "OPENROUTER_API_KEY"),
        or_models,
        data_file: data_dir.join("profiles.json"),
        env_file: env_file.clone(),
        page,
    });

    let port: u16 = std::env::var("OROSCOPO_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let server = match Server::http(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(_) => {
            if already_running(port) {
                println!("Mappa del Cielo è già aperta: apro il browser.");
                open_browser(&format!("http://127.0.0.1:{port}"));
                return;
            }
            Server::http("127.0.0.1:0").expect("impossibile avviare il server")
        }
    };
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(port);
    let url = format!("http://127.0.0.1:{port}");

    println!("Mappa del Cielo Natale — {url}");
    println!("File chiavi:  {} {}", env_file.display(), if env_file.exists() { "(trovato)" } else { "(mancante: analisi AI disattivata)" });
    println!("OpenCode Go:  {}", if cfg.go_key.is_empty() { "chiave mancante" } else { "chiave trovata" });
    println!("OpenRouter:   {}", if cfg.or_key.is_empty() { "chiave mancante" } else { "chiave trovata" });
    println!("Persone in:   {}", cfg.data_file.display());
    println!("\nLascia aperta questa finestra mentre usi l'app; chiudila per uscire.");
    open_browser(&url);

    let lock = Arc::new(Mutex::new(()));
    for req in server.incoming_requests() {
        let cfg = Arc::clone(&cfg);
        let lock = Arc::clone(&lock);
        thread::spawn(move || handle(req, &cfg, &lock));
    }
}
