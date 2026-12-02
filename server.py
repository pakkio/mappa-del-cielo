"""Server locale per la Mappa del Cielo.

- Serve la pagina e i dati dei luoghi.
- Salva le persone in profiles.json (stessa cartella).
- Chiama OpenRouter (modelli gratuiti) per l'analisi della personalità.
  Le chiavi (OPENCODEGO_API_KEY, OPENROUTER_API_KEY) vengono lette solo da ~/.env
  e non arrivano mai al browser.

Avvio:  python server.py      poi apri http://127.0.0.1:8765
"""
import json, os, sys, threading, time, uuid, urllib.request, urllib.error
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler

HERE = os.path.dirname(os.path.abspath(__file__))
PROFILES = os.path.join(HERE, "profiles.json")
PORT = int(os.environ.get("OROSCOPO_PORT", "8765"))
LOCK = threading.Lock()


ENV_FILE = os.path.join(os.path.expanduser("~"), ".env")


def load_env():
    env = {}
    for path in (ENV_FILE,):
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                for line in f:
                    line = line.strip()
                    if not line or line.startswith("#") or "=" not in line:
                        continue
                    k, v = line.split("=", 1)
                    env.setdefault(k.strip(), v.strip().strip('"').strip("'"))
    return env


ENV = load_env()
API_KEY = os.environ.get("OPENROUTER_API_KEY") or ENV.get("OPENROUTER_API_KEY", "")
MODELS = [m.strip() for m in (os.environ.get("OROSCOPO_MODELS") or ENV.get("OROSCOPO_MODELS") or
          "google/gemma-4-31b-it:free,nvidia/nemotron-3-ultra-550b-a55b:free,baidu/ernie-5.5-flash-preview:free,google/gemma-4-26b-a4b-it:free").split(",") if m.strip()]

GO_KEY = os.environ.get("OPENCODEGO_API_KEY") or ENV.get("OPENCODEGO_API_KEY", "")
GO_URL = "https://opencode.ai/inference/go/openai/v1/chat/completions"
# Modelli OpenCode Go (endpoint chat-completions), dal più rapido; tempi misurati su una risposta breve
GO_MODELS = [
    ("minimax-m3.1-flash", "MiniMax M3.1 Flash — il più rapido"),
    ("kimi-k3", "Kimi K3 — brillante"),
    ("glm-5.3-flash", "GLM 5.3 Flash"),
    ("deepseek-v4.1-flash", "DeepSeek V4.1 Flash"),
    ("kimi-k3.1-pro", "Kimi K3.1 Pro — il più profondo (lento)"),
    ("deepseek-v4-pro", "DeepSeek V4 Pro — complesso (lento)"),
    ("glm-5.3", "GLM 5.3 — complesso (lento)"),
]
PRO = {"kimi-k3.1-pro", "deepseek-v4-pro", "glm-5.3"}


def model_choices():
    out = []
    if GO_KEY:
        out += [{"id": "go:" + m, "label": l} for m, l in GO_MODELS]
    if API_KEY:
        out.append({"id": "or:auto", "label": "OpenRouter gratuiti (più lenti)"})
    return out


STATIC = {
    "/": ("mappa-del-cielo.html", "text/html; charset=utf-8"),
    "/index.html": ("mappa-del-cielo.html", "text/html; charset=utf-8"),
    "/places.json": ("places.json", "application/json; charset=utf-8"),
    "/tz.json": ("tz.json", "application/json; charset=utf-8"),
}

SYSTEM_PROMPT = """Sei un'astrologa italiana colta, brillante e piena di calore umano, con lo stile di una grande scrittrice.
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
- Lunghezza: 600-900 parole."""


