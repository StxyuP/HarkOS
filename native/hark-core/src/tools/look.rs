//! `look` — See the screen or clipboard image (mode=window|cursor|desktop|clipboard)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Handler port of `hark_files.capture_screen` / `hark.tools.vision.capture_smart`
//! / `win_system.capture_clipboard_image` using the PowerShell bridge pattern from
//! `screen.rs` (`run.ps1` + `args.json` + CREATE_NO_WINDOW + last-line JSON).
//! Screen modes crop exactly like `vision.compute_crop_rect` and save a PNG into a
//! writable scratch dir; the result carries the same keys as Python (base64 `image`,
//! `mime`, `bytes`, `rect`, `window`, `mode`, `max_width`) plus the saved `path`.
//! Clipboard mode grabs `Clipboard::GetImage()` and returns the Python clipboard shape
//! (`image`, `mime`, `bytes`, `width`, `height`, `mode`) plus `path`.

use super::Tool;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Look;

const VALID_MODES: [&str; 4] = ["window", "cursor", "desktop", "clipboard"];
const DEFAULT_MAX_WIDTH: i64 = 1280;
const CURSOR_BOX: (i64, i64) = (800, 600);

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "look", "description": "See the screen or clipboard image (mode=window|cursor|desktop|clipboard). Pixels only: to click or type use act, for window/clipboard text use screen.", "parameters": {"type": "OBJECT", "properties": {"mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}}, "required": []}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        ""
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let mode = normalize_mode(args);
        if !VALID_MODES.contains(&mode.as_str()) {
            return Ok(json!({"error": "mode must be window, cursor, desktop, or clipboard."}));
        }
        let max_width = max_width_arg(args);
        if mode == "clipboard" {
            return Ok(clipboard_image_result(max_width));
        }
        Ok(screen_capture_result(&mode, max_width))
    }
}

// ---------------------------------------------------------------------------
// argument helpers
// ---------------------------------------------------------------------------

