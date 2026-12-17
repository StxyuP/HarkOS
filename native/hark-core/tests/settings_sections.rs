//! Settings sections seam: the fixed five-section field list both shells render.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:187-284` (`harkSettingsSections`). JS quirks are
//! kept verbatim: toggles default on unless exactly `false` (including
//! `screen_look` here, unlike `harkSettingsModel`), `Number(x) || fallback`
//! for numbers, memory choices follow `(memory && memory.options) || ['auto']`
//! so present-but-empty options stay empty, and `ready`/`stale` mirror the
//! model rules.

use hark_core::settings::{
    settings_sections, FieldValue, MemoryInfo, SectionId, SettingsField, SettingsInfo, StatusInfo,
};

fn st(settings: SettingsInfo, memory: Option<MemoryInfo>) -> StatusInfo {
    StatusInfo { ok: true, settings, memory }
}

fn field<'a>(res: &'a hark_core::settings::SettingsSections, section: SectionId, key: &str) -> &'a SettingsField {
    res.sections
        .iter()
        .find(|s| s.id == section)
        .unwrap_or_else(|| panic!("missing section {section:?}"))
        .fields
        .iter()
        .find(|f| f.key == key)
        .unwrap_or_else(|| panic!("missing field {key}"))
}

#[test]
fn defaults_without_status_render_five_sections_in_order() {
    let r = settings_sections(&StatusInfo::default());
    assert_eq!(r.ready, false);
    assert_eq!(r.stale, false);
    let ids: Vec<SectionId> = r.sections.iter().map(|s| s.id).collect();
    assert_eq!(
        ids,
        vec![SectionId::Voice, SectionId::Access, SectionId::Project, SectionId::Memory, SectionId::Flow]
    );
    let titles: Vec<&str> = r.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["Voice and pace", "What the voice may do", "Project folder", "Memory and journal", "Flow"]
    );
    let counts: Vec<usize> = r.sections.iter().map(|s| s.fields.len()).collect();
    assert_eq!(counts, vec![7, 8, 5, 5, 4]);
}

#[test]
fn defaults_values_match_js_fallbacks() {
    let r = settings_sections(&StatusInfo::default());
    assert_eq!(field(&r, SectionId::Voice, "tool_earcon").value, FieldValue::Bool(true));
    assert_eq!(field(&r, SectionId::Voice, "google_search").value, FieldValue::Bool(true));
    assert_eq!(field(&r, SectionId::Voice, "turn_detection").value, FieldValue::Text("balanced".into()));
    assert_eq!(field(&r, SectionId::Voice, "orb_skin").value, FieldValue::Text("obsidian-mist".into()));
    assert_eq!(field(&r, SectionId::Access, "approval_mode").value, FieldValue::Text("confirm".into()));
    assert_eq!(
        field(&r, SectionId::Access, "readonly_reviewer_model").value,
        FieldValue::Text("gemini-3.5-flash-lite".into())
    );
    assert_eq!(field(&r, SectionId::Project, "project_root").value, FieldValue::Text("".into()));
    // Sections toggle: screen_look defaults ON here (unlike settings_model).
    assert_eq!(field(&r, SectionId::Project, "screen_look").value, FieldValue::Bool(true));
    assert_eq!(field(&r, SectionId::Memory, "memory_provider").value, FieldValue::Text("auto".into()));
    assert_eq!(
        field(&r, SectionId::Memory, "memory_provider").choices,
        vec![("auto".to_string(), "auto".to_string())]
    );
    assert_eq!(field(&r, SectionId::Memory, "memory_project").value, FieldValue::Text("default".into()));
    assert_eq!(field(&r, SectionId::Memory, "journal_project").value, FieldValue::Text("hark".into()));
    assert_eq!(field(&r, SectionId::Memory, "journal_window_minutes").value, FieldValue::Number(10));
    assert_eq!(field(&r, SectionId::Flow, "tool_queue_depth").value, FieldValue::Number(8));
    assert_eq!(
        field(&r, SectionId::Flow, "visual_widgets_mode").value,
        FieldValue::Text("on_demand".into())
    );
}

#[test]
fn stale_when_ok_without_memory() {
    let r = settings_sections(&st(SettingsInfo::default(), None));
    assert_eq!(r.ready, false);
    assert_eq!(r.stale, true);
}

