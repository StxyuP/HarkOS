# hark traps

Part of `hark-maintenance`. Read when: Every trap that cost real time here, with file:line coordinates.

## Traps that cost real time here

- **A setting with no consumer is a lie the UI tells.** `test_every_writable_setting_has_a_field_on_the_screen`
  only proves the *screen* renders it. Before shipping a key, grep the whole repo for it outside
  `hark_core.py` and `src/standalone/js/views/`; zero hits means the toggle writes a value nobody
  reads. Fixed this way: `tts_voice` (now passed to `SPEAKER.speak(voice=...)` through
  `hark_tools._local_tts_voice()`), `dictate_restore_clipboard` (now `paste_at_cursor(restore=…)`),
  and `auto_vision` (removed — it had no implementation at all).
- **`save_config(cfg, merge_existing=True)` deep-merges.** A deleted persona stays alive and its
  value gets coerced. Settings writes use `merge_existing=False, strip_defaults=False` with the
  full config read from disk.
- **Stale resumption handle kills a dropped call.** When a dropped call fails to reconnect with
  its handle, fail once, drop the dead handle, and retry carrying the conversation as context.
  A new call keeps the transcript and seeds the session with it; a dropped call must not take
  the conversation away.
- **Moving code with `text.replace(line, "", 1)` deletes the FIRST match** — usually the copy you
  just inserted into a factory. Cut by line range anchored after the start index, and assert
  before writing.
- **`// ── lifecycle` exists in more than one factory.** Anchor heading searches after the start.
- **The plugin module is cached by the running gateway.** Code changes only take effect after a
  gateway reload; say so instead of claiming a live effect.
- **`src/*.js` are fragments** with `/*@ENGINE@*/` / `/*@PLUGIN_ID@*/` placeholders, so
  `node --check` on them fails by design. Check the built bundles instead.
- **`hark_tools.py` has no `_files()`** — the file helpers live in `hark_files.py` and are reached as `_core()._files()`. Calling `_files()` there raises NameError inside a tool handler, which surfaces as `read_aloud failed: NameError`, not a traceback.
- **`core._tools()` is not `import hark_tools`.** The core loads the module as `hermes_hark_tools` through `_load_sibling`, so a test that patches `hark_tools.REGISTRY` edits a different module object than the one `run_server_tool` calls. Always take the module from `core._tools()` in tests.
- **`test_shell.py` is POSIX-only** and skips on Windows (105 skips is normal); the refusal itself
  is pinned by `test_shell_platform.py`.
- **No long comments.** The user does not want unnecessary or long comments in code
  (`ไม่เอา comment ที่ยาวไปนะ ไม่จำเป็น`). Keep comments short, only where they
  explain *why*, not *what*.
- **PowerShell bridge** — PS 5.1 stdout is CP874 by default; Thai control labels become replacement characters (`�`). Force UTF-8 in every `_ps_file` script body:
  `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)` injected *after* `param()` (param must remain the first statement). `ConvertTo-Json -InputObject @($list)` breaks in PS5.1; use positional `ConvertTo-Json @($list)`.
- **Never drive click by point coordinates** — a point that works on one screen resolution breaks on another; match by visible name through UI Automation.
- **Stale backend on `/settings` or `/persona`** means the gateway is still running an older
 module (its last `Mounted plugin API routes` line predates the change). The panel must say
 "restart the gateway" and disable controls, not show a made-up provider or swallow the 404.
