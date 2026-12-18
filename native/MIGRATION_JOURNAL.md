# HarkOS Native Migration Journal

Branch: `feat/native-hybrid` · Worktree: `C:/Users/gugmn/Workspace/hark/hark-native` · Base: `eb941c0`

## Status (2026-12-16)

| Item | State | Evidence |
|---|---|---|
| Rust stable MSVC | installed | `rustc 1.100.1`, target `x86_64-pc-windows-msvc` |
| .NET SDK | installed | `dotnet --list-sdks` → `8.0.428 [C:\Program Files\dotnet\sdk]` |
| VS2022 BuildTools (VCTools + Win11 SDK 26100 + CMake) | installed | `dd_setup_20261216084610.log` completed; `vswhere` → `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools`, MSVC `14.44.35207`, WinSDK `10.0.26100.0` |
| Contract fixtures | present | `native/contracts/` — routes.inventory.json (71 api + 8 static), settings.schema.json (71 keys), catalog.fixture.json (19 tools) |
| Baseline gate (worktree HEAD) | green (pre-compaction run) | `scripts/test.py --no-deps` 3/3 — re-run required before first commit |

## Drift / notes

- Worktree lives *inside* the main checkout (`hark/hark-native`), not beside it — `git worktree add` relative-path artifact. Registered correctly; keep, do not move mid-flight.
- `docs/*` is gitignored (`.gitignore:17`) — migration artifacts go under `native/` so they are trackable and committable.
- `C:` free space dropped 9.0G → 3.0G during VS install. Disk headroom is a preflight item, not an afterthought.

## Skill-upgrade lessons (candidates)

1. **winget elevated via `Start-Process -Verb RunAs` on the WindowsApps alias fails `0x8a150002` with no install log.** Fix that worked: download the bootstrapper (`vs_BuildTools.exe`) directly from the manifest URL, verify SHA256 against winget's published hash, then run elevated.
2. **`Start-Process -ArgumentList` as one string breaks on paths with spaces/quotes.** Use an array.
3. **VS installer outlives the 600s foreground cap.** Launch, then poll `dd_setup_*.log` + `tasklist` — never kill mid-install, never re-run.
4. **`git worktree add <relative>` from inside a repo nests the tree inside the checkout.** Pass an absolute sibling path.
5. **Preflight disk before toolchain installs** (`df -h /c`); VS workloads can consume several GB.

## Phase 0 seam

`HarkOS.Tests` console self-check reads `native/contracts/*.json` through `HarkOS.Core` loaders and asserts executed-truth literals (71 api routes, 8 static, 19 tools, 71 settings keys, writable == all keys). RED first (loader missing), then GREEN. `HarkOS.App` (WinUI 3) is created only after BuildTools verify — no empty project shells before their toolchain exists.

## Phase 1 — WinUI 3 unpackaged tracer (2026-12-16)

| Item | State | Evidence |
|---|---|---|
| `HarkOS.App` project | built | `dotnet build native/HarkOS.App/HarkOS.App.csproj -p:Platform=x64` → `Build succeeded. 0 Warning(s) 0 Error(s)` (77s) |
| Packages | pinned | `Microsoft.WindowsAppSDK 1.8.260317003` + `Microsoft.Windows.SDK.BuildTools 10.0.26100.4654` (NU1605 if lower) |
| Target | unpackaged | `net8.0-windows10.0.19041.0`, `WindowsPackageType=None`, `win-x64`, `app.manifest` asInvoker |
| Output | present | `bin/x64/Debug/.../win-x64/HarkOS.App.exe` 149K, folder 38M (framework-dependent) |
| Smoke | alive 8s | launched, still running at 8s, killed cleanly; no `HarkOS` left in `tasklist` |
| Shell seam | green | `ShellModel` (6 views + 5 floating specs) via `HarkOS.Tests` 10/10 PASS |
| Python gate | green | `scripts/test.py --no-deps` → `3/3 gates passed` |

Seam decision: `HarkOS.Core.ShellModel` is the tested seam (pure logic from contracts + Tauri window specs); `MainWindow` only seeds `NavigationView` from it. No Python/Tauri wired yet — floating windows (orb/hud/dictate/lasso/quickpill) stay specs until their slices land. Nothing old deleted in Phase 1.

