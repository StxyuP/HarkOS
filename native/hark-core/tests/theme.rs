//! Orb theme seam: tool-symbol matching, palettes/skins, colour maths.
//!
//! Expected values are executed truth from the JS engine at
//! `src/engine/02a_orb_theme.js:62-121` (`GL_TOOL_SYMBOLS`, `GL_ORB_SKINS`,
//! `GL_ORB_PALETTES`, gesture colours), `:123-171` (`harkParseRgb`,
//! `harkIsLightTheme`, `harkRgb`, `harkMixRgb`), `:198-203` (`harkSymbolFor`)
//! and `:205-207` (`harkSmooth`, `harkSpring`). JS quirks are kept verbatim:
//! missing name -> `""` -> fallback `tool`, `parse_rgb` never clamps, and
//! the light-theme luminance test compares against a dark colour.

use hark_core::theme::{
    is_light_theme, mix_rgb, mood_is_valid, parse_rgb, resolve_mood, rgb_string, smooth, spring,
    symbol_for, MoodInput, ThemeInput, GESTURES, MOODS, ORB_SKINS, PALETTES,
};

#[test]
fn symbol_for_matches_probe_table() {
    let cases: &[(&str, &str)] = &[
        ("mcp", "mcp"),
        ("MCP_X", "mcp"),
        ("connection", "mcp"),
        ("plugin", "mcp"),
        ("calendar", "calendar"),
        ("reminder", "calendar"),
        ("alarm", "clock"),
        ("cron", "clock"),
        ("schedule", "clock"),
        ("timer", "clock"),
        ("mobile", "phone"),
        ("phone", "phone"),
        ("ha_light", "home"),
        ("home", "home"),
        ("kanban", "board"),
        ("todo", "todo"),
        ("task_list", "todo"),
        ("delegate", "agent"),
        ("subagent", "agent"),
        ("agent", "agent"),
        ("mission", "agent"),
        ("skill", "skill"),
        ("catalog", "skill"),
        ("evolve", "skill"),
        ("memory", "memory"),
        ("recall", "memory"),
        ("session_search", "memory"),
        ("clarify", "question"),
        ("message", "message"),
        ("discord", "message"),
        ("yb_ping", "message"),
        ("slack", "message"),
        ("telegram", "message"),
        ("whatsapp", "message"),
        ("email", "message"),
        ("comment", "message"),
        ("send_x", "message"),
        ("drive", "folder"),
        ("feishu_doc", "folder"),
        ("folder", "folder"),
        ("video", "video"),
        ("vision", "eye"),
        ("look", "eye"),
        ("my_look_tool", "eye"),
        ("point_ask", "eye"),
        ("image", "image"),
        ("speech", "audio"),
        ("tts", "audio"),
        ("audio", "audio"),
        ("transcriber", "audio"),
        ("dictate", "audio"),
        ("", "tool"),
        ("computer_use", "pointer"),
        ("gui_tour", "pointer"),
        ("act", "pointer"),
        ("badact", "tool"),
        ("browser", "browser"),
        ("web", "web"),
        ("fetch", "web"),
        ("http", "web"),
        ("search", "search"),
        ("grep", "search"),
        ("find", "search"),
        ("terminal", "terminal"),
        ("shell", "terminal"),
        ("bash", "terminal"),
        ("process", "terminal"),
        ("execute_code", "code"),
        ("python", "code"),
        ("code", "code"),
        ("desktop", "screen"),
        ("window", "screen"),
        ("pane", "screen"),
        ("preview", "screen"),
        ("theme", "screen"),
        ("tip", "screen"),
        ("screen", "screen"),
        ("patch", "edit"),
        ("edit", "edit"),
        ("write", "edit"),
        ("file", "file"),
        ("read", "file"),
        ("something_new", "tool"),
    ];
    for &(name, want) in cases {
        assert_eq!(symbol_for(name), want, "{name}");
    }
    assert_eq!(symbol_for(""), "tool");
}