def read_profiles():
    if not os.path.exists(PROFILES):
        return []
    try:
        with open(PROFILES, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return []


def write_profiles(items):
    tmp = PROFILES + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(items, f, ensure_ascii=False, indent=1)
    os.replace(tmp, PROFILES)


def call_go(chart_text, name, first, session):
    rest = [m for m, _ in GO_MODELS if m != first]
    if first in PRO:  # un modello complesso ripiega prima sugli altri complessi
        rest.sort(key=lambda m: m not in PRO)
    order = [first] + rest
    last = None
    for model in order:
        body = {
            "model": model,
            "messages": [
                {"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": f"Nome: {name or 'non indicato'}\n\nDATI DEL TEMA NATALE\n{chart_text}"},
            ],
            "temperature": 0.85,
            "max_tokens": 16000 if model in PRO else 8000,
        }
        if model not in PRO:
            body["reasoning_effort"] = "low"
        req = urllib.request.Request(GO_URL, data=json.dumps(body).encode("utf-8"), method="POST", headers={
            "Authorization": f"Bearer {GO_KEY}",
            "Content-Type": "application/json",
            "User-Agent": "mappa-del-cielo/1.0",
            "x-opencode-session": session,
        })
        try:
            with urllib.request.urlopen(req, timeout=400 if model in PRO else 150) as r:
                data = json.loads(r.read().decode("utf-8"))
            if "error" in data:
                raise RuntimeError(str(data["error"]))
            text = (data.get("choices") or [{}])[0].get("message", {}).get("content") or ""
            if text.strip():
                return text.strip(), "OpenCode Go · " + model
            raise RuntimeError(f"{model}: risposta vuota")
        except urllib.error.HTTPError as e:
            last = RuntimeError(f"{model}: errore {e.code} {e.read().decode('utf-8', 'replace')[:300]}")
        except Exception as e:
            last = RuntimeError(f"{model}: {e}")
        sys.stderr.write(f"fallback dopo {last}\n")
    raise last


def call_llm(chart_text, name, choice, session):
    if choice.startswith("go:") and GO_KEY:
        try:
            return call_go(chart_text, name, choice[3:], session)
        except RuntimeError:
            if not API_KEY:
                raise
    elif not choice.startswith("or:") and GO_KEY:
        return call_go(chart_text, name, GO_MODELS[0][0], session)
    return call_openrouter(chart_text, name)


def call_openrouter(chart_text, name):
    if not API_KEY:
        raise RuntimeError("OPENROUTER_API_KEY non trovata in ../.env")
    last = None
    for i in range(0, len(MODELS), 3):  # OpenRouter accetta al massimo 3 modelli di riserva per richiesta
        try:
            return _call(chart_text, name, MODELS[i:i + 3])
        except RuntimeError as e:
            last = e
    raise last


def _call(chart_text, name, models):
    body = {
        "models": models,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": f"Nome: {name or 'non indicato'}\n\nDATI DEL TEMA NATALE\n{chart_text}"},
        ],
        "temperature": 0.85,
        "max_tokens": 8000,
    }
    req = urllib.request.Request(
        "https://openrouter.ai/api/v1/chat/completions",
        data=json.dumps(body).encode("utf-8"),
        headers={
            "Authorization": f"Bearer {API_KEY}",
            "Content-Type": "application/json",
            "X-Title": "Mappa del Cielo",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as r:
            data = json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", "replace")[:400]
        raise RuntimeError(f"OpenRouter ha risposto {e.code}: {detail}")
    if "error" in data:
        raise RuntimeError(f"OpenRouter: {data['error'].get('message', data['error'])}")
    text = (data.get("choices") or [{}])[0].get("message", {}).get("content") or ""
    if not text.strip():
        raise RuntimeError("Il modello ha restituito una risposta vuota. Riprova tra poco.")
    return text.strip(), "OpenRouter · " + data.get("model", models[0])


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        sys.stderr.write("%s %s\n" % (time.strftime("%H:%M:%S"), fmt % args))

    def send_json(self, obj, code=200):
        b = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n).decode("utf-8") or "{}") if n else {}

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/api/health":
            return self.send_json({"ok": True, "ai": bool(API_KEY or GO_KEY), "models": model_choices()})
        if path == "/api/profiles":
            with LOCK:
                return self.send_json(read_profiles())
        if path in STATIC:
            fn, ctype = STATIC[path]
            with open(os.path.join(HERE, fn), "rb") as f:
                b = f.read()
            if fn.endswith(".html"):
                b = (b'<!doctype html><html lang="it"><head><meta charset="utf-8">'
                     b'<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">'
                     b'<style>body{margin:0}[hidden]{display:none!important}</style></head><body>' + b + b'</body></html>')
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)
            return
        self.send_json({"error": "non trovato"}, 404)

    def do_POST(self):
        path = self.path.split("?")[0]
        try:
            data = self.body()
        except ValueError:
            return self.send_json({"error": "JSON non valido"}, 400)
        if path == "/api/profiles":
            with LOCK:
                items = read_profiles()
                pid = data.get("id") or uuid.uuid4().hex[:10]
                data["id"] = pid
                data["updated"] = time.strftime("%Y-%m-%d %H:%M")
                old = next((p for p in items if p["id"] == pid), None)
                if old:
                    merged = {**old, **data}
                    items = [merged if p["id"] == pid else p for p in items]
                    data = merged
                else:
                    items.append(data)
                write_profiles(items)
            return self.send_json(data)
        if path == "/api/analyze":
            try:
                session = "mdc-" + (data.get("id") or uuid.uuid4().hex[:12])
                text, model = call_llm(data.get("chart", ""), data.get("name", ""), data.get("model", ""), session)
            except Exception as e:  # errore leggibile per la pagina
                return self.send_json({"error": str(e)}, 502)
            pid = data.get("id")
            if pid:
                with LOCK:
                    items = read_profiles()
                    for p in items:
                        if p["id"] == pid:
                            p["analysis"], p["analysisModel"], p["analysisDate"] = text, model, time.strftime("%Y-%m-%d %H:%M")
                            p["chart"] = data.get("chart", "")
                    write_profiles(items)
            return self.send_json({"text": text, "model": model})
        self.send_json({"error": "non trovato"}, 404)

    def do_DELETE(self):
        path = self.path.split("?")[0]
        if path.startswith("/api/profiles/"):
            pid = path.rsplit("/", 1)[1]
            with LOCK:
                items = [p for p in read_profiles() if p["id"] != pid]
                write_profiles(items)
            return self.send_json({"ok": True})
        self.send_json({"error": "non trovato"}, 404)


if __name__ == "__main__":
    print(f"Mappa del Cielo: http://127.0.0.1:{PORT}")
    print("File chiavi:", ENV_FILE, "(trovato)" if os.path.exists(ENV_FILE) else "(MANCANTE)")
    print("OpenCode Go:", "chiave trovata" if GO_KEY else "chiave mancante (OPENCODEGO_API_KEY)")
    print("OpenRouter:", "chiave trovata" if API_KEY else "chiave mancante (OPENROUTER_API_KEY)")
    print("Modelli:", ", ".join(c["id"] for c in model_choices()))
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
