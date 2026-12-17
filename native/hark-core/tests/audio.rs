//! Audio codec seam: base64 bytes, float→PCM16, RMS, linear resample.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:309-372` (`harkBase64FromBytes`,
//! `harkBytesFromBase64`, `harkFloatToPcm16`, `harkRms`, `harkResample`).
//! JS semantics are kept verbatim: `Int16Array` assignment truncates toward
//! zero, RMS divides by `max(1, length)`, equal-rate resample returns the
//! input untouched, and the resample tail holds the last sample instead of
//! fading to zero.

use hark_core::audio::{base64_from_bytes, bytes_from_base64, float_to_pcm16, resample, rms};

#[test]
fn base64_encodes_bytes_like_btoa() {
    assert_eq!(base64_from_bytes(&[0, 1, 2, 250, 251, 252, 253, 254, 255]), "AAEC+vv8/f7/");
    assert_eq!(base64_from_bytes(&[]), "");
    assert_eq!(base64_from_bytes(b"hi"), "aGk=");
}

#[test]
fn base64_decodes_like_atob() {
    assert_eq!(bytes_from_base64("AAEC+vv8/f7/"), Ok(vec![0, 1, 2, 250, 251, 252, 253, 254, 255]));
    assert_eq!(bytes_from_base64(""), Ok(vec![]));
    assert_eq!(bytes_from_base64("aGk="), Ok(b"hi".to_vec()));
    // JS atob throws InvalidCharacterError on garbage; the port errors instead.
    assert!(bytes_from_base64("!!!").is_err());
    // Forgiving-base64 (HTML spec): whitespace ignored, padding optional.
    assert_eq!(bytes_from_base64("aGk"), Ok(b"hi".to_vec()));
    assert_eq!(bytes_from_base64("aG k="), Ok(b"hi".to_vec()));
    assert_eq!(bytes_from_base64("YWI"), Ok(b"ab".to_vec()));
    // Padding that does not complete a 4-char quantum is malformed.
    assert!(bytes_from_base64("aG=").is_err());
    assert!(bytes_from_base64("abcd=").is_err());
}

#[test]
fn float_to_pcm16_clamps_and_truncates_like_int16array() {
    let input = [0.0f32, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 0.25, -0.25, 1.0 / 3.0, -1.0 / 3.0, 0.1, -0.1];
    assert_eq!(
        float_to_pcm16(&input),
        vec![0, 16383, -16384, 32767, -32768, 32767, -32768, 8191, -8192, 10922, -10922, 3276, -3276]
    );
    assert_eq!(float_to_pcm16(&[]), Vec::<i16>::new());
    // Little-endian buffer bytes, as handed to `new Uint8Array(pcm.buffer)` in JS.
    let pcm = float_to_pcm16(&[1.0, -1.0, 0.5]);
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(bytes, vec![255, 127, 0, 128, 255, 63]);
}

#[test]
fn rms_matches_js_root_mean_square() {
    assert_eq!(rms(&[0.5, -0.5]), 0.5);
    assert_eq!(rms(&[1.0]), 1.0);
    assert_eq!(rms(&[]), 0.0);
    assert_eq!(rms(&[2.0, -2.0]), 2.0);
}

#[test]
fn float_edge_values_follow_js_typed_array_store() {
    // JS: Math.max/min propagate NaN (→ 0 in Int16Array); ±Infinity clamp to ±1.
    assert_eq!(float_to_pcm16(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY]), vec![0, 32767, -32768]);
    assert!(rms(&[f32::NAN]).is_nan());
    assert!(rms(&[f32::INFINITY]).is_infinite());
}

#[test]
fn resample_equal_rates_returns_input_untouched() {
    let borrowed = resample(&[0.0, 1.0, 2.0], 16000, 16000);
    assert_eq!(borrowed, std::borrow::Cow::Borrowed(&[0.0f32, 1.0, 2.0][..]));
}

#[test]
fn resample_linear_interpolates_like_js() {
    let down = resample(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 8, 4);
    assert_eq!(down.as_ref(), &[0.0f32, 2.0, 4.0, 6.0][..]);
    // Tail holds the last sample twice (JS `b = a` at the end), never zero-fades.
    let up = resample(&[0.0, 2.0, 4.0], 4, 8);
    assert_eq!(up.as_ref(), &[0.0f32, 1.0, 2.0, 3.0, 4.0, 4.0][..]);
    let wide = resample(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0], 16000, 24000);
    assert_eq!(wide.len(), 15);
    let head: Vec<f32> = wide[..5].to_vec();
    // f32 interpolation of 2/3 steps; compare at JS Float32Array precision.
    assert_eq!(head[0], 0.0);
    assert_eq!(head[3], 2.0);
    assert!((head[1] - 0.6666667).abs() < 1e-6, "head[1]={}", head[1]);
    assert!((head[2] - 1.3333334).abs() < 1e-6, "head[2]={}", head[2]);
    assert!((head[4] - 2.6666667).abs() < 1e-6, "head[4]={}", head[4]);
    assert!(resample(&[], 48000, 16000).is_empty());
}

/// Known divergence from JS, pinned so the audio slice inherits it instead of rediscovering it.
///
/// Executed from `src/engine/01_utils.js:259-278` (probe over the real source):
///   non-empty input, fromRate=0 -> RangeError: Invalid typed array length: Infinity
///   non-empty input, toRate=0   -> OK, length 0
///   empty input,     fromRate=0 -> OK, length 0
///   non-empty input, both=0     -> OK, length 3 (equal-rate short-circuit)
///
/// Rust returns an empty buffer for the first row where JS throws. On a device that
/// reports a 0 Hz rate that is silent audio with no diagnostic, so the native audio
/// slice must decide how to surface it; it cannot rely on this returning a loud error.
#[test]
fn resample_zero_rates_pin_the_known_js_divergence() {
    // JS THROWS here (length = floor(n / 0) = Infinity). Rust returns empty.
    assert!(
        resample(&[1.0, 2.0, 3.0], 0, 16000).is_empty(),
        "fromRate=0 with non-empty input: JS throws RangeError, Rust returns empty"
    );
    // Parity: ratio is Infinity, so length is 0 on both sides.
    assert!(resample(&[1.0, 2.0, 3.0], 16000, 0).is_empty());
    // Parity: empty input cannot reach a typed-array-length error.
    assert!(resample(&[], 0, 16000).is_empty());
    // Parity: equal-rate short-circuit returns the input before any division.
    assert_eq!(resample(&[1.0, 2.0, 3.0], 0, 0).len(), 3);
}