/// `str(args.get("mode") or settings.get("vision_crop") or "window").strip().lower()`
/// with Python truthiness for the falsy scalar shapes.
fn normalize_mode(args: &Value) -> String {
    let raw = match args.get("mode") {
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(Value::Bool(b)) => {
            if *b {
                "true".to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    };
    if raw.is_empty() {
        "window".to_string()
    } else {
        raw
    }
}

fn max_width_arg(args: &Value) -> i64 {
    let v = match args.get("max_width") {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(DEFAULT_MAX_WIDTH),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(DEFAULT_MAX_WIDTH),
        _ => DEFAULT_MAX_WIDTH,
    };
    if v == 0 {
        DEFAULT_MAX_WIDTH
    } else {
        v
    }
}

/// `max(320, min(int(max_width or 1280), 2560))` from `capture_clipboard_image`.
fn clipboard_limit(max_width: i64) -> i64 {
    let v = if max_width == 0 {
        DEFAULT_MAX_WIDTH
    } else {
        max_width
    };
    v.clamp(320, 2560)
}

// ---------------------------------------------------------------------------
// crop geometry (port of hark/tools/vision.py compute_crop_rect)
// ---------------------------------------------------------------------------

/// Compute clamped screen crop geometry `[left, top, right, bottom]` for
/// `window`, `cursor`, or `desktop` mode.
fn compute_crop_rect(
    mode: &str,
    window_rect: Option<[i64; 4]>,
    cursor_pos: Option<(i64, i64)>,
    screen_rect: Option<[i64; 4]>,
    cursor_box: (i64, i64),
) -> [i64; 4] {
    let [sl, st, sr, sb] = screen_rect.unwrap_or([0, 0, 1920, 1080]);
    let sw = (sr - sl).max(1);
    let sh = (sb - st).max(1);
    let m = mode.trim().to_lowercase();
    let m = if m.is_empty() { "window".to_string() } else { m };
    if m == "desktop" {
        return [sl, st, sr, sb];
    }
    if m == "cursor" {
        let (cx, cy) = cursor_pos.unwrap_or((0, 0));
        let bw = sw.min(cursor_box.0.max(64));
        let bh = sh.min(cursor_box.1.max(64));
        let left = sl.max((cx - bw / 2).min(sr - bw));
        let top = st.max((cy - bh / 2).min(sb - bh));
        return [left, top, left + bw, top + bh];
    }
    let [wl, wt, wr, wb] = window_rect.unwrap_or([sl, st, sr, sb]);
    let cl = sl.max(wl.min(sr));
    let ct = st.max(wt.min(sb));
    let cr = cl.max(wr.min(sr));
    let cb = ct.max(wb.min(sb));
    if cr - cl < 32 || cb - ct < 32 {
        [sl, st, sr, sb]
    } else {
        [cl, ct, cr, cb]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Geometry {
    title: String,
    window_rect: [i64; 4],
    cursor: (i64, i64),
    screen: [i64; 4],
}

fn json_i64(val: &Value, default: i64) -> i64 {
    match val {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(default),
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

fn int_array4(val: Option<&Value>, default: [i64; 4]) -> [i64; 4] {
    let mut out = default;
    if let Some(Value::Array(items)) = val {
        for (i, item) in items.iter().take(4).enumerate() {
            out[i] = json_i64(item, default[i]);
        }
    }
    out
}

/// Parse the geometry JSON printed by `GEOMETRY_PS` with Python-shaped fallbacks
/// (no foreground window => title "", window rect = screen rect; no cursor => 0,0).
fn geometry_from_json(v: &Value) -> Geometry {
    let default_screen = [0, 0, 1920, 1080];
    let screen = int_array4(v.get("screen"), default_screen);
    let window_rect = int_array4(v.get("rect"), screen);
    let title = v
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let cursor = match v.get("cursor") {
        Some(Value::Array(items)) if items.len() >= 2 => {
            (json_i64(&items[0], 0), json_i64(&items[1], 0))
        }
        _ => (0, 0),
    };
    Geometry {
        title,
        window_rect,
        cursor,
        screen,
    }
}

/// Read the PNG IHDR width/height without any image crate.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        None
    } else {
        Some((w, h))
    }
}

/// Resolve capture dimensions from the script JSON, falling back to the PNG header.
fn resolve_dimensions(raw: &Value, bytes: &[u8]) -> Result<(u32, u32), String> {
    if let Some(err) = raw.get("error") {
        let msg = err
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| err.to_string());
        return Err(msg);
    }
    let w = raw.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let h = raw.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
    if w > 0 && h > 0 {
        return Ok((w as u32, h as u32));
    }
    png_dimensions(bytes).ok_or_else(|| "capture returned no image size".to_string())
}

// ---------------------------------------------------------------------------
// PowerShell bridge (same pattern as screen.rs `_ps_file`)
// ---------------------------------------------------------------------------

/// Windows PowerShell 5.1 writes stdout in the console code page (CP874 here), which
/// turns Thai UI labels into replacement characters, so the child is told to emit UTF-8.
const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

/// `param()` must stay the script's first statement, so the encoding lines go right
/// after it (or at the top when the script has no param block).
fn with_utf8_preamble(script_body: &str) -> String {
    let stripped = script_body.trim_start();
    if stripped.starts_with("param") {
        let lead_len = script_body.len() - stripped.len();
        let lead = &script_body[..lead_len];
        match stripped.find('\n') {
            Some(i) => format!(
                "{}{}\n{}{}",
                lead,
                &stripped[..i],
                PS_UTF8_PREAMBLE,
                &stripped[i + 1..]
            ),
            None => format!("{}{}\n{}", lead, stripped, PS_UTF8_PREAMBLE),
        }
    } else {
        format!("{}{}", PS_UTF8_PREAMBLE, script_body)
    }
}

/// Parse the last stdout line as JSON (PowerShell emits one JSON line after any noise).
fn parse_last_json_line(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let last = raw.lines().last().unwrap_or("").trim();
    match serde_json::from_str::<Value>(last) {
        Ok(v) => Ok(v),
        Err(_) => Err(cap_chars(raw, 400)),
    }
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn unique_scratch_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("hark-look-{}-{}-{}", std::process::id(), n, nanos)
}

/// Bases tried in order: `HARK_PS_TMP`, the OS temp dir, then the crate's `target/tmp`
/// (this host's system temp dir refuses directory creation from the cargo test binary).
fn scratch_candidates() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HARK_PS_TMP") {
        if !v.is_empty() {
            bases.push(PathBuf::from(v));
        }
    }
    bases.push(std::env::temp_dir());
    bases.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp"),
    );
    bases
}