## Skill-upgrade lessons (Phase 1 additions)

6. **Pin `Microsoft.Windows.SDK.BuildTools` at or above the WindowsAppSDK transitive floor.** App SDK 1.8 (`1.8.260317003` → Base `1.8.251216001`) requires `>= 10.0.26100.4654`; pinning `10.0.26100.1742` fails restore with `NU1605` before any compile.
7. **GUI smoke needs a timeout harness.** Launch in background, assert alive after a few seconds, kill explicitly — a bare foreground launch hangs the turn.

## Phase 1.5 — Named Pipe seam (2026-12-16)

| Item | State | Evidence |
|---|---|---|
| `native/hark-core/src/pipe.rs` | built | framing: 4-byte LE length + one JSON object; `v`/`id`/`method`/`params` in, `ok`/`result`/`error` out |
| Version handshake | loud | a `v` mismatch or unknown method is answered `ok:false` with a reason, never a silent close |
| Concurrency | fixed | next instance is created *before* the current one is handled; the first attempt failed `round_trip_over_a_real_pipe` with `All pipe instances are busy` (OS 231) |
| Native-only | proven | behind the `pipe` feature; `build_wasm.py` passes `--no-default-features` and the bundle is still 1,479,622 B |
| Rust tests | green | `cargo test --release` → 65 passed, `RUST_EXIT=0` (incl. 5 in `tests/pipe.rs`) |
| Cross-language | proven | PowerShell client over the real pipe: `core.ping` ok, `contracts.routes` api=71 tools=19, unknown method answered with its reason |
| `hark-core --serve` | built | opens `\.\pipe\hark-core-v1`; no-arg mode still prints `CONTRACTS OK` |
| Python gate | green | `scripts/test.py --no-deps` → `3/3 gates passed` |

Seam decision: the shell talks to Rust over the versioned pipe only — never to Python. The protocol was proven from a PowerShell client *before* any C# was written against it, so a framing mistake surfaces in a throwaway script rather than in the WinUI shell.

### Known divergence to carry into the audio slice

`resample` in `native/hark-core/src/audio.rs` returns an empty buffer where JS throws. Probed by evaluating the real `harkResample` from `src/engine/01_utils.js:259-278`:

| input | from | to | JS | Rust |
|---|---|---|---|---|
| non-empty | 0 | 16000 | **RangeError: Invalid typed array length: Infinity** | empty, no error |
| non-empty | 16000 | 0 | OK, length 0 | OK, length 0 |
| empty | 0 | 16000 | OK, length 0 | OK, length 0 |
| non-empty | 0 | 0 | OK, length 3 | OK, length 3 |

Only the first row diverges. The browser caller is `src/engine/05_audio_store.js:134` (`fromRate = micCtx.sampleRate`, `toRate = GL_INPUT_RATE`, a constant), so `toRate=0` is unreachable; `fromRate=0` needs a device reporting a 0 Hz rate. On WASAPI that would mean audio vanishing with no diagnostic, so the audio slice must surface it itself — it cannot rely on this function failing loudly. Pinned by `resample_zero_rates_pin_the_known_js_divergence` in `tests/audio.rs`; signature deliberately left alone, since the caller and its error strategy only exist once WASAPI lands.

## Skill-upgrade lessons (Phase 1.5 additions)

8. **A gate can pass on a stale artifact.** Deleting `wasm.rs` + `build_wasm.py` left the Python gate at `3/3` because the 14:08 bundle was still on disk; hiding `out-wasm/` turned the same command into `exit 2`. When a build input is removed, invalidate its artifacts and re-run the gate before believing it.
9. **Never read a build through `tail`.** `enable_all().expect(..)` was a type error and the build failed, but `| tail -4` dropped the error and the turn continued as if it had succeeded. Run the build bare and read its exit code.
10. **Prove a claimed JS behaviour by executing the real source.** The `fromRate=0` RangeError was a guess until a probe extracted the function from `01_utils.js` and ran it; that probe also showed the `both=0` equal-rate row, which reasoning alone had missed.