#[test]
fn parse_rgb_matches_probe() {
    assert_eq!(parse_rgb(Some("#abc")), Some([170, 187, 204]));
    assert_eq!(parse_rgb(Some("#ABCDEF")), Some([171, 205, 239]));
    assert_eq!(parse_rgb(Some("#25f")), Some([34, 85, 255]));
    assert_eq!(parse_rgb(Some(" #0a141e ")), Some([10, 20, 30]));
    assert_eq!(parse_rgb(Some("#12")), None);
    assert_eq!(parse_rgb(Some("#12345")), None);
    assert_eq!(parse_rgb(Some("#1234567")), None);
    assert_eq!(parse_rgb(Some("#ggg")), None);
    assert_eq!(parse_rgb(Some("rgb(1,2,3)")), Some([1, 2, 3]));
    assert_eq!(parse_rgb(Some("rgba(255, 0, 128, 0.5)")), Some([255, 0, 128]));
    assert_eq!(parse_rgb(Some("RGB( 10 , 20 , 30 )")), Some([10, 20, 30]));
    assert_eq!(parse_rgb(Some("rgb(1,2)")), None);
    assert_eq!(parse_rgb(Some("rgb(999,2,3)")), Some([999, 2, 3]));
    assert_eq!(parse_rgb(Some("red")), None);
    assert_eq!(parse_rgb(Some("")), None);
    assert_eq!(parse_rgb(None), None);
}

#[test]
fn is_light_theme_matches_probe() {
    let none: Option<ThemeInput> = None;
    assert!(!is_light_theme(&none));
    assert!(!is_light_theme(&Some(ThemeInput::default())));
    let cases: &[(&str, Option<&str>, Option<bool>, Option<&str>, bool)] = &[
        ("theme-light", Some("light"), None, None, true),
        ("theme-dark", Some("dark"), None, None, false),
        ("light-true", None, Some(true), None, true),
        ("light-false", None, Some(false), None, false),
        ("theme-LIGHT", Some("LIGHT"), None, None, false),
        ("color-white", None, None, Some("#ffffff"), false),
        ("color-black", None, None, Some("#000000"), true),
        ("color-grey", None, None, Some("#808080"), false),
        ("color-rgb-white", None, None, Some("rgb(255,255,255)"), false),
        ("color-nope", None, None, Some("nope"), false),
        ("dark+light-true", Some("dark"), Some(true), None, true),
        ("light+light-false", Some("light"), Some(false), None, true),
        ("color-fefefe", None, None, Some("#fefefe"), false),
        ("color-010101", None, None, Some("#010101"), true),
    ];
    for (label, theme, light, color, want) in cases {
        let input = ThemeInput {
            theme: theme.map(str::to_string),
            light: *light,
            color: color.map(str::to_string),
        };
        assert_eq!(is_light_theme(&Some(input)), *want, "{label}");
    }
}

#[test]
fn rgb_string_matches_probe() {
    assert_eq!(rgb_string([255.0, 0.0, 128.0], None), "rgb(255,0,128)");
    assert_eq!(rgb_string([300.4, -5.0, 12.5], None), "rgb(255,0,13)");
    assert_eq!(
        rgb_string([1.0, 2.0, 3.0], Some(0.5)),
        "rgba(1,2,3,0.5)"
    );
    assert_eq!(rgb_string([1.0, 2.0, 3.0], None), "rgb(1,2,3)");
    // JS Math.max(0, Math.min(255, Math.round(NaN))) = NaN (printed "NaN"),
    // Math.min(255, +Infinity) = 255, Math.max(0, -Infinity) = 0.
    assert_eq!(
        rgb_string([f64::NAN, f64::INFINITY, f64::NEG_INFINITY], Some(0.0)),
        "rgba(NaN,255,0,0)"
    );
    assert_eq!(
        rgb_string([0.4, 0.5, 0.6], Some(1.5)),
        "rgba(0,1,1,1.5)"
    );
}