fn make_scratch_dir() -> Result<PathBuf, String> {
    let name = unique_scratch_name();
    let mut last_err = String::new();
    for base in scratch_candidates() {
        let dir = base.join(&name);
        match std::fs::create_dir_all(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "PowerShell launch failed: could not create scratch dir: {last_err}"
    ))
}

struct PsRun {
    stdout: String,
    stderr: String,
}

/// Spawn the process hidden, read both pipes on threads so a grandchild holding a pipe
/// cannot block the caller past the deadline, and kill it on timeout.
fn run_ps_process(argv: &[String], timeout_s: f64, temp_dir: Option<&Path>) -> Result<PsRun, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = temp_dir {
        // Add-Type compiles its C# helper through %TEMP%; point the child at our own
        // writable scratch dir because this host's system temp dir can refuse writes.
        cmd.env("TEMP", dir).env("TMP", dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_s.max(0.0));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("PowerShell timed out after {:.0}s", timeout_s));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("PowerShell launch failed: {e}")),
        }
    }
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    Ok(PsRun {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

fn ps_file_in(dir: &Path, script_body: &str, payload: &Value, timeout: f64) -> Result<Value, String> {
    let ps1 = dir.join("run.ps1");
    let argf = dir.join("args.json");
    let text = with_utf8_preamble(script_body);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // utf-8-sig, as Python writes it
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(&ps1, bytes).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let args_json =
        serde_json::to_string(payload).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    std::fs::write(&argf, args_json.as_bytes())
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let argv = vec![
        "powershell".to_string(),
        "-NoProfile".to_string(),
        "-NonInteractive".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        ps1.to_string_lossy().to_string(),
        argf.to_string_lossy().to_string(),
    ];
    let run = run_ps_process(&argv, timeout, Some(dir))?;
    let raw = run.stdout.trim();
    if raw.is_empty() {
        let err = run.stderr.trim();
        return Err(if err.is_empty() {
            "PowerShell returned nothing".to_string()
        } else {
            cap_chars(err, 400)
        });
    }
    parse_last_json_line(raw)
}

// ---------------------------------------------------------------------------
// PowerShell scripts (Add-Type System.Drawing / CopyFromScreen)
// ---------------------------------------------------------------------------

/// Active window rect/title, cursor position, and primary screen rect in one probe.
const GEOMETRY_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkLookGeom {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static void Init() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    try { SetProcessDPIAware(); } catch {}
  }
  public static string[] Read() {
    int sw = GetSystemMetrics(0); if (sw <= 0) sw = 1920;
    int sh = GetSystemMetrics(1); if (sh <= 0) sh = 1080;
    IntPtr hwnd = GetForegroundWindow();
    string title = "";
    int l = 0, t = 0, r = sw, b = sh;
    if (hwnd != IntPtr.Zero) {
      int n = GetWindowTextLengthW(hwnd);
      var sb = new StringBuilder(n + 1);
      if (n > 0) GetWindowTextW(hwnd, sb, n + 1);
      title = sb.ToString().Trim();
      RECT rc;
      if (GetWindowRect(hwnd, out rc)) { l = rc.Left; t = rc.Top; r = rc.Right; b = rc.Bottom; }
    }
    POINT pt;
    int cx = 0, cy = 0;
    if (GetCursorPos(out pt)) { cx = pt.X; cy = pt.Y; }
    return new string[] { hwnd.ToInt64().ToString(), title, l.ToString(), t.ToString(), r.ToString(), b.ToString(), cx.ToString(), cy.ToString(), sw.ToString(), sh.ToString() };
  }
}
"@
[HarkLookGeom]::Init()
$r = [HarkLookGeom]::Read()
@{ hwnd = [long]$r[0]; title = $r[1]; rect = @([int]$r[2], [int]$r[3], [int]$r[4], [int]$r[5]); cursor = @([int]$r[6], [int]$r[7]); screen = @(0, 0, [int]$r[8], [int]$r[9]) } | ConvertTo-Json -Compress
"#;

/// Capture a screen rect with System.Drawing CopyFromScreen, downscale to max_width,
/// and save a PNG to `cfg.out`.
const CAPTURE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkLookDpi {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static void Init() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    try { SetProcessDPIAware(); } catch {}
  }
}
"@
[HarkLookDpi]::Init()
$left = [int]$cfg.left
$top = [int]$cfg.top
$w = [int]$cfg.width
$h = [int]$cfg.height
if ($w -lt 1) { $w = 1 }
if ($h -lt 1) { $h = 1 }
$maxW = [int]$cfg.max_width
$out = [string]$cfg.out
$src = $null
try {
  $src = [System.Drawing.Bitmap]::new($w, $h)
  $g = [System.Drawing.Graphics]::FromImage($src)
  try {
    $g.CopyFromScreen($left, $top, 0, 0, [System.Drawing.Size]::new($w, $h))
  } finally {
    $g.Dispose()
  }
  if ($maxW -gt 0 -and $w -gt $maxW) {
    $newW = $maxW
    $newH = [int][Math]::Max(1, [Math]::Floor($h * ($maxW / [double]$w)))
    $dst = [System.Drawing.Bitmap]::new($newW, $newH)
    $gd = [System.Drawing.Graphics]::FromImage($dst)
    try {
      $gd.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $gd.DrawImage($src, 0, 0, $newW, $newH)
    } finally {
      $gd.Dispose()
    }
    $src.Dispose()
    $src = $dst
    $w = $newW
    $h = $newH
  }
  $src.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
  @{ ok = $true; width = $w; height = $h } | ConvertTo-Json -Compress
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
} finally {
  if ($null -ne $src) { $src.Dispose() }
}
"#;