#[test]
fn explicit_values_win_over_defaults() {
    let r = settings_sections(&st(
        SettingsInfo {
            tool_earcon: Some(false),
            google_search: Some(false),
            turn_detection: Some("snappy".into()),
            orb_skin: Some("constellation".into()),
            approval_mode: Some("yolo".into()),
            mcp_tools: Some(false),
            readonly_reviewer_model: Some("my-reviewer".into()),
            project_root: Some("C:/proj".into()),
            browser_tools: Some(false),
            screen_look: Some(false),
            memory_provider: Some("native".into()),
            memory_project: Some("mp".into()),
            journal_project: Some("jp".into()),
            journal_window_minutes: Some(serde_json::json!("45")),
            tool_queue_depth: Some(serde_json::json!("3")),
            visual_widgets_mode: Some("smart_auto".into()),
            ..SettingsInfo::default()
        },
        Some(MemoryInfo {
            choice: Some("auto".into()),
            effective: Some("memcore".into()),
            options: vec!["auto".into(), "native".into(), "memcore".into(), "off".into()],
            ..MemoryInfo::default()
        }),
    ));
    assert_eq!(r.ready, true);
    assert_eq!(r.stale, false);
    assert_eq!(field(&r, SectionId::Voice, "tool_earcon").value, FieldValue::Bool(false));
    assert_eq!(field(&r, SectionId::Voice, "google_search").value, FieldValue::Bool(false));
    assert_eq!(field(&r, SectionId::Voice, "turn_detection").value, FieldValue::Text("snappy".into()));
    assert_eq!(field(&r, SectionId::Voice, "orb_skin").value, FieldValue::Text("constellation".into()));
    assert_eq!(field(&r, SectionId::Access, "approval_mode").value, FieldValue::Text("yolo".into()));
    assert_eq!(field(&r, SectionId::Access, "mcp_tools").value, FieldValue::Bool(false));
    assert_eq!(
        field(&r, SectionId::Access, "readonly_reviewer_model").value,
        FieldValue::Text("my-reviewer".into())
    );
    assert_eq!(field(&r, SectionId::Project, "project_root").value, FieldValue::Text("C:/proj".into()));
    assert_eq!(field(&r, SectionId::Project, "browser_tools").value, FieldValue::Bool(false));
    assert_eq!(field(&r, SectionId::Project, "screen_look").value, FieldValue::Bool(false));
    // memory.choice wins over settings.memory_provider
    assert_eq!(field(&r, SectionId::Memory, "memory_provider").value, FieldValue::Text("auto".into()));
    assert_eq!(
        field(&r, SectionId::Memory, "memory_provider").choices,
        vec![
            ("auto".to_string(), "auto".to_string()),
            ("native".to_string(), "native".to_string()),
            ("memcore".to_string(), "memcore · in use".to_string()),
            ("off".to_string(), "off".to_string()),
        ]
    );
    assert_eq!(field(&r, SectionId::Memory, "memory_project").value, FieldValue::Text("mp".into()));
    assert_eq!(field(&r, SectionId::Memory, "journal_project").value, FieldValue::Text("jp".into()));
    assert_eq!(field(&r, SectionId::Memory, "journal_window_minutes").value, FieldValue::Number(45));
    assert_eq!(field(&r, SectionId::Flow, "tool_queue_depth").value, FieldValue::Number(3));
    assert_eq!(
        field(&r, SectionId::Flow, "visual_widgets_mode").value,
        FieldValue::Text("smart_auto".into())
    );
}

#[test]
fn memory_empty_options_stay_empty() {
    let r = settings_sections(&st(
        SettingsInfo::default(),
        Some(MemoryInfo {
            choice: Some("native".into()),
            effective: Some("native".into()),
            options: vec![],
            ..MemoryInfo::default()
        }),
    ));
    assert_eq!(r.ready, true);
    assert_eq!(field(&r, SectionId::Memory, "memory_provider").value, FieldValue::Text("native".into()));
    assert!(field(&r, SectionId::Memory, "memory_provider").choices.is_empty());
}

#[test]
fn memory_empty_choice_falls_back_to_settings_provider() {
    let r = settings_sections(&st(
        SettingsInfo {
            memory_provider: Some("off".into()),
            ..SettingsInfo::default()
        },
        Some(MemoryInfo {
            choice: Some("".into()),
            effective: Some("off".into()),
            options: vec!["off".into(), "auto".into()],
            ..MemoryInfo::default()
        }),
    ));
    assert_eq!(field(&r, SectionId::Memory, "memory_provider").value, FieldValue::Text("off".into()));
    assert_eq!(
        field(&r, SectionId::Memory, "memory_provider").choices,
        vec![
            ("off".to_string(), "off · in use".to_string()),
            ("auto".to_string(), "auto".to_string()),
        ]
    );
}

#[test]
fn number_zero_and_garbage_fall_back_like_js_number_or() {
    let r = settings_sections(&st(
        SettingsInfo {
            journal_window_minutes: Some(serde_json::json!(0)),
            tool_queue_depth: Some(serde_json::json!("garbage")),
            ..SettingsInfo::default()
        },
        Some(MemoryInfo {
            choice: Some("auto".into()),
            effective: Some("auto".into()),
            options: vec!["auto".into()],
            ..MemoryInfo::default()
        }),
    ));
    assert_eq!(field(&r, SectionId::Memory, "journal_window_minutes").value, FieldValue::Number(10));
    assert_eq!(field(&r, SectionId::Flow, "tool_queue_depth").value, FieldValue::Number(8));
}

#[test]
fn field_metadata_spot_checks() {
    let r = settings_sections(&StatusInfo::default());
    let earcon = field(&r, SectionId::Voice, "tool_earcon");
    assert_eq!(earcon.kind, hark_core::settings::FieldKind::Toggle);
    assert_eq!(earcon.label, "Tool blip");
    assert_eq!(earcon.hint.as_deref(), Some("A short tone when a tool starts."));
    assert!(earcon.choices.is_empty());
    let turn = field(&r, SectionId::Voice, "turn_detection");
    assert_eq!(turn.kind, hark_core::settings::FieldKind::Select);
    assert_eq!(turn.hint, None);
    assert_eq!(
        turn.choices,
        vec![
            ("patient".to_string(), "Patient".to_string()),
            ("balanced".to_string(), "Balanced".to_string()),
            ("snappy".to_string(), "Snappy".to_string()),
        ]
    );
    let window = field(&r, SectionId::Memory, "journal_window_minutes");
    assert_eq!(window.kind, hark_core::settings::FieldKind::Number);
    assert_eq!((window.min, window.max), (Some(1), Some(120)));
    let depth = field(&r, SectionId::Flow, "tool_queue_depth");
    assert_eq!((depth.min, depth.max), (Some(1), Some(32)));
    assert_eq!(depth.hint, None);
}
