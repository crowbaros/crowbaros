use crate::common::contract::Contract;
use fulcrum_wire::{
    ArgReader, DecodeError, Encode, Header, NewId, ObjectId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_ops_v1 as ops, crowbar_agent_tree_bridge_v1 as bridge,
            crowbar_agent_tree_update_v1 as update, crowbar_agent_tree_v1 as tree,
        },
        crowbar_app_tree_v1::crowbar_app_tree_v1 as app,
    },
};

const REVISION: &str = "0123456789abcdef0123456789abcdef";

fn bytes(contract: &mut Contract, name: &str) -> Vec<u8> {
    contract
        .file(&format!("{name}.hex"))
        .split_whitespace()
        .map(|s| u8::from_str_radix(s, 16).unwrap())
        .collect()
}

fn read<T>(
    contract: &mut Contract,
    name: &str,
    object: u32,
    decode: impl FnOnce(u16, &mut ArgReader<'_>) -> Result<T, DecodeError>,
) -> T {
    let data = bytes(contract, name);
    let header = Header::parse(data[..8].try_into().unwrap()).unwrap();
    assert_eq!((header.object, header.size), (object, data.len()));
    decode(header.opcode, &mut ArgReader::new(&data[8..], &mut Default::default())).unwrap()
}

fn sent(contract: &mut Contract, name: &str, object: u32, event: impl Encode) {
    let (data, fds) = event.to_message(object).unwrap();
    assert!(fds.is_empty());
    assert_eq!(data, bytes(contract, name), "{name}");
}

#[test]
fn the_thread_app_and_bridge_agree_on_a_tree_act() {
    let c = &mut Contract::of("tree-acts");
    sent(
        c,
        "revision",
        10,
        tree::Event::Revision {
            revision: REVISION.into(),
        },
    );
    for (name, expected) in [
        ("command", ("notes::Save", 0, 0)),
        ("control", ("", 17, tree::action::CLICK)),
    ] {
        let ops::Request::ActOnTree {
            id: NewId(11),
            window_id,
            revision,
            command,
            node,
            action,
            wait_ms: 100,
        } = read(c, name, 9, ops::Request::decode)
        else {
            panic!("{name}")
        };
        assert_eq!(window_id, "0x5");
        assert_eq!(revision, REVISION);
        assert_eq!((command.as_str(), node, action), expected);
        sent(
            c,
            &format!("app-{name}"),
            4,
            app::Event::Act {
                surface: ObjectId(5),
                serial: 42,
                stamp: 41,
                command,
                node,
                action,
            },
        );
    }
    assert!(matches!(
        read(c, "app-offer", 4, app::Request::decode),
        app::Request::Offer {
            surface: ObjectId(5),
            stamp: 41
        }
    ));
    assert!(matches!(
        read(c, "app-finished", 4, app::Request::decode),
        app::Request::Finished {
            serial: 42,
            accepted: 1
        }
    ));
    assert!(matches!(
        read(c, "bridge-offer", 8, update::Request::decode),
        update::Request::Offer { stamp: 41 }
    ));
    sent(
        c,
        "prepare",
        7,
        bridge::Event::Prepare {
            serial: 42,
            window_id: "0x5".into(),
            stamp: 41,
            node: 17,
            action: tree::action::CLICK,
        },
    );
    assert!(matches!(
        read(c, "ready", 7, bridge::Request::decode),
        bridge::Request::Ready { serial: 42 }
    ));
    sent(c, "invoke", 7, bridge::Event::Invoke { serial: 42 });
    assert!(matches!(
        read(c, "bridge-finished", 7, bridge::Request::decode),
        bridge::Request::Finished {
            serial: 42,
            accepted: 0
        }
    ));
    c.every_file_was_read();
}