/// Grab the clipboard image via System.Windows.Forms and save a PNG to `cfg.out`.
const CLIPBOARD_IMG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$limit = [int]$cfg.max_width
if ($limit -lt 320) { $limit = 320 }
if ($limit -gt 2560) { $limit = 2560 }
$out = [string]$cfg.out
$img = $null
$ok = $false
for ($i = 0; $i -lt 4; $i++) {
  try {
    $img = [System.Windows.Forms.Clipboard]::GetImage()
    $ok = $true
    break
  } catch {
    if ($i -lt 3) { Start-Sleep -Milliseconds 20 }
  }
}
if (-not $ok -or $null -eq $img) {
  @{ error = 'No image found in the clipboard.' } | ConvertTo-Json -Compress
  exit 0
}
$work = $img
$resized = $false
try {
  if ($img.Width -gt $limit) {
    $newW = $limit
    $newH = [int][Math]::Max(1, [Math]::Floor($img.Height * ($limit / [double]$img.Width)))
    $dst = [System.Drawing.Bitmap]::new($newW, $newH)
    $gd = [System.Drawing.Graphics]::FromImage($dst)
    try {
      $gd.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $gd.DrawImage($img, 0, 0, $newW, $newH)
    } finally {
      $gd.Dispose()
    }
    $work = $dst
    $resized = $true
  }
  $w = $work.Width
  $h = $work.Height
  $work.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
  @{ ok = $true; width = $w; height = $h } | ConvertTo-Json -Compress
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
} finally {
  if ($resized -and $null -ne $work) { $work.Dispose() }
  if ($null -ne $img) { $img.Dispose() }
}
"#;

