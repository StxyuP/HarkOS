use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// write / undo / mkdir / move (ported from hark/tools/files.py)
// ---------------------------------------------------------------------------

/// Microsecond UTC stamp in Python's `%Y%m%d-%H%M%S-%f` shape (local time in Python;
/// the core has no tz database, so UTC stands in — ordering by name is unaffected).
pub(super) fn now_stamp() -> String {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let micros = d.subsec_micros();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, dd) = civil_from_days(days);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:06}",
        y,
        m,
        dd,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        micros
    )
}

/// Howard Hinnant's civil-from-days (days since 1970-01-01 -> y, m, d).
pub(super) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let (y, m, d) = crate::civil_from_days(z);
    (y, m as i64, d as i64)
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Python `_sha256(text)` — hex digest of the UTF-8 bytes (hand-rolled, no new crates).
pub(super) fn sha256_hex(text: &str) -> String {
    let data = text.as_bytes();
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// Python `_apply_hunks`: create / append / one-or-many `old -> new` hunks.
pub(super) fn apply_hunks(
    original: &str,
    op: &str,
    old: &str,
    new: &str,
    edits: Option<&[Value]>,
) -> Result<String, String> {
    if op == "create" || op == "overwrite" {
        return Ok(new.to_string());
    }
    if op == "append" {
        let sep = if original.is_empty() || original.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        return Ok(format!("{original}{sep}{new}"));
    }
    let hunks: Vec<(String, String, bool)> = match edits {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|h| {
                (
                    str_arg(h, "old"),
                    str_arg(h, "new"),
                    bool_arg(h, "replace_all", false),
                )
            })
            .collect(),
        _ => vec![(old.to_string(), new.to_string(), false)],
    };
    let mut updated = original.to_string();
    for (idx, (tgt, rep, replace_all)) in hunks.iter().enumerate() {
        let idx = idx + 1;
        if tgt.is_empty() {
            return Err(format!("Edit hunk #{idx} requires non-empty 'old' text."));
        }
        let cnt = updated.matches(tgt.as_str()).count();
        if cnt == 0 {
            return Err(format!("Edit hunk #{idx} target not found."));
        }
        if cnt > 1 && !*replace_all {
            return Err(format!(
                "Edit hunk #{idx} matched {cnt} times; provide more context or replace_all=True."
            ));
        }
        updated = if *replace_all {
            updated.replace(tgt.as_str(), rep)
        } else {
            updated.replacen(tgt.as_str(), rep, 1)
        };
    }
    Ok(updated)
}

/// Python `str.splitlines(keepends=True)` over the common line boundaries.
pub(super) fn split_keepends(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                cur.push('\n');
                out.push(std::mem::take(&mut cur));
            }
            '\r' => {
                cur.push('\r');
                if chars.peek() == Some(&'\n') {
                    cur.push(chars.next().unwrap());
                }
                out.push(std::mem::take(&mut cur));
            }
            '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => {
                cur.push(c);
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One diff opcode, difflib-shaped: tag 0 equal, 1 replace, 2 delete, 3 insert.
#[derive(Clone, Copy)]
pub(super) struct DiffOp {
    tag: u8,
    i1: usize,
    i2: usize,
    j1: usize,
    j2: usize,
}

