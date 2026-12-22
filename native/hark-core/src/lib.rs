//! HarkOS native core (Rust). Phase 2 tracer: the contracts seam only — Windows/audio/Gemini
//! Live slices land one at a time behind this same boundary.

pub mod audio;
pub mod audio_io;
#[cfg(feature = "json-support")]
pub mod contracts;
#[cfg(feature = "json-support")]
pub mod decisions;
#[cfg(feature = "json-support")]
pub mod events;
#[cfg(feature = "json-support")]
pub mod handoff;
pub mod human_interrupt;
#[cfg(feature = "json-support")]
pub mod live;
#[cfg(feature = "json-support")]
pub mod mcp;
#[cfg(feature = "json-support")]
pub mod metrics;
#[cfg(all(windows, feature = "pipe"))]
pub mod pipe;
pub mod policy;
pub mod privacy_mask;
#[cfg(feature = "json-support")]
pub mod receipt;
pub mod screen_watch;
#[cfg(feature = "json-support")]
pub mod tools;
pub mod win32_native;
pub mod win_com;

/// Resolves the `native/contracts` directory that holds the executed-truth fixtures.
pub fn contracts_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("HARK_CONTRACTS_DIR") {
        if !dir.trim().is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("contracts")
}

/// Resolves HarkOS's writable state directory (`$HARK_HOME`, `%LOCALAPPDATA%/Hark`, or temp).
pub fn data_dir() -> std::path::PathBuf {
    if let Ok(val) = std::env::var("HARK_HOME") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!("hark-test-{}", std::process::id()));
    }
    #[cfg(not(test))]
    {
        if let Ok(val) = std::env::var("LOCALAPPDATA") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return std::path::PathBuf::from(trimmed).join("Hark");
            }
        }
        std::env::temp_dir().join("hark")
    }
}

/// Resolves the tool state directory: `$HARK_HOME`, else `%LOCALAPPDATA%/Hark`, else `<temp>/hark`.
pub fn state_dir() -> std::path::PathBuf {
    data_dir()
}

/// Resolves the user's home directory (`USERPROFILE`, `HOME`, or temp fallback).
pub fn home_dir() -> std::path::PathBuf {
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(v) = std::env::var(key) {
            if !v.trim().is_empty() {
                return std::path::PathBuf::from(v);
            }
        }
    }
    std::env::temp_dir()
}

/// Truncates `s` to at most `max` Unicode scalar values (chars).
pub fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Days since 1970-01-01 -> `(year, month, day)` (Howard Hinnant's `civil_from_days`).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Formats Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Current UTC timestamp as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_iso_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso_from_unix(secs)
}

#[cfg(test)]
mod data_dir_tests {
    #[test]
    fn test_data_dir_isolates_from_local_appdata_when_hark_home_unset() {
        let prev = std::env::var_os("HARK_HOME");
        std::env::remove_var("HARK_HOME");
        let dir = super::data_dir();
        if let Some(v) = prev {
            std::env::set_var("HARK_HOME", v);
        }
        let dir_str = dir.to_string_lossy().to_lowercase();
        assert!(
            dir_str.contains("hark-test-"),
            "tests must not write to real user data dir: {dir_str}"
        );
    }
}
