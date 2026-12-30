use fulcrum_wire::{
    ArgReader, DecodeError, Encode, Header, NewId,
    protocol::crowbar_agent_v1::{
        crowbar_agent_ops_v1 as ops, crowbar_agent_tree_bridge_v1 as bridge, crowbar_agent_tree_update_v1 as update,
        crowbar_agent_tree_v1 as tree,
    },
};

fn bytes(name: &str) -> Vec<u8> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../compositor/tests/fixtures/tree-acts/");
    std::fs::read_to_string(dir.join(format!("{name}.hex")))
        .unwrap()
        .split_whitespace()
        .map(|s| u8::from_str_radix(s, 16).unwrap())
        .collect()
}

fn read<T>(name: &str, object: u32, decode: impl FnOnce(u16, &mut ArgReader<'_>) -> Result<T, DecodeError>) -> T {
    let data = bytes(name);
    let header = Header::parse(data[..8].try_into().unwrap()).unwrap();
    assert_eq!((header.object, header.size), (object, data.len()));
    decode(header.opcode, &mut ArgReader::new(&data[8..], &mut Default::default())).unwrap()
}

fn sent(name: &str, object: u32, request: impl Encode) {
    let (data, fds) = request.to_message(object).unwrap();
    assert!(fds.is_empty());
    assert_eq!(data, bytes(name), "{name}");
}

#[test]
fn the_thread_and_bridge_speak_fulcrums_tree_act_protocol() {
    let tree::Event::Revision { revision } = read("revision", 10, tree::Event::decode) else {
        panic!()
    };
    assert_eq!(revision, "0123456789abcdef0123456789abcdef");
    let click = super::vocab::action_bit("click").unwrap();
    for (name, command, node, action) in [("command", "notes::Save", 0, 0), ("control", "", 17, click)] {
        sent(
            name,
            9,
            ops::Request::ActOnTree {
                id: NewId(11),
                window_id: "0x5".into(),
                revision: revision.clone(),
                command: command.into(),
                node,
                action,
                wait_ms: 100,
            },
        );
    }
    sent("bridge-offer", 8, update::Request::Offer { stamp: 41 });
    let bridge::Event::Prepare {
        serial: 42,
        window_id,
        stamp: 41,
        node: 17,
        action,
    } = read("prepare", 7, bridge::Event::decode)
    else {
        panic!()
    };
    assert_eq!((window_id.as_str(), action), ("0x5", click));
    sent("ready", 7, bridge::Request::Ready { serial: 42 });
    assert!(matches!(
        read("invoke", 7, bridge::Event::decode),
        bridge::Event::Invoke { serial: 42 }
    ));
    sent(
        "bridge-finished",
        7,
        bridge::Request::Finished {
            serial: 42,
            accepted: 0,
        },
    );
}
