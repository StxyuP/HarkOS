# adding a feature to hark

Part of `hark-maintenance`. Read when: The setting-to-screen checklist, capability order, the settings panel model, and how to answer feature-planning questions.

## Adding a feature — the checklist

1. **Setting** — add the key to `DEFAULT_SETTINGS` (that alone makes it writable, since
   `WRITABLE = tuple(DEFAULT_SETTINGS)`); add enum/int bounds to `_ENUM_SETTINGS` / `_INT_RANGES`
   so a bad value is a 400, not a 500. Then **give it a reader** — a grep hit outside `hark_core.py`
   and `src/standalone/js/views/` — or it is a placebo toggle.
2. **Backend** — put the logic in `hark_core.py` (profile state, Gemini, memory) or the right
   module: `hark_tools.py` (server tools) · `hark_api.py` (routes) · `hark/agent/` (missions,
   dictate) · `hark/llm/` (brain, pool) · `hark/forge/` (routines, widgets). The browser-side
   engine is `src/engine/*.js` fragments; the shipped UI is `src/standalone/`.

   **Call journal** — `journal_state()` reads `hark/events.jsonl` (job.start carries the request,
   job.end the status) and returns `running` + `finished` inside `journal_window_minutes`; the same
   block goes into `build_system_instruction()` so the next call opens with what the last one left.
   `journal_note()` writes one memcore line into `journal_project` at hangup, and `recall_memory`
   searches both that project and `memory_project`. Nothing is ever rerun: the work lives in its
   Hermes session, the journal only remembers it. A `running` job whose session still exists is
   re-attached to `state.jobs` as `resumed: true` so `check_hermes` sees it and the poller delivers
   its answer; after `GL_RESUME_DEADLINE` (2 min) it is let go with a notice saying where it lives.
   Clip args and output at persist time (cap each at ~2 KB) so the mission journal stays small
   (660 KB → 52 KB at 20 steps) while the full record stays in memory for the active session.
   **Event log trimming** — `trim_event_log(path, max_bytes=2MB, keep=5000)` runs after every
   `events.jsonl` append (`dashboard/plugin_api.py`) and keeps only the newest 5000 lines once the
   log passes 2MB, so a long-lived profile stays cheap.
   **Thread id on jobs** — `check_hermes` returns `thread_id` per job so the model passes the right
   id to `read_thread`; `read_thread` resolves a job id to its session thread, and an unknown id
   returns `No thread called …` instead of a crash.

   **Project files** — `read_file` and `grep_project` are server tools in `hark_core.py`, scoped to
   the `project_root` setting: `_project_file()` refuses `..`, absolute paths and any dot-path, the
   reader caps at 200 KB / 400 numbered lines, grep skips `.git`/`node_modules`/hidden dirs and caps
   at 50 hits. `file_tools` turns both off. `fs_find` and `fs_grep` skip hark's own edit backups
   (`.bak-<stamp>`, `.redo-<stamp>`) so a search for a real file is not drowned in its own edit
   history. Pattern copied from JARVIS `actions/workspace_files.py`.

   **Screen look** — `capture_screen()` (hark_core) grabs ONE PNG of the main display via
   System.Drawing PowerShell on Windows, `screencapture` on macOS, grim/import on Linux; it is off
   unless `screen_look` is true. `GET /look` returns base64, and `CLIENT_TOOLS.look` in the engine
   pushes it as one `realtimeInput.video` frame, waits 250 ms, then tells the model to describe it.
   Cost on Windows: measure it warm (~0.7 s per call once the gateway is up, ~300 KB at 1280 wide);
   a cold `python -c` probe shows ~4 s and that number is the interpreter + imports, not the capture.

   **Project edits** — `edit_line` only *proposes*: `edit_project_file()` parks one change in
   `_EDIT_PENDING` (single slot, 120 s TTL) and returns `needs_approval` + `edit_approval`; the
   engine turns that into `state.editApproval` and an Approve/Deny card in both shells, and
   `POST /edit/answer` → `answer_edit()` writes a timestamped `.bak` then the file. `replace` needs
   the exact text to appear exactly once; `append` adds one line. No create, no delete. With
   `voice_approval` on, `listenForApproval()` answers the parked edit by the same whole-utterance
   rule (it checks `state.editApproval` first, then the Hermes approval), through `wire.answerEdit`.
   `undo_edit` puts the newest `.bak-<stamp>` back, keeping the undone text as `.redo-<stamp>`;
   calling it with no pending backup returns `error` rather than overwriting anything.
   `file_edits` gates both: off removes `edit_line` and `undo_edit` from the catalog entirely.