#[test]
fn mix_rgb_matches_probe() {
    assert_eq!(mix_rgb([0, 0, 0], [255, 255, 255], 0.0), "rgb(0,0,0)");
    assert_eq!(
        mix_rgb([0, 0, 0], [255, 255, 255], 1.0),
        "rgb(255,255,255)"
    );
    assert_eq!(
        mix_rgb([0, 0, 0], [255, 255, 255], 0.5),
        "rgb(128,128,128)"
    );
    assert_eq!(mix_rgb([10, 20, 30], [110, 120, 130], -1.0), "rgb(10,20,30)");
    assert_eq!(
        mix_rgb([10, 20, 30], [110, 120, 130], 2.0),
        "rgb(110,120,130)"
    );
    assert_eq!(
        mix_rgb([10, 20, 30], [110, 120, 130], 0.25),
        "rgb(35,45,55)"
    );
}

#[test]
fn easing_matches_probe() {
    assert_eq!(smooth(-0.5), 0.0);
    assert_eq!(spring(-0.5), 0.0);
    assert_eq!(smooth(0.0), 0.0);
    assert_eq!(spring(0.0), 0.0);
    assert!((smooth(0.25) - 0.15625).abs() < 1e-12);
    assert!((spring(0.25) - 1.039772070942897).abs() < 1e-12);
    assert_eq!(smooth(0.5), 0.5);
    assert!((spring(0.5) - 1.0466234331136903).abs() < 1e-12);
    assert!((smooth(0.75) - 0.84375).abs() < 1e-12);
    assert!((spring(0.75) - 0.9943112442060362).abs() < 1e-12);
    assert_eq!(smooth(1.0), 1.0);
    assert_eq!(spring(1.0), 1.0);
    assert_eq!(smooth(1.5), 1.0);
    assert_eq!(spring(1.5), 1.0);
    assert!(smooth(f64::NAN).is_nan());
    assert!(spring(f64::NAN).is_nan());
}

#[test]
fn skins_and_moods_match_probe() {
    assert_eq!(
        ORB_SKINS,
        ["obsidian-mist", "liquid-aurora", "acoustic-rings", "constellation"]
    );
    assert_eq!(
        MOODS,
        [
            "idle", "listening", "speaking", "thinking", "dictate", "tier4", "muted", "error"
        ]
    );
    for mood in MOODS {
        assert!(mood_is_valid(mood));
    }
    assert!(!mood_is_valid(""));
    assert!(!mood_is_valid("IDLE"));
}

#[test]
fn palettes_and_gestures_match_probe() {
    // Index: 0 dark, 1 light; mood index follows MOODS order.
    assert_eq!(PALETTES[0][0], [[232, 236, 244], [74, 86, 128], [180, 194, 228]], "dark idle");
    assert_eq!(PALETTES[0][7], [[242, 108, 114], [166, 46, 62], [235, 88, 98]], "dark error");
    assert_eq!(PALETTES[1][1], [[196, 134, 28], [188, 86, 56], [212, 144, 44]], "light listening");
    assert_eq!(
        GESTURES,
        [
            [61, 214, 140],
            [241, 106, 106],
            [110, 232, 246],
            [248, 196, 86],
            [132, 226, 255],
            [168, 158, 255],
        ]
    );
}

