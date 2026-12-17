# hark platform surface

Part of `hark-maintenance`. Read when: Windows UI Automation, the shell sandbox, the model pool, memcore writes, skill loading, and the CLI.

## Windows UI Automation bridge (desktop_click / desktop_scroll)

When a tool clicks or scrolls a visible control on Windows, use UI Automation through a PowerShell bridge (`_ps_file` in `hark_tools.py`), not guessed coordinates:

1. **Tree** — `_get_active_ui_tree(limit)` builds an element tree from `AutomationElement.RootElement`, returning name, role, and bounds for each visible control.
2. **Match priority** — exact label match first, then starts-with, then contains. "File" must not resolve to "Profiles" because contains matched a substring earlier in the list.
3. **Read identity before Invoke** — `InvokePattern.Invoke()` destroys the element. Read `$cur.Name`/`$cur.Role` into variables *before* calling `$pat.Invoke()`, otherwise the click result reports `name: ''`.
4. **Click result** — return `{status: 'clicked', name, matched, via: 'invoke', role}` so the model sees what actually matched.
5. **`@($list) | ConvertTo-Json` fails on PowerShell 5.1** with `Argument types do not match` once the list holds more than one object — this is what kept `_UiaWorker.inspect()` dead (`ok:false` on every call). Serialize with `$arr=$out.ToArray(); ConvertTo-Json -InputObject @{...; elements=$arr}` instead.
6. **The worker is reached through `hark_tools._uia()`** (one per process, `None` off Windows); `_get_active_ui_tree` and a named `desktop_click` use it and fall back to `_ps_file`. Tests that pin the one-shot script must patch `_uia` to `lambda: None`, or they spawn PowerShell.
7. **`_UIA_WORKER_PS` is one giant if/elseif chain** — every segment you replace must keep its closing `}` or PowerShell exits on `Unexpected token 'elseif'` and the worker looks dead (`ok:false`, or `did not answer`). Probe it with `subprocess.communicate(input='{"op":"inspect"}\n')` and read stderr before believing the code.
8. **`request()` must not block on `readline()` while holding the lock** — a hung PowerShell stops every later UIA call. It reads on a thread and kills the worker on timeout.
9. **Mutating clicks park in confirm mode** — `hark/core/policy.classify_desktop_action()` returns `mutating: true` for destructive verbs (delete/pay/shutdown/ลบ/ชำระ) and outbound ones (send/submit/login/ยืนยัน); `v3_act` proposes mutating actions through `APPROVAL_QUEUE` and returns `needs_approval` without clicking. In `yolo` mode nothing parks. A new risky verb goes in the label tuples in `classify_desktop_action`, not in `act`.
10. **Mutating follows the effect, not the action name** — `_act_mutating` classifies a coordinate click with no name as mutating, hotkeys carrying enter/f4/delete as mutating, and drag as mutating. A new action that can write or submit needs a line there. In confirm mode these park; in yolo mode they run.
11. **Inside a mission the pipeline must not park** — `MissionRunner._handle_approval` puts `mission_id` in its own proposal and re-runs the tool after approval. If the pipeline parks with a callback too, `queue.answer()` executes the action and the runner executes it again, and the mission can hang with no `resume()`. `execute()` returns a plain `needs_approval` when `ctx['mission']` is set.

## Mission skill-loading via skill-proof bridge

When a HARK mission should load a skill and apply its playbook, the path goes through Trinity's `skill-proof` bridge — not by dropping a `SKILL.md` into the hark repo (there are none there). This is the class of work: "make a mission consult a skill before acting."

**How it works** (read from source, not memory):

- `hark/plugins/trinity.py:99` — `SkillProofBridge.select_skill(goal, guard_ms, limit)` shells out to `skill-proof select --json --limit <N> <goal>`. Fail-open: returns `{"ok": False, ...}` when the binary is missing, disabled, or exits non-zero.
- `hark_core.py:815-819` — `_load_skill(mission_goal)` calls `trinity["skill_proof"].select_skill(goal)` only when `sp.enabled and sp.available()`, else returns `None`.
- `hark/agent/runner.py:492-501` — `MissionRunner` takes the loader result, extracts `content` or `playbook`, sets `rec.playbook`, and appends `[PLAYBOOK]\n<content>` to the mission system prompt. The skill is advisory text in the prompt, not executable code and not a tool-catalog change.

**Pitfalls**

- **Loaded skill changes the prompt, not behavior.** A skill's playbook is injected as instructions; the model may still ignore it. Do not treat `rec.playbook` as a guard or verification gate — it is context, not enforcement.
- **Fail-open means silent skip.** If `skill-proof` is not on PATH or returns non-zero, `_load_skill` returns `None` and the mission runs with no playbook. No error surfaces. Verify `sp.available()` before assuming a skill will load.
- **No SKILL.md in hark.** The hark repo has no `SKILL.md` files; skills live in the Hermes skills directory. A hark change that "adds a skill" means writing a skill in the skills directory, not editing hark source.
- **Playbook text goes into sys_prompt, not tool schemas.** The mission tool schemas come from `hark_core.tool_catalog()` — loading a skill does not add or remove callable tools. A skill that tells the model to call a tool not in the catalog is a dead instruction.

**Verification pattern** — see `tests/test_v3_agent.py:256` (mock `skill_loader` returning playbook text that lands in `sys_prompt`) and `tests/test_v3_tools_body.py:605-608` (mock `SkillProofBridge.select_skill` returning `{"selected": {"name": "memcore"}}`). A regression test for skill-loading should assert the playbook text appears in the mission system prompt, not merely that the loader was called.

