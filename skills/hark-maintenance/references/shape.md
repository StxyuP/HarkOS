# hark shape and settings flow

Part of `hark-maintenance`. Read when: What hark is, where each kind of truth lives, how settings reach the screen, and how a change becomes live.

## Current shape (verified 2026-12-08) — hark is NOT a Hermes plugin

- **Product surface:** standalone. `python hark_serve.py [--port]` serves the web app from
  `src/standalone/` as-is (zero bundler, **no build step**) and the API under `/api/plugins/hark/*`.
  `/status`, not `/api/status`; a bare `/status` is 404.
- **Not a plugin:** there is no `plugin.yaml`, no `__init__.py`, no `desktop/`, no `dashboard/`.
  `hermes plugins doctor hark` answers "holds no plugin manifest … 0 registrations" — that is the
  current truth, not a breakage. The `~/.hermes/plugins/hark` junction is vestigial.
- **Settings home:** `hark_core.DEFAULT_SETTINGS` (values) + `WRITABLE = tuple(DEFAULT_SETTINGS)`
  (what `/settings` may write) + `_ENUM_SETTINGS` / `_INT_RANGES` (validation). No `config_schema`.
- **User data root:** `~/.hark` when it already exists (legacy is preserved in place), else
  `%LOCALAPPDATA%\Hark` — see `hark_paths.resolve_user_paths()`.
- **Two event logs, only one is live:** the app writes `~/.hark/hark/events.jsonl`. The
  `$HERMES_HOME/hark/events.jsonl` file is the old Hermes-plugin profile and is frozen — reading it
  and concluding "no calls have run" is wrong.
- **Gate:** `python scripts/test.py --no-deps` → 3/3 (pytest + node engine + node task queue).
  There is no `scripts/build.py`. `src/engine/*.js` are fragments only the node suite and
  `test_core.py` load; the shipped UI is `src/standalone/`.
- **Tool surface:** `hark_core.tool_catalog()` returns 19 (14 server + `look` + 4 call-side);
  `REGISTRY` holds 24 handlers. Sub-tools (`read_file`, `grep_project`, `edit_line`, `undo_edit` →
  `files`; `desktop_*`/`media_control` → `act`/`screen`; `run_readonly`/`system_check` → `shell`)
  are reached through an `action` argument — absent from the catalog is by design, not dead code.
- **Legacy aliases are intentional** (ADR P5); a handler with no catalog entry AND no internal
  caller is the only kind that counts as dead.

## The no-hardcode rule

A value the user can reasonably want to change has exactly ONE home and it is data:

```
hark_core.DEFAULT_SETTINGS  ->  hark_core.WRITABLE  ->  GET /status.settings
      (runtime default)          (what /settings may write)         |
                                        src/standalone/js/views/settings.js renders it
```

Never write a list, default, label or threshold into the JS. The screen reads `/status` and
renders whatever it returns; a new option appears without touching the view.
Built-in personas are code (`PERSONAS`); everything personal ships as `custom_personas` data
so it can be edited or deleted from the screen.

**A setting needs a reader, not just a field.** See the first trap below: a key that renders on the
screen but is read by nobody is worse than a missing feature, because the UI promises it.

**Memory provider** — the user may switch between Hermes native memory and other memory providers.
Keep the memory boundary behind `hark_core.status()['memory_provider']` so swapping is a setting
change, not a code change.

## Reloading after code change

Standalone has no plugin cache: `hark_serve.py` imports the modules at start, so **the running
server keeps the old code until it is restarted**. Changes take effect on the next start.

1. If the user has the app open, tell them the change is live on next start (or restart it
   yourself when they are not mid-call) — do not claim a live effect from a running process.
2. Prove the new code loads: start it on a spare port and read the API.

   ```
   python hark_serve.py --port 7867 --no-hotkey &
   curl -s http://127.0.0.1:7867/api/plugins/hark/status
   ```
   Then kill that process. `/status` carries `settings`, so a removed key or a new default is
   visible in the response itself.
3. The old Hermes-plugin reload ritual (`hermes gateway restart`, `hermes hark events`) no longer
   applies: the plugin manifest is gone and `hermes hark` has no CLI to register.

## No-hardcode, without the religion

A value a user would reasonably change goes in the settings chain above. Three things stay in code
on purpose, and turning them into settings is a debt, not a win: validation lists
(`MEMORY_PROVIDERS` — loosening it lets a typo through), tuned heuristics (`GL_PROGRESS` budgets),
and behaviour (tool names, `_POLICY` lines, pinned by tests). Storage caps are neither: the
`/log` args field was 400 chars and silently cut long `ask_hermes` requests, so it is 4000 now.

## Where the truth lives

| Question | File |
|---|---|
| what the model can call | `hark_core.tool_catalog()` |
| how a tool call runs | `hark_tools.REGISTRY.dispatch()` → `ToolPipeline` (one path since 496571b) |
| what the voice is told | `hark_core._POLICY` + `build_system_instruction()` |
| what the user can change | `hark_core.DEFAULT_SETTINGS` → `WRITABLE` → `/status.settings` |
| how a call is measured | `bench/score_call.py` over `<profile>/hark/events.jsonl` |
| why the engine is shaped this way | `createGeminiLiveEngine` (thin) + four factories |