/// Line opcodes from an LCS over the differing middle (common prefix/suffix trimmed).
pub(super) fn diff_opcodes(a: &[String], b: &[String]) -> Vec<DiffOp> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];

    // (tag, a index, b index) per line of the middle section.
    let mut mid: Vec<(u8, usize, usize)> = Vec::new();
    if am.len().saturating_mul(bm.len()) <= 4_000_000 {
        let (n, m) = (am.len(), bm.len());
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * (m + 1) + j] = if am[i] == bm[j] {
                    lcs[(i + 1) * (m + 1) + j + 1] + 1
                } else {
                    lcs[(i + 1) * (m + 1) + j].max(lcs[i * (m + 1) + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            if am[i] == bm[j] {
                mid.push((0, i, j));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * (m + 1) + j] >= lcs[i * (m + 1) + j + 1] {
                mid.push((2, i, j));
                i += 1;
            } else {
                mid.push((3, i, j));
                j += 1;
            }
        }
        while i < n {
            mid.push((2, i, j));
            i += 1;
        }
        while j < m {
            mid.push((3, i, j));
            j += 1;
        }
    } else {
        // Too big for the DP table: one whole-block replacement hunk.
        for i in 0..am.len() {
            mid.push((2, i, 0));
        }
        for j in 0..bm.len() {
            mid.push((3, am.len(), j));
        }
    }

    let mut ops: Vec<DiffOp> = Vec::new();
    if pre > 0 {
        ops.push(DiffOp { tag: 0, i1: 0, i2: pre, j1: 0, j2: pre });
    }
    let mut k = 0usize;
    while k < mid.len() {
        if mid[k].0 == 0 {
            let mut e = k;
            while e + 1 < mid.len() && mid[e + 1].0 == 0 {
                e += 1;
            }
            ops.push(DiffOp {
                tag: 0,
                i1: mid[k].1 + pre,
                i2: mid[e].1 + pre + 1,
                j1: mid[k].2 + pre,
                j2: mid[e].2 + pre + 1,
            });
            k = e + 1;
        } else {
            let a_start = mid[k].1 + pre;
            let b_start = mid[k].2 + pre;
            let (mut dels, mut inss) = (0usize, 0usize);
            let mut e = k;
            while e < mid.len() && mid[e].0 != 0 {
                if mid[e].0 == 2 {
                    dels += 1;
                } else {
                    inss += 1;
                }
                e += 1;
            }
            let tag = if dels > 0 && inss > 0 {
                1
            } else if dels > 0 {
                2
            } else {
                3
            };
            ops.push(DiffOp {
                tag,
                i1: a_start,
                i2: a_start + dels,
                j1: b_start,
                j2: b_start + inss,
            });
            k = e;
        }
    }
    if suf > 0 {
        ops.push(DiffOp {
            tag: 0,
            i1: a.len() - suf,
            i2: a.len(),
            j1: b.len() - suf,
            j2: b.len(),
        });
    }
    ops
}

/// difflib `_format_range_unified`.
pub(super) fn format_range(start: usize, stop: usize) -> String {
    let start = start as i64;
    let stop = stop as i64;
    let mut beginning = start + 1;
    let length = stop - start;
    if length == 1 {
        return beginning.to_string();
    }
    if length == 0 {
        beginning -= 1;
    }
    format!("{beginning},{length}")
}

/// difflib `SequenceMatcher.get_grouped_opcodes(n)` over the opcode list.
pub(super) fn grouped_opcodes(codes: &[DiffOp], n: usize) -> Vec<Vec<DiffOp>> {
    let mut codes: Vec<DiffOp> = if codes.is_empty() {
        vec![DiffOp { tag: 0, i1: 0, i2: 1, j1: 0, j2: 1 }]
    } else {
        codes.to_vec()
    };
    if codes[0].tag == 0 {
        let c = codes[0];
        codes[0] = DiffOp {
            tag: 0,
            i1: c.i1.max(c.i2.saturating_sub(n)),
            i2: c.i2,
            j1: c.j1.max(c.j2.saturating_sub(n)),
            j2: c.j2,
        };
    }
    let last_idx = codes.len() - 1;
    if codes[last_idx].tag == 0 {
        let c = codes[last_idx];
        codes[last_idx] = DiffOp {
            tag: 0,
            i1: c.i1,
            i2: c.i2.min(c.i1 + n),
            j1: c.j1,
            j2: c.j2.min(c.j1 + n),
        };
    }
    let nn = n + n;
    let mut groups: Vec<Vec<DiffOp>> = Vec::new();
    let mut group: Vec<DiffOp> = Vec::new();
    for mut op in codes {
        if op.tag == 0 && op.i2 - op.i1 > nn {
            group.push(DiffOp {
                tag: 0,
                i1: op.i1,
                i2: (op.i1 + n).min(op.i2),
                j1: op.j1,
                j2: (op.j1 + n).min(op.j2),
            });
            groups.push(std::mem::take(&mut group));
            op.i1 = op.i1.max(op.i2.saturating_sub(n));
            op.j1 = op.j1.max(op.j2.saturating_sub(n));
        }
        group.push(op);
    }
    if !(group.len() == 1 && group[0].tag == 0) {
        groups.push(group);
    }
    groups
}