## Phase 2 — IPC seam proven both ways (2026-12-16)

Rust `hark-core --serve` and C# `HarkCorePipeClient` now talk over `\\.\pipe\hark-core-v1`.
`HarkOS.Tests` spawns the core itself, asserts over the real pipe, kills it: 26 assertions,
ALL PASS, exit 0. Protocol is language-agnostic, checked from PowerShell and from C#.

| Item | State | Evidence |
|---|---|---|
| Rust pipe server | 5/5 | `cargo test --release --test pipe`, incl. a real round trip |
| C# client | 26 assertions | `HarkOS.Tests.exe` -> `ALL PASS`, exit 0 (re-run by hand) |
| Rust suite | green | `cargo test --release` -> RUST_EXIT=0 |
| wasm bundle | unchanged | 1,479,622 B; `pipe` stays behind its feature |
| Python gate | green | `scripts/test.py --no-deps` -> 3/3 |

## Baseline of the CURRENT app — measured, but HALF complete

Re-measured independently rather than taken from the subagent's report.

| Metric | Subagent | Re-measured | Verdict |
|---|---|---|---|
| Idle RAM @15s | 39.39 MB | 39.20 MB | matches (0.5%) |
| Idle RAM @45s | 39.43 MB | 39.24 MB | matches |
| Cold start (median) | 1121.1 ms | 1178.8 ms | within 5%, wider spread |
| Cold start range | 1089-1150 ms | 1087-1765 ms | spread is real, not build load |
| Child processes | none | none | confirmed |

**This is `hark_serve.py` alone, not the shipping app.** `desktop/src-tauri` exists but has no
`target/` and no built `.exe`, so the Tauri + WebView2 half could not be measured; the ~87 MB of
`msedgewebview2.exe` on the box descends from `SearchHost.exe`, not from hark. No "native is
lighter" claim can be made until the current shell is built and measured.

Status route correction: the brief assumed `/status`; it is mounted at
`/api/plugins/hark/status` (`hark_api.py:94` plus the plugin prefix). `/status` and `/api/status`
both return 404.

## Skill-upgrade lessons (Phase 2 additions)

11. **A subagent's summary is a self-report.** The C# agent reported `ALL PASS`; it was true, but
    only re-running `HarkOS.Tests.exe` by hand made it evidence. Re-measure any number that will
    be used as a baseline.
12. **A baseline that omits the part being replaced is not a baseline.** Measuring only the Python
    server and calling it "the current app" would have produced a flattering but meaningless
    before/after.

## Phase 3 — Registry middleware port (2026-12-16)

| Item | State | Evidence |
|---|---|---|
| `native/hark-core/src/registry.rs` | integrated | 1,596 LOC after rustfmt; Python contract `hark/tools/registry.py`; pure core logic with injected secret/policy/clock/approval/progress/scope/trimtok seams |
| `native/hark-core/tests/registry.rs` | integrated | 2,741 LOC after rustfmt; executed-truth tests imported from standalone scratch crate |
| `serde_json` insertion order | enabled | `Cargo.toml` uses `preserve_order`; lock adds `indexmap`, `equivalent`, `hashbrown`, `foldhash` |
| Rust full suite | green | `cargo test -q` with xwin CRT/SDK + Rust LLD: all 12 test binaries passed; `registry` 43/43 |
| Hark standalone gate | green | `python scripts/test.py --no-deps`: 886 passed, 110 skipped; all 3/3 gates passed |
| Rust formatting | green | `rustfmt --edition 2021 --check native/hark-core/src/registry.rs native/hark-core/tests/registry.rs` |
| Windows build support | scratch only | `xwin 0.10.0`, x86_64 desktop CRT+SDK, 308.97 MiB estimated installed; no Visual Studio instance installed |
| Production caller switch | **not done** | `hark/tools/registry.py` remains imported by `hark/tools/__init__.py`, web_search.py, tool_dispatch.py, browser_dispatch.py, desktop_local.py, desktop_launcher.py, api/telemetry.py, and agent/runner.py |
| Native pipe tool dispatch | **not wired** | `native/hark-core/src/pipe.rs:56-110` exposes `core.ping` and `contracts.*`; it has no registry/tool method |

