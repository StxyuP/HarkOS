# hark browser tool

Part of `hark-maintenance`. Read when: The browser tool, the bsk driver, choosing a provider, and reading JS-rendered pages.

## Browser tool (hark/tools/browser.py)

One lazy Playwright Chromium behind the `browser` tool, off by default (`browser_tools`). Actions: `open` (http/https only), `snapshot` (interactive elements with `ref` numbers), `click`, `fill`, `close`; click/fill are mutating and park in confirm mode; yolo runs them outright. Measured on the Windows host: cold `open` 9.3 s (launch + navigate), warm `snapshot` **35 ms** — the same job through UI Automation costs 750 ms, so a page task belongs here, not in `desktop_context`. `SESSION` is module-level and holds the browser between calls; tests patch `hark.tools.browser.SESSION` with a fake so no browser starts. Playwright browsers live in `%LOCALAPPDATA%\ms-playwright`; a version bump needs `python -m playwright install chromium` again.

`fill` on a `contenteditable` element (Gmail, Notion, X) must not call `input_value()` — that
raises and marks a successful fill as `outcome: unknown`, inviting a duplicate write. Read back
with `el.value ?? el.innerText` instead; if nothing is readable, report success without re-entering.

An ambiguous click outcome (BSK-style `element not interactable`) returns `retry_safe: false`
with a "do not repeat automatically" hint. Never retry a click that may have submitted a form,
paid an invoice, or logged the user in — a second click is a second charge, not a recovery.

## bsk_driver subprocess error parsing (hark/tools/bsk_driver.py)

When `bsk` CLI exits non-zero but still writes JSON to stdout — e.g. `tab list` with no active
session returns `{"code":"not_found","data":{"reason":"no active session"}}` — reading only
stderr (which is empty) and returning `{"error":""}` loses the real error. Parse stdout JSON
`error`/`message` fields before falling back to stderr. This applies to every bsk action
(tabs, read, scroll, snapshot, click, fill, open, select, media).

**Verification:** reproduce with `bsk tab list` when no session exists; confirm stdout carries
the JSON error while stderr is empty.

## Field names come from the payload, not from memory

`bsk tab list` sends `tab_id` (int); older payloads used `id`/`tabId`. Reading the wrong key made
every media action fail in 43–94 ms with an error message that named nothing. `_tab_id_of()`
(`hark/tools/bsk_driver.py:38-40`) walks `tab_id → id → tabId` and its docstring pins the provider
version that changed.

**Rule:** dump the real payload once (`bsk tab list --json`) before naming a key, and keep a
fallback chain with a docstring naming the version that introduced the change.

## Browser provider investigation — procedure + pitfalls

When the user says "the browser tool doesn't work" or "bsk is not working," diagnose before
replacing anything. hark's `browser` tool (`hark/tools/browser.py`) backs either a live BSK
bridge (`hark/tools/bsk_driver.py`) or a lazy Playwright Chromium (`browser.SESSION`); one is
pinned per `BrowserSession` and the user cannot manually choose.

### Procedure

1. **Scan the event log for the real error rate.** Read `<profile>/hark/events.jsonl` — the
   live path is `~/.hark/hark/events.jsonl`, NOT the frozen `$HERMES_HOME/hark/events.jsonl`.
   Count `tool.start`/`tool.end` rows with `tool: browser`. An error row with `detail=None`
   cannot tell you why it failed — see the `detail` trap in `traps.md` before blaming the provider.
2. **Verify the bridge independently; do not trust the log.** Run `bsk doctor`, `bsk browsers
   --json`, `bsk open https://example.com --json`, `bsk snapshot --json`, `bsk tab list
   --json`, `bsk close --json`. If these pass, BSK is not broken — the failure is in hark's
   session binding or the log detail field.
3. **Read hark's side, file:line.** `hark/tools/bsk_driver.py`: `binary_path()` uses
   `shutil.which("bsk")`; `_exec()` runs `[exe, *args]` with a 12 s default timeout;
   `available()` runs `bsk status --json` with a 2.5 s cache TTL; `tabs()` runs `bsk tab
   list --json` and parses stdout JSON; `open()` runs `bsk open <url> --json` and retries
   once in a fresh BSK session on `session_window_closed`.
   `hark/tools/browser_dispatch.py`: `_resolve_browser_provider()` pins one backend per
   `BrowserSession` (`_BROWSER_PROVIDER_ATTR`); auto-selects "bsk" if live else "playwright";
   once pinned to Playwright, BSK-only actions are rejected; a dead BSK on `open` falls back
   to Playwright and sets `provider_reset`.
   `hark/core/settings.py:84`: only `browser_tools` (bool). There is **no** `browser_provider`
   setting — the user cannot manually choose BSK vs Playwright.
4. **Reproduce the lifecycle failure.** BSK `tab list` before `open` or after `close` returns
   `{"code":"not_found","data":{"reason":"no active session"}}` with empty stderr — this is
   not "browser broken," it is lifecycle ordering. Reproduce with `bsk open` first, then
   `tab list`.
