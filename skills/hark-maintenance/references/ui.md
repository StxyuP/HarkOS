# hark UI rules

Part of `hark-maintenance`. Read when: Labels, overlays, dock buttons, the mobile drawer, and the task-queue component.

## User-facing labels and nav text

When a tab or screen's contents change, its label must change with it — the i18n label names what
the user actually manages now, not what it used to be. A "Plugins" tab that lists MCP servers and
capabilities is a lie the UI tells.

1. **Rename in both languages** — edit `src/standalone/js/i18n.js` for both the Thai block and
   the English block (`nav_plugins` → `การเชื่อมต่อ` / `Integrations`). A Thai label that still
   says "ปลั๊กอิน" on an Integrations screen is misleading.
2. **Verify in the running app, not the source** — start the server on a spare port
   (`python hark_serve.py --port 7875 --no-hotkey`), open the view in a headless browser, and
   read the actual heading, section order, and any folded `<details>` blocks. Do not trust the
   source alone; the screen may still show the old label or a section that needs opening.
3. **Commit with a `feat(ui)` scope** — the message names what changed and why (e.g. "servers
   first, developer panels folded"), not just that a string was swapped.

## Transient overlays never cover the dock or bottom nav

The approval pill and any other floating card must not sit on the message bar, Send button,
or the bottom rail:

- Place the pill by its own anchor above the dock, then measure with `getBoundingClientRect()`
  at 1440×900, 1280×720, and 610×844 (mobile) before shipping. A card overlapping the bottom
  rail swallows taps on the Send button and model selectors.
- `.stage-center > *` keeps `flex: 0 0 auto` so a widget card is not flex-crushed to a 46px
  header strip while its body hides behind `overflow:hidden`.
- A resize listener reapplies focus mode when the window crosses below 1120px; sampling once at
  boot leaves the drawer backdrop as a click-blocking scrim after a shrink.
- Repair an already-floating pill by converting it to `position: relative` and placing it in flow
  under `.stage-center` (anchor: directly under `#stageErrorActions`), not by re-coordinating its
  `right`/`bottom`. A `fixed` pill measured fine at one width covers the dock or subtitle at
  another width; flow placement cannot.

Verify with `getBoundingClientRect()` at each breakpoint and a screenshot read through
vision_analyze: card visible, dock fully unobstructed, bottom nav not overlapped.
The dictate HUD is a floating overlay too: place it bottom-right with its own margin, not
bottom-centre where it sits on top of the app's dock. Raise it so it clears the dock band
(the last ~100 px on Windows) at every common breakpoint (1366×768, 1536×864, 1920×1080).
Measure with `getBoundingClientRect()` and verify the HUD box does not overlap the dock band.

## Dock icon buttons carry visible text labels

An icon-only button in the dock (e.g. `#micTestBtn`) is understood only on hover or by its
`title`. Add a visible text label alongside the icon so the button names what it does:

```html
<button class="btn btn--icon btn--ghost" id="micTestBtn" title="ทดสอบไมค์" aria-label="ทดสอบไมค์">
  <svg class="icon" viewBox="0 0 24 24" ...></svg>
  <span class="mic-test-label">ทดสอบไมค์</span>
</button>
```

```css
.mic-test-label { font-size: 11px; line-height: 1; white-space: nowrap; margin-right: 2px; }
```

Verify the label is readable without hovering and does not run into the adjacent input.

## Mobile drawer is a full-screen sheet on narrow widths

At ≤780px width, do not render the transcript drawer as a desktop side panel that leaves a waste gutter and buries the orb, dock, call button, and Say input. Make it a full-screen sheet:

- `.drawer` width `100vw`, `border-left: 0`
- Close button ≥36×36 px, fully inside the viewport (its rect must not touch the right edge)
- Transcript toggle icon-only (hide its label) so the topbar does not overflow and clip text
- Verify with `getBoundingClientRect()` at 390×844: drawer `x` is `0`, width equals viewport width, close button rect is fully inside, and `document.documentElement.scrollWidth` is not greater than viewport width

## Task queue / work list UI component

When the call screen must show "what was asked and its status", add a task queue that aggregates three sources into one ordered list:

1. `call.jobs` — each job becomes a row: title = `job.request`, detail = tool in use or result, status = working/done/failed
2. `call.activity` — each activity becomes a row: title = `label || name`, detail = `detail`, status = running/error → working/failed/done
3. `call.toolQueue.waiting` — each waiting tool becomes a row: title = tool name, detail = "Waiting to run", status = queued

**Engine function** (`harkTaskQueue(call)` in `src/engine.js`): build rows `{id, title, detail, status}`, prefixing ids with `job:`, `activity:`, `queued:` so they never collide.

**Component** (both shells, `Activity({ call })`): section with `className='hark-task-queue'` and `aria-label='Task queue'`; head shows `${taskQueue.length} ${taskQueue.length === 1 ? 'item' : 'items'}`; rows reversed (newest first), each with a Codicon icon (loading+spin for working, clock for queued, pass for done, error for failed), title in `hark-task__body`, optional detail, and a status chip colored working=accent, queued=yellow, done=green, failed=red; empty state: "Tasks you ask Hark to do will appear here."

**CSS**: add `.hark-task-queue`, `.hark-task-queue__head`, `.hark-task`, `.hark-task__body`, `.hark-task__status` plus `.hark-task__status--working/queued/done/failed` and `.hark-task--failed`. Put the same rules in `src/ui.css`, the `CSS` string in `desktop/plugin.js`, and `dashboard/dist/style.css`.

**Test** (node test in `tests/engine.test.mjs`): call `harkTaskQueue({ jobs, activity, toolQueue })` and assert `rows.map(row => [row.title, row.status])` equals the expected `[[title, status], ...]` pairs.

**Apply to built bundles**: `scripts/build.py` regenerates `desktop/plugin.js` and `dashboard/dist/` from `src/`. After editing `src/`, run `python scripts/build.py`, then `node --check desktop/plugin.js && node --check dashboard/dist/index.js`. `node --check` on `src/*.js` fails by design — they carry `/*@ENGINE@*/` / `/*@PLUGIN_ID@*/` placeholders; check the built bundles instead.
