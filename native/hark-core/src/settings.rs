//! Settings screen model: one description built from /status alone.
//!
//! Ported from `src/engine/01_utils.js:143-176` (`harkSettingsModel`) with JS
//! semantics preserved: missing sections fall back to empty, toggles default
//! on unless exactly `false`, `screen_look` is on only when exactly `true`,
//! depth is `Number(x) || 8`, and the line falls back to the restart copy
//! when memory is absent. The fixed field list follows
//! `src/engine/01_utils.js:187-284` (`harkSettingsSections`), where
//! `screen_look` is an ordinary toggle defaulting on.

use serde_json::Value;
use std::collections::BTreeMap;

/// Memory block of a /status payload (`status.memory`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryInfo {
    /// Chosen provider id (`memory.choice`).
    pub choice: Option<String>,
    /// Provider actually in use (`memory.effective`).
    pub effective: Option<String>,
    /// Provider ids on offer (`memory.options`).
    pub options: Vec<String>,
    /// Memory project (`memory.project`); empty means absent like JS `''`.
    pub project: Option<String>,
    /// Whether the provider allows writes (`memory.writable`).
    pub writable: bool,
}

/// Settings bag of a /status payload (`status.settings`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsInfo {
    /// Active persona id (`settings.persona`).
    pub persona: Option<String>,
    /// Named custom personas (`settings.custom_personas`).
    pub custom_personas: Vec<(String, String)>,
    /// Fallback memory project (`settings.memory_project`).
    pub memory_project: Option<String>,
    /// Tool sound toggle (`settings.tool_earcon`).
    pub tool_earcon: Option<bool>,
    /// Tool queue toggle (`settings.tool_queue`).
    pub tool_queue: Option<bool>,
    /// Queue depth before sanitising (`settings.tool_queue_depth`, any JSON).
    pub tool_queue_depth: Option<Value>,
    /// Call journal toggle (`settings.call_journal`).
    pub call_journal: Option<bool>,
    /// Journal project (`settings.journal_project`).
    pub journal_project: Option<String>,
    /// File read/search toggle (`settings.file_tools`).
    pub file_tools: Option<bool>,
    /// Propose-edits toggle (`settings.file_edits`).
    pub file_edits: Option<bool>,
    /// Screen look toggle (`settings.screen_look`).
    pub screen_look: Option<bool>,
    /// Adaptive endpointing toggle (`settings.adaptive_endpointing`).
    pub adaptive_endpointing: Option<bool>,
    /// Orb skin id (`settings.orb_skin`).
    pub orb_skin: Option<String>,
    /// Quick-facts grounding toggle (`settings.google_search`).
    pub google_search: Option<bool>,
    /// Turn-taking preset (`settings.turn_detection`).
    pub turn_detection: Option<String>,
    /// Approval handling (`settings.approval_mode`).
    pub approval_mode: Option<String>,
    /// MCP servers toggle (`settings.mcp_tools`).
    pub mcp_tools: Option<bool>,
    /// iPhone tools toggle (`settings.phone_tools`).
    pub phone_tools: Option<bool>,
    /// Desktop tools toggle (`settings.desktop_tools`).
    pub desktop_tools: Option<bool>,
    /// System checks toggle (`settings.system_checks`).
    pub system_checks: Option<bool>,
    /// Read-only shell toggle (`settings.readonly_shell`).
    pub readonly_shell: Option<bool>,
    /// Safety reviewer model (`settings.readonly_reviewer_model`).
    pub readonly_reviewer_model: Option<String>,
    /// Share open chat toggle (`settings.share_chat_context`).
    pub share_chat_context: Option<bool>,
    /// Project folder (`settings.project_root`).
    pub project_root: Option<String>,
    /// Browser control toggle (`settings.browser_tools`).
    pub browser_tools: Option<bool>,
    /// Voice approval toggle (`settings.voice_approval`).
    pub voice_approval: Option<bool>,
    /// Dictate voice toggle (`settings.dictate_voice`).
    pub dictate_voice: Option<bool>,
    /// Memory provider id (`settings.memory_provider`).
    pub memory_provider: Option<String>,
    /// Journal window before sanitising (`settings.journal_window_minutes`, any JSON).
    pub journal_window_minutes: Option<Value>,
    /// Deep Think voice toggle (`settings.deep_think_voice`).
    pub deep_think_voice: Option<bool>,
    /// Visual widgets preset (`settings.visual_widgets_mode`).
    pub visual_widgets_mode: Option<String>,
}