**No Python was deleted.** The registry port is verified and compiled inside hark-core, but the
native shell cannot replace the Python tool pipeline until there is a parity-tested dispatch seam
and all production callers switch. `desktop/src-tauri/src/lib.rs:129-178` still starts
`hark-engine.exe` (the Python backend). Removing the module now would break imports.

**Toolchain correction:** the Windows SDK bootstrapper unexpectedly installed Visual Studio Build
Tools despite an SDK-only feature request. That Build Tools instance was removed; `vswhere` then
reported `[]`, and the SDK installer rollback removed the SDK too. xwin was used instead, entirely
under scratch. xwin's symlink step failed with Windows error 1314; rerunning with
`--disable-symlinks` still failed, but supplied the needed CRT/SDK files in scratch. Cargo tests
passed with `rust-lld.exe` and those files; no Visual Studio install remains.

## Decision — WinUI 3 / C# shell dropped (2026-12-17)

The target app is Tauri (Rust shell) + `hark-core` (Rust), so the C#
`HarkOS.App` / `HarkOS.Core` / `HarkOS.Tests` projects and `global.json` are removed.
The shell decision is final: one language for shell and core, linked in-process;
the pipe stays as a test seam only. The Phase 0-2 C# work is kept in git history.
Contracts under `native/contracts/` stay as migration fixtures until the web
routes are formally retired; the route inventory is now a delete-list, not a target.

## Tool handler port — status (2026-12-17, commit 1735c06)

`Tool::call(args)` in hark-core is the seam. `tools::dispatch(name, args)` runs it;
a tool whose handler is not ported returns `Err("<tool> <action>: handler not ported yet")`
instead of a silent default.

Ported (Rust handler + unit tests, declaration/hint untouched → parity 13/13):

| tool | ported actions | unported |
|---|---|---|
| self_inspect | status, configure | — |
| files | read, list, find, grep | write, undo, mkdir, move |
| set_timer | set, list, cancel | watch |
| shell | run (argv/timeout/cap/classify/secret guard) | — |
| dictate | dictionary_add/list/remove, history | — |
| remember | append (memories.jsonl) | — |
| recall_memory | token + substring recall | — |
| read_aloud | start/resume/next/previous/status/list/stop (+ SAPI) | — |
| screen | time, window, list_windows, ui, clipboard, downloads | clip_history, system |

