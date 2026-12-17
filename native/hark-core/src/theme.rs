//! Orb theme: tool-symbol matching, palettes/skins, colour maths.
//!
//! Ported from `src/engine/02a_orb_theme.js:62-207`. JS semantics are kept
//! verbatim except for the browser-only branches with no Rust analogue: the
//! `document.documentElement.dataset.theme` check in `harkIsLightTheme`
//! (`:147`) and the canvas drawing in `harkStrokeCircle` (`:173-196`) stay
//! behind in the JS shell.

use fancy_regex::Regex;
use std::sync::OnceLock;

/// Theme-relevant fields of an orb state snapshot (`theme`/`light`/`color`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeInput {
    /// Theme id (`s.theme`); compared exactly, so `LIGHT` is not light.
    pub theme: Option<String>,
    /// Explicit light flag (`s.light`); `true` wins, `false` also short-circuits.
    pub light: Option<bool>,
    /// Accent colour (`s.color`); parsed by [`parse_rgb`] for the luminance test.
    pub color: Option<String>,
}

/// One RGB colour (`[r, g, b]` in JS), channels unclamped after parsing.
pub type Rgb = [i64; 3];
/// One palette entry: front face, back depth and glow colours.
pub type Palette = [Rgb; 3];

/// Orb skin ids (`GL_ORB_SKINS`).
pub const ORB_SKINS: [&str; 4] = [
    "obsidian-mist",
    "liquid-aurora",
    "acoustic-rings",
    "constellation",
];

/// Mood ids accepted as explicit orb moods (`GL_ORB_PALETTES` keys).
pub const MOODS: [&str; 8] = [
    "idle",
    "listening",
    "speaking",
    "thinking",
    "dictate",
    "tier4",
    "muted",
    "error",
];

/// Mood ids in palette order `[front, back, glow]` per theme and mood.
pub const PALETTES: [[Palette; 8]; 2] = [
    // dark: idle, listening, speaking, thinking, dictate, tier4, muted, error
    [
        [[232, 236, 244], [74, 86, 128], [180, 194, 228]],
        [[246, 206, 128], [224, 126, 98], [244, 184, 108]],
        [[106, 232, 182], [124, 224, 244], [92, 228, 198]],
        [[148, 152, 250], [52, 92, 212], [114, 132, 246]],
        [[94, 236, 212], [34, 148, 144], [78, 228, 206]],
        [[248, 196, 86], [186, 118, 36], [245, 178, 64]],
        [[212, 172, 98], [110, 96, 76], [188, 150, 86]],
        [[242, 108, 114], [166, 46, 62], [235, 88, 98]],
    ],
    // light
    [
        [[26, 29, 36], [112, 124, 146], [72, 84, 110]],
        [[196, 134, 28], [188, 86, 56], [212, 144, 44]],
        [[18, 152, 108], [26, 148, 178], [24, 164, 128]],
        [[88, 82, 204], [36, 68, 178], [76, 86, 214]],
        [[14, 148, 132], [22, 108, 112], [22, 156, 142]],
        [[194, 124, 18], [146, 84, 18], [202, 132, 24]],
        [[148, 114, 52], [102, 92, 78], [142, 110, 56]],
        [[204, 48, 58], [142, 28, 42], [208, 56, 66]],
    ],
];

/// Gesture accent colours (`GL_GESTURE_*`): emerald, crimson, scan, amber, look, think.
pub const GESTURES: [Rgb; 6] = [
    [61, 214, 140],
    [241, 106, 106],
    [110, 232, 246],
    [248, 196, 86],
    [132, 226, 255],
    [168, 158, 255],
];

fn tool_symbol_rules() -> &'static [(&'static str, Regex)] {
    static RULES: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    RULES.get_or_init(|| {
        tool_rules()
            .iter()
            .map(|&(kind, pattern)| {
                (
                    kind,
                    Regex::new(pattern)
                        .expect("tool-symbol pattern is a verbatim JS port and must compile"),
                )
            })
            .collect()
    })
}

fn rgb_prefix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)")
            .expect("rgb-prefix pattern is a verbatim JS port and must compile")
    })
}

