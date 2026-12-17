---
name: hark-maintenance
description: "Use when changing hark: keep it configurable."
version: 2.0.0
author: Mika
license: MIT
metadata:
  hermes:
    tags: [hark, voice, plugin, maintenance]
    related_skills: [code-craft, superpowers:verification-before-completion]
proof_contract:
  {
    "schema_version": "skill-proof.contract.v1",
    "skill": "hark-maintenance",
    "requirements": [
      {
        "id": "GATE_RUN",
        "description": "hark gate passes: build.py + scripts/test.py exit 0",
        "verifier": "tool_result",
        "tool": "terminal",
        "expected": {
          "exit_code": 0,
          "command_contains": "scripts/test.py"
        },
        "must_pass": true
      }
    ]
  }
---

# hark maintenance

## When to Use

Any change to hark: a new setting, tool, route, persona, memory behaviour or UI control; or when
the user asks to "make it configurable", "update the plugin screen", or "clean up hark".

hark is the full-duplex voice app at `C:\Users\gugmn\Workspace\hark`. Every change must keep it
editable from its own screen.

This file is the router. It holds the shape and the rules that outrank every area. Load **one**
reference for the part you are touching; loading several dilutes the procedure.

## Shape you can trust (verified 2026-12-08)

| Fact | Value |
|---|---|
| Product surface | standalone: `python hark_serve.py [--port]` serves `src/standalone/` as-is (zero bundler, no build step); API under `/api/plugins/hark/*`; `/status`, not `/api/status` |
| Not a plugin | no `plugin.yaml`, no `__init__.py`, no `desktop/`. `hermes plugins doctor hark` answering "holds no plugin manifest … 0 registrations" is the current truth, not breakage |
| Settings home | `hark_core.DEFAULT_SETTINGS` (values) → `WRITABLE` (what `/settings` may write) → `GET /status.settings` → `settings.js` renders it |
| User data root | `~/.hark` when it already exists, else `%LOCALAPPDATA%\Hark` — `hark_paths.resolve_user_paths()` |
| Live event log | `~/.hark/hark/events.jsonl`. The `$HERMES_HOME/hark/events.jsonl` file is the frozen old profile — reading it and concluding "no calls ran" is wrong |
| Gate | `python scripts/test.py --no-deps` → 3/3 (pytest + node engine + node task queue). There is no `scripts/build.py` |
| Tool surface | `hark_core.tool_catalog()` returns 19 (14 server + `look` + 4 call-side); `REGISTRY` holds 24 handlers |
| Sub-tools | reached through an `action` argument (`read_file`/`grep_project`/`edit_line`/`undo_edit` → `files`; `desktop_*`/`media_control` → `act`/`screen`; `run_readonly`/`system_check` → `shell`). Absent from the catalog by design, not dead code |

## The no-hardcode rule

A value the user can reasonably want to change has exactly ONE home and it is data:

```
hark_core.DEFAULT_SETTINGS  ->  hark_core.WRITABLE  ->  GET /status.settings
      (runtime default)          (what /settings may write)         |
                                        src/standalone/js/views/settings.js renders it
```

Never write a list, default, label or threshold into the JS. The screen reads `/status` and renders
whatever it returns. Built-in personas are code (`PERSONAS`); everything personal ships as
`custom_personas` data so it can be edited or deleted from the screen.

**A setting needs a reader, not just a field.** A key that renders on the screen but is read by
nobody is worse than a missing feature, because the UI promises it.

## Load one reference

| Situation | Read |
|---|---|
| What hark is, where each truth lives, how settings reach the screen, reloading after a change | `references/shape.md` |
| Adding a setting/tool/persona/route; capability order; the settings panel model | `references/features.md` |
| Labels, nav text, overlays, dock buttons, the drawer, the task-queue component | `references/ui.md` |
| The browser tool, `bsk_driver`, provider choice, JS-rendered pages | `references/browser.md` |
| The confirm/yolo gate, `_POLICY`, parked work, refusals | `references/approvals.md` |
| Gemini Live session, audio truncation, the `begin()`/mic race, TTS output | `references/voice.md` |
| Windows UIA bridge, shell sandbox, model pool, memcore writes, skill loading, the CLI | `references/platform.md` |
| Reading a bad call from the log, the gate, a dead orb, test migration, lint/CSP/build | `references/diagnostics.md` |
| Every trap that cost real time here, with coordinates | `references/traps.md` |

## Rules that outrank the area

1. **Parked is not done.** `needs_approval` means nothing happened on disk. Never say "created",
   "saved" or "done" for parked work: say it is waiting for approval and name the file or command.
   Verify the file, the row or the tab before reporting an effect — a `status: ok` from a call that
   only queued the work is not evidence.
2. **A tool that can park needs its own approval detail.** `_default_detail`
   (`hark/tools/registry.py`) knows only `files` and `shell`; a new mutating tool must render its
   target, or the user approves a sentence they cannot judge.
3. **One home per claim.** Two places stating the same rule will drift, and the copy nobody edits
   becomes the lie. Point at the other file instead of restating it.
4. **No long comments.** Short, only where they explain *why*, never *what*.
5. **The gate is the only proof.** `python scripts/test.py --no-deps` → 3/3 plus one real smoke
   path. If you did not run it, write "not run".

6. **Verify the memcore CLI contract before calling it from hark_memory.** The installed CLI exposes
   only `mcp/rebuild/doctor/graduate/decay/read/save/forget`; `--brain` is the only global flag and
   goes BEFORE the subcommand. There is no `--db`, no `--agent`, no `search`, no `remember`, no
   `project add`. `memcore_error(done)` already judges success by `returncode` *and* the `error:`
   prefix — use it for every call. Brain dir resolves from `MEMCORE_BRAIN_DIR` else `~/.memcore/brain`
   (not `MEMCORE_DB`).

7. **Normalize arguments before the registry missing-arg check.** `registry.execute()` rejects missing
   required args before `spec.validate` runs, so `{op: …}` without `action` dies at `missing_arg` and
   validate never normalizes it. Add op→action aliases (e.g. `n` → `visual_click`, `map` → `window`)
   and `target`/`title` fallbacks in `_act_validate`, not only in dispatch.

8. **Tool failures must carry `detail` together with `status`.** `tool.end` events can have
   `detail=None` (measured on this build), so reading the log cannot tell why a call failed. Route
   every non-ok result through a single outcome helper before `finishActivity`/`harkEvent`, and persist
   `args_keys` (names only, clipped) — never arg values — through engine → POST /log → sanitizer →
   events.jsonl so a failure is diagnosable after the fact.

## Verification

- The gate ran and its output is quoted (`3/3`), or the turn says "not run".
- Every new setting has a reader outside `hark_core.py` and `src/standalone/js/views/`.
- Every new mutating tool renders its target in the approval card.
- Every new UI control traces to a value `/status` returns.
- No claim of "done" rests on a parked or queued result.
