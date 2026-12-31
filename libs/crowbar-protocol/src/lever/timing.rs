use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDeadline {
    pub due_utc: String,
    pub seconds_until_due: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingDeadline {
    pub task: String,
    #[serde(flatten)]
    pub deadline: TaskDeadline,
}

impl WaitingDeadline {
    pub fn description(&self) -> String {
        format!(
            "Waiting assignment {} · {}",
            self.task,
            self.deadline.description(false)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnTiming {
    pub turn: u64,
    pub elapsed_seconds: Option<u64>,
    pub ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<TaskDeadline>,
}

fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

impl TurnTiming {
    pub fn description(&self) -> String {
        let elapsed = self
            .elapsed_seconds
            .map_or_else(|| "Elapsed time unknown".into(), |s| format!("{} elapsed", duration(s)));
        let timing = format!("Turn {} · {elapsed}", self.turn);
        let Some(due) = &self.deadline else {
            return format!("{timing} · No deadline");
        };
        format!("{timing} · {}", due.description(self.ended))
    }
}

impl TaskDeadline {
    fn description(&self, ended: bool) -> String {
        let remaining = duration(self.seconds_until_due.unsigned_abs());
        let state = match (ended, self.seconds_until_due) {
            (false, 0) => "Due now".into(),
            (false, 1..) => format!("{remaining} until due"),
            (false, _) => format!("{remaining} overdue"),
            (true, 0) => "Ended at deadline".into(),
            (true, 1..) => format!("Ended {remaining} before deadline"),
            (true, _) => format!("Ended {remaining} after deadline"),
        };
        format!("Due {} · {state}", self.due_utc)
    }
}

pub const TURN_RESUMPTION: &str = "Stop ends the turn. To continue, review the record and send a new message or assignment. Earlier actions may have taken effect.";
pub const DELIVERY_DEADLINE: &str = "Passing the deadline leaves work running.";