/// One /status payload as the settings model reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusInfo {
    /// Backend answered okay (`status.ok`).
    pub ok: bool,
    /// Settings bag; missing reads as `{}` like JS.
    pub settings: SettingsInfo,
    /// Memory block; `None` is an older backend (JS absent/null).
    pub memory: Option<MemoryInfo>,
}

/// Memory view carried by the settings model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryModel {
    /// Chosen provider id, or empty when absent (JS `(memory && memory.choice) || ''`).
    pub choice: String,
    /// Effective provider id, or empty when absent.
    pub effective: String,
    /// Provider options, empty when absent.
    pub options: Vec<String>,
    /// Project: memory's own, else settings', else empty.
    pub project: String,
    /// True only when memory exists and is writable.
    pub writable: bool,
}

/// The settings model both shells render from (JS `harkSettingsModel` result).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsModel {
    /// True when the backend carries a memory block.
    pub ready: bool,
    /// True when the backend answered but predates the memory block.
    pub stale: bool,
    /// Memory view (defaults when the backend has none).
    pub memory: MemoryModel,
    /// Active persona id, empty when unset.
    pub persona: String,
    /// Custom personas by name.
    pub custom: BTreeMap<String, String>,
    /// Custom persona names in insertion order (JS `Object.keys`).
    pub names: Vec<String>,
    /// Tool-start sound; on unless exactly false.
    pub tool_earcon: bool,
    /// Tool queue; on unless exactly false.
    pub tool_queue: bool,
    /// Queue depth; `Number(x) || 8` per JS.
    pub tool_queue_depth: i64,
    /// Call journal; on unless exactly false.
    pub call_journal: bool,
    /// Journal project; `hark` when unset/empty.
    pub journal_project: String,
    /// File tools; on unless exactly false.
    pub file_tools: bool,
    /// File edits; on unless exactly false.
    pub file_edits: bool,
    /// Screen look; on only when exactly true.
    pub screen_look: bool,
    /// Adaptive endpointing; on unless exactly false.
    pub adaptive_endpointing: bool,
    /// Orb skin id; `obsidian-mist` when unset/empty.
    pub orb_skin: String,
    /// Human settings line (restart copy without memory).
    pub line: String,
}

fn toggle(v: Option<bool>) -> bool {
    // JS `value !== false`: only an explicit false turns a toggle off.
    v != Some(false)
}

fn js_number(v: Option<&Value>) -> f64 {
    // JS Number(x): numbers pass, numeric strings parse, the rest is NaN.
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => f64::NAN,
    }
}

