//! Shared PowerShell bridge for the tool modules.
//!
//! One implementation of the mechanics that used to be copied into `screen`,
//! `act`, `look` and `ask_web`:
//!   * script-file preamble (UTF-8 output + `param()` stays first) and UTF-8-sig BOM
//!   * `args.json` payload (arguments never enter the PowerShell argv)
//!   * hidden `powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File ...`
//!   * child `TEMP`/`TMP` redirected to a writable scratch dir
//!   * timeout kill with both pipes drained on threads
//!   * last-line JSON result / capped stderr error
//!   * scratch cleanup by the caller of [`run_ps`]
//!
//! Script bodies and result shaping stay in their owning tool modules; only the
//! launch machinery lives here. `browser.rs` keeps its CDP-specific launcher.

use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Windows PowerShell 5.1 writes stdout in the console code page (CP874 here), which
/// turns Thai UI labels into replacement characters, so the child is told to emit UTF-8.
const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

/// `param()` must stay the script's first statement, so the encoding lines go right
/// after it (or at the top when the script has no param block).
pub fn with_utf8_preamble(script_body: &str) -> String {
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

pub fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Parse the last stdout line as JSON (PowerShell emits one JSON line after any noise).
pub fn parse_last_json_line(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let last = raw.lines().last().unwrap_or("").trim();
    match serde_json::from_str::<Value>(last) {
        Ok(v) => Ok(v),
        Err(_) => Err(cap_chars(raw, 400)),
    }
}

fn next_nonce() -> u128 {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed) as u128;
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        ^ (n << 64)
}

fn unique_scratch_name(tag: &str) -> String {
    format!("{}-{}-{}", tag, std::process::id(), next_nonce())
}

/// Bases tried in order: `HARK_PS_TMP`, the OS temp dir, then the crate's
/// `target/tmp` (the host's system temp dir refuses writes from the cargo test child).
pub fn scratch_candidates() -> Vec<PathBuf> {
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

fn base_is_writable(base: &Path) -> bool {
    let probe = base.join(format!("hark-probe-{}-{}", std::process::id(), next_nonce()));
    if std::fs::create_dir_all(&probe).is_ok() {
        let _ = std::fs::remove_dir_all(&probe);
        true
    } else {
        false
    }
}

/// First scratch base that can actually be written. On this host the OS temp is not
/// writable from the test child, so callers fall through to `target/tmp`.
pub fn scratch_base() -> PathBuf {
    scratch_candidates()
        .into_iter()
        .find(|base| base_is_writable(base))
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("tmp")
        })
}

/// Create a fresh scratch dir under the first writable base. Callers own it and
/// remove it when done.
pub fn make_scratch_dir(tag: &str) -> Result<PathBuf, String> {
    let name = unique_scratch_name(tag);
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
fn run_ps_process(
    argv: &[String],
    timeout: Duration,
    temp_dir: Option<&Path>,
) -> Result<PsRun, String> {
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
    let deadline = Instant::now() + timeout.max(Duration::ZERO);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "PowerShell timed out after {:.0}s",
                        timeout.as_secs_f64()
                    ));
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

/// Write `run.ps1` + `args.json` into an existing `dir`, run it hidden, parse the
/// JSON line. The directory is left intact: some callers write extra output files
/// there (screenshots, fetched bodies) and clean up themselves.
pub fn run_ps_in(
    dir: &Path,
    script: &str,
    args: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    let ps1 = dir.join("run.ps1");
    let argf = dir.join("args.json");
    let text = with_utf8_preamble(script);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // utf-8-sig, as Python writes it
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(&ps1, bytes).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let args_json = serde_json::to_string(args).map_err(|e| format!("PowerShell launch failed: {e}"))?;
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

/// One-shot bridge: own a fresh scratch dir, run the script, clean up, return JSON.
pub fn run_ps(script: &str, args: &Value, timeout: Duration) -> Result<Value, String> {
    let dir = make_scratch_dir("hark-ps")?;
    let result = run_ps_in(&dir, script, args, timeout);
    let _ = std::fs::remove_dir_all(&dir);
    result
}
