<div align="center">

# ◉ HarkOS

**Native Rust + Tauri 2 desktop AI companion for Windows — live screen awareness, Gemini Live voice, 3-Mode Live Dictate, and 13 native OS & browser tools.**

<p align="center">
  <code>100% Native Rust</code> &nbsp;·&nbsp;
  <code>Tauri 2</code> &nbsp;·&nbsp;
  <code>Windows 11</code> &nbsp;·&nbsp;
  <code>13 Native Tools</code> &nbsp;·&nbsp;
  <a href="LICENSE"><code>MIT License</code></a>
</p>

<p align="center">
  <a href="#quick-start">Quick Start</a> &nbsp;·&nbsp;
  <a href="#highlights">Highlights</a> &nbsp;·&nbsp;
  <a href="#13-native-tools">13 Native Tools</a> &nbsp;·&nbsp;
  <a href="#architecture">Architecture</a> &nbsp;·&nbsp;
  <a href="#controls">Controls</a> &nbsp;·&nbsp;
  <a href="#verification">Verification</a>
</p>

</div>

---

**HarkOS** compiles down to a single portable Windows executable (`HarkOS.exe`, **15.8 MB**) with no Python runtime and no Electron sidecar. Audio I/O (WASAPI), Gemini Live WebSockets, dirty-rect screen streaming, UI Automation, WinRT SMTC/OCR, Windows app discovery, and process queries all run in-process inside Rust.

---

<a id="quick-start"></a>
## Quick Start

### Run
Double-click `HarkOS.exe` at the repository root, then right-click the Orb → **Settings** to add your Gemini API key(s).

### Build from source (Windows 11)
Requires Rust (`rustup` + MSVC toolchain). WebView2 ships with Windows 11.

```powershell
git clone https://github.com/StxyuP/HarkOS.git
cd HarkOS

# Run tests, build optimized --release binary, and deploy HarkOS.exe to repo root
.\build.ps1

# Fast rebuild without re-running tests
.\build.ps1 -SkipTests
```

`build.ps1` deploys `HarkOS.exe` with Medium integrity so WebView2, Win32 input, and UI Automation work without elevation surprises, and runs `cargo sweep --time 3` when installed.

---

<a id="highlights"></a>
## Highlights

- **Real-time Smart Screen Stream (`screen_watch/`)** — Dirty-rect-gated live frame streaming over Gemini Live (`DXGI` Desktop Duplication with automatic `GDI StretchBlt` fallback on `E_ACCESSDENIED`), privacy blackout masking (`privacy_mask.rs`), and a single-slot frame drain so the model sees screen changes without spamming `look()`.
- **Universal Native Windows App Launcher (`win_com/apps.rs` + `tools/act/launcher.rs`)** — Discovers installed Win32, Electron, PWA, and Microsoft Store/UWP apps directly from `shell:AppsFolder`, Registry `App Paths`, Start Menu/Desktop `.lnk`, and safe `PATH` executables (60s TTL cache). No hardcoded app catalog to edit when you install something new.
- **Single Shared Alias Table (`tools/act/aliases.rs`)** — Thai names, developer abbreviations (`agy`, `gc`, `wt`), and `HARK_APP_ALIASES` / `HARK_WINDOW_ALIASES` overrides live in one file and power `act(open)`, `act(focus)`, and `look(window=...)` identically.
- **Windows 11 Native Snap & Linear Click Ladder** — Horizontal window snaps drive native `Win+Left` / `Win+Right` (with `MoveWindow` fallback). Named clicks follow one linear ladder (`UIA Invoke/Select/Toggle` → `PostMessageW` → `SendInput` + cursor restore → `WinRT OCR` → `Vision LLM`), reporting `via` and `tried` on every call so failures are diagnosable from logs.
- **Bounded Execution (`live/loop_guard.rs`)** — Per-tool circuit breaker, turn call budget, exact-call dedup, `look` cap, blind raw `(x,y)` click blocking, `InFlightToolGuard` (preventing premature budget resets during async tool calls), and explicit `guard_reason` receipts.
- **Gemini Live Voice + 3-Mode Live Dictate** — Direct WebSocket transport with `contextWindowCompression`, persistent `resume_handle`, speaker echo gate, barge-in cancellation, and **Verbatim / Smart / Translate** dictation (`Smart / Natural / Formal` styles) with `dictionary.json` bias.
- **Bilingual Thai + English Memory** — BM25 retrieval (`recall_memory`) handling spaceless Thai, 90-day half-life recency decay, memory-type weighting, and automatic superseding (`remember`) on near-duplicates.
- **Hands-Free Hard-Wall Safety** — No modal approval queues. Secret paths/values and destructive shell patterns are blocked in `policy.rs`, excluded windows are masked in `privacy_mask.rs`, and mutating actions log undoable redacted receipts in `actions.jsonl`.

