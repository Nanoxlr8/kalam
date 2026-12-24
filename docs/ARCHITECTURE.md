# Kalam 2 architecture

One small native Windows program. No Python, no Electron, no browser engine in the always-on part.

```
key down ─▶ input thread ─▶ UI thread: Orchestrator (pure state machine) ─▶ effects
                                   │
      audio thread (WASAPI) ──20 ms frames──▶ engine thread (tokio) ──▶ live socket (while you talk)
                 └──▶ data thread: Opus file on disk (crash-safe)          └▶ backups raced only if live is late
      context thread (UI Automation) ─ what field is this, text around the caret
      insert thread ─ focus check, paste/type, read back, clipboard restore
```

## Rules that keep it fast and unhangable

1. The UI thread never does I/O. No microphone, network, disk, clipboard or UI Automation call on it. Nothing on it may take more than 5 ms.
2. Workers talk to the UI thread only by posting messages. Nobody waits for the UI thread; the UI thread waits for nobody.
3. `kalam_core::orchestrator::Orchestrator` owns every decision. It is pure: `handle(now, input) -> effects`. Every state has a deadline, so no input sequence and no lost message can leave it stuck.
4. A worker that can hang on someone else's process (UI Automation, clipboard, a dying audio driver) runs with a deadline. If it misses it, its thread is abandoned and replaced, and the dictation goes on without it.
5. Every worker body is wrapped in `catch_unwind`; a panic becomes a normal failure with the audio kept.
6. Audio is on disk before the network sees it. It is deleted only by the retention setting.
7. Idle means idle: no timer, no animation, no polling. 0 % CPU.
8. The main window (WebView2) exists only while open. Closing it destroys the web view and gives the memory back.

## Crates

| Crate | What | Runs on |
|---|---|---|
| `kalam-core` | types, settings, history, text rules, audio maths, orchestrator | any OS, fully unit-tested |
| `kalam-engine` | live engine, backups, local engine, router, mock servers | any OS, tested against mocks |
| `kalam-app` | the Windows program | Windows 10 1809+ |
| `ui/` | main window page (plain HTML/CSS/JS, embedded in the exe) | WebView2; opens in any browser with a mock bridge |

The contracts are the public types in `kalam-core/src/types.rs`, `orchestrator/mod.rs`, `data/mod.rs`, `text/mod.rs` and `kalam-engine/src/lib.rs`.

## Latency plan

Google's old route uploaded the clip after key-up and waited (~1.7 s, sometimes 30-70 s). Kalam 2 works while you talk:

1. A spare TLS+WebSocket connection is always ready (no quota, renewed quietly, dropped after long idle).
2. Key down: capture starts, the spare gets its `setup`, frames stream as they are recorded.
3. One turn per dictation, one socket per dictation (the engine's smart mode remembers earlier turns on a socket). Only literal mode may commit at pauses. Dictations past ~150 s are cut at a pause, because the server ends a turn at ~220 s.
4. Key up: a short tail is recorded (last syllable), the live final arrives (target p50 under 500 ms).
5. If live is late, breaks, or its text looks wrong, a *different* engine gets the whole clip. First good answer wins, exactly once.
6. Nothing works? The audio is on disk, the row says why, one key retries, and offline rows are sent by themselves when the network returns.

One account per provider. No key rotation.
