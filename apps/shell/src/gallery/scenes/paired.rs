use crowbar_protocol::lever::{
    DelegateAccess, DelegateCapacity, DelegateStatus, FleetAssignment, FleetChild, FleetLimits, FleetMachine,
    FleetPair, FleetTaskState, FleetTaskView, FleetWork, MachineId, TaskSummary,
};

fn machine(name: &str, id: &str) -> FleetMachine {
    FleetMachine {
        id: MachineId(id.repeat(43)),
        name: name.into(),
    }
}

pub(super) fn card() -> String {
    FleetAssignment {
        goal: None,
        pair: FleetPair {
            local: machine("Book", "C"),
            peer: machine("Desk", "B"),
            pairing: "review".into(),
        },
        thread: "review".into(),
        work: FleetWork {
            instance: "opencode".into(),
            model: "anthropic/claude-sonnet-5-5".into(),
            effort: "high".into(),
            access: DelegateAccess::FilesOnly,
            brief: "Check the restart test against the retry limit.".into(),
            purpose: Some("Check test coverage".into()),
            done_when: Some("Name the missing case.".into()),
            stop_when: Some("The revision differs.".into()),
        },
    }
    .handoff_detail("parent", None, None)
}

pub(super) fn source() -> Box<FleetTaskView> {
    Box::new(FleetTaskView::Incoming {
        goal: None,
        machine: machine("Book", "C"),
        parent: "notes".into(),
        turn: 2,
        group: "retry".into(),
        task: "recovery".into(),
        position: 1,
    })
}

pub(super) fn assignment(task: &mut TaskSummary, scene: &str) {
    let stopped = scene == "delegates-paired-stop";
    let handoff = scene == "delegate-paired-decision";
    let state = match task.id.as_str() {
        "limit" => FleetTaskState::Done,
        _ if handoff => FleetTaskState::LocalDecision,
        _ if stopped => FleetTaskState::Stopping,
        "restart" => FleetTaskState::Working,
        _ => FleetTaskState::Question,
    };
    task.child = None;
    task.activity = None;
    task.waiting = matches!(state, FleetTaskState::Question | FleetTaskState::LocalDecision);
    if handoff {
        task.position = 0;
    }
    task.group_stopped = stopped;
    task.fleet = Some(Box::new(FleetTaskView::Outgoing {
        goal: None,
        check: None,
        machine: machine("Desk", if task.id == "restart" { "A" } else { "B" }),
        thread: "review".into(),
        handoff,
        state,
        notice: None,
        unconfirmed: task.id == "restart" || state == FleetTaskState::Stopping,
        child: Some(FleetChild {
            thread: if task.id == "limit" { "timeouts" } else { "parent" }.into(),
            turn: 1,
        }),
        limits: Some(FleetLimits {
            status: DelegateStatus::Available,
            capacity: Some(DelegateCapacity {
                active: 1,
                limit: 3,
                available: 2,
                branch: None,
                project: None,
                depth: None,
            }),
        }),
        independent: false,
    }));
}
