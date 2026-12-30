use super::*;
use crate::backend::{LeverBackend, LiveLeverBackend};
use crowbar_ipc::frames::{LARGE_MAX_FRAME, VERSION_1, encode_frame, read_frame_bytes};
use crowbar_protocol::lever::{FleetMachine, HomeSelection, MachineId, ServerMessage, SharedDefinition};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

fn request(stream: &mut UnixStream) -> ClientRequest {
    serde_json::from_slice(&read_frame_bytes(stream, LARGE_MAX_FRAME).unwrap()).unwrap()
}

fn reply(stream: &mut UnixStream, reply: Reply) {
    stream.write_all(&encode_frame(&ServerMessage::Reply(reply))).unwrap();
}

fn accept(listener: &UnixListener) -> UnixStream {
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
    stream
        .write_all(&encode_frame(&serde_json::json!({"version":VERSION_1})))
        .unwrap();
    stream
}

#[test]
fn a_dropped_comparison_closes_the_connection_and_apply_uses_only_its_own_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("person");
    let listener = UnixListener::bind(&socket).unwrap();
    let backend = LiveLeverBackend::new(socket, None, dir.path().join("launcher"));
    let machine = |key: &str| FleetMachine {
        name: "Desk".into(),
        id: MachineId(key.repeat(43)),
    };
    let pair = FleetPair {
        local: machine("A"),
        peer: machine("B"),
        pairing: "C".repeat(43),
    };
    let address = "127.0.0.1:1234".parse().unwrap();
    let destination = FleetDestination {
        pair: pair.clone(),
        address,
    };
    let path = DefinitionPath::try_from("global/instructions/style.md".to_owned()).unwrap();
    let offer = HomeOffer {
        owner: pair.reversed(),
        selection: HomeSelection {
            revision: "a".repeat(40),
            definitions: vec![SharedDefinition {
                path: path.clone(),
                removed_at: None,
            }],
        },
        route: "Q".repeat(43),
    };
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        assert_eq!(request(&mut stream), fleet(FleetRequest::List {}));
        reply(
            &mut stream,
            Reply::Fleet(Box::new(FleetReply::List {
                local: Some(pair.local.clone()),
                pairs: vec![pair],
            })),
        );
        let mut stream = accept(&listener);
        assert_eq!(
            request(&mut stream),
            fleet(FleetRequest::Contact {
                destination: destination.clone(),
                operation: FleetCall::Home(FleetHomeCall::Inspect {})
            })
        );
        reply(
            &mut stream,
            Reply::Fleet(Box::new(FleetReply::Received {
                destination,
                response: FleetReport::Home(Box::new(FleetHomeReport::Offered(offer.clone()))),
            })),
        );
        for choice in ["drop", "wrong", "disconnect", "confirm"] {
            let mut stream = accept(&listener);
            let ClientRequest::Fleet(operation) = request(&mut stream) else {
                panic!()
            };
            let FleetRequest::ReviewHome(mut compare) = *operation else {
                panic!()
            };
            assert_eq!(compare.file.offer, offer);
            assert_eq!(compare.file.path, path);
            if choice == "wrong" {
                compare.file.offer.route = "Z".repeat(43);
            }
            reply(
                &mut stream,
                Reply::Fleet(Box::new(FleetReply::HomeReview(Box::new(HomeReview {
                    request: *compare,
                    confirmation: choice[..1].repeat(43),
                    local_revision: None,
                    local_text: None,
                    incoming: Some("Use headings.".into()),
                })))),
            );
            if matches!(choice, "disconnect" | "confirm") {
                assert_eq!(
                    request(&mut stream),
                    fleet(FleetRequest::ApplyHome {
                        confirmation: choice[..1].repeat(43)
                    })
                );
                if choice == "disconnect" {
                    continue;
                }
                reply(
                    &mut stream,
                    Reply::AgentHome(AgentHomeReply::Saved {
                        path: path.clone(),
                        revision: "b".repeat(40),
                    }),
                );
            } else {
                assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
            }
        }
    });
    let Answer::Machines(mut sources) = backend.paired_home(Query::Machines(None)).unwrap() else {
        panic!()
    };
    let query = Query::Inspect(Box::new(sources.pop().unwrap()), address);
    let Answer::Files(mut files) = backend.paired_home(query).unwrap() else {
        panic!()
    };
    let file = files.pop().unwrap();
    let compare = || backend.paired_home(Query::Compare(Box::new(file.clone())));
    drop(compare().unwrap());
    assert!(compare().is_err());
    let Answer::Compared(unconfirmed) = compare().unwrap() else {
        panic!()
    };
    assert_eq!(
        (unconfirmed.save)().unwrap_err().message(),
        "Could not confirm the save. Check the history of global/instructions/style.md before trying again."
    );
    let Answer::Compared(pending) = compare().unwrap() else {
        panic!()
    };
    assert_eq!(pending.review.incoming.as_deref(), Some("Use headings."));
    assert_eq!((pending.save)().unwrap(), "b".repeat(40));
    server.join().unwrap();
}
