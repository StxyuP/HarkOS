//! Text guards seam: clip/squash/plain/write-error/phase-label.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:178-307` (`harkWriteError`, `harkClip`, `harkSquash`,
//! `harkPlain`) and `src/engine/02a_orb_theme.js:247-275` (`harkPhaseLabel`),
//! locked by `tests/engine.test.mjs:793-798, 852-861`. JS quirks are kept
//! verbatim: negative-limit slice counting from the end, and `String(error)`
//! fallbacks such as `"[object Object]"`, `"null"`, `"undefined"`.

use hark_core::text::{clip, phase_label, plain, squash, write_error, CallSnapshot, WriteErrorInput};

#[test]
fn write_error_maps_404_and_not_found_to_gateway_restart() {
    let restart = "The gateway is running an older hark. Restart the gateway, then try again.";
    assert_eq!(
        write_error(&WriteErrorInput::Message("404 Not Found")),
        restart
    );
    assert_eq!(
        write_error(&WriteErrorInput::Detail("404 route missing")),
        restart
    );
    assert_eq!(
        write_error(&WriteErrorInput::Message("resource NOT FOUND here")),
        restart
    );
    assert_eq!(write_error(&WriteErrorInput::Text("404 boom")), restart);
}

#[test]
fn write_error_passes_other_messages_through() {
    assert_eq!(
        write_error(&WriteErrorInput::Message("voice must be a str")),
        "voice must be a str"
    );
    // JS: (error.message || error.detail) — a truthy message wins over detail.
    assert_eq!(
        write_error(&WriteErrorInput::Both {
            message: "boom",
            detail: "404 x"
        }),
        "boom"
    );
}

#[test]
fn write_error_stringifies_missing_fields_like_js() {
    // JS String({message:''}) and String(null/undefined), kept verbatim.
    assert_eq!(write_error(&WriteErrorInput::EmptyMessage), "[object Object]");
    assert_eq!(write_error(&WriteErrorInput::Null), "null");
    assert_eq!(write_error(&WriteErrorInput::Undefined), "undefined");
}

#[test]
fn clip_short_and_exact_lengths_pass_through() {
    assert_eq!(clip(Some("hi"), 10), "hi");
    assert_eq!(clip(Some("1234567890"), 10), "1234567890");
    assert_eq!(clip(Some(""), 5), "");
}

#[test]
fn clip_over_limit_appends_space_ellipsis() {
    assert_eq!(clip(Some("12345678901"), 10), "1234567890 …");
    assert_eq!(clip(Some("abc"), 0), " …");
}

#[test]
fn clip_null_and_negative_limit_match_js_slice() {
    assert_eq!(clip(None, 5), "");
    // JS slice(0, -1) drops the last char before appending the ellipsis.
    assert_eq!(clip(Some("abc"), -1), "ab …");
}

#[test]
fn squash_collapses_whitespace_and_trims() {
    assert_eq!(squash(Some("a  b\tc\nd")), "a b c d");
    assert_eq!(squash(Some("  hello world  ")), "hello world");
    assert_eq!(squash(Some("one two")), "one two");
    assert_eq!(squash(None), "");
}

#[test]
fn plain_strips_markdown_for_speech() {
    assert_eq!(
        plain("## Done\n- **one** `two`\n[link](http://x)"),
        "Done • one two link"
    );
    assert_eq!(plain("before\n```js\nconst x=1\n```\nafter"), "before [code omitted] after");
    assert_eq!(plain("run `make test` now"), "run make test now");
    assert_eq!(plain("see ![cat](cat.png) here"), "see here");
    assert_eq!(plain("see [docs](http://x) here"), "see docs here");
    assert_eq!(plain("# Title\nbody"), "Title body");
    assert_eq!(plain("a __b__ and *c*"), "a b and c");
    assert_eq!(plain("- one\n- two"), "• one • two");
    assert_eq!(plain("* one\n+ two"), "• one • two");
    assert_eq!(plain(""), "");
    assert_eq!(plain("just words here"), "just words here");
}

#[test]
fn phase_label_non_live_states() {
    assert_eq!(phase_label(None), "Ready");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "connecting", ..Default::default() })), "Connecting…");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "reconnecting", ..Default::default() })), "Reconnecting…");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "error", ..Default::default() })), "Call failed");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "ending", ..Default::default() })), "Ending…");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "idle", ..Default::default() })), "Ready");
    assert_eq!(phase_label(Some(&CallSnapshot::default())), "Ready");
    assert_eq!(phase_label(Some(&CallSnapshot { phase: "weird", ..Default::default() })), "Ready");
}

#[test]
fn phase_label_live_priority_order() {
    // muted (paused vs muted) beats speaking, which beats edit approval.
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", muted: true, ..Default::default() })),
        "Muted"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", muted: true, paused: true, ..Default::default() })),
        "Paused"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", muted: true, model_speaking: true, ..Default::default() })),
        "Muted"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", model_speaking: true, ..Default::default() })),
        "Speaking"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", model_speaking: true, edit_approval: true, ..Default::default() })),
        "Speaking"
    );
}

#[test]
fn phase_label_live_approval_and_listening() {
    assert_eq!(
        phase_label(Some(&CallSnapshot {
            phase: "live",
            edit_approval: true,
            agent_name: Some("Hark"),
            ..Default::default()
        })),
        "Hark needs you"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", edit_approval: true, ..Default::default() })),
        "Hark needs you"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot {
            phase: "live",
            edit_approval: true,
            agent_name: Some(""),
            ..Default::default()
        })),
        "Hark needs you"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", user_speaking: true, ..Default::default() })),
        "Hearing you"
    );
    assert_eq!(
        phase_label(Some(&CallSnapshot { phase: "live", ..Default::default() })),
        "Listening"
    );
}