**Approval mode — confirm vs yolo** — `approval_mode` setting: `confirm` parks mutating proposals (file writes, clicks, shell writes, browser actions) in `APPROVAL_QUEUE` waiting for an answer — a UI click with a server-issued single-use proof, or voice when `voice_approval` is on; forged/replayed/expired proofs → 403. `yolo` runs everything immediately, nothing parks. Classifiers (`_files_mutating`, `_shell_mutating`, `_act_mutating`, policy label tuples) return `mutating: bool`, not tier ints. There is no Tier 4 click-only: a mutating action parks with `needs_approval` in confirm mode and runs outright in yolo. Read-only actions are automatic in both modes.

**Tool queue** — every voice tool call goes through one FIFO queue in `harkTools`
   (`toolQueue`, `toolRunning`): arrival order, one at a time, depth cap from `tool_queue_depth`,
   `toolCallCancellation` removes a call that has not started (no response is sent for it), and
   `state.toolQueue` drives the "N queued" line in both shells. `tool_queue: false` restores
   fire-and-forget. Settings: `tool_queue`, `tool_queue_depth` (1–32).

   **Concurrent jobs** — `state.jobs` holds up to five jobs; `state.delegation` points at the newest
   (finished or not, so the stage keeps showing a result after a job ends). One event listener and
   one poller serve every job, matched by `session_id`. `ask_hermes` refuses only a chat that is
   already working — a different chat runs alongside. `check_hermes` lists running jobs (or details
   one by `job` id); `cancel_hermes` asks "which" when several are live. `job_history` sets how
   many recent jobs the call screen and `check_hermes` keep. The stage says "N jobs running";
   progress and partial notices are budgeted per job.
3. **Route** — dashboard/plugin_api.py; raise `HTTPException(400)` on a bad value, never 500.
4. **UI** — both shells (`src/desktop.js` with `jsx`, `src/dashboard.js` with `h`). If it is
   user-editable, it belongs in `SettingsPanel`, driven by `/status` through `harkSettingsModel(status)`
   in `src/engine.js` — one model returns `ready`, `stale`, `line`, memory/persona sections, and
   `harkWriteError(error)` maps 404 to "restart the gateway". Same sections, labels, and order in
   both shells; no list hardcoded in either JS file.

   **Approvals on the web tab** — the engine already polls `approval.pending` and answers with `approval.respond` (same path Desktop uses). The web tab needs no server→client request channel of its own. Do not write comments claiming approvals can't reach this surface; they arrive by polling. Approve/Deny buttons work in both Desktop and the web tab.

- Approval summaries name the concrete target: `Run: <command>` / `Write <path>` /
  `Browser open: <url>`. A generic label leaves the user approving something they cannot
  identify, and a voice "approve" then finds nothing to close.
5. **Tool** (if the voice may call it) — `tool_catalog()` + `SERVER_TOOLS`/`CLIENT_TOOLS`, and a
   `_POLICY` line saying WHEN to call it. Policy lines are behaviour; tests pin them.
**Telemetry** — every tool/job boundary posts `harkEvent(env, {...})`; a real call is measured
from `bench/score_call.py`, never from a text bench.