- **`turn_detection` default is `balanced`, which sends no `realtimeInputConfig`** — `_activity_detection()` returns `{}` so Gemini uses its default `endOfSpeechSensitivity = END_SENSITIVITY_HIGH` and cuts the turn at short pauses. Always inspect the built config (`build_setup`) rather than the settings file.
- **`tool.end` error may carry no `detail`** — `events.jsonl` tool error rows can have `detail=None` (measured 23/23 on this build), so reading the log cannot tell you why a call failed. Route every non-ok result through a single outcome helper *before* `finishActivity` / `harkEvent` so `status` and `detail` are set together: `harkToolOutcome(result)` returns `{status, detail}` — `!result` → ok, `result.refused` → refused + clipped reason, `result.error` → error + clipped text, else ok with no detail. Tests must call `_test.flushEvents()` before asserting on logged events, because `harkEvent` batches writes (`GL_EVENT_BATCH`) and `t.logs` holds batches, not single events. Verify `detail` is populated end-to-end (`finishActivity` → `harkEvent`) before trusting a clean log as proof of no errors.
- **A job may start and never end** — `job.start` with no matching `job.end` means the delegation object was dropped before `finishDelegation` ran (resume path, crash, or early return). Check for start-without-end before concluding a job completed cleanly.
- **Adaptive endpointing is a one-shot guess, and inert outside `balanced`** — `hark_core.py:916` only consults it when `turn_detection == "balanced"`, so on `patient`/`snappy` the toggle does nothing at all. It reads one `noiseLevel()` (= `ambientPeak`) at session start, never mid-call, so it cannot rescue a turn that is being cut. `audio.begin()` awaits `startMic()` before `start()` posts `/session`, and `loadJournal()`'s RPC sits in between, so the mic is already streaming when the value is read — do not assume `ambientPeak ≈ 0` without measuring a real call. Set `turn_detection` explicitly instead of relying on adaptation.
- **`job.end` written twice** — `loadJournal()` re-attaches journal jobs as `status: 'working'` without deduping against `state.jobs`, so `finishDelegation`'s guard (`d.status === 'done' || d.status === 'failed'`) never fires on them and `harkEvent(job.end)` runs again. Dedupe by `id` on attach (skip ids already in `state.jobs`) before `finishDelegation` can emit a second `job.end`.
- **`read_thread` gets a job id, not always a session id** — resolve it through `state.jobs` before reading history; an unknown id returns `No thread called …` as an answer, not a crash.
- **MCP add/remove arguments** — `add_mcp_server` receives args as a space-separated string. Split on whitespace into a list (`['a.js','b.js']`); passing the raw string explodes it into individual characters (`['a','.','j','s',...]`).

- **Verifier runs before `rec.result` is set.** The verifier executed before the result was populated, so every long mission ended FAILED with "no result written" even though the work completed. Sequence the verifier *after* `rec.result` is assigned; a FAILED mission with real output is a sequencing bug, not a broken task.
- **`tool_calls` missing `type/function`, tool reply missing `tool_call_id`.** The assistant sent tool calls without the `type`/`function` wrapper and tool replies without `tool_call_id`, which surfaced as HTTP 400 code 11148 and killed the mission at turn two. Every tool call payload must carry `type: "function"` and every tool reply must carry `tool_call_id` matching the request.
- **Don't trust subagent reports; verify key claims by hand.** Delegated units return consolidated summaries that sound complete. Hand-check the first few claims yourself before treating the batch as verified — a subagent can report "done" on work that never ran.
- **Scoped file tools reject a root whose path segments hit the secret blocklist.** `SECRET_BLOCKLIST_RULES` in `hark/core/policy.py:94` matches any segment containing `secret`, so a workspace folder named e.g. `hark-p2secrets` makes `resolve_scoped_path` (`hark/tools/files.py:60-75`) refuse the root itself and `fs_find`/`fs_grep`/`fs_list` return `Access denied by secret blocklist` instantly — fast, not a hang. A benchmark probe without `ctx` silently falls back to the home dir (`_ctx_roots`, `files.py:39-45`), so `count=0` there is a probe bug, not a product bug.  Bench scoped tools with explicit `ctx={"project_root": ..., "fs_access_mode": "project"}` on a tree whose name avoids the blocklist, and run probes under a thread timeout so one hang cannot eat the session.
- **ripgrep enumeration is not a drop-in for `os.walk` in `fs_find`.** `rg --files` does not follow
  Windows junctions while `os.walk` does, so on `~/Workspace` a plain rg run returned 1453 files
  against the walk's 1714 — 261 real files (`.hermes/skills/**`, a junction to `.agents/skills`)
  silently missing. `--follow` restores parity (2071 raw → 1714 kept, missing=0). rg also ignores
  `_SKIP_DIRS` unless told, returning 6684 paths that Python then has to prune: on that tree
  `rg --files` took 62–186 ms but re-filtering cost 274–1283 ms, so end-to-end rg (337 ms) lost to
  the plain walk (88 ms). Measure enumeration **plus** the post-filter and a file-set diff against
  `_walk_files`, never the subprocess alone — a "74 ms vs 350 ms" number taken from the bare
  subprocess is what made this look like a win.