/// difflib `unified_diff(..., n=3)` over two texts (header uses `a/{name}` / `b/{name}`).
pub(super) fn unified_diff(original: &str, updated: &str, name: &str) -> String {
    let a = split_keepends(original);
    let b = split_keepends(updated);
    let groups = grouped_opcodes(&diff_opcodes(&a, &b), 3);
    let mut out = String::new();
    for (gi, group) in groups.iter().enumerate() {
        if gi == 0 {
            out.push_str(&format!("--- a/{name}\n+++ b/{name}\n"));
        }
        let first = group[0];
        let last = group[group.len() - 1];
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            format_range(first.i1, last.i2),
            format_range(first.j1, last.j2)
        ));
        for op in group {
            match op.tag {
                0 => {
                    for line in &a[op.i1..op.i2] {
                        out.push(' ');
                        out.push_str(line);
                    }
                }
                2 => {
                    for line in &a[op.i1..op.i2] {
                        out.push('-');
                        out.push_str(line);
                    }
                }
                3 => {
                    for line in &b[op.j1..op.j2] {
                        out.push('+');
                        out.push_str(line);
                    }
                }
                _ => {
                    for line in &a[op.i1..op.i2] {
                        out.push('-');
                        out.push_str(line);
                    }
                    for line in &b[op.j1..op.j2] {
                        out.push('+');
                        out.push_str(line);
                    }
                }
            }
        }
    }
    out
}

/// Python `Path.read_text(encoding="utf-8", errors="replace")` without newline translation.
pub(super) fn read_text_lossy(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&raw).to_string())
}

