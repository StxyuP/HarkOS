//! Settings model seam: one description of the settings screen from /status.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/01_utils.js:143-176` (`harkSettingsModel`), locked by
//! `tests/engine.test.mjs:834-850`. JS quirks are kept verbatim:
//! missing status/settings/memory fall back to empty/`{}`/`null`, toggles
//! default on unless exactly `false`, `screenLook` is on only when exactly
//! `true`, `Number(x) || 8` depth, and the line switches to the restart copy
//! when memory is absent.

use hark_core::settings::{settings_model, MemoryInfo, SettingsInfo, SettingsModel, StatusInfo};

fn base() -> SettingsInfo {
    SettingsInfo::default()
}

#[test]
fn older_backend_without_memory_is_stale_with_restart_line() {
    let m = settings_model(&StatusInfo {
        ok: true,
        settings: SettingsInfo {
            persona: Some("mika".into()),
            ..base()
        },
        memory: None,
    });
    assert_eq!(m.ready, false);
    assert_eq!(m.stale, true);
    assert_eq!(m.line, "Settings · restart the gateway to load this screen");
    assert_eq!(m.persona, "mika");
    assert!(m.names.is_empty());
}

#[test]
fn current_backend_line_names_persona_memory_and_project() {
    let m = settings_model(&StatusInfo {
        ok: true,
        settings: SettingsInfo {
            persona: Some("mika".into()),
            custom_personas: vec![("mika".into(), "sharp".into())],
            ..base()
        },
        memory: Some(MemoryInfo {
            choice: Some("auto".into()),
            effective: Some("memcore".into()),
            options: vec!["auto".into(), "native".into(), "memcore".into(), "off".into()],
            project: Some("default".into()),
            writable: false,
        }),
    });
    assert_eq!(m.ready, true);
    assert_eq!(m.stale, false);
    assert_eq!(m.line, "Settings · persona mika · memory memcore (default)");
    assert_eq!(m.names, vec!["mika".to_string()]);
    assert_eq!(m.memory.choice, "auto");
    assert_eq!(m.memory.effective, "memcore");
    assert_eq!(m.memory.project, "default");
}

#[test]
fn missing_status_and_settings_default_everything() {
    let m = settings_model(&StatusInfo::default());
    assert_eq!(m.ready, false);
    assert_eq!(m.stale, false);
    assert_eq!(m.persona, "");
    assert_eq!(m.line, "Settings · restart the gateway to load this screen");
    assert_eq!(m.memory.choice, "");
    assert_eq!(m.memory.effective, "");
    assert!(m.memory.options.is_empty());
    assert_eq!(m.memory.project, "");
    assert_eq!(m.memory.writable, false);
    // JS defaults: toggles on, depth 8, journal project hark, orb obsidian-mist.
    assert_eq!(m.tool_earcon, true);
    assert_eq!(m.tool_queue, true);
    assert_eq!(m.tool_queue_depth, 8);
    assert_eq!(m.call_journal, true);
    assert_eq!(m.journal_project, "hark");
    assert_eq!(m.file_tools, true);
    assert_eq!(m.file_edits, true);
    assert_eq!(m.screen_look, false);
    assert_eq!(m.adaptive_endpointing, true);
    assert_eq!(m.orb_skin, "obsidian-mist");
    assert!(m.custom.is_empty());
}

#[test]
fn not_ok_status_is_not_stale() {
    let m = settings_model(&StatusInfo {
        ok: false,
        settings: base(),
        memory: None,
    });
    assert_eq!(m.ready, false);
    assert_eq!(m.stale, false);
}

#[test]
fn memory_project_falls_back_to_settings_then_line_omits_parens() {
    let m = settings_model(&StatusInfo {
        ok: true,
        settings: SettingsInfo {
            persona: Some("".into()),
            memory_project: Some("p1".into()),
            ..base()
        },
        memory: Some(MemoryInfo {
            choice: Some("native".into()),
            effective: Some("native".into()),
            options: vec!["native".into()],
            project: None,
            writable: true,
        }),
    });
    assert_eq!(m.memory.project, "p1");
    assert_eq!(m.memory.writable, true);
    // JS line: persona fallback `—`, and no `(project)` when memory.project
    // itself is empty — even though the model project fell back to settings.
    assert_eq!(m.line, "Settings · persona — · memory native");
}

#[test]
fn explicit_settings_win_over_defaults() {
    let m = settings_model(&StatusInfo {
        ok: true,
        settings: SettingsInfo {
            tool_earcon: Some(false),
            tool_queue: Some(false),
            tool_queue_depth: Some(serde_json::json!("3")),
            call_journal: Some(false),
            journal_project: Some("j".into()),
            screen_look: Some(true),
            orb_skin: Some("liquid-aurora".into()),
            ..base()
        },
        memory: Some(MemoryInfo {
            choice: Some("off".into()),
            effective: Some("off".into()),
            options: vec![],
            project: Some("".into()),
            writable: false,
        }),
    });
    assert_eq!(m.tool_earcon, false);
    assert_eq!(m.tool_queue, false);
    assert_eq!(m.tool_queue_depth, 3);
    assert_eq!(m.call_journal, false);
    assert_eq!(m.journal_project, "j");
    assert_eq!(m.screen_look, true);
    assert_eq!(m.orb_skin, "liquid-aurora");
    assert_eq!(m.line, "Settings · persona — · memory off");
}

#[test]
fn model_type_carries_custom_personas_and_memory() {
    // Compile-time shape check: every field the JS model returns exists.
    let m: SettingsModel = settings_model(&StatusInfo::default());
    let _ = (
        m.ready,
        m.stale,
        m.persona,
        m.custom,
        m.names,
        m.tool_earcon,
        m.tool_queue,
        m.tool_queue_depth,
        m.call_journal,
        m.journal_project,
        m.file_tools,
        m.file_edits,
        m.screen_look,
        m.adaptive_endpointing,
        m.orb_skin,
        m.line,
        m.memory.choice,
        m.memory.effective,
        m.memory.options,
        m.memory.project,
        m.memory.writable,
    );
}
