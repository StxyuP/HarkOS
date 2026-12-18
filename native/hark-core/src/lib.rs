//! HarkOS native core (Rust). Phase 2 tracer: the contracts seam only — Windows/audio/Gemini
//! Live slices land one at a time behind this same boundary.

pub mod audio;
pub mod audio_io;
pub mod callstate;
#[cfg(feature = "json-support")]
pub mod contracts;
#[cfg(feature = "json-support")]
pub mod decisions;
#[cfg(feature = "json-support")]
pub mod live;
#[cfg(feature = "json-support")]
pub mod tools;
pub mod registry;
pub mod orb;
#[cfg(feature = "json-support")]
pub mod receipt;
#[cfg(all(windows, feature = "pipe"))]
pub mod pipe;
pub mod policy;
pub mod secrets;
#[cfg(feature = "json-support")]
pub mod settings;
pub mod speech;
pub mod text;
pub mod theme;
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
