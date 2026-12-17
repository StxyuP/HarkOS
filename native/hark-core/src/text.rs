//! Text guards: clip/squash/plain for speech, write-error mapping, phase label.
//!
//! Ported from the JS engine (`src/engine/01_utils.js:178-185, 286-307` and
//! `src/engine/02a_orb_theme.js:247-275`) with patterns kept verbatim via
//! `fancy-regex`. JS quirks are preserved: `length`/`slice` count UTF-16 code
//! units, `String(text || '')` treats empty as missing, and `String(error)`
//! fallbacks are modelled by [`WriteErrorInput`].

use fancy_regex::Regex;
use std::sync::OnceLock;

/// One write failure as the caller observed it, before JS stringification.
/// The JS glue resolves truthiness (`error.message || error.detail`, then
/// `String(error)`) into a single resolved message before crossing the seam;
/// `Text` carries that resolved string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteErrorInput<'a> {
    /// `error.message` (first truthy field wins, like JS `||`).
    Message(&'a str),
    /// `error.detail` only.
    Detail(&'a str),
    /// Both `error.message` and `error.detail` present.
    Both {
        /// `error.message`.
        message: &'a str,
        /// `error.detail`.
        detail: &'a str,
    },
    /// An object whose message is empty: JS falls through to `String(error)`.
    EmptyMessage,
    /// A null error value.
    Null,
    /// An undefined error value.
    Undefined,
    /// A bare string thrown as the error.
    Text(&'a str),
}

/// Live call snapshot fields the phase label reads (JS `call` object).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallSnapshot<'a> {
    /// Call phase (`connecting`/`live`/`ending`/…); empty means absent.
    pub phase: &'a str,
    /// Microphone muted.
    pub muted: bool,
    /// Mute is a pause (has a resume deadline).
    pub paused: bool,
    /// The model is currently speaking.
    pub model_speaking: bool,
    /// An edit is waiting for approval.
    pub edit_approval: bool,
    /// Who is speaking right now (the user).
    pub user_speaking: bool,
    /// Agent display name for the approval label; empty means JS default.
    pub agent_name: Option<&'a str>,
}

fn not_found() -> &'static Regex {
    // JS /404|not found/i.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)404|not found")
            .expect("not-found pattern is a verbatim JS port and must compile")
    })
}

fn ws_run() -> &'static Regex {
    // JS /\s+/g.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").expect("ws pattern is a verbatim JS port and must compile"))
}

fn code_fence() -> &'static Regex {
    // JS /```[\s\S]*?```/g (non-greedy to the closing fence).
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"```[\s\S]*?```").expect("code-fence pattern is a verbatim JS port and must compile")
    })
}

fn inline_code() -> &'static Regex {
    // JS /`([^`]+)`/g.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"`([^`]+)`").expect("inline-code pattern is a verbatim JS port and must compile")
    })
}

fn md_image() -> &'static Regex {
    // JS /!\[[^\]]*\]\([^)]*\)/g.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"!\[[^\]]*\]\([^)]*\)").expect("image pattern is a verbatim JS port and must compile")
    })
}

fn md_link() -> &'static Regex {
    // JS /\[([^\]]+)\]\([^)]*\)/g.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[([^\]]+)\]\([^)]*\)").expect("link pattern is a verbatim JS port and must compile")
    })
}

fn md_header() -> &'static Regex {
    // JS /^#{1,6}\s+/gm.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^#{1,6}\s+").expect("header pattern is a verbatim JS port and must compile")
    })
}

fn md_emphasis() -> &'static Regex {
    // JS /[*_~]{1,3}([^*_~]+)[*_~]{1,3}/g.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"[*_~]{1,3}([^*_~]+)[*_~]{1,3}")
            .expect("emphasis pattern is a verbatim JS port and must compile")
    })
}

fn md_list() -> &'static Regex {
    // JS /^\s*[-*+]\s+/gm.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*[-*+]\s+").expect("list pattern is a verbatim JS port and must compile")
    })
}

