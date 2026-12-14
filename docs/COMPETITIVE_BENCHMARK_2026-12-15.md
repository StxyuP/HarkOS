# External Desktop AI Assistant Benchmark & Native Adoption Findings (2026-12-15)

Benchmarking **HarkOS (`v0.2.0` Native Tauri v2)** against leading external desktop AI companions to identify concrete UX, latency, and OS-mastery gaps worth adopting—and bloat patterns to explicitly reject.

---

## 1. Competitive Landscape Teardown

| Assistant | Core Strength | What They Did Better Than HarkOS (Before Wave 3) | Verdict |
| :--- | :--- | :--- | :--- |
| **Cluely** | Covert real-time call overlay | **Screen-Share Stealth:** floating overlay stays invisible to Zoom/Meet/Teams/OBS screen capture while visible to the user. | **ADOPT** |
| **Raycast AI** | Keyboard-first inline AI | **Inline Selected-Text Transform:** highlight text in any app -> 1 action transforms & replaces in place without clobbering clipboard. | **ADOPT** |
| **Nūs Companion** (`potlakai.github.io/nus`) | Spatial "Knot" overlay + local-first `/capture` & `/brief` | **Zero-Friction `/capture` & `/brief`:** dump timestamped context-tagged thoughts to local Markdown and pull instant situational briefs. *(HarkOS already matched/surpassed Nūs's Knot + Screen Lasso with 3D Solar Eclipse Orb + click-through `lasso.html`.)* | **ADOPT** |
| **Open.Jarvis** (`dmrr35/Open.Jarvis`) | Windows voice/text desktop assistant | **Offline/Keyless Fast-Path:** deterministic OS commands run in `<10ms` with 0 LLM tokens even offline or rate-limited. | **ADOPT** |
| **OpenJarvis** (`open-jarvis/OpenJarvis`) | Tauri local-first agent stack + MCP | Real-time energy/throughput telemetry. *(HarkOS already has `hark/core/telemetry.py` p50/p95 + `system_doctor` + `9.2 MB` Tauri binary; heavy GPU/energy monitors add bloat.)* | **SKIP** |
| **Highlight AI** | Cloud-synced always-on work dashboard | Cross-app cloud meeting/Slack/Notion dashboard. *(Conflicts with HarkOS's local-first, zero-cloud-account design.)* | **SKIP** |
| **Screenpipe** | 24/7 continuous screen + audio SQLite recorder | Searchable 24/7 visual history. *(High continuous CPU/disk/privacy cost; violates HarkOS's lightweight sweet spot.)* | **KILL** |

---

## 2. Adopted Native Capabilities (Wave 2 + Wave 3)

1. **Cluely-Grade Native Stealth Mode (`desktop/src-tauri/src/lib.rs`, `desktop/dist/hud.html`)**
   - Uses Tauri v2's built-in `WebviewWindow::set_content_protected(enabled)` (Win32 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` on Windows 10/11).
   - **Zero new Cargo crates, zero `unsafe` FFI.** Applies atomically to all 5 native windows (`main`, `orb`, `hud`, `dictate`, `lasso`).
   - Accessible via System Tray (`Toggle Stealth`), HUD header pill (`Stealth`), or typing `stealth` / `stealth on` / `stealth off` in `Alt+Space` Mini HUD.

2. **Raycast-Grade Inline Selected-Text AI Transform (`hark/tools/win_system.py:_transform_selection`, `hark/tools/tool_dispatch.py`)**
   - Single atomic `act(action="system", op="transform_selection", value="fix_grammar|translate_en|translate_th|summarize|shorter|formal|<custom>")`.
   - Saves original clipboard -> `Ctrl+C` -> secret-checks via shared `_SECRET_CLIP_RE` (refuses credentials before any LLM call) -> calls shared `hark.llm.pool.generate_multimodal` -> replaces selection in place via `desktop_type` -> restores original clipboard in `finally:`.
   - Gated as `mutating` in `_act_mutating` for safety.

3. **Nūs-Grade Local Quick Capture & Daily Brief (`hark/tools/win_system.py:_quick_capture`, `_daily_brief`)**
   - `act(action="system", op="capture", value="<note>")`: appends `- **YYYY-MM-DD HH:MM** [ActiveApp: Title] <note>` to `~/.hark/captures.md` (secret-guarded, `<5ms` Win32 active context); `value="list"` returns recent 10 items.
   - `act(action="system", op="brief")`: `<50ms` 100% local snapshot (time, active window, battery, network/Wi-Fi, top 3 recent downloads, last 5 captures) with **0 LLM tokens**.

4. **Open.Jarvis-Grade Offline Thai+English Deterministic Fast-Path (`hark/tools/quick_command.py`, `desktop/dist/hud.html`)**
   - Pure stdlib `<1ms` parser mapping English & Thai commands (`snap left`, `จัดขวา`, `แบ่งจอ Brave, Code`, `โปร่งใส 75`, `ปรับเสียง 45%`, `ปิดเสียง`, `โหมดมืด`, `แบต`, `เน็ต`, `สรุปสถานะ`, `จด ...`, `แก้คำ`, `แปลอังกฤษ`, `หยุดเพลง`) directly to `act()` args.
   - Returns `None` for open-ended/complex prompts so they fall through cleanly to Gemini.

5. **Native Win32 Window & OS Superpowers (Wave 2)**
   - `win_windows.py`: `opacity` (`SetLayeredWindowAttributes`, clamped `20–100%`), `tile_pair` (atomic 2-app left+right split), `desktop_left/right/new` (Windows 11 Virtual Desktops).
   - `win_system.py`: `network` (local IP + Wi-Fi SSID/signal), `screenshot_save` (`~/Pictures/HarkOS/`), `empty_trash` (pure Win32 `SHEmptyRecycleBinW`, gated `mutating`).

---

## 3. Measurable Before / After Findings

| Metric | Before (Wave 1) | After (Wave 2 + Wave 3) | Delta / Impact |
| :--- | :--- | :--- | :--- |
| **Deterministic OS/Window command latency** | `~1,500–3,000 ms` (LLM round-trip) | **`<10 ms`** (`parse_quick_command` + Win32) | **~200x faster, 0 LLM tokens, works offline** |
| **Inline selected-text AI rewrite** | 4 LLM turns (`hotkey` -> `read` -> `gen` -> `paste`) + clobbered clipboard | **1 atomic call** (`transform_selection`) + clipboard restored | **4x fewer turns, zero clipboard loss, secret-guarded** |
| **Screen-share privacy (Zoom/Meet/OBS)** | Floating Orb/HUD visible on share | **1-click native Stealth Mode** (`set_content_protected`) | **0 extra Rust crates, all 5 windows protected** |
| **Side-by-side 2-app split** | 2–3 separate window calls | **1 atomic `<5 ms` call** (`tile_pair`) | **Instant dual-pane workspace** |
| **Unused top-level imports (`hark/`)** | 10 unused imports | **0 unused imports** (AST-verified) | **Cleaner startup & maintenance** |
| **Automated test coverage (`test_pc_control.py`)** | 19 tests | **27 tests** (all 3/3 suites green) | **Full contract coverage for all new native ops** |

---

## 4. Wave 4 Native Upgrades (Inspired by Raycast, Wispr Flow, Maccy, PowerToys & PopClip)

1. **Workspace Snapshot & 1-Click Restore** (`hark/tools/win_windows.py:save_workspace`, `load_workspace`, `list_workspaces` + Thai/Eng `quick_command.py`): zero-hardcode layout snapshots in `~/.hark/workspaces.json`, restores all matched windows in `<50 ms`.
2. **Wispr-Style Context-Aware Auto-Tone** (`hark/tools/win_system.py:infer_app_tone`, `hark/agent/dictate.py`): automatically adjusts writing tone for Chat (LINE/Discord/Slack), Email/Docs (Gmail/Outlook/Word), and Code/Terminals (VS Code/Terminal).
3. **Passive Win32 Clipboard Watcher** (`hark/tools/win_system.py:ClipboardWatcher`): polls `GetClipboardSequenceNumber()` (single integer check, ~0% CPU), only reads clipboard on change, automatically drops secrets via `_SECRET_CLIP_RE`.
4. **Region Snip & OCR (`Alt+Shift+S`)** (`hark/tools/vision.py:capture_region_ocr`, `desktop/dist/lasso.html`, `desktop/src-tauri/src/lib.rs`): drag-to-snip overlay crops exact screen region (5–10x smaller image) for fast Gemini Vision OCR + auto-copy to clipboard.
5. **Cursor Quick-Action Pill (`Alt+Q`)** (`desktop/dist/quickpill.html`, `desktop/src-tauri/tauri.conf.json`): 1-click floating glass pill (`แก้คำ · แปล EN · แปล TH · สรุป`) wired directly to `transform_selection` + included in Stealth Mode.