fn tool_rules() -> &'static [(&'static str, &'static str)] {
    &[
        ("mcp", r"mcp|connection|plugin"),
        ("calendar", r"calendar|reminder"),
        ("clock", r"alarm|cron|schedule|timer"),
        ("phone", r"mobile|phone"),
        ("home", r"^ha_|home"),
        ("board", r"kanban"),
        ("todo", r"todo|task_list"),
        ("agent", r"delegate|subagent|agent|mission"),
        ("skill", r"skill|catalog|evolve"),
        ("memory", r"memory|recall|session_search"),
        ("question", r"clarify"),
        (
            "message",
            r"message|discord|^yb_|slack|telegram|whatsapp|email|comment|send_",
        ),
        ("folder", r"drive|feishu_doc|folder"),
        ("video", r"video"),
        ("eye", r"vision|(^|_)look($|_)|point_ask"),
        ("image", r"image"),
        ("audio", r"speech|tts|audio|transcri|dictate"),
        ("pointer", r"computer_use|gui_tour|(^|_)act($|_)"),
        ("browser", r"browser"),
        ("web", r"web|fetch|http"),
        ("search", r"search|grep|find"),
        ("terminal", r"terminal|shell|bash|process"),
        ("code", r"execute_code|python|code"),
        ("screen", r"desktop|window|pane|preview|theme|tip|screen"),
        ("edit", r"patch|edit|write"),
        ("file", r"file|(^|_)read"),
    ]
}

/// Tool name -> orb symbol kind (`harkSymbolFor`): first rule whose pattern
/// tests true on the lowercased name wins; no match is `"tool"`.
pub fn symbol_for(name: &str) -> &'static str {
    let lowered = name.to_lowercase();
    for &(kind, ref pattern) in tool_symbol_rules() {
        if pattern.is_match(&lowered).unwrap_or(false) {
            return kind;
        }
    }
    "tool"
}

/// True when `mood` is an explicit palette mood (`GL_ORB_PALETTES.dark[key]`).
pub fn mood_is_valid(mood: &str) -> bool {
    MOODS.contains(&mood)
}

fn hex_channel(pair: &str) -> i64 {
    i64::from_str_radix(pair, 16).unwrap_or(0)
}

/// Parses `#rgb`/`#rrggbb` or `rgb(r,g,b)` (alpha ignored) to channels
/// (`harkParseRgb`); anything else is `None`. JS `str || ''` makes missing
/// input an empty string, so `None` and `""` both parse to `None`.
pub fn parse_rgb(input: Option<&str>) -> Option<Rgb> {
    let s = input.unwrap_or("").trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let d = |i: usize| hex.as_bytes()[i] as char;
            let dup = |i: usize| i64::from_str_radix(&d(i).to_string().repeat(2), 16).unwrap_or(0);
            return Some([dup(0), dup(1), dup(2)]);
        }
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some([
                hex_channel(&hex[0..2]),
                hex_channel(&hex[2..4]),
                hex_channel(&hex[4..6]),
            ]);
        }
        return None;
    }
    let re = rgb_prefix();
    let caps = re.captures(s).ok()??;
    let channel = |i: usize| caps.get(i).and_then(|m| m.as_str().parse::<i64>().ok());
    Some([channel(1)?, channel(2)?, channel(3)?])
}

/// Whether the theme counts as light (`harkIsLightTheme`): explicit light
/// flag wins, then explicit dark, then a dark accent colour — note the
/// luminance comparison is inverted, so mid-grey counts as dark-theme.
pub fn is_light_theme(input: &Option<ThemeInput>) -> bool {
    let Some(s) = input else {
        return false;
    };
    if s.theme.as_deref() == Some("light") || s.light == Some(true) {
        return true;
    }
    if s.theme.as_deref() == Some("dark") || s.light == Some(false) {
        return false;
    }
    if let Some(parsed) = parse_rgb(s.color.as_deref()) {
        let lum = (0.2126 * parsed[0] as f64 + 0.7152 * parsed[1] as f64 + 0.0722 * parsed[2] as f64) / 255.0;
        return lum < 0.22;
    }
    false
}

fn clamp_round(value: f64) -> String {
    clamp_value(js_round_f64(value)).to_string()
}

fn js_round_f64(value: f64) -> f64 {
    // JS Math.round: half rounds toward +Infinity; NaN and ±Infinity pass through.
    if value.is_nan() || value.is_infinite() {
        return value;
    }
    let floored = value.floor();
    if value - floored >= 0.5 {
        floored + 1.0
    } else {
        floored
    }
}

fn clamp_value(rounded: f64) -> f64 {
    // JS Math.max(0, Math.min(255, x)): any NaN makes the result NaN.
    if rounded.is_nan() {
        return f64::NAN;
    }
    if rounded < 0.0 {
        0.0
    } else if rounded > 255.0 {
        255.0
    } else {
        rounded
    }
}