5. **Check the Playwright fallback.** `browser open` starts a Playwright Chromium
   (`%LOCALAPPDATA%\ms-playwright`) when BSK is unavailable. Cold open ~9.3 s; warm snapshot
   ~35 ms. Tests patch `hark.tools.browser.SESSION` with a fake so no browser starts.

### Pitfalls

- **BSK tab list needs a bound session.** Calling `bsk tab list` before `open` or after
  `close` is not "browser broken" — it is lifecycle ordering. Always `bsk open` first.
- **Empty stderr ≠ no error.** BSK writes JSON errors to stdout (`{"code":"not_found",
  "message":...}`) with empty stderr. Parse stdout JSON `error`/`message` fields before
  falling back to stderr — applies to tabs/read/snapshot/click/fill/open/select/media.
- **`detail=None` hides failures** — mechanism, the fix (`harkToolOutcome`), and the test caveat
  live in `traps.md`; a log-only diagnosis dead-ends there, so do not conclude "no errors".
- **No provider toggle.** hark auto-selects BSK if live, else Playwright; there is no
  `browser_provider` setting. A user who wants Playwright when BSK is live cannot force it
  without code.
- **Do not hard-code "BSK doesn't work."** BSK may be live (daemon + extension connected)
  while hark's session binding or a transient tab-list call is the actual issue. Verify with
  the CLI before recommending a provider swap.
- **Ephemeral headless is not a browser replacement.** A tool that launches its own Chromium
  without the user's profile cannot log into sites the user is already signed into in Chrome.
  That is a regression for hark's browser tool, not an upgrade — no matter how many GitHub
  stars the rival has. Check for `launch_persistent_context` / `connect_over_cdp` before
  considering any rival.
- **Do not copy the rival's surface, copy the outcome.** OpenJarvis's click ladder is worth
  stealing as a fallback when BSK refs go stale; OpenJarvis itself is not worth adopting
  (no persistent login, no CDP, no approval tier).

### What good looks like

- BSK `doctor` passes; `browsers` shows Chrome connected; `open`/`snapshot`/`read`/`click`/
  `close` round-trip on `https://example.com`.
- hark `browser` tool returns `status: ok` with `driver: bsk` or `driver: playwright`, not
  `error: browser_provider_unavailable`.
- An error row in `events.jsonl` has `status=error` with `detail` filled, not `detail=None`.

### References

- `hark-maintenance` — "Browser tool (hark/tools/browser.py)" and "bsk_driver subprocess
  error parsing" sections for how the tool works and its settings surface.
- `competitive-teardown` — "Voice front-end (hark)" worked pattern and the teardown matrix
  format for comparing BSK against Playwright MCP / Chrome DevTools MCP / Browser Use.

### Test marker

### Evaluating a browser automation replacement

When the user asks to replace BSK with another browser tool, do not decide from stars or README. Clone the rival repo and read its browser tool source, then check six things:

1. Persistent login / CDP to real Chrome. Does it connect to the user's existing Chrome profile (cookies, logins) via launch_persistent_context / connect_over_cdp, or launch ephemeral headless Chromium? If ephemeral, every login is lost — it cannot replace BSK for hark, where the user's Chrome session is the identity layer.
2. Perception. How does the model see the page? inner_text(body) truncated at 5,000 chars, AX tree snapshot (page.accessibility.snapshot()), or element refs with clickable targets? AX tree without @ref ids forces the model to guess selectors — slower than BSK's VOM refs.

3. Click strategy. Can it click by natural-language description? OpenJarvis has a ladder worth stealing: CSS to exact text to fuzzy text to role keyword, with count() pre-check before actionability wait, ordinal after filtering to actionable-only matches, iframe search, and visible-elements hint on failure.

4. Param tolerance. Does the tool spec accept aliases (target/text/element/query for selector)? Models pass different names; rejecting them breaks the workflow.

5. SSRF check. Navigate must have an SSRF check that cannot be bypassed — but if it blocks localhost, hark's own dashboard is unreachable; the check needs an allowlist.
6. **Approval gate.** Hark's browser actions are mutating: they park for approval in confirm mode and run outright in yolo. A replacement tool without an approval gate ships silent side effects (click = submit = charge).

Verdict shape: ITERATE — fix BSK harness (unpin, use step/plan), steal the click ladder + param aliases + SSRF check as fallback in hark's Playwright provider. Do not adopt OpenJarvis itself: no persistent login, no CDP, no approval gate.

## Resolving content on JS-rendered pages (YouTube, music, etc.)

When a page is a single-page app, scraping its HTML yields nothing — the content is injected client-side. Do not regex the HTML for IDs that never land there.

1. **Find the real endpoint** — use the same API the player/client uses (e.g. YouTube InnerTube `browse` endpoint), not the public HTML page.
2. **BFS, not DFS** — walk results breadth-first in document order so the top hit is deterministic across calls. DFS with `pop()` can return a different videoId on the second call for the same query.
3. **Verify end-to-end** — prove the resolved ID plays (returns `playing` + a real `watch?v=` URL, not a `search` URL) before shipping.
