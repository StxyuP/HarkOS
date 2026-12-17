//! Speech-text guards seam: notice stripping, promise detection, close-info mapping.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:97-139` (`harkNoticeShown`, `harkCloseInfo`,
//! `harkPromisedAction`, `GL_FALLBACK_MODEL`) and locked by
//! `tests/engine.test.mjs:676-694, 786-791`. The Rust guards must match that truth
//! exactly — including JS `String(...).trim()` whitespace and the single-strip
//! (non-global) instruction tail.

use hark_core::speech::{close_info, notice_shown, promised_action, CloseEvent, FALLBACK_MODEL};

#[test]
fn notice_shows_news_not_instructions() {
    assert_eq!(
        notice_shown("[System] The user approved that request. Acknowledge it in a few words."),
        "The user approved that request."
    );
    assert_eq!(
        notice_shown("[System] mission finished: 3 files changed. Tell the user briefly."),
        "mission finished: 3 files changed."
    );
    assert_eq!(notice_shown("plain notice text"), "plain notice text");
}

#[test]
fn notice_strips_every_instruction_tail_once() {
    assert_eq!(notice_shown("[System] Done. Tell the user in plain speech."), "Done.");
    assert_eq!(notice_shown("[System] Done. Say it in one short sentence."), "Done.");
    assert_eq!(
        notice_shown("[System] Done. Acknowledge it in a word or two without asking anything else."),
        "Done."
    );
    assert_eq!(
        notice_shown("[System]NoSpace after tag. Tell the user briefly."),
        "NoSpace after tag."
    );
}

#[test]
fn notice_keeps_text_outside_the_stripped_shapes() {
    // JS strips the instruction tail only at the very end (single anchored pass).
    assert_eq!(
        notice_shown("News. Tell the user briefly. Extra tail."),
        "News. Tell the user briefly. Extra tail."
    );
    assert_eq!(
        notice_shown("Keep. Tell the user briefly"),
        "Keep. Tell the user briefly"
    );
    // Leading spaces defeat the `^\[System\]` anchor; trim still applies.
    assert_eq!(
        notice_shown("  [System] Leading spaces. Tell the user briefly.  "),
        "[System] Leading spaces."
    );
    // Only the final instruction phrase is stripped, not a chain of them.
    assert_eq!(
        notice_shown("[System] Multi. Tell the user briefly. Say it in one short sentence."),
        "Multi. Tell the user briefly."
    );
}

#[test]
fn notice_empty_inputs_trim_to_empty() {
    assert_eq!(notice_shown(""), "");
    assert_eq!(notice_shown("   "), "");
}

#[test]
fn promise_detection_ignores_sign_offs() {
    for yes in ["I'll check that", "Let me look that up", "I'm going to search", "I will run it"] {
        assert!(promised_action(yes), "must detect promise: {yes:?}");
    }
    for no in [
        "Let me know if you need anything else.",
        "I'll be here.",
        "Hermes checked and it is green.",
        "Sure, ask away.",
    ] {
        assert!(!promised_action(no), "must not detect promise: {no:?}");
    }
}

#[test]
fn thai_promise_is_caught_thai_report_is_not() {
    for yes in ["เดี๋ยวเช็คให้นะ", "เดี๋ยวจะไปถามให้เลย", "กำลังจะเปิดให้ดู", "จะลองหาข้อมูลให้นะ"] {
        assert!(promised_action(yes), "must detect Thai promise: {yes:?}");
    }
    for no in ["เช็คให้แล้วนะ", "เดี๋ยวก่อนนะ", "จะเอาอะไรอีกไหม", "เปิดให้ดูแล้ว"] {
        assert!(!promised_action(no), "must not detect Thai promise: {no:?}");
    }
}

#[test]
fn promise_edges_match_js_truth() {
    assert!(!promised_action("I'll know soon."), "know is negated by the lookahead");
    assert!(promised_action("I'm gonna ask him."));
    assert!(promised_action("I am going to see."));
    assert!(promised_action("Let me fetch it."));
    assert!(promised_action("จะทำให้นะ"));
    assert!(promised_action("กำลังจะอ่านให้ดู"));
    assert!(!promised_action(""));
    assert!(!promised_action("   "));
}

#[test]
fn close_info_defaults_without_reason_or_code() {
    for event in [
        CloseEvent { code: None, reason: None },
        CloseEvent { code: Some(1000), reason: None },
        CloseEvent { code: Some(1000), reason: Some("") },
        CloseEvent { code: None, reason: Some("   ") },
    ] {
        let info = close_info(&event);
        assert!(!info.final_flag, "not final: {event:?}");
        assert!(!info.quota, "not quota: {event:?}");
        assert_eq!(info.message, "Gemini closed the call.");
    }
}

#[test]
fn close_info_quota_is_final_with_next_step() {
    let quota_message = "This Gemini key is out of quota for this model. \
                         Pick another Live model, or check billing at aistudio.google.com.";
    for reason in [
        "You exceeded your current quota, please check your plan and billing details.",
        "Rate limit reached",
        "RESOURCE_EXHAUSTED",
        "resource exhausted",
        "Billing account disabled",
        "quota mentioned in passing",
    ] {
        let info = close_info(&CloseEvent { code: Some(1011), reason: Some(reason) });
        assert!(info.quota, "quota: {reason:?}");
        assert!(info.final_flag, "final: {reason:?}");
        assert_eq!(info.message, quota_message);
    }
    let no_code = close_info(&CloseEvent { code: None, reason: Some("token quota exhausted") });
    assert!(no_code.quota && no_code.final_flag);
    assert_eq!(no_code.message, quota_message);
}

#[test]
fn close_info_auth_reject_only_for_1008_with_auth_reason() {
    let rejected = close_info(&CloseEvent {
        code: Some(1008),
        reason: Some("API key not valid. Please pass a valid API key."),
    });
    assert!(rejected.final_flag);
    assert!(!rejected.quota);
    assert_eq!(
        rejected.message,
        "Gemini rejected the key or token: API key not valid. Please pass a valid API key."
    );

    let perm = close_info(&CloseEvent {
        code: Some(1008),
        reason: Some("permission denied for token xyz"),
    });
    assert!(perm.final_flag && !perm.quota);
    assert_eq!(
        perm.message,
        "Gemini rejected the key or token: permission denied for token xyz"
    );
}

#[test]
fn close_info_other_reasons_echo_or_stay_final_by_code() {
    let boom = close_info(&CloseEvent { code: Some(1006), reason: Some("boom") });
    assert!(!boom.final_flag && !boom.quota);
    assert_eq!(boom.message, "Gemini closed the call: boom");

    let policy = close_info(&CloseEvent { code: Some(1008), reason: Some("policy violation") });
    assert!(policy.final_flag && !policy.quota);
    assert_eq!(policy.message, "Gemini closed the call: policy violation");

    let empty_1008 = close_info(&CloseEvent { code: Some(1008), reason: Some("") });
    assert!(empty_1008.final_flag && !empty_1008.quota);
    assert_eq!(empty_1008.message, "Gemini closed the call.");

    let bad_frame = close_info(&CloseEvent { code: Some(1007), reason: Some("bad frame") });
    assert!(bad_frame.final_flag && !bad_frame.quota);
    assert_eq!(bad_frame.message, "Gemini closed the call: bad frame");
}

#[test]
fn fallback_model_matches_js_constant() {
    assert_eq!(FALLBACK_MODEL, "gemini-2.5-flash-native-audio-latest");
}
