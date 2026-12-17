//! Call-state wording: task-queue rows + phase label.
//!
//! Ported from `src/engine/02a_orb_theme.js:211-275` (`harkTaskQueue`,
//! `harkPhaseLabel`) with JS semantics preserved: string fallbacks use JS
//! truthiness (empty string counts as absent), `paused_until` only counts
//! when nonzero, the queue sort is descending by `Number(ts || 0)` and
//! stable, and at most two done/failed rows survive the retention filter.

/// One in-flight tool activity (`call.activity` item).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivityItem {
    /// Activity id (`item.id`); `None` renders as `undefined` in the row id.
    pub id: Option<String>,
    /// Timestamp (`item.ts`, any JSON number coerced like JS `Number`).
    pub ts: Option<f64>,
    /// Preferred title (`item.label`).
    pub label: Option<String>,
    /// Fallback title (`item.name`).
    pub name: Option<String>,
    /// Secondary line (`item.detail`).
    pub detail: Option<String>,
    /// Raw status string (`item.status`).
    pub status: Option<String>,
}

/// Waiting tool names (`call.toolQueue`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolQueue {
    /// Names waiting to run, in order.
    pub waiting: Vec<String>,
}

/// Call snapshot fields the wording reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CallState {
    /// Tool activity rows (`call.activity`).
    pub activity: Vec<ActivityItem>,
    /// Waiting queue (`call.toolQueue`), if present.
    pub tool_queue: Option<ToolQueue>,
    /// Call phase (`call.phase`).
    pub phase: Option<String>,
    /// Whether the user is muted (`call.muted`).
    pub muted: bool,
    /// Pause deadline (`call.pausedUntil`); `Some(0.0)` is JS-falsy.
    pub paused_until: Option<f64>,
    /// Whether the model is speaking (`call.modelSpeaking`).
    pub model_speaking: bool,
    /// Whether the user is speaking (`call.userSpeaking`).
    pub user_speaking: bool,
    /// Whether an edit approval is pending (`call.editApproval`).
    pub edit_approval: bool,
    /// Agent display name (`call.agentName`); empty falls back to `Hark`.
    pub agent_name: Option<String>,
}

/// Lifecycle status of one queue row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// Tool is running.
    Working,
    /// Tool finished cleanly.
    Done,
    /// Tool failed.
    Failed,
    /// Tool is queued and not yet running.
    Queued,
}

/// One display row of the task queue (`harkTaskQueue` output element).
#[derive(Clone, Debug, PartialEq)]
pub struct QueueRow {
    /// Stable row id (`activity:<id>` or `queued:<index>:<name>`).
    pub id: String,
    /// Timestamp copied verbatim; queued rows have none (`undefined` in JS).
    pub ts: Option<f64>,
    /// Primary line text.
    pub title: String,
    /// Secondary line text.
    pub detail: String,
    /// Lifecycle status.
    pub status: RowStatus,
}

fn nonempty(value: Option<&String>) -> Option<&str> {
    value.filter(|s| !s.is_empty()).map(String::as_str)
}

fn ts_number(ts: Option<f64>) -> f64 {
    // JS `Number(ts || 0)`: undefined and 0 both read as 0.
    ts.unwrap_or(0.0)
}

/// Builds the display task queue (`harkTaskQueue`): activity rows plus
/// waiting names, newest first, keeping at most two done and two failed.
pub fn task_queue(call: &Option<CallState>) -> Vec<QueueRow> {
    let Some(call) = call else {
        return Vec::new();
    };
    let mut rows: Vec<QueueRow> = Vec::new();
    for item in &call.activity {
        let title = nonempty(item.label.as_ref())
            .or_else(|| nonempty(item.name.as_ref()))
            .unwrap_or("Tool call")
            .to_string();
        let detail = nonempty(item.detail.as_ref()).unwrap_or("").to_string();
        let status = match item.status.as_deref() {
            Some("running") => RowStatus::Working,
            Some("error") => RowStatus::Failed,
            _ => RowStatus::Done,
        };
        let id_part = item.id.as_deref().unwrap_or("undefined");
        rows.push(QueueRow {
            id: format!("activity:{id_part}"),
            ts: item.ts,
            title,
            detail,
            status,
        });
    }
    if let Some(queue) = &call.tool_queue {
        for (index, name) in queue.waiting.iter().enumerate() {
            rows.push(QueueRow {
                id: format!("queued:{index}:{name}"),
                ts: None,
                title: name.clone(),
                detail: "Waiting to run".to_string(),
                status: RowStatus::Queued,
            });
        }
    }
    rows.sort_by(|a, b| {
        ts_number(b.ts)
            .partial_cmp(&ts_number(a.ts))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut retained = [0usize; 2];
    rows.retain(|row| match row.status {
        RowStatus::Queued | RowStatus::Working => true,
        RowStatus::Done => {
            retained[0] += 1;
            retained[0] <= 2
        }
        RowStatus::Failed => {
            retained[1] += 1;
            retained[1] <= 2
        }
    });
    rows
}

/// One wording for the call's phase (`harkPhaseLabel`), shared by both shells.
pub fn phase_label(call: &Option<CallState>) -> String {
    let Some(call) = call else {
        return "Ready".to_string();
    };
    match call.phase.as_deref() {
        Some("connecting") => "Connecting…".to_string(),
        Some("reconnecting") => "Reconnecting…".to_string(),
        Some("error") => "Call failed".to_string(),
        Some("ending") => "Ending…".to_string(),
        Some("live") => {
            if call.muted {
                let paused = call.paused_until.is_some_and(|until| until != 0.0);
                if paused {
                    "Paused".to_string()
                } else {
                    "Muted".to_string()
                }
            } else if call.model_speaking {
                "Speaking".to_string()
            } else if call.edit_approval {
                let who = nonempty(call.agent_name.as_ref()).unwrap_or("Hark");
                format!("{who} needs you")
            } else if call.user_speaking {
                "Hearing you".to_string()
            } else {
                "Listening".to_string()
            }
        }
        _ => "Ready".to_string(),
    }
}
