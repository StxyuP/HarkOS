<div align="center">

# HarkOS

**Full-duplex Gemini Live voice secretary, multi-language dictation, and zero-hardcode Windows control — 100% Standalone.**

Talk naturally with sub-second barge-in, dictate or translate straight to any cursor across Gemini languages, arrange windows and browser tabs hands-free, watch progress on a live Mini System HUD, and manage keys or tools without editing JSON.

[![Version](https://img.shields.io/badge/version-2.4.0-111216?style=flat-square)](hark/core/settings.py)
[![Default Model](https://img.shields.io/badge/default%20model-gemini--4--live-3dd68c?style=flat-square&labelColor=111216)](hark_core.py)
[![Frontend](https://img.shields.io/badge/frontend-Zero--Bundler%20JS-f0b44c?style=flat-square&labelColor=111216)](src/standalone)
[![License: MIT](https://img.shields.io/badge/license-MIT-9ba3b2?style=flat-square&labelColor=111216)](LICENSE)

<br />

<img src="docs/preview-studio.png" alt="HarkOS Studio View — Warm Obsidian 5-View Standalone Web App" width="100%" />

<p>
  <a href="docs/harkos-demo.mp4"><strong>Watch the 60s Product Launch Reel (1080p MP4)</strong></a>
</p>
<!-- Tip for inline GitHub video playback: drag-and-drop docs/harkos-demo.mp4 into a GitHub issue/PR box and paste the generated https://github.com/user-attachments/assets/... link here. -->

</div>

---

## Why HarkOS?

Most voice assistants leave you with either a chat bubble that cannot touch your desktop, or a sluggish wrapper that stalls several seconds before responding.

**HarkOS** keeps both latency and system control local:
- **Sub-second full-duplex voice** over Google **Gemini 4 Live** (`gemini-4-live` default), with instant barge-in and an interactive 3D particle Orb (`src/engine/02c_orb.js`).
- **Real-time Streaming Dictation & Multi-Language Live Translate** (`Alt+Shift+D` via `gemini-3.5-transcribe-live`, `Alt+Shift+T` via `gemini-4-live-translate`) — pick any target language (`translate_target_lang`) or custom language code, stream text into your cursor (`hark/dictate_hud.py`), and apply your personal Thai/English dictionary.
- **Zero-Hardcode PC Control Pack** (`hark/tools/app_discovery.py`, `hark/tools/win_windows.py`, `hark/tools/win_system.py`) — discovers installed Windows apps automatically, snaps windows across monitors, switches browser tabs via UI Automation, and adjusts system volume, brightness, and media.
- **Mini System HUD & Windows Tray** (`hark/hud.py`, `hark/tray.py`, `hark_tray.pyw`) — frameless floating presentation HUD narrating live tool progress with an inline mini-CLI bar, paired with a native tray companion.
- **Hot-Swappable Key Vault & 10-Key Pool** (`hark/llm/pool.py`, `views/integrations.js`) — swap, test, or remove Gemini keys and 9router brain providers from the UI, track per-model quota, and rotate automatically on `429` or socket faults.
- **Zero-Bundler 5-View Web App** (`src/standalone/`) — pure ES modules served out of the box with Python (`python hark_serve.py --open`).

---

## Architecture

```mermaid
flowchart LR
    subgraph UI["Surfaces (Zero-Bundler & Win32)"]
        SA["Standalone 5-View Web App\nStudio · Dictate · Activity · Keys & Tools · Settings\nsrc/standalone/*"]
        HUD["Mini System HUD · Floating Orb · Dictate Pill\nhark/hud.py · hark/overlay.py · hark/dictate_hud.py"]
        TRAY["Windows Tray & Global Hotkeys\nAlt+Shift+H/M/D/T/O/A\nhark_tray.pyw · hark_hotkey.py"]
    end

    subgraph API["REST + CommandBus + SSE (/api/plugins/hark/*)"]
        SRV["hark_serve.py (stdlib ThreadingHTTPServer / FastAPI)\nhark_api.py"]
    end

    subgraph CORE["HarkOS Core & Subsystems"]
        HC["hark_core.py · hark/core/settings.py\nSettings · Ephemeral Tokens · Binary Policy"]
        POOL["hark/llm/pool.py · models.py\nHot-Swappable Key Vault + 10-Key Pool"]
        DIC["hark/agent/dictate_live.py · dictate.py\n16 kHz PCM Streamer · Live Translate · Auto-Paste"]
        TOOLS["hark/tools/* · hark_tools.py · hark_mcp.py\nApp Discovery · Win32 Snap/Audio · Vision · Reader · MCP"]
        FILES["hark_files.py · hark_shell.py\nGuarded Edits · Read-Only Sandbox"]
        MEM["hark_memory.py · hark/agent/continuity.py\nMemory + Cross-Call Continuity"]
    end

    subgraph EXT["Gemini Endpoints"]
        GL["Gemini 4 Live API\nVoice Assistant + Live Translate + Live STT"]
        GEN["Gemini Workhorse Endpoints\ngenerateContent · decisions · embeddings"]
    end

    SA & HUD & TRAY --> SRV
    SA -. "Locked Ephemeral Token" .-> GL
    DIC -. "16 kHz PCM Stream + Pool Rotation" .-> GL
    SRV --> HC
    HC --> POOL & DIC & TOOLS & FILES & MEM
    POOL --> GEN
```

---

## Quick Start

Runs directly with Python (built-in stdlib `ThreadingHTTPServer`, or optional FastAPI/Uvicorn via `HARK_HTTP_BACKEND=fastapi`).

```bash
# Clone HarkOS
git clone https://github.com/StxyuP/HarkOS.git
cd HarkOS

# Launch the Standalone Web App & open in your browser
python hark_serve.py --open
```

- Opens at **`http://127.0.0.1:7865`** (use `--port 8765`, `--app` for frameless desktop window mode, `--dictate-only`, or run `pythonw hark_tray.pyw` for the Windows tray companion).
- Add Gemini keys through **First-Run Setup** or the **Key Vault** in **Keys & Tools** (masked on display and stored locally via your OS credential manager or `HARK_HOME` user-data directory). You can also pass `GEMINI_LIVE_API_KEY` in the environment.
- **Windows Global Hotkeys** (customizable live in **Settings**; disable with `--no-hotkey`):
  - `Alt+Shift+H` — Start / End voice call from any app
  - `Alt+Shift+M` — Toggle mic mute during a call
  - `Alt+Shift+D` — Start / Stop Smart Dictation (streaming STT + cursor auto-paste)
  - `Alt+Shift+T` — Start / Stop Live Translate (streaming translation to your chosen target language)
  - `Alt+Shift+O` — Toggle Floating Desktop Orb
  - `Alt+Shift+A` — Point & Ask (800×600 crop around cursor)

---

## 5-View Standalone Web App

Crafted in **Warm Obsidian** (dark) and **Warm Paper** (light) themes with `TH / EN` UI switching:

| View | Key Components & Features |
|---|---|
| **Studio** | Interactive 3D particle Orb, 16-bar mic meter, ambient window/clipboard status pill, live 2-line subtitle, collapsible **Transcript Drawer**, quick-prompt chips, and floating bottom dock (`Start call`, `Test Mic`, model/voice/skin pickers). |
| **Dictate** | Real-time streaming modes (`smart`, `verbatim`, `translate_en`, `rewrite`), **Multi-Language Target Picker** (presets + custom Gemini language/code), live waveform bar, re-paste/copy actions, history search, and personal dictionary. |
| **Activity** | **Pending Approvals** queue (`confirm` mode pause cards with inline diff + Approve/Deny), autonomous missions (`hark/agent/runner.py`), timers/watchers, live continuity timeline, and **Tool Incidents** log. |
| **Keys & Tools** | **Hot-Swappable Key Vault** (swap/test/remove live keys, configure 9router brain provider, manage 10-key Gemini pool), Core Tools switches, **MCP Servers** manager (local stdio & `https://`), plus expandable Forge routines, Trinity, and model quota limits. |
| **Settings** | 3 one-click presets (**Hands-Free Secretary**, **Coding Partner**, **Private Voice Chat**), live hotkey recorder, Mini System HUD options, approval policy, and theme preferences. |
| **`Ctrl+K` Command Palette** | Instant keyboard jump to any view, dictation mode, orb skin, theme toggle, language switch, preset, or persona. |

---

## Capabilities & Tool Matrix

| Category | Modules / Tools | What It Does |
|---|---|---|
| **PC Control Pack** | `app_discovery.py`, `desktop_launcher.py`, `win_windows.py`, `win_system.py` | Discover installed Windows apps without hardcoding paths; snap/resize/focus windows; switch browser tabs via UI Automation; adjust volume, mute, brightness, and media keys. |
| **Mini System HUD & Tray** | `hark/hud.py`, `hark/hud_state.py`, `hark/tray.py`, `hark_tray.pyw` | Frameless always-on-top progress HUD with live phase pill (`READY / WORKING / CONFIRM / DONE`), progress bar, and inline mini-CLI input + Windows tray menu. |
| **Smart Lazy Vision & UI Tree** | `vision.py`, `desktop_local.py` | On-demand screen/window/cursor-crop/clipboard capture (`PIL.ImageGrab` → `ffmpeg gdigrab`) and Win32/UIA inspection cleanly first. |
| **Universal Reader & Local TTS** | `reader.py`, `aloud.py`, `hark_tts.py` | Read articles, files, or clipboard aloud with bookmarks; optional local offload to `edge-tts` / Windows SAPI. |
| **Web Lookup & Timers** | `web_search.py`, `hark_tools.py` | Fast grounded web search (`ask_web`), URL Q&A, and local countdown timers. |
| **Project Files & Guarded Edits** | `files.py`, `hark_files.py`, `hark_shell.py` | Scoped workspace reads/grep (`..` and secret dotfiles blocked) plus `edit_line` proposals that create `.bak-*` backups for `undo_edit`. |
| **Local & Remote MCP** | `hark_mcp.py`, `mcp_oauth.py` | Connect local stdio JSON-RPC 2.0 servers (`npx`, Python) and remote HTTPS MCP endpoints cleanly from **Keys & Tools**. |
| **Memory & Continuity** | `hark_memory.py`, `hark/agent/continuity.py` | Persist user preferences and resume call context smoothly across sessions. |

---

## Binary Approval Safety (`confirm` / `yolo`)

1. **Read-Only — Auto-Run:** Window/app queries, screen reads, web lookup, reader, timers, and scoped file inspection run immediately without interrupting voice flow.
2. **Mutating — `confirm` (default) vs `yolo`:** File edits, mutating shell commands, and sensitive state changes pause in the **Activity** Confirm queue (with optional spoken approval when `voice_approval` is enabled) unless `approval_mode` is set to `yolo`.

**Privacy Guarantees:**
- Voice calls mint a **single-use, 30-minute locked ephemeral token** on the backend — your raw Gemini keys stay off the browser.
- Secret path guards block `.env`, credential stores, private keys, and token files across file and shell routes.
- Zero telemetry and no background cloud sync when closed.

---

## Project Layout & Verification

```text
HarkOS/
├── hark_serve.py            # Standalone HTTP server (stdlib / FastAPI) + hotkey host
├── hark_api.py              # REST + CommandBus + SSE endpoints (/api/plugins/hark/*)
├── hark_core.py             # Ephemeral tokens, persona & voice config, policy gates
├── hark_host.py             # Standalone OS path & settings adapter
├── hark_tray.pyw            # Windows System Tray launcher
├── hark_mcp.py              # Standalone stdio / HTTPS MCP client
├── hark_files.py            # Scoped file ops & screen capture bridge
├── hark_memory.py           # Local / MemCore memory adapter
├── hark/
│   ├── agent/               # dictate_live.py, dictate.py, runner.py, incidents.py, continuity.py
│   ├── api/                 # approvals.py, dictate.py, forge.py, hotkeys.py
│   ├── core/                # paths.py, settings.py, prompts.py, progress_bus
│   ├── forge/               # executor.py, watcher.py
│   ├── http/                # server.py
│   ├── llm/                 # pool.py (10-key rotation), models.py
│   ├── tools/               # app_discovery.py, win_windows.py, win_system.py, browser.py, files.py, ...
│   ├── dictate_hud.py       # Non-activating Floating Dictate Pill HUD
│   ├── hud.py / hud_state.py# Frameless Mini System HUD & inline command runner
│   ├── overlay.py           # Floating Desktop Orb (+ overlay_paint.py)
│   └── tray.py              # Windows System Tray controller
├── src/
│   ├── standalone/          # Zero-bundler 5-view Web App (index.html, app.css, js/*)
│   └── engine/              # Modular Gemini Live engine (01_utils .. 05_audio_store)
├── scripts/
│   └── test.py              # Unified standalone 3-gate runner (syntax + pytest + node)
└── tests/                   # Pytest + Node test suites
```

```bash
python scripts/test.py                   # Run all 3 verification gates (Python + Pytest + Node)
```

---

## License

MIT — see [LICENSE](LICENSE).
