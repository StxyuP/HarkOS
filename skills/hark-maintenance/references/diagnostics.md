# diagnosing hark

Part of `hark-maintenance`. Read when: Reading a bad call from the log, the gate, a dead orb, test migration, and the lint/CSP/build reality.

## Reading a bad call from the log

`<profile>/hark/events.jsonl` is the evidence, not a hunch: `tool.start` carries the args, `tool.end`
carries status + `detail` (the error text) + ms, `job.start`/`job.end` the request and duration.
A 1 ms error is a validation path, not a network failure. The recurring mistake is an id: the voice
passes a job id or a project name where a thread id belongs, so `check_hermes` returns `thread_id`
and `read_thread` accepts either. Measure routing with `bench/score_call.py --script`, never by ear.
For a quick scan of these log shapes, run `scripts/diagnose_events.py` in the skill directory — it reports duplicate `job.end`, jobs started without `job.end`, and tool errors with `detail=None`.

For a number instead of a hunch, `bench/score_call.py --summary --since "YYYY-MM-DD HH:MM" --out bench/baselines/<profile>-<date>.json`
aggregates a real call window: turns, first-audio median/p90, tool calls with error rate by tool, and job ends
(duplicate, started-without-end). Compare the same field after a change. `--since` takes a space, the log
writes ISO `T` — the comparison normalizes both, so do not "fix" it by hand. Routing accuracy still needs
`--script` on one live call; `bench/out/` is scratch and gitignored, `bench/baselines/` is tracked.

## Making a tool failure diagnosable after the fact

`tool.end` events can carry `detail=None` (measured 23/23 on this build), and `harkEvent` drops arg
values entirely, so the log cannot tell you *why* a call failed. Route every non-ok result through a
single outcome helper (`harkToolOutcome`) before `finishActivity`/`harkEvent` so `status` and `detail`
are set together. Persist `args_keys` (argument names only, clipped to 40 chars) and `action` (for
`act`) through engine → POST /log → privacy sanitizer → events.jsonl — never the argument values.
Add `args_keys` and `action` to `_EVENT_FIELDS` in `hark/core/privacy.py`; stamp handler-returned
errors without a `code` via `policy.error_code(err_msg)` before `_notify_incident`.

## Reliability notes

- **Event batching** — `harkEvent` queues into a module-level batch flushed at 20 events or 1.5 s
  (`GL_EVENT_BATCH`), and `stop()` flushes. `POST /log` takes `{events: [...]}` (max 200) and keeps
  the single-event shape. Tests must assert on `t.loggedEvents()` — `t.logs` holds batches now.
- **Session mint cap** — `/session` is limited to 20 starts per minute per gateway process
  (`_session_slot` in plugin_api), counted on *attempts* so a broken-key loop dies cheaply.

## The gate (never claim done without it)

```bash
cd /c/Users/gugmn/Workspace/hark
python scripts/build.py            # bundles from src/
python scripts/test.py [--no-deps] # 3/3: bundles fresh, python suite, node suite
hermes plugins validate hark       # admission lint on plugin.js surface
hermes plugins doctor hark         # import + registration
node --check desktop/plugin.js && node --check dashboard/dist/index.js
# after the detached restart has run:
hermes plugins doctor hark         # confirm the new build is loaded
hermes hark events --tail 5        # confirm events are flowing from the new build
```

## Checking whether a change is allowed — lint, CSP, and build reality

Before proposing a capability migration (e.g. ScriptProcessor → AudioWorklet) or a structural change (e.g. splitting src/engine.js into a package), verify empirically instead of trusting code comments or assumptions:

1. **Lint** — `hermes-agent/hermes_cli/plugin_validate_desktop.py` is the admission lint for `plugin.js`. Run its forbidden/review patterns against your proposed JS (strip comments first, mask regex literals). A comment like "catalog rule: no blob/module loads" is not enforced — `audioWorklet.addModule(URL.createObjectURL(new Blob([...])))` produced zero forbidden and zero review hits. Don't assume; probe.
2. **CSP** — `hermes-agent/hermes_cli/webapp_page_policy.py` sets `page_headers` for Webapp HTML. `worker-src 'self' blob:` and `script-src 'self' blob:` are already present, so blob-based module loading is permitted in the web surface. Desktop CSP is separate — confirm before assuming.
3. **Build** — `scripts/build.py` does placeholder substitution only (`/*@ENGINE@*/` → engine.js text, `/*@PLUGIN_ID@*/` → plugin id). There is no bundler. Splitting `src/engine.js` into multiple files requires adding concatenation or a bundler step, and `tests/fakes.mjs` loads the engine as one file via `new Function(source + return {...})` — it breaks on split files.
4. **Python half** — `plugin_api.py` loads `hark_core.py` via `spec_from_file_location` at a fixed path. Moving `hark_core` into a package changes that path.
5. **Validation CLI** — `hermes plugins validate <path>` requires a path argument; running it bare errors out.