fn js_round(value: f64) -> i64 {
    let rounded = js_round_f64(value);
    if rounded.is_nan() {
        return 0;
    }
    rounded as i64
}

/// Formats channels as `rgb(r,g,b)` or `rgba(r,g,b,a)` (`harkRgb`), rounding
/// and clamping each channel exactly like the JS `max(0, min(255, round))`.
pub fn rgb_string(color: [f64; 3], alpha: Option<f64>) -> String {
    let channels = [
        clamp_round(color[0]),
        clamp_round(color[1]),
        clamp_round(color[2]),
    ];
    match alpha {
        None => format!("rgb({},{},{})", channels[0], channels[1], channels[2]),
        Some(a) => format!(
            "rgba({},{},{},{})",
            channels[0],
            channels[1],
            channels[2],
            format_alpha(a)
        ),
    }
}

fn format_alpha(a: f64) -> String {
    if a.is_nan() {
        return "NaN".to_string();
    }
    if a.fract() == 0.0 && a.abs() < 1e15 {
        format!("{}", a as i64)
    } else {
        let mut text = format!("{a}");
        if text.contains('e') || text.contains('E') {
            text = format!("{:?}", a);
        }
        text
    }
}

/// Mixes `back` toward `front` by clamped `f` (`harkMixRgb`), returning an
/// `rgb(...)` string with `Math.round` per channel.
pub fn mix_rgb(back: Rgb, front: Rgb, f: f64) -> String {
    let k = if f <= 0.0 {
        0.0
    } else if f >= 1.0 {
        1.0
    } else {
        f
    };
    let mix = |b: i64, front: i64| -> i64 {
        let value = b as f64 + (front as f64 - b as f64) * k;
        js_round(value)
    };
    format!(
        "rgb({},{},{})",
        mix(back[0], front[0]),
        mix(back[1], front[1]),
        mix(back[2], front[2])
    )
}

/// Smoothstep easing (`harkSmooth`): clamped outside 0..1, NaN propagates.
pub fn smooth(x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        x * x * (3.0 - 2.0 * x)
    }
}

/// Damped spring easing (`harkSpring`): overshoots past 1 mid-flight,
/// clamped outside 0..1, NaN propagates.
pub fn spring(x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        1.0 - (-6.0 * x).exp() * (7.0 * x).cos()
    }
}

/// Orb snapshot fields the mood resolution reads (`resolveMood` input `s`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoodInput {
    /// Explicit mood override (`s.mood`); only palette moods count.
    pub mood: Option<String>,
    /// Call phase (`s.phase`); only `"error"` is special here.
    pub phase: Option<String>,
    /// Whether the user is muted (`s.muted`).
    pub muted: bool,
    /// Whether tools are working (`s.working`).
    pub working: bool,
    /// Whether the model is speaking (`s.modelSpeaking`).
    pub model_speaking: bool,
    /// Whether the user is speaking (`s.userSpeaking`).
    pub user_speaking: bool,
}

/// Picks the orb mood (`resolveMood`): a valid explicit mood wins, then
/// phase error, muted, working, speaking, listening, else idle. The live
/// voice/mic levels only count while `live`, with strict `>` thresholds.
pub fn resolve_mood(input: Option<&MoodInput>, live: bool, voice: f64, mic: f64) -> &'static str {
    if let Some(s) = input {
        if let Some(explicit) = s.mood.as_deref() {
            if !explicit.is_empty() && mood_is_valid(explicit) {
                return match explicit {
                    "idle" => "idle",
                    "listening" => "listening",
                    "speaking" => "speaking",
                    "thinking" => "thinking",
                    "dictate" => "dictate",
                    "tier4" => "tier4",
                    "muted" => "muted",
                    "error" => "error",
                    _ => "idle",
                };
            }
        }
        if s.phase.as_deref() == Some("error") {
            return "error";
        }
        if s.muted {
            return "muted";
        }
        if s.working {
            return "thinking";
        }
        if s.model_speaking || (live && voice > 0.12) {
            return "speaking";
        }
        if s.user_speaking || (live && mic > 0.14) {
            return "listening";
        }
        return "idle";
    }
    if live && voice > 0.12 {
        return "speaking";
    }
    if live && mic > 0.14 {
        return "listening";
    }
    "idle"
}