pub(super) fn fs_write(
    path: &str,
    op: &str,
    old: &str,
    new: &str,
    edits: Option<&[Value]>,
    expected_digest: Option<&str>,
) -> Value {
    if !matches!(op, "edit" | "create" | "overwrite" | "append") {
        return json!({"error": format!("Unsupported mode '{op}'. Use edit, create, overwrite, or append.")});
    }
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let existed = target.is_file();
    if op == "edit" && !existed {
        return json!({"error": format!("Cannot edit missing file: {path}")});
    }
    if op == "create" && existed {
        return json!({
            "error": format!(
                "File already exists: {path}. Use mode='overwrite' (backed up for undo), 'edit', or 'append' to change it."
            )
        });
    }
    let original = if existed {
        match read_text_lossy(&target) {
            Ok(t) => t,
            Err(e) => return json!({"error": format!("Could not read file: {e}")}),
        }
    } else {
        String::new()
    };
    let digest = sha256_hex(&original);
    let updated = match apply_hunks(&original, op, old, new, edits) {
        Ok(u) => u,
        Err(e) => return json!({"error": e}),
    };
    let name = file_name_of(&target);
    let diff_text: String = unified_diff(&original, &updated, &name).chars().take(4000).collect();
    if let Some(want) = expected_digest {
        if want != digest {
            return json!({
                "error": "File changed since preview (TOCTOU digest mismatch). Re-read and retry."
            });
        }
    }
    let mut backup_name: Option<String> = None;
    let written: Result<(), String> = (|| {
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        if existed {
            // Backup lives beside the target: `<name>.bak-<stamp>` (fs_undo reads these).
            let backup = target.with_file_name(format!("{name}.bak-{}", now_stamp()));
            fs::write(&backup, original.as_bytes()).map_err(|e| e.to_string())?;
            backup_name = Some(file_name_of(&backup));
        }
        fs::write(&target, updated.as_bytes()).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = written {
        return json!({"error": format!("Could not write file: {e}")});
    }
    let expected_digest_out = sha256_hex(&updated);
    let (verified, expected_desc, actual_state) =
        verify_write_postcondition(&target, &expected_digest_out, updated.len());
    let mut out = json!({
        "status": "applied",
        "path": target.to_string_lossy(),
        "mode": op,
        "backup": backup_name,
        "digest": expected_digest_out,
        "diff": diff_text,
        "verified": verified,
        "expected": expected_desc,
        "actual": actual_state,
    });
    if !verified {
        out["do_not_claim_done"] = json!(true);
    }
    out
}

/// Deterministic post-condition check for `files.write`: reads written bytes back from disk
/// and compares byte length + SHA-256 digest against the intended content.
pub(super) fn verify_write_postcondition(
    target: &Path,
    expected_digest: &str,
    expected_bytes: usize,
) -> (bool, String, Value) {
    let expected = format!("sha256={expected_digest} ({expected_bytes} bytes)");
    match fs::read(target) {
        Ok(disk_bytes) => {
            let actual_bytes = disk_bytes.len();
            let actual_digest = sha256_hex(&String::from_utf8_lossy(&disk_bytes));
            let verified = actual_bytes == expected_bytes && actual_digest == expected_digest;
            (
                verified,
                expected,
                json!({
                    "exists": true,
                    "bytes": actual_bytes,
                    "digest": actual_digest,
                }),
            )
        }
        Err(e) => (
            false,
            expected,
            json!({
                "exists": false,
                "error": e.to_string(),
            }),
        ),
    }
}

#[cfg(test)]
mod postcondition_tests {
    use super::*;

    #[test]
    fn verify_write_postcondition_checks_disk_bytes_and_digest() {
        let dir = std::env::temp_dir().join(format!("hark_write_verify_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("check.txt");
        let body = "hello harkos\n";
        fs::write(&file, body.as_bytes()).expect("write");
        let digest = sha256_hex(body);

        let (ok, exp, act) = verify_write_postcondition(&file, &digest, body.len());
        assert!(ok, "expected={exp} actual={act}");
        assert_eq!(act["exists"], true);
        assert_eq!(act["bytes"], body.len());

        let (bad_digest, _, _) = verify_write_postcondition(&file, "deadbeef", body.len());
        assert!(!bad_digest);

        let missing = dir.join("missing.txt");
        let (bad_missing, _, act_missing) = verify_write_postcondition(&missing, &digest, body.len());
        assert!(!bad_missing);
        assert_eq!(act_missing["exists"], false);

        let _ = fs::remove_dir_all(&dir);
    }
}

pub(super) fn fs_mkdir(path: &str) -> Value {
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if target.is_file() {
        return json!({"error": format!("Cannot create directory over existing file: {path}")});
    }
    if target.is_dir() {
        return json!({"status": "exists", "path": target.to_string_lossy()});
    }
    if let Err(e) = fs::create_dir_all(&target) {
        return json!({"error": format!("Could not create directory: {e}")});
    }
    json!({"status": "created", "path": target.to_string_lossy()})
}

pub(super) fn fs_move(src_path: &str, dst_path: &str) -> Value {
    let src = match resolve_scoped_path(src_path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let dst = match resolve_scoped_path(dst_path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !src.exists() {
        return json!({"error": format!("Source not found: {src_path}")});
    }
    if dst.exists() {
        return json!({
            "error": format!("Destination already exists (move will not overwrite): {dst_path}")
        });
    }
    let moved: Result<(), String> = (|| {
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::rename(&src, &dst).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = moved {
        return json!({"error": format!("Could not move: {e}")});
    }
    json!({
        "status": "moved",
        "path": src.to_string_lossy(),
        "dst": dst.to_string_lossy(),
    })
}

pub(super) fn fs_undo(path: &str) -> Value {
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = file_name_of(&target);
    let prefix = format!("{name}.bak-");
    // Python: sorted(parent.glob(f"{name}.bak-*")) minus `.used`, files, not symlinks.
    let mut backups: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = fs::read_dir(&parent) {
        for entry in rd.filter_map(|e| e.ok()) {
            let p = entry.path();
            let fname = file_name_of(&p);
            if !fname.starts_with(&prefix) || fname.ends_with(".used") {
                continue;
            }
            if p.is_file() && !is_symlink(&p) {
                backups.push(p);
            }
        }
    }
    let sort_key = |p: &PathBuf| {
        let n = file_name_of(p);
        if cfg!(windows) {
            n.to_lowercase()
        } else {
            n
        }
    };
    backups.sort_by_key(sort_key);
    let newest = match backups.pop() {
        Some(b) => b,
        None => return fs_undo_from_journal(path, &target),
    };
    let newest_name = file_name_of(&newest);
    let restored: Result<(), String> = (|| {
        if target.is_file() {
            // Keep what is being replaced aside as `<name>.redo-<stamp>`.
            let current = fs::read(&target).map_err(|e| e.to_string())?;
            let redo = target.with_file_name(format!("{name}.redo-{}", now_stamp()));
            fs::write(&redo, &current).map_err(|e| e.to_string())?;
        }
        let content = fs::read(&newest).map_err(|e| e.to_string())?;
        if let Some(p) = target.parent() {
            if !p.as_os_str().is_empty() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
        }
        fs::write(&target, &content).map_err(|e| e.to_string())?;
        let used = newest.with_file_name(format!("{newest_name}.used"));
        fs::rename(&newest, &used).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = restored {
        return json!({"error": format!("Could not restore backup: {e}")});
    }
    json!({
        "status": "restored",
        "path": target.to_string_lossy(),
        "from": newest_name,
    })
}

/// Undo for actions that leave no `.bak-*` file: a recorded `move` is moved
/// back, a recorded `mkdir` is removed only when still empty.
pub(super) fn fs_undo_from_journal(raw_path: &str, target: &Path) -> Value {
    let journal = crate::receipt::journal_path();
    let target_str = target.to_string_lossy().to_string();

    if let Some(entry) = crate::receipt::last_matching(&journal, "files", "move", &target_str) {
        let Some(from) = entry.get("from").and_then(|v| v.as_str()) else {
            return json!({"error": format!("Undo record for {raw_path} has no source path.")});
        };
        let src = PathBuf::from(from);
        if !target.exists() {
            return json!({"error": format!("Nothing to undo: {raw_path} no longer exists at the recorded destination.")});
        }
        if src.exists() {
            return json!({"error": format!("Cannot move back: source path already exists: {from}")});
        }
        if let Some(parent) = src.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return json!({"error": format!("Could not move back: {e}")});
                }
            }
        }
        if let Err(e) = fs::rename(target, &src) {
            return json!({"error": format!("Could not move back: {e}")});
        }
        return json!({
            "status": "restored",
            "kind": "move",
            "path": src.to_string_lossy(),
            "from": target_str,
        });
    }

    if let Some(_entry) = crate::receipt::last_matching(&journal, "files", "mkdir", &target_str) {
        if !target.exists() {
            return json!({"error": format!("Nothing to undo: directory is already gone: {raw_path}")});
        }
        if !target.is_dir() {
            return json!({"error": format!("Cannot undo mkdir: not a directory: {raw_path}")});
        }
        let empty = fs::read_dir(target)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false);
        if !empty {
            return json!({
                "error": format!("Directory is not empty — not removed: {raw_path}"),
                "code": "not_empty",
            });
        }
        if let Err(e) = fs::remove_dir(target) {
            return json!({"error": format!("Could not remove directory: {e}")});
        }
        return json!({
            "status": "removed",
            "kind": "mkdir",
            "path": target_str,
        });
    }

    json!({"error": format!("No backup found for {raw_path}.")})
}

