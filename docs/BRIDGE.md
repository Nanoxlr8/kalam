# Page <-> app messages

The main window page (`ui/`) talks to the Rust app with JSON over `window.chrome.webview`.

* Page to app: `{"id": 7, "cmd": "history.list", "args": {...}}`
* Reply: `{"id": 7, "ok": true, "data": ...}` or `{"id": 7, "ok": false, "error": "text"}`
* App to page, unprompted: `{"event": "result", "data": {...}}`

The page never sees an API key, never loads anything from the network, and the app refuses to navigate it anywhere.
Unknown commands get `ok:false`. Field names are the serde names of the Rust types.

## Commands

| cmd | args | data |
|---|---|---|
| `init` | – | `{version, settings, keys, mics, engines, local_model, limits, state, data_dir, autostart_blocked}` |
| `settings.set` | `{patch: {...}}` any subset of `Settings` | the full new `settings` |
| `key.save` | `{engine: "gemini"\|"elevenlabs"\|"groq", key}` (`engine` here is the provider) | `keys` |
| `key.remove` | `{engine}` | `keys` |
| `key.test` | `{engine, key?}` (no key = the saved one) | – ; answer comes as event `key_test` |
| `hotkey.capture` | `{}` | `{name: "f8"}` once the user pressed a key or a mouse side button; `{name: null}` on Esc or 10 s |
| `hotkey.check` | `{name, field: "hotkey"\|"hotkey_paste_last"\|"hotkey_edit"}` | `{ok, problem: null\|"in_use"\|"reserved"\|"types_text"\|"duplicate"}` |
| `dictation.toggle` / `dictation.cancel` | – | – |
| `history.list` | `{search, before, limit, filter: "all"\|"failed"}` `before` = id of the last row you have | `{rows: [HistoryRow], more}` |
| `history.copy` | `{id, literal: bool}` | – |
| `history.delete` | `{id}` | – |
| `history.clear` | – | – (also deletes saved audio, vacuumed) |
| `history.retry` | `{id}` | – ; progress comes as `row` events |
| `history.audio` | `{id}` | `{mime: "audio/ogg", base64}` |
| `history.correct` | `{id, text}` user fixed the text | `{suggestions: [{from, to}]}` words worth adding to the dictionary |
| `stats.home` | – | see below |
| `stats.usage` | `{period: "today"\|"7d"\|"30d"}` | see below |
| `copy` | `{text}` | – |
| `open` | `{what: "data_dir"\|"logs"\|"gemini_key"\|"elevenlabs_key"\|"groq_key"\|"mic_privacy"\|"webview"}` | – |
| `local.download` / `local.remove` | – | – ; progress as `local_model` events |
| `mic.test` | `{on: bool, id: string\|null}` | – ; levels as `mic_level` events |
| `data.export` / `data.import` | – (native file dialog) | `{saved: bool}` / `settings` |

`keys` is `{"gemini": {"saved": true, "hint": "…x9Qk"}, "elevenlabs": {"saved": false, "hint": ""}, "groq": {...}}`.
`mics` is `[{"id": "...", "name": "...", "is_default": true, "bluetooth": false}]`.
`engines` is `[EngineHealth]`, `local_model` is `LocalModelState`, `state` is `{"phase": "idle", "id": null}`
with phase one of `idle arming listening working done held notice error`.
`limits` is `{"<model>": {"rpm": [used, limit], "rpd": [used, limit], "tpm": [used, limit], "reset_in": secs}}`; limit null = none published.

`stats.home`:
```json
{"today": {"dictations": 12, "words": 840, "audio_secs": 410, "saved_secs": 850}, "streak_days": 5,
 "total": {"dictations": 900, "words": 61000, "saved_secs": 60000},
 "latency": {"last_ms": 480, "p50": 460, "p90": 790, "recent": [470, 455]},
 "last": HistoryRow or null, "pending": 0, "days": [{"day": "2026-12-23", "dictations": 12, "words": 840}]}
```
`days` covers the last 14 local days, oldest first, with empty days as zero.

`stats.usage`:
```json
{"rows": [{"engine": "gemini-live", "model": "...", "ok": 40, "failed": 1, "audio_secs": 900, "tokens": 22000, "words": 2400,
           "p50": 460, "p90": 790, "paid_cost_usd": 0.02}],
 "days": [{"day": "2026-12-23", "words": 840, "dictations": 12}], "total_paid_cost_usd": 0.02}
```

## Events

| event | data |
|---|---|
| `state` | `{phase, id}` |
| `level` | `{v}` 0..1, at most 20 a second, only while the page is visible |
| `interim` | `{id, text}` |
| `row` | a new or updated `HistoryRow` |
| `removed` | `{id}` the row is gone: the key press was part of a shortcut |
| `settings` | the full `settings` (changed from the tray or the pill) |
| `mics`, `engines`, `local_model`, `limits` | same shapes as in `init` |
| `key_test` | `{engine, ok, message, ms}` |
| `mic_level` | `{v}` |
| `goto` | `{page: "home"\|"history"\|"snippets"\|"dictionary"\|"apps"\|"usage"\|"settings"}` |
