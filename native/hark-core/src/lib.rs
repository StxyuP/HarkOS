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
pub mod live;
#[cfg(all(windows, feature = "pipe"))]
pub mod pipe;
pub mod policy;
#[cfg(feature = "json-support")]
pub mod receipt;
#[cfg(feature = "json-support")]
pub mod tools;
pub mod win32_native;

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
    for (var, sub) in [("HARK_HOME", None), ("LOCALAPPDATA", Some("Hark"))] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let p = std::path::PathBuf::from(trimmed);
                return match sub {
                    Some(s) => p.join(s),
                    None => p,
                };
            }
        }
    }
    std::env::temp_dir().join("hark")
}
