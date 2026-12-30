use super::*;
use crate::lever::{FleetCall, FleetMachine, FleetReport, MachineId};
use proptest::prelude::*;
use serde_json::json;

fn pair() -> FleetPair {
    let machine = |id: &str| FleetMachine {
        name: "Writer".into(),
        id: MachineId(id.into()),
    };
    FleetPair {
        local: machine("visitor"),
        peer: machine("owner"),
        pairing: "pair".into(),
    }
}

fn place() -> ProjectPlace {
    ProjectPlace {
        owner: pair().peer.id,
        project: "book".into(),
        folder: "/book".into(),
        identity: "folder".into(),
    }
}

fn target(thread: &str) -> OwnedThread {
    OwnedThread {
        place: place(),
        thread: thread.into(),
    }
}

fn receipt(key: &str, target: OwnedThread, turn: u64) -> ProjectReport {
    ProjectReport::Accepted {
        key: key.into(),
        target,
        turn,
        start: ProjectStart::default(),
        state: TurnState::Done,
    }
}

fn launch(key: &str, text: &str) -> ProjectVisit {
    ProjectVisit::Launch {
        key: key.into(),
        text: text.into(),
        expected: ProjectStart::default(),
        require_images: false,
    }
}

proptest! {
    #[test]
    fn only_a_receipt_for_this_owner_folder_thread_and_message_can_acknowledge_a_reply(
        thread in "[a-zA-Z0-9_-]{1,64}", key in "[a-zA-Z0-9_.-]{1,128}", turn in 1..=i64::MAX as u64,
    ) {
        let pair = pair();
        let target = target(&thread);
        let visit = ProjectVisit::Reply {
            key: key.clone(),
            target: target.clone(),
            text: "Review".into(),
            expected: ProjectStart::default(),
        };
        let call = FleetCall::Project(Box::new(FleetProjectCall::Visit {
            place: place(), operation: Box::new(visit.clone()),
        }));
        let report = |place, response| FleetReport::Project(Box::new(FleetProjectReport::Visited {
            place, response: Box::new(response),
        }));
        let accepted = receipt(&key, target.clone(), turn);
        let right = report(place(), accepted.clone());
        prop_assert!(call.accepts(&pair, &right));
        prop_assert!(!call.accepts(&pair.reversed(), &right));
        prop_assert_eq!(serde_json::from_slice::<FleetCall>(&serde_json::to_vec(&call).unwrap()).unwrap(), call.clone());
        prop_assert_eq!(serde_json::from_slice::<FleetReport>(&serde_json::to_vec(&right).unwrap()).unwrap(), right);
        let other = receipt(&format!("x{key}"), target.clone(), turn);
        prop_assert!(!call.accepts(&pair, &report(place(), other)));
        prop_assert!(!visit.accepts(&place(), &receipt(&key, target.clone(), 0)));
        let stop = ProjectVisit::Stop {target: target.clone(), turn};
        let stopping = |target, turn| ProjectReport::Stopping {target, turn};
        prop_assert!(stop.accepts(&place(), &stopping(target.clone(), turn)));
        prop_assert!(!stop.accepts(&place(), &stopping(target.clone(), turn + 1)));
        for field in 0..5 {
            let mut changed = target.clone();
            match field {
                0 => changed.place.owner = pair.local.id.clone(),
                1 => changed.place.project.push('x'),
                2 => changed.place.folder.push('x'),
                3 => changed.place.identity.push('x'),
                _ => changed.thread.push('x'),
            }
            if field != 4 {
                prop_assert!(!call.accepts(&pair, &report(changed.place.clone(), accepted.clone())));
                prop_assert!(!visit.valid_at(&changed.place));
            }
            prop_assert!(!call.accepts(&pair, &report(place(), receipt(&key, changed.clone(), turn))));
            prop_assert!(!stop.accepts(&place(), &stopping(changed, turn)));
        }
    }

    #[test]
    fn a_launch_starts_at_one_and_only_resolution_can_report_a_missing_key(
        key in "[a-zA-Z0-9_.-]{1,128}", turn in any::<u64>(),
    ) {
        let start = launch(&key, "Review");
        let resolve = ProjectVisit::Resolve { key: key.clone() };
        let response = receipt(&key, target("t-1"), turn);
        prop_assert_eq!(start.accepts(&place(), &response), turn == 1);
        prop_assert_eq!(resolve.accepts(&place(), &response), turn > 0);
        let missing = ProjectReport::Unknown { key: key.clone() };
        prop_assert!(resolve.accepts(&place(), &missing));
        prop_assert!(!start.accepts(&place(), &missing));
        let retired = ProjectReport::Retired { key: key.clone() };
        prop_assert!(resolve.accepts(&place(), &retired));
        prop_assert!(start.accepts(&place(), &retired));
        let unrelated = ProjectVisit::Resolve { key: format!("q{key}") };
        prop_assert!(!unrelated.accepts(&place(), &missing));
        prop_assert!(!unrelated.accepts(&place(), &retired));
    }
}

#[test]
fn visits_reject_unknown_authority_and_out_of_range_requests() {
    let mut extra = serde_json::to_value(target("t-1")).unwrap();
    extra["access"] = json!("full-access");
    for value in [
        json!({"visit":"reply","target":extra,"expected":{},"text":"Check","key":"one"}),
        json!({"visit":"launch","text":"Check","key":"one","expected":{"trusted":true}}),
        json!({"visit":"launch","text":"Check","key":"one","expected":{},"grant":true}),
        json!({"visit":"answer-secret"}),
    ] {
        assert!(serde_json::from_value::<ProjectVisit>(value).is_err());
    }
    let mut wrong = serde_json::to_value(receipt("key", target("t-1"), 1)).unwrap();
    wrong["permission"] = json!("always");
    assert!(serde_json::from_value::<ProjectReport>(wrong).is_err());
    for key in ["", "a b", "key/1", "révision", &"x".repeat(129)] {
        assert!(!launch(key, "Check").valid_at(&place()));
    }
    for text in ["", " \t\n", &"é".repeat(8193)] {
        assert!(!launch("one", text).valid_at(&place()));
    }
    assert!(launch(&"x".repeat(128), &"é".repeat(8192)).valid_at(&place()));
    for (query, offset, valid) in [
        ("é".repeat(256), 1_000_000, true),
        ("é".repeat(257), 0, false),
        (String::new(), 1_000_001, false),
    ] {
        assert_eq!(ProjectVisit::Threads { query, offset }.valid_at(&place()), valid);
    }
    let before = |number| ProjectVisit::Open {
        target: target("t-1"),
        before: Some(number),
    };
    assert!(before(i64::MAX as u64).valid_at(&place()));
    assert!(!before(u64::MAX).valid_at(&place()));
    assert!(!before(0).valid_at(&place()));
    assert!(
        !ProjectVisit::Stop {
            target: target("t-1"),
            turn: 0
        }
        .valid_at(&place())
    );
}
