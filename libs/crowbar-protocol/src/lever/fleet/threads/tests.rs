use super::*;
use proptest::prelude::*;
use serde_json::json;

fn pair() -> FleetPair {
    let machine = |letter: &str| FleetMachine {
        id: MachineId(letter.repeat(43)),
        name: "Desk".into(),
    };
    FleetPair {
        local: machine("A"),
        peer: machine("B"),
        pairing: "P".repeat(43),
    }
}

fn row(thread: String) -> PairedThread {
    PairedThread {
        thread,
        title: "Heading".into(),
        project: None,
        state: ThreadState::Idle,
        updated: 0,
        waiting: false,
        archived: false,
    }
}

fn transfer() -> ThreadTransfer {
    let FleetPair { local, peer, pairing } = pair();
    ThreadTransfer {
        source: local.id,
        destination: peer.id,
        pairing,
        thread: "t-1".into(),
        instance: "writer".into(),
        revision: "a".repeat(64),
    }
}

proptest! {
    #[test]
    fn every_page_is_a_strict_order_after_the_previous_id(
        ids in prop::collection::vec(0..=60u8, 0..=FLEET_THREAD_PAGE + 2),
        after in prop::option::of(0..=60u8),
        more: bool,
    ) {
        let id = |i: u8| format!("t-{i:02}");
        let page = PairedThreadPage {
            threads: ids.iter().copied().map(id).map(row).collect(),
            next: more.then(|| ids.last().copied().map(id).unwrap_or_else(|| id(0))),
        };
        let mut expected = ids.clone();
        expected.sort_unstable();
        expected.dedup();
        expected.retain(|n| after.is_none_or(|a| *n > a));
        expected.truncate(FLEET_THREAD_PAGE);
        prop_assert_eq!(page.follows(after.map(id).as_deref()), ids == expected && (!more || !ids.is_empty()));
    }

    #[test]
    fn receipts_bind_the_machine_pairing_thread_instance_and_contents(
        side in 0..6usize,
        change in "[A-Z0-9]{1,12}",
    ) {
        let transfer = transfer();
        let call = FleetThreadCall::Take { transfer: transfer.clone() };
        let receipt = |transfer| FleetThreadReport::Received { transfer, thread: "t-2".into() };
        prop_assert!(call.accepts(&pair(), &receipt(transfer.clone())));
        prop_assert!(!call.accepts(&pair().reversed(), &receipt(transfer.clone())));
        let offered = FleetThreadReport::Ready { transfer: transfer.clone() };
        prop_assert!(!call.accepts(&pair(), &offered));
        let mut changed = transfer;
        match side {
            0 => changed.source.0 = change,
            1 => changed.destination.0 = change,
            2 => changed.pairing = change,
            3 => changed.thread = change,
            4 => changed.instance = change,
            _ => changed.revision = change,
        }
        prop_assert!(!call.accepts(&pair(), &receipt(changed)));
    }

    #[test]
    fn a_malformed_or_cross_owner_page_cannot_join_an_inventory(
        id in "[a-zA-Z0-9]{1,32}",
        bad in prop_oneof![Just('\n'), Just('\u{202e}'), Just('\0'), Just('\u{2069}')],
    ) {
        let offer = FleetThreadCall::Offer {};
        let offered = FleetThreadReport::Offered { instance: format!("writer{bad}") };
        prop_assert!(!offer.accepts(&pair(), &offered));
        let mut thread = row(id.clone());
        thread.title.push(bad);
        let page = PairedThreadPage { threads: vec![thread], next: None };
        prop_assert!(!page.follows(None));
        let to = FleetDestination { pair: pair(), address: "127.0.0.1:1234".parse().unwrap() };
        let mut other = to.clone();
        other.pair.pairing.push('1');
        let result = ThreadListing::refresh(to, |_| {
            Ok(PairedThreadsReply::Refreshed {
                destination: other.clone(),
                page: PairedThreadPage { threads: vec![row(id.clone())], next: None },
            })
        });
        prop_assert!(result.is_err());
    }
}

#[test]
fn a_failed_live_page_falls_back_to_the_same_owners_saved_rows() {
    let owner = PairedOwner {
        pair: pair(),
        address: Some("127.0.0.1:1234".parse().unwrap()),
    };
    let list = ThreadListing::load(Some(owner.clone()), |request| match request {
        PairedThreadsRequest::Refresh {
            destination,
            after: None,
        } if Some(&destination) == owner.destination().as_ref() => Ok(PairedThreadsReply::Refreshed {
            destination,
            page: PairedThreadPage {
                threads: vec![row("t-1".into())],
                next: Some("t-1".into()),
            },
        }),
        PairedThreadsRequest::Refresh { after: Some(id), .. } if id == "t-1" => Err("Offline".into()),
        PairedThreadsRequest::List {
            owner: Some(pair),
            after: None,
        } if pair == owner.pair => Ok(PairedThreadsReply::Listed {
            owner: Some(pair),
            page: PairedThreadPage {
                threads: vec![row("t-2".into())],
                next: None,
            },
            departures: vec![],
        }),
        _ => panic!("unexpected request"),
    })
    .unwrap();
    assert!(!list.online);
    assert_eq!(list.owner, Some(owner));
    assert_eq!(list.threads, [row("t-2".into())]);
}

#[test]
fn transferred_history_cannot_name_permissions_files_or_a_harness_session() {
    let item = json!({"message":"Hello","answer":"Welcome","state":"done","started":1,"ended":2});
    let valid = json!({"title":"Heading","turns":[item]});
    assert!(serde_json::from_value::<MovedHistory>(valid.clone()).unwrap().valid());
    for key in [
        "mode",
        "project",
        "cwd",
        "requests",
        "waits",
        "commands",
        "harness_session_id",
        "images",
        "shares",
        "sender",
        "secret",
    ] {
        let mut bad = valid.clone();
        bad[key] = json!("untrusted");
        assert!(serde_json::from_value::<MovedHistory>(bad).is_err());
        let mut bad = valid.clone();
        bad["turns"][0][key] = json!("untrusted");
        assert!(serde_json::from_value::<MovedHistory>(bad).is_err());
    }
    let mut running = valid;
    running["turns"][0]["state"] = json!("working");
    assert!(!serde_json::from_value::<MovedHistory>(running).unwrap().valid());
}