## Model ladders and the key pool (hark_pool.py)

- **Verify every ladder model live before trusting it.** `gemini-2.5-flash*` is retired on this key tier: `generate_text(..., models=("gemini-2.5-flash-lite",))` returns `404 no longer available`. A dead name in a ladder costs a round trip on every call. Probe each name with one short `generate_text`, then keep only the ones that answer.
- **A model that never answers raises `OSError` (timeout), not `PoolError`.** `call_with_fallback` must catch `OSError` and move to the next model, or one hung model (`gemma-4-31b-it` times out at 20 s) ends the whole ladder.
- **Cooldowns are scoped** (`scope="search"` for `google_search=True`). Search grounding quota is separate from plain-text quota; an unscoped 429 marks the key cooling for both and plain calls then fail on a model that is fine.
- **Never re-raise "all keys cooling" as the first answer** — `_ordered_keys` returns `[]` when everything is cooling, which is correct; the caller's error is honest. Do not add a best-effort retry there: it breaks `test_pool_rotates_on_429_and_falls_back_across_model_ladder`.
- **`ask_web` has two paths.** Grounding first (`SEARCH_LADDER` + `google_search`); when it 404s/429s/times out, `_search_snippets()` scrapes DuckDuckGo lite (parse `class='result-link'` + `class='result-snippet'`, unwrap `uddg=` for the real URL) and `FAST_TEXT_LADDER` answers from the snippets with `via: "search"`. DuckDuckGo lite answers in ~1 s; grounding quota on a free key is gone most of the day, so the snippet path is the normal one, not the exception.

## memcore CLI contract from hark (hark_memory.py)

- **`memcore` exits 0 while printing `error: …` on stdout.** Judging success by `returncode` reports a saved journal note that never landed. Use `memcore_error(done)` (checks `returncode` *and* an `error:` prefix) for every call.
- **Subcommands are `mcp / rebuild / doctor / graduate / decay / read / save / forget` only.** There is no `search`, no `remember`, no `project add`, no `member add`, and no `agent` scoping. `--brain` is the only global flag and it goes BEFORE the subcommand; there is no `--db`.
- **Brain dir resolves from `MEMCORE_BRAIN_DIR` else `~/.memcore/brain`** — not `MEMCORE_DB` (the old sqlite path).
- **`read` prints JSON.** Search mode: `{mode:'search', query, count, results:[{rel_path,slug,project,type,title,when_to_use,content,...}]}`. Card mode: `{mode:'card', ...content}` or `{mode:'card', found:false, slug}`. Index mode: `{mode:'index', loaded_scopes, available_projects, index}`.
- **`save --project P --slug S --type T --when W --content C [--source-file F]`** prints JSON `{action:'created'|'updated', rel_path, slug, project, type}`. `BrainStore.save()` auto-creates scope dirs and calls `ensure_layout()`, so a project needs NO provisioning step — do not call `project add` or `member add`.
- **Admission gate:** `VALID_TYPES = {decision, lesson, preference, fact, rule}` — `'note'` is INVALID (do not pass `--type note`). `content` must be ≥12 chars stripped; `when_to_use` ≥5 chars.
- **Timeout:** bump `memcore_cli` timeout from 8s to 20s — `save` does a full index rebuild + git snapshot, and `read` rebuilds indexes on signature change.

## Standalone must not be told to delegate

`build_system_instruction` picks `_POLICY` vs `_POLICY + _POLICY_DELEGATION` from `tool_catalog()` — a standalone catalog has no `ask_hermes`, so the delegation block (and every "[Hermes update]" rule) must stay out of it. Tests: `test_standalone_never_tells_the_voice_to_delegate_to_hermes`. If you add a policy line that names a tool, check which catalog carries that tool.

## Shell sandbox traps (hark_shell.py)

- `path_args` decides what gets path-checked. Flags that eat the next argument are declared **per
  program** in `PATH_VALUE_FLAGS`; a flag not listed for its program never hides the argument after
  it (a global table once let `cat -n /etc/shadow` and `ls -d /root/.ssh` skip the check). A
  `--flag=value` is checked unless that flag is a value flag for that program.
- `path_refusal` judges dot-folders only in the part **after** the workspace root, so a workspace
  under `~/.local` still reads its own files while `work/.ssh` is refused.
- Pure parsing lives in `tests/test_shell_paths.py` (runs everywhere); end-to-end refusals stay in
  `tests/test_shell.py` (POSIX-only, skipped on Windows by design).
- `subprocess.run(timeout=)` alone does not end a grandchild that still holds the pipe —
  the deadline passes, the shell reports "timed out", and the command has already finished.
  Kill the whole tree on Windows (`taskkill /F /T <pid>`) or `killpg` on POSIX so the
  deadline is real: measured 3 s deadline answered in ~3.3 s, not 107 s.

## CLI — `hermes hark`

The plugin registers `hermes hark` via `__init__.py` for setup checks from a terminal:

| Subcommand | What it does |
|---|---|
| `doctor` | Checks the API key, lists Live models, mints a test session token |
| `models [--all --json]` | Lists Gemini Live models (`--all` includes transcription/translation; `--json` for machine output) |
| `events [--since --event --tail --json]` | Prints what the voice did on real calls from `<profile>/hark/events.jsonl`, newest last |
| `score --since ... [--script ...]` | Runs `bench/score_call.py` over the same event log |

`HERMES_HOME` controls which profile's `hark/events.jsonl` is read. Events are written by the engine once a call runs on this build — an empty file means no calls have run yet.
