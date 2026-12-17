# hark approval gate

Part of `hark-maintenance`. Read when: The confirm/yolo gate, how _POLICY is changed, and how refusals should teach the right call.

## Tool refusals teach the right call — never loop on a bad input

When a tool handler rejects a call, the error message names the exact replacement call the model
should make instead:

- `browser open` refuses a `file:` URL → tells the model to use `act(action='open')` for local files
  or `files(action='read')` to read content.
- `act focus` without a target window → names the missing target and points at
  `screen(action='windows')` to enumerate windows first.

The refusal must be a closed-set code + a one-line hint, not a silent `ok:false` or a generic
retry-inviting message. A refusal with no way out causes the "87 failures in one session" loop
(`file:` URLs rejected repeatedly with no alternative offered). Teach the way out on the first
rejection.

## Modifying `_POLICY` — TDD first, gate after

`_POLICY` lines in `hark_core.py` are behaviour, not configuration. Tests pin them.

**The workflow:**

1. **Write the regression test first** — add it to `tests/test_core.py` (or the permanent test file for that area). Run `python scripts/test.py` until it fails (RED) on exactly the lines you mean to add. If it passes, the test is not pinning anything.
2. **Patch `_POLICY`** — one imperative sentence, no fluff. The user does not want unnecessary or long comments in code.
3. **Run the full gate** — `scripts/build.py` then `python scripts/test.py` (3/3: bundles fresh, python suite, node suite). `git diff --check` clean.
4. **Do not commit or reload** while unrelated work is pending in the repo — touch only `_POLICY` and its tests; leave other changed files alone.
5. **Clean up temporary test files** — if you created a throwaway test file to isolate behaviour, remove it once the regression is pinned in the permanent test file.

**Pitfall — concurrent test-file edits:** sibling work can clobber `tests/test_core.py` between your read and your patch. Re-read the file fresh immediately before patching, and anchor on unique surrounding context lines so a stale patch does not fail silently or land wrong.

**Pitfall — direct `pytest` needs PYTHONPATH:** Running `python -m pytest tests/test_core.py` directly (not via `scripts/test.py`) raises `ModuleNotFoundError: No module named 'agent'` unless `PYTHONPATH` includes both the hermes-agent path and `.devdeps`: `PYTHONPATH='<hermes-agent>;<hark>/.devdeps' python -m pytest ...`. Prefer `scripts/test.py` which sets this up; use the env var only when running pytest directly.

**Request-structuring template (the `_POLICY` line to add):**

- Before delegating, structure the request as: goal, actions, context and constraints, and success condition.
- Preserve the user's intent and constraints; do not add steps, targets or permissions they did not give.
- Put unresolved assumptions in the request.
- If the ambiguity would change what you do or what success means, ask one concise question before delegating.
- Do not ask about details that do not change the work.

- Mutating classification is a test invariant — `_files_mutating`, `_shell_mutating`, `_act_mutating` return booleans.
  Do not weaken the mutating boundary silently; a failing test is the invariant, not a suggestion.
  Change the policy line and its test together.
