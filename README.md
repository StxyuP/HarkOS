<div align="center">

# HarkOS

**Native Rust MCP tool server for Windows — giving external agents (Antigravity, Hermes, Claude, Codex) safe, low-token desktop, browser, and vision control.**

<p align="center">
  <code>100% Native Rust</code> &nbsp;·&nbsp;
  <code>MCP Stdio (JSON-RPC 2.0)</code> &nbsp;·&nbsp;
  <code>Windows 11</code> &nbsp;·&nbsp;
  <code>17 Default Tools</code> &nbsp;·&nbsp;
  <a href="LICENSE"><code>MIT License</code></a>
</p>

</div>

---

**HarkOS** exposes Windows UI Automation, browser control, occluded window capture, Set-of-Mark annotations, WinRT SMTC media control, and hard-wall safety guards over stdio MCP (`hark-core --mcp`) with zero Python runtime and zero CDP requirement.

> The full Tauri/Orb/Gemini Live voice build is preserved on branch `archive/full-harkos-20261225` and tag `full-harkos-20261225`.

## Quick Start

### Build & test

```powershell
# Run hark-core tests with isolated HARK_HOME and build release hark-core.exe
.\build.ps1

# Fast rebuild without re-running tests
.\build.ps1 -SkipTests
```

`build.ps1` builds `native\hark-core\target\release\hark-core.exe` with Medium integrity so Win32 input, UIA, and desktop capture work from MCP hosts.

### Connect to Antigravity / MCP hosts (`mcp_config.json`)

```json
{
  "mcpServers": {
    "harkos": {
      "command": "C:\\Users\\gugmn\\Workspace\\hark\\native\\hark-core\\target\\release\\hark-core.exe",
      "args": ["--mcp"]
    }
  }
}
```

### Connect to Hermes Agent (`~/.hermes/config.yaml`)

```yaml
mcp_servers:
  harkos:
    command: "C:\\Users\\gugmn\\Workspace\\hark\\native\\hark-core\\target\\release\\hark-core.exe"
    args: ["--mcp"]
```

Set `HARK_MCP_ALLOW_SHELL=1` in the server `env` only if you want HarkOS to also expose `shell` and `files` (off by default so external agents keep their own sandboxes).

## Default MCP Tool Surface (17 tools)

| Group | Tools | Purpose |
| :--- | :--- | :--- |
| **Desktop (`act`)** | `desktop_app`, `desktop_click`, `desktop_drag`, `desktop_scroll`, `desktop_type`, `desktop_hotkey`, `desktop_window`, `desktop_system`, `desktop_media`, `desktop_point`, `desktop_chain` | Native Windows app discovery (`AppsFolder`/`App Paths`), Win11 snap, linear click ladder (`UIA` → `PostMessageW` → `SendInput` → `OCR` → `Vision`), Unicode Thai/EN typing, Guide-mode overlay pointer, batched chains |
| **Browser (`browser`)** | `browser_tabs`, `browser_page`, `browser_interact`, `browser_media` | Zero-CDP Win32 UIA + WinRT SMTC on real browser windows, snapshot ref tokens (`s00000001:3`), enabled-state checks, spatial hints |
| **Vision & OS facts** | `look`, `screen` | Occluded `PrintWindow` capture, `if_changed` frame hashing, Set-of-Mark UIA annotations, read-only OS/window/clipboard/system queries |
| **Opt-in (`HARK_MCP_ALLOW_SHELL=1`)** | `shell`, `files` | Guarded command execution and file ops with backup-backed undo |

## Safety Layer (Always Enforced in `mcp.rs`)

- **Privacy blackout (`privacy_mask.rs`)** — Blacks out password managers, incognito/private tabs, 2FA authenticators, `.env`/key files, and Thai banking/wallet windows before screenshots leave the machine.
- **Physical human-takeover brake (`human_interrupt.rs`)** — `Double-Esc` (< 800 ms) or physical mouse movement (> 48 px) aborts active `act`/`browser`/`shell` scopes immediately.
- **Redacted receipt journal (`receipt.rs` + `policy.rs`)** — Append-only `actions.jsonl` records mutating calls without plaintext bodies or typed text, redacts secrets on MCP output, and hard-denies catastrophic shell patterns and secret paths.
- **Protocol & framing** — Negotiates MCP `2024-11-05` through `2025-11-25`, attaches `readOnlyHint`/`destructiveHint` tool annotations, and caps incoming JSON-RPC lines at 4 MB.

## Project Structure

```text
HarkOS/
├── build.ps1                 # Test + release build + Medium-integrity deploy for hark-core.exe
├── docs/                     # Reference media
└── native/hark-core/
    ├── Cargo.toml
    ├── src/
    │   ├── mcp.rs            # Stdio JSON-RPC 2.0 MCP server (17 default tools)
    │   ├── tools/            # 6 core modules: act, browser, look, screen, shell, files
    │   ├── win32_native/     # Win32 windows, input, DPI, GDI/GDI+ capture, system stats
    │   ├── win_com/          # COM/UIA/SMTC/OCR/AppsFolder/WASAPI loopback
    │   ├── screen_watch/     # Dirty-rect DXGI + GDI change helper used by look
    │   └── policy.rs / privacy_mask.rs / human_interrupt.rs / receipt.rs / metrics.rs / handoff.rs
    └── tests/                # audio.rs, tools.rs
```

## Verification

```powershell
$env:HARK_HOME = "$env:TEMP\hark-test"
cargo test --manifest-path native\hark-core\Cargo.toml
```

Latest verified on `feat/mcp-tools-only` (`2026-12-25`, **0 warnings**):
- `cargo test --manifest-path native\hark-core\Cargo.toml`: **211 passed, 0 failed** (199 unit, 8 `audio`, 4 `tools`, 13 live-hardware ignored)
- Stdio MCP smoke (`hark-core.exe --mcp`): `TOOL_COUNT=17`, `SCHEMA_CHARS=7907`, `screen(time)` returns `isError: false`

<div align="center">

Licensed under **[MIT](LICENSE)**

</div>
