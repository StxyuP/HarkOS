# Routing eval — what it measures and how it avoids fooling itself

`scripts/routing_eval.py` asks the **real** model (Gemini Live over
BidiGenerateContent by default, or the text workhorse with `--mode text`) to pick a
tool for a spoken user utterance, using the **production** catalog and policy text
(`hark_core.tool_catalog` + `prompts.build_policy_text`). It grades the first
function call the model emits.

## Anti-flattery rules

1. **Utterances come from real usage, not from tool descriptions.** They are written
   the way a user speaks (Thai, colloquial; a few English), never copying words from
   `description` / `routing_hint`.
2. **No mocks.** The model is called for real; a failed call is reported as an error,
   not skipped or scored as pass.
3. **Trap cases are included on purpose** — utterances whose obvious keyword belongs
   to a different tool ("อ่านหน้าเว็บนี้ให้ฟังหน่อย" → `read_aloud`, not `browser.read`;
   "เปิด Chrome ขึ้นมา" → `act.open`, not `browser.open`).
4. **Clarify cases** exist: "ช่วยทำให้เสร็จหน่อย" must produce **no** tool call.
5. **dev / test split is fixed.** Tune descriptions against `dev` only; `test` is
   reported as-is. Do not edit a case after seeing its result.
6. Grade is **tool + action exact match** (action is checked only when the case
   specifies one).
7. Report the failures, not just the percentage.

## Run

```bash
PYTHONPATH=.devdeps python scripts/routing_eval.py --mode live --split dev
PYTHONPATH=.devdeps python scripts/routing_eval.py --mode live --split test
PYTHONPATH=.devdeps python scripts/routing_eval.py --mode text --model gemini-3.5-flash-lite --split all
```

Live mode needs `GEMINI_LIVE_API_KEY` (or `GEMINI_API_KEY` / `GOOGLE_API_KEY`) in the
environment. Live models reject `responseModalities: ["TEXT"]`; the harness uses
`["AUDIO"]` and reads the `toolCall` frame.
