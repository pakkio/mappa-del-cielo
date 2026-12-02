# Mappa del Cielo Natale

Calcola il tema natale da data, ora e luogo di nascita con effemeridi astronomiche reali (Astronomy Engine): ruota zodiacale, case, aspetti spiegati e un'analisi della personalità scritta da un modello linguistico.

- Trova da solo coordinate e fuso orario di tutti i comuni italiani e delle città del mondo sopra i 15.000 abitanti.
- Salva le persone in locale (`profiles.json`, mai nel repository).
- L'analisi usa OpenCode Go o OpenRouter; le chiavi si leggono da `~/.env` (`OPENCODEGO_API_KEY`, `OPENROUTER_API_KEY`) e non arrivano mai al browser.

## Avvio

Con Python: `python server.py` e apri http://127.0.0.1:8765

Con l'installer per Windows: scarica `MappaDelCielo-*.msi` dalle Release.

## Compilare l'installer

`rust/build.ps1` compila l'eseguibile Rust e crea l'MSI con WiX 5. La compilazione ufficiale è su GitHub Actions (`.github/workflows/build-msi.yml`).

Firma del codice gratuita grazie a [SignPath Foundation](https://signpath.org/).

## Licenza

MIT, vedi `LICENSE`. Attribuzioni dei dati e delle librerie in `NOTICE.md`.