**Reading bench/score_call.py** — split the latency before deciding what to tune: compare
`turn.end`, `first_audio_ms`, and `tool_wait_ms` separately. `turn.end` measures the whole turn
(answer + audio), `first_audio_ms` measures time to first audio, and `tool_wait_ms` measures only
tool execution. A non-tool turn can be slower than a tool turn because the cost is answer length /
TTS composition, not tool latency — `tool_wait_ms` is typically tens of ms while `turn.end` is
seconds. Do not assume the tool is the bottleneck; when `first_audio_ms` is fast but `turn.end`
is high, shorten the answer instead of optimizing tools.

   **Progress narration** — a job running ≥ 8 s is narrated every 15 s, max 4 times per job (what
   tool, what it's doing). A job ≥ 15 s with a partial answer ≥ 200 chars is previewed max 2 times,
   each marked "not the final answer."
7. **Test** — a python test for backend/route, a node test for engine behaviour. Then the gate.

   **Live tool testing through Studio** — the typed text path in Studio uses the same `engine.sendText` → live session as voice, so it is a valid stand-in for voice when no real mic is available. Exercise each tool through it: screen, self_inspect, set_timer, files, recall, ask_web, local_mcp, mission, forge, browser tabs, shell. For mutating actions (file writes, clicks), click the approval pill and verify both sides — approve → file exists on disk with expected content; deny → file not created. STT and voice "approve" utterances still need real-mic verification; the text path proves tool wiring, not speech recognition.

**Real-mic voice command test — Playwright fake audio capture**

When you need to prove STT + voice actually hears speech (not just text wiring), feed a real wav as the system mic instead of typing:

1. **Convert the wav to 48 kHz mono with a leading silence pad.** Speech must land after the Listening phase (Connecting… → Listening takes ~2 s); audio before Listening is dropped by the suspended AudioContext.
   ```
   ffmpeg -y -v error -i <in.wav> -af adelay=6000|6000,apad=pad_dur=2 -ac 1 -ar 48000 <out_pad.wav>
   ```

2. **Launch headless Chromium with the wav as the mic.**
   ```
   --use-file-for-fake-audio-capture=<out_pad.wav>
   --use-fake-device-for-media-stream
   --use-fake-ui-for-media-stream
   --autoplay-policy=no-user-gesture-required
   ```
   plus `permissions=["microphone"]` in the browser context. See `scripts/voice_test.py` for a re-runnable probe.

3. **Click `#callBtn`, poll `#stagePhase` until `Listening`, then read `.msg` transcript entries.** Assert on concrete output (file searched, URL opened, date returned), not on "page loaded".

**Pitfall — WebAudio fake mic via browser-harness does not work.** Decoding base64 WAV chunks into a browser AudioContext then connecting to `createMediaStreamDestination` yields `peak: 0` and `AudioContext suspended` in headless: the decode context and the engine's capture context are different objects, and the context is suspended without a real user gesture. Do not use that path. Use `--use-file-for-fake-audio-capture` instead.

**Pitfall — standalone server caches modules at start.** `hark_serve.py` imports at boot; `src/standalone/` JS/CSS changes take effect only on restart. After patching the UI, restart `hark_serve.py` before testing, then hit `/status` to confirm the new build is loaded.

## Capability expansion order — the JARVIS ladder

When deciding what voice-callable tool to add next, expand in this order. Do not skip steps.

1. **read_file + grep** — read-only, project-scoped, size-limited. JARVIS's `workspace_files.py` shows the pattern: `_resolve_workspace_file()` rejects any path outside the selected project root, `_MAX_FILE_BYTES` caps read size, and the active editor file is readable without a path. Read and write stay in separate tools; the model must see before it may change.
2. **edit_line** — narrow line-level edits. Every change passes `approval.respond` gating, writes a `.bak` backup first, and reads back to verify. Approval uses the engine's existing `approval.pending` / `approval.respond` poll path; the web tab reaches it the same way as Desktop — no separate server→client channel.
3. **look** — screenshot captured by the agent and returned as a description; pixels never enter the voice channel. JARVIS's `screen_processor` + `cameras` is the reference.
4. **pointer** — mouse/keyboard/window control via `computer_use`, gated by approval per action. JARVIS's `computer_control` + `window_control` + `inputlock` is the reference.

A tool that writes files without read_file+grep first is a guessing tool. A tool that clicks without look is a blind tool.

## Saved choices on the call screen
Model, voice, and persona chosen on the call screen are written to settings so the next call starts with them — they are not one-call overrides. The backend setting has exactly one home (`hark_core.DEFAULT_SETTINGS` / `WRITABLE`); the shells read `/status` and render whatever it returns.

## Settings panel — one model, both shells

`harkSettingsSections(status)` in `src/engine.js` is the single source for the settings screen:
sections → fields (`toggle | select | number | text`), each with a label, a one-line hint and its
value. **Adding a setting means adding one field there** — never a new row in a shell. Both shells
render it generically (`SettingRow` in each), the open section is a card, and
`tests/test_core.py::test_every_writable_setting_has_a_field_on_the_screen` fails when `WRITABLE`
gains a key with no field, so the screen cannot drift behind the backend.

`harkSettingsModel(status)` still supplies `ready`, `stale`, the memory line and the custom
personas list.

`harkSettingsModel(status)` in `src/engine.js` is the single source for what the settings screen
shows and whether it can accept input. Read once from `status.ok`, `status.settings`, `status.memory`:

- `ready: false` / `stale: true` → show "restart the gateway to load this screen", disable every
  control (select, inputs, buttons) — do not render a provider name that came from nowhere.
- `memory.effective` and `persona` marked `· in use` so the screen tells the user what is active.
- `harkWriteError(error)` — 404 → "The gateway is running an older hark. Restart the gateway,
  then try again."; any other error string passes through unchanged.

Both shells import the same model and render the same sections, labels, and order. Desktop uses
`jsx`/`jsxs`, dashboard uses `h` — identical layout, different element factory.

## Responding to feature-planning questions

When the user asks what to add to hark, what is missing, or for ideas — never answer with one
sentence and stop, forcing them to keep prompting. The reply must be:

- A short structured list: what exists now, what is missing, what to do next
- One item per sentence, in the user's language
- Substance first; a follow-up question, if any, comes after the list, not before it
- If the update comes back thin, send the same task back saying what is missing instead of
  ending the turn

This applies to ideas, plans, reviews, and anything that needs thinking: call `ask_hermes` in
the same turn with a self-contained brief, then deliver the full list.
