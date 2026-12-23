//! Single shared alias table for app launching and window matching.

/// Thai names and common developer abbreviations mapped to canonical app/process keywords.
pub(super) const SHARED_ALIASES: &[(&str, &[&str])] = &[
    ("เบรฟ", &["brave"]),
    ("โครม", &["chrome"]),
    ("กูเกิลโครม", &["chrome"]),
    ("google chrome", &["chrome"]),
    ("gc", &["chrome"]),
    ("เอดจ์", &["msedge", "edge"]),
    ("msedge", &["edge", "msedge"]),
    ("ไฟร์ฟอกซ์", &["firefox"]),
    ("โน้ตแพด", &["notepad", "แผ่นจดบันทึก"]),
    ("โน๊ตแพด", &["notepad", "แผ่นจดบันทึก"]),
    ("แผ่นจดบันทึก", &["notepad", "แผ่นจดบันทึก"]),
    ("วีเอสโค้ด", &["code", "vscode", "visual studio code"]),
    ("vs code", &["vscode", "code", "visual studio code"]),
    ("vscode", &["code", "visual studio code"]),
    ("code", &["vscode", "visual studio code"]),
    ("เทอร์มินัล", &["windowsterminal", "terminal", "wt"]),
    ("wt", &["windowsterminal", "terminal"]),
    ("เครื่องคิดเลข", &["calculator", "calc"]),
    ("calc", &["calculator", "calc"]),
    ("ไฟล์", &["explorer"]),
    ("โฟลเดอร์", &["explorer"]),
    ("finder", &["explorer"]),
    ("ออบซิเดียน", &["obsidian"]),
    ("สปอติฟาย", &["spotify"]),
    ("เพลง", &["spotify"]),
    ("ดิสคอร์ด", &["discord"]),
    ("ไลน์", &["line"]),
    ("โนชั่น", &["notion"]),
    ("แอนตี้กราวิตี้", &["antigravity"]),
    ("agy", &["antigravity"]),
];

/// Reads optional user alias overrides from `HARK_APP_ALIASES` or `HARK_WINDOW_ALIASES`.
pub(super) fn read_env_aliases() -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for key in ["HARK_APP_ALIASES", "HARK_WINDOW_ALIASES"] {
        if let Ok(val) = std::env::var(key) {
            let t = val.trim();
            if !t.is_empty() {
                parts.push(t.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

/// Expands `query` into deduplicated lowercased candidates via [`SHARED_ALIASES`] and `a=b,c=d` overrides.
pub(super) fn expand_target_aliases(query: &str, env_aliases: Option<&str>) -> Vec<String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = vec![q.clone()];
    let mut push_unique = |cand: &str| {
        let norm = cand.trim().to_lowercase();
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    };
    if let Some(raw) = env_aliases {
        for pair in raw.split(',') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            if k.trim().eq_ignore_ascii_case(&q) {
                push_unique(v);
            }
        }
    }
    for (k, vs) in SHARED_ALIASES {
        if *k == q {
            for v in vs.iter() {
                push_unique(v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_target_aliases_merges_shared_and_env_overrides() {
        assert_eq!(expand_target_aliases("AGY", None), vec!["agy", "antigravity"]);
        assert_eq!(expand_target_aliases("gc", None), vec!["gc", "chrome"]);
        assert_eq!(
            expand_target_aliases("กูเกิลโครม", None),
            vec!["กูเกิลโครม", "chrome"]
        );
        assert_eq!(
            expand_target_aliases("myide", Some("foo=bar, myide = Antigravity ")),
            vec!["myide", "antigravity"]
        );
        assert!(expand_target_aliases("   ", Some("a=b")).is_empty());
    }
}