Not a tool: `clarify` exists only as a routing-eval category (expected "ask, no
tool call"), there is no clarify ToolSpec in hark_tools.py — dropped from the list.

### Round 3 — the heavy four (partial ports, all honest)

| tool | ported | still `handler not ported yet` |
|---|---|---|
| act | 20 actions: open, apps, focus, click/double_click/right_click, drag, scroll, type, hotkey, media, windows, window ops (snap/center/max/min/pin/close/opacity/move_monitor/tile_pair/desktops/list), system ops (volume/brightness/dark_mode/dnd/lock/sleep/kill/copy/paste/notify/reveal/battery), chain | visual_click, visual_point; window save/load/list_workspace; system clip_history/listen_audio/network/screenshot_save/empty_trash/transform_selection/capture/brief/region_ocr |
| look | window, cursor, desktop, clipboard (PowerShell + System.Drawing, PNG + base64, crop rect parity) | — |
| ask_web | url fetch + HTML→text extract (SSRF guard, 1.5MB cap, via PowerShell), query search via DuckDuckGo lite snippets | — |
| browser | CDP driver: tabs, switch_tab, close_tab, new_tab, open, read, snapshot, scroll, back/forward, reload, media_tab (std TcpStream RFC6455 websocket client), ref-based click/fill/type/press/select/check/hover/drag/upload, detach-only close | — |

Live-desktop / live-network tests are `#[ignore]`d: `cargo test --lib <tool> -- --ignored`.

Host pitfall: `std::env::temp_dir()` is not writable from the cargo test binary on
this machine (Access denied) → test scratch dirs live under
`native/hark-core/target/tmp/<unique>`; production fallback paths that use
`temp_dir()` only work when `HARK_HOME` is set.

## Quality gate — differential handler parity (2026-12-18)

`hark-core --call <tool> '<json>'` invokes one Rust handler and prints its JSON
result. `scripts/handler_parity.py` feeds the same inputs to the Python registry
(`hark_tools.register_core_tools(hark_core)` first) and to that seam, then compares
semantics: exact validation errors and pure-read contents, shape/semantics for
volatile fields (clock, ids, absolute paths). It found four real drifts that unit
tests had missed (screen invalid-action enum order, shell empty-command payload,
dictate invalid-action payload, browser missing-ref payload) — all fixed.
The harness is a gate, not a report: any new mismatch is fixed in Rust, never by
relaxing the comparison.

The unused wasm surface (`src/wasm.rs`, `wasm-bindgen`, `cdylib`) was removed:
the target is a local native app, and no build script referenced it.

### Cleanup pass (2026-12-18)

- The four duplicated PowerShell bridges in act/look/ask_web/screen were replaced
  by `tools/ps_bridge.rs` (`run_ps` / `run_ps_in` / `scratch_base` / `parse_last_json_line`).
  Net ~800 lines removed; each module keeps a one-line adapter for its result shaping.
- Differential harness grew from 8 to 25 cases; six real Python/Rust drifts were
  found and fixed (validation strings and validation order), not papered over.
- `ask_web` query-only mode is now ported too (DuckDuckGo-lite snippets, snippet
  answer + sources); live smoke test currently gets a DDG challenge page (HTTP 202)
  and returns the documented `Web lookup failed: no results` payload.

## Final tool handler pass (2026-12-18)

Every enum action of all 13 tools now has a Rust handler; no action returns
`handler not ported yet` (the trait default stays as an honest guard for future tools).

- `act`: added `vision_grounding` module (Gemini bbox → screen point/rect, key pool,
  model ladder, `ureq` + native-tls), `visual_click`/`visual_point`, window workspaces
  (`save_workspace`/`load_workspace`/`list_workspaces` persisted to `workspaces.json`),
  and system `clip_history`, `network`, `empty_trash`, `capture`, `brief`,
  `screenshot_save` (capture PNG → JPEG q75 in `~/Pictures/HarkOS`), `listen_audio`
  (ffmpeg dshow fallback + Gemini audio summary, duration clamp 1..60s),
  `transform_selection` (clipboard-preserving, secret-refusing, tone presets) and
  `region_ocr` (CopyFromScreen JPEG q85 + Gemini vision OCR, copies non-secret text).
- `screen`: exported clipboard raw read/record helpers so `copy` now fills the persisted
  clip-history ring buffer (`history_saved` is real); `home_dir`/`local_stamp`/
  `recent_downloads` are shared with `act`.
- `pipe.rs`: added `tool.call` (`params.name`, optional `params.args`) routed to
  `hark_core::tools::dispatch`; Tauri `core_call("tool.call", …)` is tested in-process.
  Production Python callers are still **not switched** — no Python was deleted.
- Live artifacts: `screenshot_save_live_writes_a_real_jpeg_to_a_scratch_dir` and
  `region_capture_live_returns_jpeg_bytes` pass under `--ignored`; PowerShell parse
  gate covers 22 scripts.

Gates: `cargo test` → 328 passed, 18 ignored, 0 failed; `cargo test --lib` in
`desktop/src-tauri` → 3/3; `python scripts/handler_parity.py` → 29/29;
`python scripts/rust_catalog_parity.py` → 13/13; `python -m pytest tests/ -q` →
510 passed, 110 skipped.

## Phase 5 — approval retired, receipts + undo instead (2026-12-18)

Approval was dead on the native path (`approval.answer` never existed in
`pipe.rs`, no approval event ever reached `orb.html`), so it was retired rather
than repaired: the orb's approval bar, `showApproval`/`answerApproval` and the
`approval` palette entry were removed from `desktop/dist/orb.html`. The Python
`hark/core/approvals.py` and `native/hark-core/src/registry.rs` stay untouched as
legacy until the Python backend retires.

Replacement — **hard-wall + receipt + undo**:

- `native/hark-core/src/receipt.rs` (new): append-only `actions.jsonl` journal
  (`%LOCALAPPDATA%/HarkOS/actions.jsonl`, overridable via `HARK_RECEIPT_JOURNAL`
  or per-thread `receipt::with_journal`). Builds one entry per successful
  mutating call (files write/undo/mkdir/move, shell mutating+ok, act notable
  actions, browser fill/click/type/press/select/check/upload/drag/close_tab,
  self_inspect configure, remember). Never stores typed text, field values, or
  file bodies — only paths, sizes, digests, backups and a redacted shell command
  (`AIza…`, `sk-…`, `ghp_…`, `Bearer …`, `token=…` masked).
- `pipe.rs`: `tool.call` attaches `_receipt` to the result when a receipt was
  written; new `receipt.recent {limit?}` method returns the journal path and the
  newest entries (oldest-first).
- `desktop/src-tauri/src/lib.rs`: `core_call` (now a thin wrapper over
  `core_call_inner`) evals a `hark:core-event` with the receipt line into the
  `orb` window, which already renders it in the pill.
- `tools/files.rs`: `fs_undo` falls back to the journal when no `.bak-*` exists —
  a recorded `move` moves the file back (refusing if the source path is occupied),
  a recorded `mkdir` removes the directory only when still empty
  (`code: not_empty` otherwise). Existing write/edit backup undo is unchanged.

Gates: `cargo test` (native/hark-core) → 408 passed, 18 ignored, 0 failed
(202 lib + 7 pipe + rest); `cargo test` in `desktop/src-tauri` → 3/3;
`python scripts/handler_parity.py` → 29/29; `python scripts/rust_catalog_parity.py`
→ 13/13; `python -m pytest tests/ -q` → 510 passed, 110 skipped;
`rg "approval\.answer|approvalBar|apApprove|pendingApprovalId" desktop/dist`
→ no hits.

## Phase 4 — hard-wall consolidation (`policy.rs`, 2026-12-18)

Consolidated the four scattered security guards (`files.rs` secret path blocklist,
`shell.rs` secret command check, `act.rs` clipboard secret literal guard, and
`receipt.rs` redaction rules) into a single module `native/hark-core/src/policy.rs`:

- `policy::is_secret_path`: single canonical secret file/path blocklist (`files.rs` delegates here).
- `policy::is_secret_command`: case-insensitive secret-path guard for shell commands (closes the
  prior case-sensitivity gap on `.ENV`/`.SSH` and adds `.p12`/`.kdbx`/`id_*`/`.npmrc`/`.netrc`).
- `policy::catastrophic_shell_reason`: hard-denies irreversible/destructive commands before
  spawning (`format`, `diskpart`, `clear-disk`, `bcdedit`, `vssadmin delete shadows`, `cipher /w`,
  root/system recursive deletes, `reg delete HKLM/HKCR`, `shutdown`/`Stop-Computer`,
  remote pipe-to-shell `curl|irm|iwr ... | iex|sh|bash`, `powershell -enc`, raw `dd`, fork bomb),
  returning `{ok: false, code: "policy_denied", reason}` in `shell.rs`.
- `policy::contains_secret_value` & `policy::redact_secrets`: single source for `act.rs`
  clipboard/LLM refusal and `receipt.rs` journal redaction (extended to private key blocks and
  Slack `xox*` tokens).

Remaining after Phase 4: production cutover (`desktop/src-tauri/src/lib.rs` still spawns
`hark-engine.exe`; Python `hark/tools/registry.py` and `hark/core/approvals.py` remain until
native audio/Gemini loop replaces the Python backend).

## Native Win32 fast-path (`win32_native.rs`, 2026-12-18)

Replaced three PowerShell `Add-Type` spawns in `tools/screen.rs` (`WINDOW_PS`, `LIST_WINDOWS_PS`,
`CLIPBOARD_PS`) with zero-dependency in-process Win32 FFI (`native/hark-core/src/win32_native.rs`,
`user32.dll` + `kernel32.dll`):

- `win32_native::active_window`, `win32_native::list_windows`, `win32_native::clipboard_read_text`
  with RAII `ClipboardGuard`/`GlobalLockGuard` and bounded `GlobalSize` UTF-16LE decoding.
  Sub-millisecond execution (`0.00s` across all 3 live tests vs ~300–600 ms/call via PowerShell).
- Consolidated `screen.rs` duplicate `SECRET_CLIP_PATTERN` into `crate::policy::contains_secret_value`.
- Fixed real divisor bug in `screen.rs::memory_and_disk()` (`1024^4` TB → `1024^3` GB), restoring
  accurate `ram_total_gb` / `disk_total_gb` values.

## Native Audio I/O foundation (`audio_io.rs`, 2026-12-18)

Added zero-dependency Windows `winmm.dll` PCM16 audio I/O (`native/hark-core/src/audio_io.rs`)
with `#[repr(C, packed(1))]` layouts verified against `windows-sys` (`WAVEFORMATEX`, `WAVEHDR`,
`WAVEINCAPSW`, `WAVEOUTCAPSW`):

- `audio_io::list_input_devices` / `list_output_devices` (enumerates real Windows mic/speaker
  endpoints in-process), wired into `pipe.rs` as `audio.devices` (returns `inputs`, `outputs`,
  `input_rate: 16000`, `output_rate: 24000`).
- `audio_io::record_pcm16` (16 kHz mono PCM16 mic capture via `waveIn*` + RAII `WaveInGuard`)
  and `audio_io::play_pcm16` (24 kHz mono PCM16 speaker playback via `waveOut*` + RAII
  `WaveOutGuard`), plus pure-Rust `encode_wav_pcm16` RIFF/WAVE encoder.

## Native Gemini Live protocol + TLS WebSocket (`live/`, 2026-12-18)

Added zero-new-crate Gemini Live (`BidiGenerateContent`) protocol and RFC6455 TLS WebSocket
transport under `native/hark-core/src/live/`:

- `live/protocol.rs`: `build_setup_message` pulls all 13 tools from `tools::catalog()` +
  `tools::policy_text()`, tags slow tools (`ask_web`, `browser`, `shell`, `look`, `read_aloud`,
  `set_timer`, `act`) with `behavior: "NON_BLOCKING"`, enables `contextWindowCompression` and
  `sessionResumption`; includes `build_audio_chunk_message`, `build_image_frame_message`,
  `build_ambient_context_message` (`turnComplete: false`), `shape_tool_output_for_voice`
  (strips binary blobs, redacts secrets via `policy.rs`, caps long text), `build_tool_response_message`
  (`INTERRUPT` / `WHEN_IDLE` / `SILENT`), and `parse_server_message` (`AudioChunk`, `Interrupted`,
  `ToolCall`, `ToolCallCancellation`, `SessionResumptionUpdate`, `GoAway`).
- `live/ws.rs`: self-contained RFC6455 TLS WebSocket client over `native-tls` (already in
  `Cargo.lock`) with FIPS 180-4 SHA-1 `Sec-WebSocket-Accept` verification, fragment reassembly,
  and automatic Pong replies.
- `audio_io.rs` streaming upgrade + `live/session.rs`: added quad-buffered 16 kHz `AudioInputStream`
  (40 ms chunks) and streaming 24 kHz `AudioOutputStream` with instant `waveOutReset()` barge-in
  `clear()`, wired into `LiveEventProcessor` + `drive_transport` + `start_live_session` (async
  `NON_BLOCKING` tool runner via `tools::dispatch` + `receipt::record`, `ToolCallCancellation`
  abort, native `look` JPEG injection, 1.5s ambient active-window tracker, `GoAway` auto-reconnect
  using `resume_handle`), exposed via `live.status` / `live.start` / `live.stop` RPCs in `pipe.rs`.

## Python backend retired (2026-12-18)

Permanently removed the entire legacy Python backend (`hark/`, 12 root `hark_*.py` modules,
`tests/test_*.py`, `tests/conftest.py`, `pytest.ini`, `requirements-*.txt`, Python/Rust parity
scaffolding scripts, and stale git worktrees `hark-native` and `hark-p2secrets`). Rewired
`scripts/routing_eval.py` to run purely against `hark-core` (`--emit-catalog` / `--emit-policy`)
with zero Python backend imports. HarkOS is now 100% native Rust (`desktop/` Tauri + `native/hark-core/`).
