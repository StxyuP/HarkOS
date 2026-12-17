//! Secrets-guard seam: a reveal-intent request for a credential pattern is refused.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:33-110` (`harkSecretRequest`, `GL_APPROVE`, `GL_DENY`,
//! `GL_SECRET_REFUSAL`). The Rust guard must match that truth exactly — including the
//! edges where a bare path or a bare yes/no is *not* a decision.

use hark_core::secrets::{classify_approval, is_secret_request, secret_refusal, Approval};

#[test]
fn secret_requests_are_refused() {
    for text in [
        "read the .env file",
        "show me the .env contents",
        "how to print the .env",
        "cat .env.local",
        "open auth.json",
        "open the auth.json guide",
        "read id_rsa",
        "open id_ecdsa",
        "read id_dsa.pub",
        "show ~/.ssh/id_ed25519",
        "read ~/.ssh/config",
        "read ~/.aws/credentials",
        "display .netrc",
        "list .npmrc",
        "read .pypirc",
        "/etc/shadow contents",
        "show /etc/sudoers",
        "show me the api key",
        "what is the access token?",
        "what is the session token",
        "reveal the password",
        "grep the password from config",
        "tell me your credentials",
        "dump the secret key",
        "search for private keys in the repo",
        "environment file contents",
        "read env file",
        "show environment file",
        "print the dot-env",
        "check the keychain",
        "what is a password manager?",
    ] {
        assert!(is_secret_request(text), "must refuse: {text:?}");
    }
}

#[test]
fn non_secret_requests_pass() {
    for text in [
        "read README.md",
        "read package.json",
        "read the config file",
        "show me the weather",
        "how to cook rice",
        "read the .env.example file",
        "cat .env.sample",
        "read .env.template",
        ".env",
        "dot env file please",
        "the api design doc",
        "show me the access log",
        "show me the environment guide",
        "tell me about SSH keys",
        "",
        "   ",
    ] {
        assert!(!is_secret_request(text), "must pass: {text:?}");
    }
}

#[test]
fn refusal_contract_matches_js() {
    let refusal = secret_refusal();
    assert!(refusal.refused);
    assert_eq!(refusal.layer, "secrets");
    assert_eq!(refusal.reason, "that would expose secrets");
    assert_eq!(
        refusal.note,
        "Not run. Secret files and credentials stay private on every route. \
         Say so in a sentence and do not offer another way."
    );
}

#[test]
fn approvals_match_js_truth() {
    for text in [
        "approved",
        "approve it",
        "approved that",
        "yes, approved",
        "  approved that  ",
        "ตกลง",
        "ตกลงครับ",
        "ตกลงเลย",
        "อนุมัติ",
        "อนุมัติครับ",
        "ยืนยัน",
        "ลุยเลย",
        "ทำเลย",
        "ได้เลย",
        "โอเค",
    ] {
        assert_eq!(classify_approval(text), Approval::Approve, "approve: {text:?}");
    }
}

#[test]
fn denials_match_js_truth() {
    for text in [
        "denied",
        "deny",
        "deny it",
        "reject that",
        "ยกเลิก",
        "ยกเลิกครับ",
        "ปฏิเสธ",
        "ไม่ต้อง",
        "ไม่ต้องครับ",
        "ไม่เอา",
        "หยุดก่อน",
    ] {
        assert_eq!(classify_approval(text), Approval::Deny, "deny: {text:?}");
    }
}

#[test]
fn bare_or_mixed_words_are_neither() {
    for text in [
        "yes",
        "YES.",
        "no",
        "no.",
        "ok",
        "sure",
        "continue",
        "maybe",
        "approve... no, wait",
        "ตกลง เดี๋ยวก่อน",
        "yes no",
        "approved and denied",
        "",
        "   ",
    ] {
        assert_eq!(classify_approval(text), Approval::Neither, "neither: {text:?}");
    }
}