---

<a id="13-native-tools"></a>
## 13 Native Tools

All tools live in `native/hark-core/src/tools/`, share argument parsing via `tools/args.rs`, and keep read-only OS facts cleanly separated from mutating actions:

| Tool | Role | Key Implementation Details |
| :--- | :--- | :--- |
| **`act`** | Desktop & OS control (`open`, `apps`, `focus`, `click`/`double_click`/`right_click`, `drag`, `scroll`, `type`, `hotkey`, `media`, `window`, `system`, `visual_point`, `chain`) | Universal `AppsFolder`/`App Paths` launcher, native Win11 snap, linear click ladder with `via`/`tried` trace, post-action verification |
| **`browser`** | Native browser tabs, pages, forms & media (`open`, `read`, `snapshot`, `click`/`check`/`select`/`fill`/`type`/`press`/`hover`/`drag`, `scroll`, `tabs`/`switch_tab`/`close_tab`/`new_tab`, `media_tab`, `search_in_tab`, `close`) | Zero-CDP Win32 UIA + WinRT SMTC + Windows OCR on real Brave/Chrome/Edge/Firefox windows; sparse SPA reads flagged honestly |
| **`screen`** | Single home for read-only OS facts (`window`, `list_windows`, `ui`, `clipboard`, `clip_history`, `downloads`, `system`, `time`) | In-process Win32 FFI (`CreateToolhelp32Snapshot`, `K32GetProcessMemoryInfo`, `GlobalMemoryStatusEx`, `EnumDisplayMonitors`) |
| **`look`** | On-demand screen, window, region, or clipboard image capture | Fast native BitBlt/GDI capture, background `PrintWindow`, `if_changed` frame hashing, Set-of-Mark UIA annotations |
| **`files`** | Read, search, write, edit, organize, and `undo` files | BFS traversal with time budgets, OneDrive Known Folder fallback, secret-path blocks, backup-backed undo |
| **`shell`** | Bounded command execution | Catastrophic-command and credential-path guards, timeout kill, 12,000-char output cap |
| **`read_aloud`** | Speak files, active browser pages, clipboard, or inline text | Chunked stateful playback persisted in `read_aloud_state.json` |
| **`set_timer`** | Countdowns, process-exit watchers, and download watchers | Interruptible sleep loops, in-process Win32 process checks, pushes alerts to `events.jsonl` |
| **`dictate`** | Search dictation history and manage `dictionary.json` terms/aliases | Shared Unicode Thai+English scorer |
| **`remember`** | Persist `preference`, `decision`, `fact`, `lesson`, or `note` | Thai/EN auto-supersede on `memories.jsonl` |
| **`recall_memory`** | Search long-term memory with alias expansion | BM25 + recency decay + type weighting |
| **`ask_web`** | Grounded web search and page answers | Direct Gemini grounded lookup with URL guard |
| **`self_inspect`** | Inspect key pool/quota status and allowlisted settings | Strict allowlist; never exposes secrets |

---

<a id="architecture"></a>
## Architecture