/// Replaces every match of `re` in `text` using `make` for the replacement
/// (JS `String.replace` runs the callback per match; closure returns text).
fn replace_all_with<F: FnMut(&fancy_regex::Match<'_>) -> String>(
    re: &Regex,
    text: &str,
    mut make: F,
) -> String {
    // Collect first: JS replaces on the original string, indices stay valid.
    let mut spans: Vec<(usize, usize, String)> = Vec::new();
    let mut start = 0usize;
    while start <= text.len() {
        match re.find_from_pos(text, start) {
            Ok(Some(m)) => {
                let repl = make(&m);
                let next = if m.end() == m.start() {
                    // Empty match: advance one char so the loop terminates.
                    m.end() + text[m.end()..].chars().next().map_or(0, char::len_utf8)
                } else {
                    m.end()
                };
                spans.push((m.start(), m.end(), repl));
                if next > text.len() {
                    break;
                }
                start = next;
            }
            Ok(None) => break,
            Err(_) => broken_text(re, text),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for (s, e, repl) in spans {
        out.push_str(&text[last..s]);
        out.push_str(&repl);
        last = e;
    }
    out.push_str(&text[last..]);
    out
}

fn broken_text(re: &Regex, text: &str) -> ! {
    // fancy-regex errors only on backtracking blowup; JS never throws here,
    // so surface it instead of silently returning mangled text.
    let _ = re;
    panic!("regex search failed on pattern input of {} chars", text.len());
}

/// Returns the text cut to `limit` UTF-16 units, else cut + ` …` (JS `harkClip`).
pub fn clip(text: Option<&str>, limit: i64) -> String {
    // JS: String(text == null ? '' : text); length and slice are UTF-16 units.
    let s: Vec<u16> = text.unwrap_or("").encode_utf16().collect();
    if (s.len() as i64) <= limit {
        return text.unwrap_or("").to_string();
    }
    // JS slice(0, limit): negative counts from the end; beyond length clamps.
    let end: i64 = if limit < 0 {
        (s.len() as i64 + limit).max(0)
    } else {
        limit.min(s.len() as i64)
    };
    let head: String = String::from_utf16_lossy(&s[..end as usize]);
    format!("{head} …")
}

/// Same cut as [`clip`], but returns raw UTF-16 units so a lone surrogate at the
/// cut stays a lone surrogate on the JS side (Rust `String` cannot hold one).
pub fn clip_units(text: Option<&str>, limit: i64) -> Vec<u16> {
    let s: Vec<u16> = text.unwrap_or("").encode_utf16().collect();
    if (s.len() as i64) <= limit {
        return s;
    }
    let end: i64 = if limit < 0 {
        (s.len() as i64 + limit).max(0)
    } else {
        limit.min(s.len() as i64)
    };
    let mut out: Vec<u16> = s[..end as usize].to_vec();
    out.extend(" …".encode_utf16());
    out
}

/// Collapse every whitespace run to one space and trim (JS `harkSquash`).
pub fn squash(text: Option<&str>) -> String {
    // JS: String(text == null ? '' : text).replace(/\s+/g, ' ').trim().
    let s = text.unwrap_or("");
    replace_all_with(ws_run(), s, |_| " ".to_string()).trim().to_string()
}

/// Strip markdown so a tool reply reads as plain facts (JS `harkPlain`).
pub fn plain(text: &str) -> String {
    // JS: String(text || '') — any falsy text (including "") becomes "".
    let s = text;
    let s = replace_all_with(code_fence(), s, |_| " [code omitted] ".to_string());
    let s = replace_all_with(inline_code(), &s, |m| {
        s[m.start() + 1..m.end() - 1].to_string()
    });
    let s = replace_all_with(md_image(), &s, |_| String::new());
    let s = replace_all_with(md_link(), &s, |m| {
        let inner = m.as_str();
        // Capture group 1: between '[' and ']'.
        let open = inner.find('[').unwrap_or(0);
        let close = inner.find(']').unwrap_or(inner.len());
        inner[open + 1..close].to_string()
    });
    let s = replace_all_with(md_header(), &s, |_| String::new());
    let s = replace_all_with(md_emphasis(), &s, |m| {
        // Keep group 1: strip the 1-3 marker chars on each side.
        let inner = m.as_str();
        let lead = inner.chars().take_while(|c| "*_~".contains(*c)).count();
        let trail = inner.chars().rev().take_while(|c| "*_~".contains(*c)).count();
        inner[lead..inner.len() - trail].to_string()
    });
    let s = replace_all_with(md_list(), &s, |_| "• ".to_string());
    squash(Some(&s))
}

/// Message for a failed write, steering 404s to a gateway restart (JS `harkWriteError`).
pub fn write_error(error: &WriteErrorInput<'_>) -> String {
    // JS: (error && (error.message || error.detail)) || String(error).
    let message: String = match error {
        WriteErrorInput::Message(m) => {
            // An empty message only reaches here when JS already resolved a
            // truthy field: keep it as-is (the glue maps {} to EmptyMessage).
            m.to_string()
        }
        WriteErrorInput::Detail(d) => d.to_string(),
        WriteErrorInput::Both { message, detail } => {
            if message.is_empty() {
                detail.to_string()
            } else {
                message.to_string()
            }
        }
        WriteErrorInput::EmptyMessage => "[object Object]".to_string(),
        WriteErrorInput::Null => "null".to_string(),
        WriteErrorInput::Undefined => "undefined".to_string(),
        WriteErrorInput::Text(t) => t.to_string(),
    };
    if not_found().is_match(&message).unwrap_or(false) {
        "The gateway is running an older hark. Restart the gateway, then try again.".to_string()
    } else {
        message
    }
}

/// One-word status for a call snapshot (JS `harkPhaseLabel`).
pub fn phase_label(call: Option<&CallSnapshot<'_>>) -> String {
    // JS: no call -> Ready; phases map verbatim, live priority muted>speaking>approval.
    let Some(c) = call else {
        return "Ready".to_string();
    };
    match c.phase {
        "connecting" => "Connecting…".to_string(),
        "reconnecting" => "Reconnecting…".to_string(),
        "error" => "Call failed".to_string(),
        "ending" => "Ending…".to_string(),
        "live" => {
            if c.muted {
                if c.paused {
                    "Paused".to_string()
                } else {
                    "Muted".to_string()
                }
            } else if c.model_speaking {
                "Speaking".to_string()
            } else if c.edit_approval {
                let name = c.agent_name.filter(|n| !n.is_empty()).unwrap_or("Hark");
                format!("{name} needs you")
            } else if c.user_speaking {
                "Hearing you".to_string()
            } else {
                "Listening".to_string()
            }
        }
        _ => "Ready".to_string(),
    }
}
