use crowbar_protocol::lever::{
    DelegateCapacity, DelegateStatus, FleetChild, FleetLimits, FleetMachine, FleetTaskState, FleetTaskView, MachineId,
    TaskSummary,
};

fn machine(name: &str, id: &str) -> FleetMachine {
    FleetMachine {
        id: MachineId(id.repeat(43)),
        name: name.into(),
    }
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

pub(super) fn assignment(task: &mut TaskSummary, stopped: bool) {
    let state = match task.id.as_str() {
        "limit" => FleetTaskState::Done,
        _ if stopped => FleetTaskState::Stopping,
        "restart" => FleetTaskState::Working,
        _ => FleetTaskState::Question,
    };
    task.child = None;
    task.activity = None;
    task.waiting = state == FleetTaskState::Question;
    task.group_stopped = stopped;
    task.fleet = Some(Box::new(FleetTaskView::Outgoing {
        goal: None,
        check: None,
        machine: machine("Desk", if task.id == "restart" { "A" } else { "B" }),
        thread: "review".into(),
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