/// Builds the settings model from one /status payload (JS `harkSettingsModel`).
pub fn settings_model(status: &StatusInfo) -> SettingsModel {
    let s = &status.settings;
    let memory = status.memory.as_ref();
    let custom: BTreeMap<String, String> = s.custom_personas.iter().cloned().collect();
    let names: Vec<String> = s.custom_personas.iter().map(|(k, _)| k.clone()).collect();
    let persona = s.persona.clone().unwrap_or_default();
    let depth_num = js_number(s.tool_queue_depth.as_ref());
    let memory_model = MemoryModel {
        choice: memory
            .and_then(|m| m.choice.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_default(),
        effective: memory
            .and_then(|m| m.effective.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_default(),
        options: memory.map(|m| m.options.clone()).unwrap_or_default(),
        project: memory
            .and_then(|m| m.project.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| s.memory_project.clone().filter(|v| !v.is_empty()))
            .unwrap_or_default(),
        writable: memory.is_some_and(|m| m.writable),
    };
    let line = match memory {
        Some(mem) => {
            let who = if persona.is_empty() { "—" } else { persona.as_str() };
            let eff = mem.effective.as_deref().filter(|v| !v.is_empty()).unwrap_or("");
            let proj = mem.project.as_deref().filter(|v| !v.is_empty()).unwrap_or("");
            if proj.is_empty() {
                format!("Settings · persona {who} · memory {eff}")
            } else {
                format!("Settings · persona {who} · memory {eff} ({proj})")
            }
        }
        None => "Settings · restart the gateway to load this screen".to_string(),
    };
    SettingsModel {
        ready: memory.is_some(),
        // JS: Boolean(status && status.ok && !memory) — stale needs ok true
        // with no memory; a missing status object is never stale.
        stale: status.ok && memory.is_none(),
        memory: memory_model,
        persona,
        custom,
        names,
        tool_earcon: toggle(s.tool_earcon),
        tool_queue: toggle(s.tool_queue),
        // JS `Number(x) || 8`: NaN and 0 fall back to 8.
        tool_queue_depth: if depth_num.is_nan() || depth_num == 0.0 {
            8
        } else {
            depth_num as i64
        },
        call_journal: toggle(s.call_journal),
        journal_project: s
            .journal_project
            .clone()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "hark".to_string()),
        file_tools: toggle(s.file_tools),
        file_edits: toggle(s.file_edits),
        screen_look: s.screen_look == Some(true),
        adaptive_endpointing: toggle(s.adaptive_endpointing),
        orb_skin: s
            .orb_skin
            .clone()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "obsidian-mist".to_string()),
        line,
    }
}

/// Fixed section ids in render order (JS `harkSettingsSections`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionId {
    /// Voice and pace section.
    Voice,
    /// Access section.
    Access,
    /// Project folder section.
    Project,
    /// Memory and journal section.
    Memory,
    /// Flow section.
    Flow,
}

/// Field control kind (JS `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// On/off toggle.
    Toggle,
    /// Free-text input.
    Text,
    /// Single-choice dropdown.
    Select,
    /// Numeric input with bounds.
    Number,
}

/// Typed field value (JS `value`); numbers stay integral like `Number(x) || fallback`.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    /// Toggle state.
    Bool(bool),
    /// Text/select value.
    Text(String),
    /// Number value after the JS fallback.
    Number(i64),
}

/// One settings field (JS field object).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsField {
    /// Writable settings key.
    pub key: String,
    /// Control kind.
    pub kind: FieldKind,
    /// Shown label.
    pub label: String,
    /// Helper text; `None` when JS omits `hint`.
    pub hint: Option<String>,
    /// Current value after JS fallbacks.
    pub value: FieldValue,
    /// `(id, label)` choices; empty for non-selects.
    pub choices: Vec<(String, String)>,
    /// Lower bound; set only for number fields with `min`.
    pub min: Option<i64>,
    /// Upper bound; set only for number fields with `max`.
    pub max: Option<i64>,
}

/// One settings section (JS section object).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsSection {
    /// Section id.
    pub id: SectionId,
    /// Shown title.
    pub title: String,
    /// Fields in render order.
    pub fields: Vec<SettingsField>,
}

/// The fixed settings field list both shells render (JS `harkSettingsSections`).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsSections {
    /// True when the backend carries a memory block.
    pub ready: bool,
    /// True when the backend answered but predates the memory block.
    pub stale: bool,
    /// Five sections in fixed order.
    pub sections: Vec<SettingsSection>,
}

fn text_or(v: &Option<String>, fallback: &str) -> String {
    // JS `value || fallback`: unset and empty both take the fallback.
    v.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| fallback.to_string())
}

