<div align="center">

# HarkOS

**Native Windows Voice Assistant, Multi-Language Dictation, and Local-First OS Control (Tauri v2).**

Talk hands-free with sub-second barge-in over **Gemini Live**, dictate or translate straight into any cursor, control Windows layouts and browser tabs with zero hardcoding, manage your own local **SQLite FTS5 Memory**, and run everything from one native desktop app—no external CLIs required.

[![Version](https://img.shields.io/badge/desktop-v0.2.0%20Tauri%20v2-111216?style=flat-square)](desktop/src-tauri/tauri.conf.json)
[![Default Model](https://img.shields.io/badge/voice-gemini--4--live-3dd68c?style=flat-square&labelColor=111216)](hark_core.py)
[![Memory](https://img.shields.io/badge/memory-Native%20SQLite%20FTS5-f29f3d?style=flat-square&labelColor=111216)](hark/core/memory.py)
[![License: MIT](https://img.shields.io/badge/license-MIT-9ba3b2?style=flat-square&labelColor=111216)](LICENSE)

<br />

<img src="docs/preview-studio.png" alt="HarkOS Native Desktop App — Warm Midnight Editorial UI" width="100%" />

</div>

---

## Highlights

- **Pure Native Desktop App (Tauri v2 + Bundled Engine)** — Single self-contained Windows installer (`HarkOS-Setup.exe`) with 6 native windows: **Main App**, **3D Solar Eclipse Floating Orb** (`Alt+Shift+O`), **Mini HUD** (`Alt+Space`), **Dictate Pill** (`Alt+Shift+D`), **Region Snip & Screen Lasso** (`Alt+Shift+S`), and **Quick Actions Pill** (`Alt+Q`).
- **Screen-Share Stealth Mode** — 1-click toggle (Tray / Mini HUD / `stealth`) hides all HarkOS windows from Zoom, Meet, Teams, and OBS capture via native Windows content protection.
- **Full-Duplex Voice & Streaming Dictation** — Sub-second Gemini Live voice assistant, cursor auto-paste dictation & multi-language translation with **context-aware auto-tone** (casual in LINE/Discord, formal in Gmail/Outlook, technical precision in VS Code/Terminal).
- **Zero-Hardcode Windows OS Control** — Discovers installed apps automatically, snaps/splits windows (`tile_pair`), adjusts window transparency (`opacity`), switches Windows 11 Virtual Desktops, saves/restores full **Workspace Layouts**, controls browser tabs via UI Automation, checks battery/network, and runs offline Thai+English quick commands in `<10 ms` with `0` LLM tokens.
- **Region Snip & Inline AI Transform** — Drag any screen region (`Alt+Shift+S`) for cropped Gemini Vision OCR, or highlight text in any app and press `Alt+Q` (`แก้คำ · แปล EN · แปล TH · สรุป`) to rewrite in place while preserving your clipboard.
- **100% Local Native Memory (`~/.hark/memory.db`)** — Built-in SQLite FTS5 memory store (`fact / preference / decision / lesson`) with supersede-first updates, Thai phonetic alias expansion, secret filtering, Call Digests, and Quick Captures—managed directly from the **Memory** tab inside HarkOS.
- **Bring Your Own API Keys (Unlimited)** — Add, test, switch, or remove as many Gemini API keys or OpenAI-compatible/local brain endpoints as you want directly in **Keys & Tools**—with automatic failover on rate limits.

---

## Quick Start

### Option 1: Windows Native Installer (Recommended)
Run **`HarkOS-Setup.exe`** (includes both the Tauri v2 desktop app and the bundled `hark-engine.exe` backend). Launch **HarkOS** from the Start Menu.

### Option 2: Run from Source (Python 3.11+)
```bash
git clone https://github.com/StxyuP/HarkOS.git
cd HarkOS
python hark_serve.py --open
```
Opens at **`http://127.0.0.1:7865`**. Add your API key(s) in **Keys & Tools** (stored locally in Windows Credential Manager / `HARK_HOME`, never logged in plain text).

---

## Global Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Shift+H` | Show / Hide main HarkOS window |
| `Alt+Space` | Toggle **Mini HUD** (offline Thai + English quick commands) |
| `Alt+Shift+O` | Toggle **3D Floating Orb** (drag-and-drop files, radial actions) |
| `Alt+Shift+D` | Toggle **Dictate Pill** (voice-to-cursor) |
| `Alt+Shift+S` | **Region Snip & OCR** (drag box -> Gemini Vision -> clipboard) |
| `Alt+Q` | **Quick Actions Pill** (transform highlighted text in place) |
| `Ctrl+K` | Command Palette inside HarkOS |

---

## Architecture

```mermaid
flowchart LR
    subgraph DESKTOP["Native Tauri v2 Desktop (desktop/src-tauri)"]
        MAIN["Main App · 6 Views\nHome · Dictate · History · Memory · Keys & Tools · Settings"]
        OVL["Native Overlays\n3D Orb · Mini HUD · Dictate Pill · Screen Lasso · Quick Pill"]
        TRAY["System Tray · Global Hotkeys · Stealth Mode"]
    end

    subgraph ENGINE["Local Engine (hark-engine.exe / hark_serve.py)"]
        API["Stdlib HTTP + SSE (/api/plugins/hark/*)\nLoopback UI Session + Per-Launch Native IPC Token"]
        CORE["hark_core.py · hark/core/*\nNative SQLite FTS5 Memory · Fault-Preserving Compactor · Settings"]
        TOOLS["hark/tools/*\nWin32 Windows & Workspaces · System & Audio · Vision OCR · Offline Quick-Command · MCP"]
    end

    subgraph AI["AI Backends (BYOK)"]
        GL["Gemini Live & Workhorse APIs"]
        OAI["OpenAI-Compatible / Local Brain (Optional)"]
    end

    MAIN & OVL & TRAY --> API
    API --> CORE --> TOOLS
    CORE --> GL & OAI
```

---

## 6 Views Inside HarkOS

| View | What It Does |
| :--- | :--- |
| **Home** | Interactive 3D particle Orb, mic meter, live subtitles, collapsible Transcript Drawer, quick prompts, and command bar. |
| **Dictate** | Streaming voice-to-cursor (`smart`, `verbatim`, `translate`, `rewrite`), language picker, personal Thai/English dictionary, and history. |
| **History** | Live task progress, autonomous missions, timers, and activity log. |
| **Memory** | Native SQLite FTS5 memory manager—search Thai/English, filter (`Fact / Preference / Decision / Lesson`), add/update/delete, plus Call Digests & Quick Captures. |
| **Keys & Tools** | Manage unlimited Gemini API keys, optional custom/local AI endpoints, MCP servers, and tool toggles. |
| **Settings** | Power-user controls: voice & persona, live hotkey bindings, Mini HUD, theme (`Dark / Light`), and UI language (`TH / EN`). |

---

## Verification

```bash
python scripts/test.py
```

Runs all 3 suites (Python unit + live HTTP-to-Win32 E2E, Node Live engine, and Node task queue).

## License

[MIT](LICENSE)
