# hark voice and audio

Part of `hark-maintenance`. Read when: Gemini Live session handling, audio truncation, the begin()/mic race, and TTS output checks.

## Verifying audio output (edge-tts / local TTS)

edge-tts can close the socket mid-stream and write a 0-byte mp3 while still exiting 0. Never trust the exit code or "speaking_local" status:

1. **Retry the stream** on socket close (`ConnectionClosed`).
2. **Require real audio bytes** — check the output file size > 0 before reporting success.
3. **Keep the actual stderr** in the error message; do not route stderr to `DEVNULL` where the diagnostic is lost.
4. **Pick a voice that matches the language** (e.g. `th-TH-*` for Thai) so the SAPI fallback doesn't speak the wrong language silently.

## Diagnosing audio truncation (silent timeout)

When the user reports voice getting cut mid-sentence, run this procedure before proposing a fix:

1. **Check `turn_detection`** — read `hark_core.DEFAULT_SETTINGS["turn_detection"]`. `balanced` makes `_activity_detection()` return `{}`, so `build_setup` omits `realtimeInputConfig` entirely. Gemini then uses its default `endOfSpeechSensitivity = END_SENSITIVITY_HIGH`, which ends the turn at the shortest silence and cuts long speech (Thai especially).
2. **Verify with real code** — run `build_setup({**DEFAULT_SETTINGS, "turn_detection": "<mode>"})` and inspect `realtimeInputConfig`:
   - `balanced` → `<ABSENT>` (no config sent)
   - `patient` → `{"automaticActivityDetection": {"endOfSpeechSensitivity": "END_SENSITIVITY_LOW", "silenceDurationMs": 900}}`
   - `snappy` → `{"automaticActivityDetection": {"endOfSpeechSensitivity": "END_SENSITIVITY_HIGH", "silenceDurationMs": 350}}`
3. **Check the client** — `begin()` → `startMic()` streams 64ms mic frames continuously; no client-side gate cuts the mic. The truncation is server-side endpointing, not the mic.
4. **Do not guess the Gemini default** — read it from the Live API reference: `endOfSpeechSensitivity` default is `END_SENSITIVITY_HIGH`, `disabled` default is false (automatic VAD on).
- **Adaptive endpointing is not the fix** — it reads one `noiseLevel()` at session start, never mid-call, and `hark_core.py:916` ignores it unless `turn_detection == "balanced"`. If you need longer silence windows, set `turn_detection` explicitly instead of relying on adaptation.

## Audio `begin()` blocks session mint — bounded resume race

When the call hangs at `Connecting…` before `/session` is ever posted and the WebSocket trace is empty, `audio.begin()` is awaiting something that never resolves — most commonly `outCtx.resume()` with no user activation in a headless or test browser. The mic race blocks `start()` from posting `/session`, so the call never leaves `Connecting…` and no error is surfaced.

Fix pattern:
- Give `outCtx.resume()` a bounded race (e.g. 2.5 s) instead of an unbounded await.
- Give mic permission a bounded race (e.g. 4 s).
- Mic failures that are not explicit permission denials: log and skip so the text/tool path stays live; explicit denials still fail loudly.
- After the fix, verify `Listening…` appears within ~4 s of starting.