If the empirical check passes, the change is lint-safe. If it fails, the change is blocked at admission regardless of how useful it seems.

## Diagnosing a dead orb / frozen standalone UI

When the user reports "the orb is gone" or "buttons at the bottom can't be pressed," do not assume the controls are covered or disabled. A JS exception in the orb frame loop can kill the whole render loop while leaving every button `pointer-events: auto` and hit-testing as itself.

1. **Read the live source first** — open `src/standalone/js/chrome.js` on disk and check `createOrbLoop` → `resolveOrbGesture`. A variable (e.g. `prog`) used before its `const` declaration throws `ReferenceError` every frame; the `requestAnimationFrame(frame)` at the end of `frame()` never re-enters, so the canvas stops drawing and the page looks frozen.
2. **Verify pixels, not impressions** — open the running page (`http://127.0.0.1:7865/`), read the orb canvas (`#orb`) and count non-zero alpha pixels via `getImageData(0,0,w,h).data`. Zero non-zero alpha means nothing is drawing; a live orb shows tens of thousands.
3. **Verify controls are reachable** — `getComputedStyle(btn).pointerEvents` must be `auto`, and `document.elementFromPoint(cx, cy)` on a button's centre must return the button itself (or a child of it). If both pass, the button is not blocked; the page is just not redrawing.
4. **Find the variable-declaration-order bug** — grep for `prog` (or the suspect identifier) in `resolveOrbGesture`: if `activeTool = ... || !!prog` appears before `const prog = ...`, move the declaration above the first use. This is the exact mechanism that killed the Orb A+B render loop.
5. **Prove the fix live** — restart `hark_serve.py` (standalone has no plugin cache; the running server keeps old code until restarted), reload the page, re-measure canvas pixels and button click focus. Then run the node engine suite (`node tests/engine.test.mjs`) to confirm no regression.

## Migrating hark tests when semantics change (tier → mutating binary)

When hark's production code drops `tier` and switches to binary `mutating`, migrate every test file that still imports or asserts the old symbols. Do this per-file, never batch-write all files at once.

**Always-on rules**

1. **Verify source before touching tests.** Open the production file (`hark_tools.py`, `hark/core/approvals.py`, `hark/tools/registry.py`, `hark/tools/ops.py`, `hark/forge/evolver.py`, `hark/llm/router.py`, `hark/tools/browser_dispatch.py`) and read the real signature (`propose(mutating=)`, `ToolSpec.mutating`, `classify_browser_click -> bool`, `_act_mutating -> bool`, etc.). Do not guess from memory or from another test file.
2. **Back up before touching.** Copy any file you will edit to `scratch/hark-backup-pre-<purpose>` before the first patch, so a wrong patch is revertible.
3. **Patch one file at a time, targeted only.** Use `patch` with unique context lines; do not write a long script that overwrites whole test files. Only touch lines that reference the old semantics (`tier=`, `AutonomyTier`, `classify_*_tier`, `click_only`, tier ints like `== 4`).
4. **Run the gate per batch.** After each file (or small batch of related files), run `python scripts/test.py` or `python -m pytest <file> -q` to prove green before moving on. Do not claim done after writing a stub.
5. **3-Strike Scientist Mode.** If you try the same patch path 3 times and it still fails, stop guessing. Form a new hypothesis, isolate the variable, run a minimal repro, and find the root cause before patching again.
6. **No apology theater.** If a patch misses, state the root cause in one sentence and fix it immediately.

**Pitfalls**

- **Hand-rolled mocks reimplement the old shape.** A test's `FakeSession` or local `browser` fixture may expose `snapshot(query=)` / `click_label` that no longer exist on `BrowserSession` (which now has only `snapshot(limit)` / `click(ref)`). Grep the production class before assuming the mock's API is still valid.
- **Local fixtures don't cross files.** A `browser` fixture defined in `test_browser.py` is not available in `test_auto_hybrid.py`; don't import it across files.
- **Deleted symbols still imported.** Tests that import `AutonomyTier`, `classify_write_tier`, `self_inspect_tier`, `propose(tier=...)`, `_choose_browser_provider`, `_url_prefers_bsk` will fail at collection. Search the test tree for these symbols before declaring a batch green.
- **`tier` carve-outs don't exist anymore.** `answer()` verifies proof only when proof is sent; there is no Tier 4 hard-lock, no voice ban at the queue level, and `scope_grant` works for any mutating action with a verified UI proof. Do not assert `403` for Tier 4 scope or click-only edits.

**What green looks like**

Every test file that referenced `tier` now references `mutating` (boolean), `propose(mutating=...)`, `grant(source, receipt)`, `is_allowed(key, mutating)`, `classify_browser_click -> bool`, and the gate `python scripts/test.py` returns 3/3 with no red in the migrated files.