fn js_number_or(v: Option<&Value>, fallback: i64) -> i64 {
    // JS `Number(x) || fallback`: NaN and 0 take the fallback.
    let n = js_number(v);
    if n.is_nan() || n == 0.0 {
        fallback
    } else {
        n as i64
    }
}

fn choices(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(id, label)| (id.to_string(), label.to_string())).collect()
}

/// Builds the fixed settings sections from one /status payload (JS `harkSettingsSections`).
pub fn settings_sections(status: &StatusInfo) -> SettingsSections {
    let s = &status.settings;
    let memory = status.memory.as_ref();
    // JS: (memory && memory.options) || ['auto'] — present-but-empty stays empty,
    // and only the option equal to memory.effective gets the ` · in use` label.
    let mem_choices: Vec<(String, String)> = match memory {
        Some(m) => m
            .options
            .iter()
            .map(|id| {
                let label = if Some(id.as_str()) == m.effective.as_deref() {
                    format!("{id} · in use")
                } else {
                    id.clone()
                };
                (id.clone(), label)
            })
            .collect(),
        None => choices(&[("auto", "auto")]),
    };
    let tgl = |key: &str, v: Option<bool>, label: &str, hint: Option<&str>| SettingsField {
        key: key.to_string(),
        kind: FieldKind::Toggle,
        label: label.to_string(),
        hint: hint.map(str::to_string),
        value: FieldValue::Bool(toggle(v)),
        choices: Vec::new(),
        min: None,
        max: None,
    };
    let txt = |key: &str, v: String, label: &str, hint: Option<&str>| SettingsField {
        key: key.to_string(),
        kind: FieldKind::Text,
        label: label.to_string(),
        hint: hint.map(str::to_string),
        value: FieldValue::Text(v),
        choices: Vec::new(),
        min: None,
        max: None,
    };
    let sel = |key: &str, v: String, label: &str, hint: Option<&str>, ch: Vec<(String, String)>| SettingsField {
        key: key.to_string(),
        kind: FieldKind::Select,
        label: label.to_string(),
        hint: hint.map(str::to_string),
        value: FieldValue::Text(v),
        choices: ch,
        min: None,
        max: None,
    };
    let num = |key: &str, v: i64, label: &str, hint: Option<&str>, min: i64, max: i64| SettingsField {
        key: key.to_string(),
        kind: FieldKind::Number,
        label: label.to_string(),
        hint: hint.map(str::to_string),
        value: FieldValue::Number(v),
        choices: Vec::new(),
        min: Some(min),
        max: Some(max),
    };
    SettingsSections {
        ready: memory.is_some(),
        stale: status.ok && memory.is_none(),
        sections: vec![
            SettingsSection {
                id: SectionId::Voice,
                title: "Voice and pace".to_string(),
                fields: vec![
                    tgl("tool_earcon", s.tool_earcon, "Tool blip", Some("A short tone when a tool starts.")),
                    tgl("adaptive_endpointing", s.adaptive_endpointing, "Noise-adaptive pauses", Some("Wait longer when the room is noisy.")),
                    tgl("google_search", s.google_search, "Quick facts", Some("Google Search grounding for fast answers.")),
                    tgl("voice_approval", s.voice_approval, "Answer approvals by voice", Some("Say approve or deny. Use headphones.")),
                    tgl("dictate_voice", s.dictate_voice, "Dictate by voice", Some("Search dictate history and teach dictionary terms by voice.")),
                    sel("turn_detection", text_or(&s.turn_detection, "balanced"), "Turn taking", None, choices(&[("patient", "Patient"), ("balanced", "Balanced"), ("snappy", "Snappy")])),
                    sel("orb_skin", text_or(&s.orb_skin, "obsidian-mist"), "Orb skin", None, choices(&[("obsidian-mist", "Obsidian Mist"), ("liquid-aurora", "Liquid Aurora"), ("acoustic-rings", "Acoustic Rings"), ("constellation", "Constellation")])),
                ],
            },
            SettingsSection {
                id: SectionId::Access,
                title: "What the voice may do".to_string(),
                fields: vec![
                    sel("approval_mode", text_or(&s.approval_mode, "confirm"), "Approval mode", Some("Confirm parks changes for approval; YOLO auto-runs everything."), choices(&[("confirm", "Confirm"), ("yolo", "YOLO")])),
                    tgl("mcp_tools", s.mcp_tools, "MCP tools", Some("Use the servers connected to this profile.")),
                    tgl("phone_tools", s.phone_tools, "iPhone tools", Some("Alarms, timers and reminders.")),
                    tgl("desktop_tools", s.desktop_tools, "Desktop & media tools", Some("Open websites, control media playback, and read stories aloud.")),
                    tgl("system_checks", s.system_checks, "System checks", Some("Time, disk, memory, git status.")),
                    tgl("readonly_shell", s.readonly_shell, "Read-only commands", Some("macOS and Linux only.")),
                    txt("readonly_reviewer_model", text_or(&s.readonly_reviewer_model, "gemini-3.5-flash-lite"), "Safety reviewer", Some("Model that reviews read-only commands.")),
                    tgl("share_chat_context", s.share_chat_context, "Read the open chat", Some("The voice sees recent chat context.")),
                ],
            },
            SettingsSection {
                id: SectionId::Project,
                title: "Project folder".to_string(),
                fields: vec![
                    txt("project_root", s.project_root.clone().unwrap_or_default(), "Folder", Some("The only folder it can read or edit.")),
                    tgl("file_tools", s.file_tools, "Read files and search", None),
                    tgl("browser_tools", s.browser_tools, "Web page control", Some("Open, read, click and fill a page in Chromium.")),
                    tgl("file_edits", s.file_edits, "Propose edits", Some("Nothing is written without your click.")),
                    // Sections use the plain toggle rule here, unlike settings_model.
                    tgl("screen_look", s.screen_look, "Look at the screen", Some("One compressed screenshot, only when visual context is needed.")),
                ],
            },
            SettingsSection {
                id: SectionId::Memory,
                title: "Memory and journal".to_string(),
                fields: vec![
                    sel(
                        "memory_provider",
                        memory
                            .and_then(|m| m.choice.clone())
                            .filter(|v| !v.is_empty())
                            .or_else(|| s.memory_provider.clone().filter(|v| !v.is_empty()))
                            .unwrap_or_else(|| "auto".to_string()),
                        "Memory",
                        None,
                        mem_choices,
                    ),
                    txt("memory_project", text_or(&s.memory_project, "default"), "Memory project", None),
                    tgl("call_journal", s.call_journal, "Call journal", Some("Carry work across calls.")),
                    txt("journal_project", text_or(&s.journal_project, "hark"), "Journal project", Some("Kept apart from memory.")),
                    num("journal_window_minutes", js_number_or(s.journal_window_minutes.as_ref(), 10), "Journal window", Some("Minutes of history"), 1, 120),
                ],
            },
            SettingsSection {
                id: SectionId::Flow,
                title: "Flow".to_string(),
                fields: vec![
                    tgl("tool_queue", s.tool_queue, "Queue tool calls", Some("One at a time, in order.")),
                    num("tool_queue_depth", js_number_or(s.tool_queue_depth.as_ref(), 8), "Queue depth", None, 1, 32),
                    tgl("deep_think_voice", s.deep_think_voice, "Deep Think voice", Some("Use extended thinking Live model without changing your default model.")),
                    sel("visual_widgets_mode", text_or(&s.visual_widgets_mode, "on_demand"), "Visual widgets", None, choices(&[("off", "Off"), ("on_demand", "On-Demand"), ("smart_auto", "Smart Auto")])),
                ],
            },
        ],
    }
}