// ---------------------------------------------------------------------------
// handlers
// ---------------------------------------------------------------------------

fn cleanup_scripts(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("run.ps1"));
    let _ = std::fs::remove_file(dir.join("args.json"));
}

fn screen_capture_result(mode: &str, max_width: i64) -> Value {
    let dir = match make_scratch_dir() {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("Could not capture the screen: {e}")}),
    };
    let geom_raw = match ps_file_in(&dir, GEOMETRY_PS, &json!({}), 15.0) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    if let Some(err) = geom_raw.get("error") {
        let _ = std::fs::remove_dir_all(&dir);
        return json!({"error": format!("Could not capture the screen: {err}")});
    }
    let geom = geometry_from_json(&geom_raw);
    let rect = compute_crop_rect(
        mode,
        Some(geom.window_rect),
        Some(geom.cursor),
        Some(geom.screen),
        CURSOR_BOX,
    );
    let width = (rect[2] - rect[0]).max(1);
    let height = (rect[3] - rect[1]).max(1);
    let out_path = dir.join("shot.png");
    let payload = json!({
        "out": out_path.to_string_lossy(),
        "left": rect[0],
        "top": rect[1],
        "width": width,
        "height": height,
        "max_width": max_width,
    });
    let raw = match ps_file_in(&dir, CAPTURE_PS, &payload, 20.0) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    if let Some(err) = raw.get("error") {
        let _ = std::fs::remove_dir_all(&dir);
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": format!("Could not capture the screen: {msg}")});
    }
    let bytes = match std::fs::read(&out_path) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": "Could not capture the screen: screenshot file is empty"});
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    let (w, h) = match resolve_dimensions(&raw, &bytes) {
        Ok(d) => d,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    cleanup_scripts(&dir);
    let image = crate::audio::base64_from_bytes(&bytes);
    json!({
        "skipped": false,
        "mode": mode,
        "rect": rect.to_vec(),
        "window": geom.title,
        "mime": "image/png",
        "bytes": bytes.len(),
        "width": w,
        "height": h,
        "max_width": max_width,
        "path": out_path.to_string_lossy(),
        "image": image,
    })
}