```text
  Desktop UI (desktop/dist — Vanilla HTML/CSS/JS, Zero Bundler)
  ├── orb.html / orb.css / tokens.css / orbit-menu.json
  ├── orb-engine.js / orb-modes.js / orb-app.js     : 3D Obsidian Orb, radial arc, Live UI bus
  └── ghost_cursor.html / ghost_cursor.js           : Click-through DPI-aware AI Ghost Cursor
                         │  Tauri 2 IPC (in-process)
                         ▼
  Tauri 2 Shell (desktop/src-tauri/src)
  ├── lib.rs / main.rs / orb_window.rs / native_orb.rs
  ├── app_settings.rs / ghost_cursor.rs
  └── core_bridge.rs                                : Direct in-process hark-core bridge
                         │  direct Rust calls
                         ▼
  Native Rust Core (native/hark-core/src)
  ├── live/          : Gemini Live WS, LoopGuard, continuity, echo gate, 3-Mode Dictate
  ├── screen_watch/  : Dirty-rect screen stream (DXGI + GDI fallback) & single-slot drain
  ├── tools/         : 13 tools + shared args.rs + unified act/aliases.rs
  ├── win_com/       : COM/UIA/WASAPI/SMTC/OCR + apps.rs (AppsFolder & App Paths)
  ├── win32_native/  : Win32 windows, input, DPI, capture, luma, Toolhelp32/RAM stats
  ├── policy.rs / privacy_mask.rs / human_interrupt.rs
  └── receipt.rs / events.rs / handoff.rs / metrics.rs / mcp.rs / pipe.rs
```

---

<a id="controls"></a>
## Controls

| Action | Result |
| :--- | :--- |
| **Left-click Orb** | Toggle **Gemini Live** voice commander |
| **Right-click Orb** or **`⋯`** | Open 5-Mode Radial Arc (**Live / Dictate / Read Aloud / Feed / Settings**) |
| **Drag Orb** | Reposition anywhere on screen |
| **``Alt + ` ``** | Show/hide Orb globally |
| **`Esc`** | Close active card or radial arc (`Double Esc` triggers physical interrupt) |
| **System Tray** | Left-click toggles Orb; right-click toggles Live, Stealth Mode, or Quit |

---

## Project Structure

```text
HarkOS/
├── HarkOS.exe                  # Portable release binary (generated by build.ps1, gitignored)
├── build.ps1                   # Test + release build + Medium-integrity deploy + cargo sweep
├── bench/                      # Adversarial KPI snapshots & ledger.jsonl
├── desktop/
│   ├── dist/                   # Obsidian Orb & Ghost Cursor UI
│   └── src-tauri/src/          # Tauri 2 shell
├── docs/                       # Setup, privacy, architecture notes & demo video
└── native/
    ├── contracts/              # Shared IPC/catalog contracts
    └── hark-core/src/          # Native Rust engine (Live WS, screen_watch, Win32/COM, 13 tools)
```

---

<a id="verification"></a>
## Verification

Run the full suites with an isolated `HARK_HOME` so tests never touch your real `%LOCALAPPDATA%\Hark` data:

```powershell
$env:HARK_HOME = "$env:TEMP\hark-test"
cargo test --manifest-path native\hark-core\Cargo.toml
cargo test --manifest-path desktop\src-tauri\Cargo.toml --lib
cargo check --manifest-path native\hark-core\Cargo.toml --examples
```

Latest verified results (Windows 11, **0 warnings**):

| Suite | Result |
| :--- | :--- |
| `hark-core` unit tests (`src/lib.rs`) | **279 passed, 0 failed** (15 live-hardware tests ignored) |
| `hark-core` integration tests (`audio`, `contracts`, `pipe`, `tools`) | **26 passed, 0 failed** (`8 + 3 + 9 + 6`) |
| `harkos-desktop` unit tests (`desktop/src-tauri`) | **7 passed, 0 failed** |
| `cargo check --examples` (`hark-core`) | **exit 0, 0 warnings** |
| `.\build.ps1` release build (`HarkOS.exe`) | **exit 0 — 15.8 MB** |

---

<div align="center">

Licensed under **[MIT](LICENSE)**

</div>
