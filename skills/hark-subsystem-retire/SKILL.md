---
name: hark-subsystem-retire
description: Use when retiring a legacy Hark subsystem.
---

---
name: hark-subsystem-retire
description: Use when retiring a legacy Hark subsystem.
version: 1
author: stx
license: MIT
metadata:
  hermes:
    tags:
      - hark
      - retire
      - subsystem
      - tauri
    related_skills: []
---

## When to Use

Use when retiring a legacy Hark subsystem (e.g. evolution/trinity/incident) and replacing it with DictateDictionary-owned word learning, including dependency cleanup across backend, standalone frontend, tests, and Tauri app context.

## Always-on rules

1. **Snapshot before mutate** — commit, branch, or patch file first; never start deletion without a revert path. `ไม่มีทางถอย = ยังไม่ลงมือ`.
2. **Map references before cutting** — `search_files` for subsystem symbols across `hark/`, `hark_*.py`, `src/`, `tests/`, `desktop/`, `scripts/` before deleting anything. Coordinate-backed claims only: file + line + value.
3. **Cut backend references first** — core singletons, tool surface, HTTP routes, settings UI, prompts, registry, plugins, agent. Remove one span at a time with unique anchors.
4. **Cut frontend references next** — standalone JS (`state`, `main`, `api`, `views/settings`, `views/activity`, `views/integrations`, `index.html`); remove trinity/evolution state keys, API methods, panes, grids, stats.
5. **Delete subsystem files last** — only after every reference is gone (e.g. `incidents.py`, `trinity.py`, evolution module).
6. **Verify with real execution** — `python -m compileall -q`, import check (`hasattr` False for removed engines), run `scripts/test.py`. If an `F` appears, isolate with Scientist Mode: don't repeat the same failing path 3×.
7. **Confirm Tauri context before touching UI files** — `desktop/src-tauri/tauri.conf.json` uses `frontendDist: ../dist`; `desktop/dist/index.html` is a loader that polls `http://127.0.0.1:7865/api/plugins/hark/status` then `location.replace` to the standalone UI served by `hark_serve.py` from `src/standalone/`. Do not delete `src/standalone` until Tauri references are confirmed or a bundled-UI decision is made.
8. **Update tests** — remove subsystem tests; add DictateDictionary word-learning tests: explicit teach immediate, implicit repeat threshold 2, correction immediate.
9. **Verdict** — when reviewing the plan or result, state one of `GO / ITERATE / RETHINK / KILL`. No hedging.

## Pitfalls

- A registry `notify` line can appear twice; deleting one occurrence leaves the other live — search all occurrences before editing.
- Do not delete `src/standalone` before confirming the Tauri loader still needs it; the loader polls localhost:7865 and redirects to the standalone UI.
- `scripts/test.py` runs over 600s → becomes a tracked background process; poll via `process_manage(action='wait', ...)`, do not re-run.
- Terminal flags inline `python -c`/`-e`; prefer `execute_code` or a script file for nontrivial inline Python.
- Zero unasked clutter: don't refactor beyond the subsystem removal scope; don't create abstractions the user didn't request.

## Notes

- Warm mirror first: receive raw drafts respectfully, then flag the hole (`BLOCKER / CONFLICT / DRIFT / NOTE`). Mistakes are data, not blame.
- Separate `[ตรวจแล้ว]`, `[สมมติฐาน]`, `[หาไม่พบ]`; `หาไม่พบ` is a valid answer, never guess to look complete.