fn clipboard_image_result(max_width: i64) -> Value {
    if !cfg!(windows) {
        return json!({"error": "Clipboard image capture is only available on Windows."});
    }
    let limit = clipboard_limit(max_width);
    let dir = match make_scratch_dir() {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("Could not read clipboard image: {e}")}),
    };
    let out_path = dir.join("clip.png");
    let payload = json!({
        "out": out_path.to_string_lossy(),
        "max_width": limit,
    });
    let raw = match ps_file_in(&dir, CLIPBOARD_IMG_PS, &payload, 15.0) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not read clipboard image: {e}")});
        }
    };
    if let Some(err) = raw.get("error") {
        let _ = std::fs::remove_dir_all(&dir);
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": msg});
    }
    let bytes = match std::fs::read(&out_path) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) | Err(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": "No image found in the clipboard."});
        }
    };
    let (w, h) = match resolve_dimensions(&raw, &bytes) {
        Ok(d) => d,
        Err(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": "No image found in the clipboard."});
        }
    };
    cleanup_scripts(&dir);
    let image = crate::audio::base64_from_bytes(&bytes);
    json!({
        "image": image,
        "mime": "image/png",
        "bytes": bytes.len(),
        "width": w,
        "height": h,
        "mode": "clipboard",
        "path": out_path.to_string_lossy(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_defaults_and_invalid_mode_payload() {
        assert_eq!(normalize_mode(&json!({})), "window");
        assert_eq!(normalize_mode(&json!({"mode": null})), "window");
        assert_eq!(normalize_mode(&json!({"mode": ""})), "window");
        assert_eq!(normalize_mode(&json!({"mode": "  "})), "window");
        assert_eq!(normalize_mode(&json!({"mode": false})), "window");
        assert_eq!(normalize_mode(&json!({"mode": 0})), "window");
        assert_eq!(normalize_mode(&json!({"mode": " Cursor "})), "cursor");
        assert_eq!(normalize_mode(&json!({"mode": "DESKTOP"})), "desktop");
        assert_eq!(normalize_mode(&json!({"mode": "clipboard"})), "clipboard");

        let bad = Look.call(&json!({"mode": "screen"})).expect("invalid returns value");
        assert_eq!(bad["error"], "mode must be window, cursor, desktop, or clipboard.");
        let bad_num = Look.call(&json!({"mode": 7})).expect("invalid returns value");
        assert_eq!(bad_num["error"], "mode must be window, cursor, desktop, or clipboard.");
    }

    #[test]
    fn max_width_and_clipboard_limit_match_python() {
        assert_eq!(max_width_arg(&json!({})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 0})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 640})), 640);
        assert_eq!(max_width_arg(&json!({"max_width": "800"})), 800);
        assert_eq!(max_width_arg(&json!({"max_width": "big"})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 640.9})), 640);

        assert_eq!(clipboard_limit(0), 1280);
        assert_eq!(clipboard_limit(100), 320);
        assert_eq!(clipboard_limit(-5), 320);
        assert_eq!(clipboard_limit(1280), 1280);
        assert_eq!(clipboard_limit(5000), 2560);
        assert_eq!(clipboard_limit(320), 320);
    }

    #[test]
    fn crop_rect_desktop_and_cursor_modes() {
        let screen = Some([0, 0, 1920, 1080]);
        assert_eq!(
            compute_crop_rect("desktop", Some([10, 10, 500, 500]), Some((5, 5)), screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // centered cursor box 800x600
        assert_eq!(
            compute_crop_rect("cursor", None, Some((500, 400)), screen, CURSOR_BOX),
            [100, 100, 900, 700]
        );
        // cursor at top-left clamps to screen origin
        assert_eq!(
            compute_crop_rect("cursor", None, Some((0, 0)), screen, CURSOR_BOX),
            [0, 0, 800, 600]
        );
        // cursor at bottom-right clamps to screen edge
        assert_eq!(
            compute_crop_rect("cursor", None, Some((1900, 1070)), screen, CURSOR_BOX),
            [1120, 480, 1920, 1080]
        );
        // a cursor box larger than the screen is capped at screen size
        assert_eq!(
            compute_crop_rect("cursor", None, Some((100, 100)), Some([0, 0, 640, 480]), (800, 600)),
            [0, 0, 640, 480]
        );
    }

    #[test]
    fn crop_rect_window_mode_clamps_and_falls_back() {
        let screen = Some([0, 0, 1920, 1080]);
        // window partly off the top-left edge is clamped
        assert_eq!(
            compute_crop_rect("window", Some([-100, -50, 900, 700]), None, screen, CURSOR_BOX),
            [0, 0, 900, 700]
        );
        // window partly off the bottom-right edge is clamped
        assert_eq!(
            compute_crop_rect("window", Some([1800, 100, 2200, 1500]), None, screen, CURSOR_BOX),
            [1800, 100, 1920, 1080]
        );
        // too-small window (<32px in either axis) falls back to full screen
        assert_eq!(
            compute_crop_rect("window", Some([10, 10, 30, 30]), None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        assert_eq!(
            compute_crop_rect("window", Some([10, 10, 500, 30]), None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // missing window rect falls back to full screen
        assert_eq!(
            compute_crop_rect("window", None, None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // empty mode behaves like window
        assert_eq!(
            compute_crop_rect("", Some([100, 100, 700, 500]), None, screen, CURSOR_BOX),
            [100, 100, 700, 500]
        );
    }

    #[test]
    fn geometry_json_parses_with_python_fallbacks() {
        let full = json!({
            "hwnd": 123,
            "title": "  Notepad  ",
            "rect": [10, 20, 810, 620],
            "cursor": [400, 300],
            "screen": [0, 0, 1920, 1080]
        });
        let g = geometry_from_json(&full);
        assert_eq!(g.title, "Notepad");
        assert_eq!(g.window_rect, [10, 20, 810, 620]);
        assert_eq!(g.cursor, (400, 300));
        assert_eq!(g.screen, [0, 0, 1920, 1080]);

        // missing fields: screen defaults, window rect inherits screen, title empty
        let empty = geometry_from_json(&json!({}));
        assert_eq!(empty.title, "");
        assert_eq!(empty.screen, [0, 0, 1920, 1080]);
        assert_eq!(empty.window_rect, [0, 0, 1920, 1080]);
        assert_eq!(empty.cursor, (0, 0));

        // stringified numbers are tolerated, extra array entries ignored
        let loose = geometry_from_json(&json!({
            "title": 5,
            "rect": ["1", 2, 3, 4, 99],
            "cursor": ["7", 8],
            "screen": [0, 0, 800, 600]
        }));
        assert_eq!(loose.title, "");
        assert_eq!(loose.window_rect, [1, 2, 3, 4]);
        assert_eq!(loose.cursor, (7, 8));
    }

    #[test]
    fn png_dimensions_and_capture_result_parsing() {
        // minimal PNG header: signature + IHDR length/type + 800x600 big-endian
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        assert_eq!(png_dimensions(&png), Some((800, 600)));
        assert_eq!(png_dimensions(&png[..20]), None);
        assert_eq!(png_dimensions(b"not a png at all, definitely not"), None);

        let ok = json!({"ok": true, "width": 1024, "height": 768});
        assert_eq!(resolve_dimensions(&ok, &png), Ok((1024, 768)));
        // missing dimensions fall back to the PNG header
        assert_eq!(resolve_dimensions(&json!({"ok": true}), &png), Ok((800, 600)));
        // script error wins over the file header
        let err = resolve_dimensions(&json!({"error": "boom"}), &png).unwrap_err();
        assert_eq!(err, "boom");
        // no dimensions anywhere is an error
        assert!(resolve_dimensions(&json!({}), b"junk").is_err());
    }

    #[test]
    fn scripts_keep_param_first_and_carry_expected_capture_calls() {
        for script in [GEOMETRY_PS, CAPTURE_PS, CLIPBOARD_IMG_PS] {
            let prepped = with_utf8_preamble(script);
            let first = prepped.trim_start().lines().next().unwrap_or("");
            let second = prepped.trim_start().lines().nth(1).unwrap_or("");
            assert!(first.starts_with("param("), "{first}");
            assert!(second.starts_with("[Console]::OutputEncoding"), "{second}");
        }
        assert!(CAPTURE_PS.contains("CopyFromScreen"));
        assert!(CAPTURE_PS.contains("System.Drawing.Bitmap"));
        assert!(CAPTURE_PS.contains("ImageFormat]::Png"));
        assert!(GEOMETRY_PS.contains("GetForegroundWindow"));
        assert!(GEOMETRY_PS.contains("GetCursorPos"));
        assert!(GEOMETRY_PS.contains("SetProcessDpiAwarenessContext"));
        assert!(CLIPBOARD_IMG_PS.contains("Clipboard]::GetImage"));
        assert!(CLIPBOARD_IMG_PS.contains("No image found in the clipboard."));
        // payload values are passed via args.json, never interpolated into the script
        assert!(!CAPTURE_PS.contains("{out}"));
        assert!(CAPTURE_PS.contains("$cfg.out"));
    }

    #[test]
    fn last_json_line_parsing_and_error_cap() {
        let v = parse_last_json_line("noise\r\n{\"ok\":true,\"width\":10}\r\n").expect("json");
        assert_eq!(v["width"], 10);
        let err = parse_last_json_line(&"x".repeat(900)).expect_err("not json");
        assert_eq!(err.chars().count(), 400);
    }

    #[test]
    fn scratch_dir_is_created_under_a_writable_base() {
        let candidates = scratch_candidates();
        assert!(candidates
            .iter()
            .any(|p| p.ends_with(Path::new("target").join("tmp"))));
        let dir = make_scratch_dir().expect("scratch dir");
        assert!(dir.is_dir(), "{}", dir.display());
        let probe = dir.join("probe.txt");
        std::fs::write(&probe, b"ok").expect("writable scratch dir");
        assert_eq!(std::fs::read_to_string(&probe).unwrap(), "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live desktop session"]
    fn look_live_captures_desktop_png() {
        let out = Look.call(&json!({"mode": "desktop"})).expect("desktop capture");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["skipped"], false);
        assert_eq!(out["mode"], "desktop");
        assert_eq!(out["mime"], "image/png");
        assert_eq!(out["rect"].as_array().expect("rect").len(), 4);
        let bytes = out["bytes"].as_u64().expect("bytes");
        assert!(bytes > 100, "png too small: {bytes}");
        let image = out["image"].as_str().expect("image");
        assert!(image.starts_with("iVBORw0KGgo"), "png base64 prefix");
        assert_eq!(out["width"].as_u64().expect("width") > 0, true);
        assert_eq!(out["height"].as_u64().expect("height") > 0, true);
        let path = out["path"].as_str().expect("path");
        assert!(Path::new(path).is_file(), "{path}");
        let _ = std::fs::remove_dir_all(Path::new(path).parent().unwrap_or(Path::new(".")));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live desktop session"]
    fn look_live_window_and_cursor_modes_return_png() {
        for mode in ["window", "cursor"] {
            let out = Look.call(&json!({"mode": mode})).expect("capture");
            assert!(out.get("error").is_none(), "{mode}: {out}");
            assert_eq!(out["mode"], mode);
            assert_eq!(out["mime"], "image/png");
            assert_eq!(out["skipped"], false);
            let rect = out["rect"].as_array().expect("rect");
            assert_eq!(rect.len(), 4);
            let w = out["width"].as_u64().expect("width");
            let h = out["height"].as_u64().expect("height");
            assert!(w > 0 && h > 0, "{mode}: {w}x{h}");
            assert!(out["bytes"].as_u64().unwrap_or(0) > 100, "{mode}");
            assert!(out["image"].as_str().unwrap_or("").starts_with("iVBORw0KGgo"));
            assert!(out["window"].is_string());
            let path = out["path"].as_str().expect("path");
            assert!(Path::new(path).is_file(), "{path}");
            let _ = std::fs::remove_dir_all(Path::new(path).parent().unwrap_or(Path::new(".")));
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live clipboard image"]
    fn look_live_clipboard_returns_image_or_error() {
        let out = Look.call(&json!({"mode": "clipboard"})).expect("clipboard capture");
        if let Some(err) = out.get("error") {
            assert_eq!(err, "No image found in the clipboard.");
        } else {
            assert_eq!(out["mode"], "clipboard");
            assert_eq!(out["mime"], "image/png");
            assert!(out["bytes"].as_u64().unwrap_or(0) > 0);
            assert!(out["width"].as_u64().unwrap_or(0) > 0);
            assert!(out["height"].as_u64().unwrap_or(0) > 0);
            assert!(out["image"].as_str().unwrap_or("").starts_with("iVBORw0KGgo"));
        }
    }
}
