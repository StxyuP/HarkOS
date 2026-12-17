<div align="center">

# HarkOS

**Local-first Windows desktop assistant — voice, dictation, and OS control, with no network listener and no bundled runtime.**

</div>

---

## Status

HarkOS is being rebuilt as a local-only desktop app:

- the **shell** is Tauri v2 (`desktop/src-tauri`), linked in-process to
- the **core** is Rust (`native/hark-core`).

The app opens no network ports and ships no Python runtime. The Python code under `hark/` is the reference implementation; capabilities move into the Rust core one slice at a time. Until a slice lands, the matching UI surface answers with an explicit `unknown method` error from the core.

## Repository layout

| Path | What it is |
| :--- | :--- |
| `hark/`, `hark_*.py` | Python reference core: tools, agent loop, memory, settings |
| `native/hark-core` | Rust core: tool-registry middleware, contract loaders, audio/text/speech guards, named-pipe protocol (test seam) |
| `desktop/src-tauri` | Tauri v2 shell: windows, tray, global hotkeys, stealth mode, core bridge |
| `desktop/dist` | Webview pages (main, orb, HUD, dictate pill, screen lasso, quick actions) |
| `tests/` | Python test suite |
| `scripts/test.py` | One command that runs the suite |

## Shell shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Shift+H` | Show / hide the main window |
| `Alt+Space` | Toggle the mini HUD |
| `Alt+Shift+O` | Toggle the floating orb |
| `Alt+Shift+D` | Toggle the dictate pill |
| `Alt+Shift+S` | Region snip |
| `Alt+Q` | Quick actions pill |

## Verification

```bash
python scripts/test.py            # Python suite
cd native/hark-core && cargo test # Rust core
```

## License

[MIT](LICENSE)
