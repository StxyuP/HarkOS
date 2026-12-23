//! Audio codec helpers: base64 bytes, float→PCM16, RMS, linear resample.
//!
//! Ported from `src/engine/01_utils.js:309-372` with JS semantics preserved:
//! `atob`/`btoa` forgiving-base64, `Int16Array` truncating store, RMS over
//! f64 accumulation, and equal-rate resample returning the input untouched.

use std::borrow::Cow;
use std::fmt;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Why a base64 string could not be decoded; JS `atob` throws on the same inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Base64Error(&'static str);

impl fmt::Display for Base64Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid base64 input: {}", self.0)
    }
}

impl std::error::Error for Base64Error {}

/// Sextet value of one base64 byte, or `None` outside the alphabet.
fn value_of(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some((b - b'A') as u32),
        b'a'..=b'z' => Some((b - b'a' + 26) as u32),
        b'0'..=b'9' => Some((b - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Bytes → base64 string with padding, like JS `btoa` over a binary string.
pub fn base64_from_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Base64 string → bytes, like JS `atob`: ASCII whitespace is ignored and
/// missing padding is tolerated; malformed input is an error, never a guess.
pub fn bytes_from_base64(input: &str) -> Result<Vec<u8>, Base64Error> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r'))
        .collect();
    let pads = cleaned.iter().rev().take_while(|&&b| b == b'=').count();
    if pads > 2 {
        return Err(Base64Error("more than two padding characters"));
    }
    // `atob` only accepts padding that completes a 4-char quantum.
    if pads > 0 && !cleaned.len().is_multiple_of(4) {
        return Err(Base64Error("padding does not complete a 4-char quantum"));
    }
    let data = &cleaned[..cleaned.len() - pads];
    if data.len() % 4 == 1 {
        return Err(Base64Error("length leaves a dangling sextet"));
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut nbits: u32 = 0;
    for &b in data {
        let v = value_of(b).ok_or(Base64Error("character outside the base64 alphabet"))?;
        acc = (acc << 6) | v;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((acc >> nbits) as u8);
        }
    }
    Ok(out)
}

/// Float samples → PCM16, like JS `Int16Array` store: clamp to [-1, 1],
/// scale negatives by 0x8000 and positives by 0x7fff, truncate toward zero.
pub fn float_to_pcm16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            let s = s.clamp(-1.0, 1.0) as f64;
            (if s < 0.0 { s * 32768.0 } else { s * 32767.0 }) as i16
        })
        .collect()
}

/// Root-mean-square of the samples (JS `harkRms`): f64 accumulation divided
/// by `max(1, length)`, so empty input is +0.0 (JS `sqrt(0/1)` keeps the sign).
pub fn rms(samples: &[f32]) -> f64 {
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let mean = sum / samples.len().max(1) as f64;
    // Rust sqrt(-0.0) is -0.0 while JS Math.sqrt(0/1) is +0.0; normalize zero.
    if mean == 0.0 { 0.0 } else { mean.sqrt() }
}

/// Computes root-mean-square amplitude of mono little-endian PCM16 bytes (`0..=32767`).
pub fn pcm16_le_rms(pcm: &[u8]) -> u16 {
    let samples = pcm.len() / 2;
    if samples == 0 {
        return 0;
    }
    let sum_sq: u64 = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| {
            let s = i32::from(i16::from_le_bytes(b));
            (s * s) as u64
        })
        .sum();
    ((sum_sq / samples as u64) as f64).sqrt().min(32767.0) as u16
}

/// Linear resample between rates, like JS `harkResample`: equal rates borrow
/// the input; otherwise interpolate in f64 and hold the last sample at the tail.
pub fn resample<'a>(input: &'a [f32], from_rate: u32, to_rate: u32) -> Cow<'a, [f32]> {
    if from_rate == to_rate {
        return Cow::Borrowed(input);
    }
    let ratio = f64::from(from_rate) / f64::from(to_rate);
    if !ratio.is_finite() || ratio <= 0.0 {
        return Cow::Owned(Vec::new());
    }
    let length = (input.len() as f64 / ratio).floor();
    if !length.is_finite() || length < 0.0 {
        return Cow::Owned(Vec::new());
    }
    let mut out = Vec::with_capacity(length as usize);
    for i in 0..length as usize {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = pos - idx as f64;
        // JS `input[idx] || 0` also swallows NaN samples; the `idx + 1` read uses `=== undefined`, so NaN survives there.
        let a = input.get(idx).copied().filter(|v| !v.is_nan()).unwrap_or(0.0) as f64;
        let b = input.get(idx + 1).map(|&v| v as f64).unwrap_or(a);
        out.push((a + (b - a) * frac) as f32);
    }
    Cow::Owned(out)
}