#[test]
fn resolve_mood_matches_probe() {
    let voice = |v: f64| v;
    let mic = |m: f64| m;
    let cases: &[(&str, Option<MoodInput>, bool, f64, f64, &str)] = &[
        ("none-false", None, false, 0.0, 0.0, "idle"),
        ("none-true", None, true, 0.2, 0.2, "speaking"),
        ("empty", Some(MoodInput::default()), false, 0.0, 0.0, "idle"),
        (
            "explicit-idle",
            Some(MoodInput { mood: Some("idle".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "idle",
        ),
        (
            "explicit-error",
            Some(MoodInput { mood: Some("error".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "error",
        ),
        (
            "explicit-tier4",
            Some(MoodInput { mood: Some("tier4".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "tier4",
        ),
        (
            "explicit-bogus",
            Some(MoodInput { mood: Some("bogus".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "idle",
        ),
        (
            "explicit-empty",
            Some(MoodInput { mood: Some(String::new()), ..MoodInput::default() }),
            false, 0.0, 0.0, "idle",
        ),
        (
            "explicit-case",
            Some(MoodInput { mood: Some("IDLE".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "idle",
        ),
        (
            "explicit-beats-all",
            Some(MoodInput {
                mood: Some("dictate".to_string()),
                phase: Some("error".to_string()),
                muted: true,
                working: true,
                model_speaking: true,
                user_speaking: true,
                ..MoodInput::default()
            }),
            true, 0.9, 0.9, "dictate",
        ),
        (
            "bogus-falls-through",
            Some(MoodInput {
                mood: Some("bogus".to_string()),
                phase: Some("error".to_string()),
                ..MoodInput::default()
            }),
            false, 0.0, 0.0, "error",
        ),
        (
            "phase-error",
            Some(MoodInput { phase: Some("error".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "error",
        ),
        (
            "phase-error-live",
            Some(MoodInput { phase: Some("error".to_string()), ..MoodInput::default() }),
            true, 0.9, 0.9, "error",
        ),
        (
            "phase-error-caps",
            Some(MoodInput { phase: Some("ERROR".to_string()), ..MoodInput::default() }),
            false, 0.0, 0.0, "idle",
        ),
        (
            "muted",
            Some(MoodInput { muted: true, ..MoodInput::default() }),
            false, 0.0, 0.0, "muted",
        ),
        (
            "muted-beats-working-voice-mic",
            Some(MoodInput {
                muted: true, working: true, model_speaking: true, user_speaking: true,
                ..MoodInput::default()
            }),
            true, 0.9, 0.9, "muted",
        ),
        (
            "working",
            Some(MoodInput { working: true, ..MoodInput::default() }),
            false, 0.0, 0.0, "thinking",
        ),
        (
            "working-beats-voice-mic",
            Some(MoodInput { working: true, ..MoodInput::default() }),
            true, 0.9, 0.9, "thinking",
        ),
        (
            "model-speaking",
            Some(MoodInput { model_speaking: true, ..MoodInput::default() }),
            false, 0.0, 0.0, "speaking",
        ),
        (
            "user-speaking",
            Some(MoodInput { user_speaking: true, ..MoodInput::default() }),
            false, 0.0, 0.0, "listening",
        ),
        (
            "model-beats-user",
            Some(MoodInput { model_speaking: true, user_speaking: true, ..MoodInput::default() }),
            false, 0.0, 0.0, "speaking",
        ),
        ("voice-edge-0.12", Some(MoodInput::default()), true, voice(0.12), 0.0, "idle"),
        ("voice-over-0.12", Some(MoodInput::default()), true, voice(0.120001), 0.0, "speaking"),
        ("voice-livefalse", Some(MoodInput::default()), false, 0.9, 0.0, "idle"),
        ("mic-edge-0.14", Some(MoodInput::default()), true, 0.0, mic(0.14), "idle"),
        ("mic-over-0.14", Some(MoodInput::default()), true, 0.0, mic(0.140001), "listening"),
        ("mic-livefalse", Some(MoodInput::default()), false, 0.0, 0.9, "idle"),
        ("voice-beats-mic", Some(MoodInput::default()), true, 0.9, 0.9, "speaking"),
        ("voice-under-mic-over", Some(MoodInput::default()), true, 0.12, 0.9, "listening"),
        (
            "idle-default",
            Some(MoodInput { phase: Some("live".to_string()), ..MoodInput::default() }),
            true, 0.0, 0.0, "idle",
        ),
    ];
    for (label, input, live, voice_level, mic_level, want) in cases {
        assert_eq!(resolve_mood(input.as_ref(), *live, *voice_level, *mic_level), *want, "{label}");
    }
}
