// SPDX-License-Identifier: MIT

use super::*;

#[test]
fn a_switch_turned_on_from_one_phone_shows_on_every_phone_that_reads_details() {
    let host = start();
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["details"]});
    host.reader.negotiate(offer);
    let mut reads = host.reader.subscribe(None);
    let mut plain = host.phone.subscribe(None);
    let (_, view) = reads.snapshot();
    assert_eq!(view["threads"][0]["details"]["switches"], json!({}));
    assert_eq!(view["turns"][0]["rows"][0]["work"]["outcome"], "allowed");
    assert_eq!(view["turns"][0]["details"]["started"], 1_800_000_000);
    let (_, view) = plain.snapshot();
    assert!(view["turns"][0].get("details").is_none());
    assert!(view["turns"][0]["rows"][0]["work"].get("outcome").is_none());

    let on = json!({"type":"set_switch","thread":"t","switch":"fast","on":true});
    host.reader.refused(on.clone(), 403);
    host.person.quiet();
    assert_eq!(host.phone.lever(on), json!({"type":"ok"}));
    let sent = host.person.action("set-switch");
    assert_eq!((&sent["switch"], &sent["on"]), (&json!("fast"), &json!(true)));
    let read = |socket: &mut client::Socket| {
        let Frame::Event {
            event: Event::Threads { threads, .. },
            ..
        } = socket.read()
        else {
            panic!()
        };
        threads[0].details.clone()
    };
    let expected = Some([("fast".to_owned(), true)].into());
    assert_eq!(read(&mut reads).unwrap().switches, expected);
    assert_eq!(read(&mut plain), None);

    let new = json!({"type":"send","text":"Start","target":{"type":"new","project":"p","instance":"h","model":"m",
        "effort":null,"mode":"ask","switches":{"fast":true}}});
    assert_eq!(host.phone.lever(new)["thread"], "new");
    assert_eq!(host.person.action("send")["switches"], json!({"fast":true}));
}
