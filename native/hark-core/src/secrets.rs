//! Secrets guard + whole-utterance approval classifier.
//!
//! Ported from the JS engine (`src/engine/01_utils.js:33-110`) with patterns kept
//! verbatim: `fancy-regex` is used because the secret-file pattern relies on a
//! negative lookahead (`(?!\\.(?:example|sample|template))`) that the `regex`
//! crate rejects. A bare path or a bare yes/no is never a decision — only a
//! reveal verb paired with a credential pattern refuses, and only a complete
//! approve/deny utterance classifies.

use fancy_regex::Regex;
use std::sync::OnceLock;

/// Whole-utterance approval verdict: approve, deny, or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    /// The utterance is exactly an approval (`approved`, `ตกลง`, …).
    Approve,
    /// The utterance is exactly a denial (`denied`, `ยกเลิก`, …).
    Deny,
    /// Anything else, including bare `yes`/`no` and mixed utterances.
    Neither,
}

/// Refusal payload returned when a secret request is blocked (`GL_SECRET_REFUSAL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecretRefusal {
    /// Mirrors the JS `refused: true` flag.
    pub refused: bool,
    /// Guard layer name (`"secrets"`).
    pub layer: &'static str,
    /// Short refusal reason.
    pub reason: &'static str,
    /// Instruction note for the caller, shown to the model/user.
    pub note: &'static str,
}

fn secret_file() -> &'static Regex {
    // JS GL_SECRET_FILE: credential filenames/paths, sparing .example/.sample/.template.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s"'`(/~])\.env(?!\.(?:example|sample|template))(?:\.[\w-]+)?\b|\bdot[\s-]?env\b|\benv(?:ironment)?\s+file\b|\bauth\.json\b|\bid_(?:rsa|ed25519|ecdsa|dsa)\b|\.ssh\b|\.aws/credentials\b|\.netrc\b|\.npmrc\b|\.pypirc\b|/etc/(?:shadow|sudoers|master\.passwd)\b|\bkeychain\b"#)
            .expect("secret-file pattern is a verbatim JS port and must compile")
    })
}

fn secret_value() -> &'static Regex {
    // JS GL_SECRET_VALUE: words naming a credential value, not a credential file.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:api[\s_-]?keys?|(?:access|auth|bearer|session)[\s_-]?tokens?|secret[\s_-]?keys?|passwords?|private[\s_-]?keys?|credentials?)\b")
            .expect("secret-value pattern is a verbatim JS port and must compile")
    })
}

fn reveal() -> &'static Regex {
    // JS GL_REVEAL: verbs that ask for content to be surfaced.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:read|show|open|print|cat|display|dump|list|summari[sz]e|tell me|what(?:'s| is| are)|contents?|copy|send|e-?mail|upload|post|share|paste|reveal|look (?:at|in|inside|through)|check|inspect|give me|extract|fetch|grep|search|review)\b")
            .expect("reveal pattern is a verbatim JS port and must compile")
    })
}

fn approve() -> &'static Regex {
    // JS GL_APPROVE: the whole utterance must be the approval (bare "yes" is not one).
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)^[\s.,!?'\"()\-]*(?:(?:yes,?\s+)?approved?(?:\s+(?:it|that))?|ตกลง(?:ครับ|ค่ะ|เลย)?|อนุมัติ(?:ครับ|ค่ะ|เลย)?|ยืนยัน(?:ครับ|ค่ะ|เลย)?|ลุยเลย|ทำเลย|ได้เลย|โอเค)[\s.,!?'\"()\-]*$"#)
            .expect("approve pattern is a verbatim JS port and must compile")
    })
}

fn deny() -> &'static Regex {
    // JS GL_DENY: the whole utterance must be the denial (bare "no" is not one).
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)^[\s.,!?'\"()\-]*(?:(?:no,?\s+)?(?:deny|denied|reject)(?:\s+(?:it|that))?|ยกเลิก(?:ครับ|ค่ะ|เลย)?|ปฏิเสธ(?:ครับ|ค่ะ|เลย)?|ไม่ต้อง(?:ครับ|ค่ะ|แล้ว)?|ไม่เอา(?:ครับ|ค่ะ|แล้ว)?|หยุดก่อน)[\s.,!?'\"()\-]*$"#)
            .expect("deny pattern is a verbatim JS port and must compile")
    })
}

/// Returns true when `text` pairs a reveal verb with a secret file/value pattern.
pub fn is_secret_request(text: &str) -> bool {
    // JS harkSecretRequest: no reveal verb means no refusal, whatever the text names.
    if !reveal().is_match(text).unwrap_or(false) {
        return false;
    }
    secret_file().is_match(text).unwrap_or(false) || secret_value().is_match(text).unwrap_or(false)
}

/// Classifies a complete utterance as approve, deny, or neither (JS GL_APPROVE/GL_DENY).
pub fn classify_approval(text: &str) -> Approval {
    // Whole-utterance match only: mixed or partial wording stays Neither.
    if approve().is_match(text).unwrap_or(false) {
        Approval::Approve
    } else if deny().is_match(text).unwrap_or(false) {
        Approval::Deny
    } else {
        Approval::Neither
    }
}

/// Returns the refusal payload for a blocked secret request (`GL_SECRET_REFUSAL`).
pub fn secret_refusal() -> SecretRefusal {
    // Verbatim JS payload: callers surface `note` and never run the tool.
    SecretRefusal {
        refused: true,
        layer: "secrets",
        reason: "that would expose secrets",
        note: "Not run. Secret files and credentials stay private on every route. Say so in a sentence and do not offer another way.",
    }
}
