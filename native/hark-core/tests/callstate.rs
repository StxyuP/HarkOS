//! Call-state wording seam: task-queue rows + phase label.
//!
//! Expected values are hard-coded literals executed from
//! `src/engine/02a_orb_theme.js` (`harkTaskQueue` 211-245, `harkPhaseLabel`
//! 247-275) via a Node probe — never recomputed from the Rust code.

use hark_core::callstate::{
    phase_label, task_queue, ActivityItem, CallState, QueueRow, RowStatus, ToolQueue,
};

fn act(
    id: Option<&str>,
    ts: Option<f64>,
    label: Option<&str>,
    name: Option<&str>,
    detail: Option<&str>,
    status: Option<&str>,
) -> ActivityItem {
    ActivityItem {
        id: id.map(str::to_string),
        ts,
        label: label.map(str::to_string),
        name: name.map(str::to_string),
        detail: detail.map(str::to_string),
        status: status.map(str::to_string),
    }
}

fn row(id: &str, ts: Option<f64>, title: &str, detail: &str, status: RowStatus) -> QueueRow {
    QueueRow {
        id: id.to_string(),
        ts,
        title: title.to_string(),
        detail: detail.to_string(),
        status,
    }
}

fn mixed_call() -> CallState {
    CallState {
        activity: vec![
            act(Some("a1"), Some(300.0), Some("Search"), None, Some("web"), Some("running")),
            act(Some("a2"), Some(200.0), None, None, None, Some("error")),
            act(Some("a3"), Some(100.0), None, Some("grep"), None, Some("done")),
            act(Some("a0"), Some(400.0), Some(""), Some("fb"), Some(""), Some("pending")),
        ],
        tool_queue: Some(ToolQueue {
            waiting: vec!["write_file".to_string(), "read_file".to_string()],
        }),
        ..CallState::default()
    }
}

#[test]
fn task_queue_none_and_empty_are_empty() {
    assert!(task_queue(&None::<CallState>).is_empty());
    assert!(task_queue(&Some(CallState::default())).is_empty());
}

#[test]
fn task_queue_mixed_rows_match_probe() {
    let want = vec![
        row("activity:a0", Some(400.0), "fb", "", RowStatus::Done),
        row("activity:a1", Some(300.0), "Search", "web", RowStatus::Working),
        row("activity:a2", Some(200.0), "Tool call", "", RowStatus::Failed),
        row("activity:a3", Some(100.0), "grep", "", RowStatus::Done),
        row("queued:0:write_file", None, "write_file", "Waiting to run", RowStatus::Queued),
        row("queued:1:read_file", None, "read_file", "Waiting to run", RowStatus::Queued),
    ];
    assert_eq!(task_queue(&Some(mixed_call())), want);
}

#[test]
fn task_queue_retains_two_done_and_two_failed() {
    let done_run = |id: &str, ts: f64, status: &str| {
        act(Some(id), Some(ts), None, None, None, Some(status))
    };
    let call = CallState {
        activity: vec![
            done_run("d1", 40.0, "done"),
            done_run("d2", 30.0, "done"),
            done_run("d3", 20.0, "done"),
            done_run("d4", 10.0, "done"),
            done_run("f1", 35.0, "error"),
            done_run("f2", 25.0, "error"),
            done_run("f3", 15.0, "error"),
            done_run("w1", 45.0, "running"),
            done_run("w2", 33.0, "running"),
            done_run("w3", 22.0, "running"),
        ],
        tool_queue: Some(ToolQueue {
            waiting: vec!["q1".to_string(), "q2".to_string(), "q3".to_string()],
        }),
        ..CallState::default()
    };
    let rows = task_queue(&Some(call));
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "activity:w1", "activity:d1", "activity:f1", "activity:w2", "activity:d2",
            "activity:f2", "activity:w3", "queued:0:q1", "queued:1:q2", "queued:2:q3",
        ]
    );
}

#[test]
fn task_queue_ties_keep_insertion_order() {
    let call = CallState {
        activity: vec![
            act(Some("t1"), Some(5.0), None, None, None, Some("running")),
            act(Some("t2"), Some(5.0), None, None, None, Some("done")),
            act(Some("z1"), Some(0.0), None, None, None, Some("done")),
        ],
        tool_queue: Some(ToolQueue {
            waiting: vec!["tieq".to_string()],
        }),
        ..CallState::default()
    };
    let rows = task_queue(&Some(call));
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["activity:t1", "activity:t2", "activity:z1", "queued:0:tieq"]);
}

#[test]
fn task_queue_missing_fields_match_probe() {
    let call = CallState {
        activity: vec![
            act(None, Some(7.0), None, None, None, Some("error")),
            act(Some(""), Some(3.0), None, None, None, None),
            act(Some("x"), None, Some("L"), None, None, None),
        ],
        ..CallState::default()
    };
    let want = vec![
        row("activity:undefined", Some(7.0), "Tool call", "", RowStatus::Failed),
        row("activity:", Some(3.0), "Tool call", "", RowStatus::Done),
        row("activity:x", None, "L", "", RowStatus::Done),
    ];
    assert_eq!(task_queue(&Some(call)), want);
}

fn phase(phase: Option<&str>) -> CallState {
    CallState {
        phase: phase.map(str::to_string),
        ..CallState::default()
    }
}

#[test]
fn phase_label_matches_probe() {
    assert_eq!(phase_label(&None::<CallState>), "Ready");
    assert_eq!(phase_label(&Some(CallState::default())), "Ready");
    let cases: &[(&str, CallState, &str)] = &[
        ("connecting", phase(Some("connecting")), "Connecting…"),
        ("reconnecting", phase(Some("reconnecting")), "Reconnecting…"),
        ("error", phase(Some("error")), "Call failed"),
        ("ending", phase(Some("ending")), "Ending…"),
        ("live-idle", phase(Some("live")), "Listening"),
        (
            "live-user",
            CallState { user_speaking: true, ..phase(Some("live")) },
            "Hearing you",
        ),
        (
            "live-model",
            CallState { model_speaking: true, ..phase(Some("live")) },
            "Speaking",
        ),
        (
            "live-muted",
            CallState { muted: true, ..phase(Some("live")) },
            "Muted",
        ),
        (
            "live-paused",
            CallState { muted: true, paused_until: Some(1_700_000_000_000.0), ..phase(Some("live")) },
            "Paused",
        ),
        (
            "live-paused0",
            CallState { muted: true, paused_until: Some(0.0), ..phase(Some("live")) },
            "Muted",
        ),
        (
            "live-edit",
            CallState { edit_approval: true, ..phase(Some("live")) },
            "Hark needs you",
        ),
        (
            "live-edit-named",
            CallState {
                edit_approval: true,
                agent_name: Some("Aria".to_string()),
                ..phase(Some("live"))
            },
            "Aria needs you",
        ),
        (
            "live-edit-emptyname",
            CallState {
                edit_approval: true,
                agent_name: Some(String::new()),
                ..phase(Some("live"))
            },
            "Hark needs you",
        ),
        (
            "live-model-edit",
            CallState { model_speaking: true, edit_approval: true, ..phase(Some("live")) },
            "Speaking",
        ),
        (
            "live-muted-model",
            CallState { muted: true, model_speaking: true, ..phase(Some("live")) },
            "Muted",
        ),
        ("live-caps", phase(Some("LIVE")), "Ready"),
        ("unknown", phase(Some("buffering")), "Ready"),
    ];
    for (label, call, want) in cases {
        assert_eq!(phase_label(&Some(call.clone())), *want, "{label}");
    }
}
