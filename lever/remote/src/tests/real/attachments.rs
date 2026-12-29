// SPDX-License-Identifier: MIT

use super::*;
use base64::engine::general_purpose::STANDARD;
use host::person::PNG;

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_records_files_and_quotes_from_the_phone_as_it_does_from_the_desktop() {
    let real = RealLever::start(|_| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [
                {"steps":[{"kind":"text","text":"Ready."}]},
                {"steps":[{"kind":"text","text":"Seen."}]},
                {"steps":[{"kind":"text","text":"Seen again."}]}
            ]
        })
    });
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["attachments"]});
    assert_eq!(real.phone.negotiate(offer)["features"], json!(["attachments"]));
    let mut view = real.watch();
    let id = real.send("Hello");
    let mut ended = |number: u64| {
        view.until(|snapshot| {
            let mut turns = snapshot.turns.iter();
            turns
                .find(|turn| turn.thread == id && turn.turn.0 == number && turn.state == wire::State::Done)
                .cloned()
        })
    };
    ended(1);

    let png = STANDARD.decode(PNG).unwrap();
    let log = b"error: missing file\n".repeat(40_000);
    let upload = |kind: &str, name: &str, bytes: &[u8]| {
        let begun = real
            .phone
            .lever(json!({"type":"begin_upload","kind":kind,"name":name,"bytes":bytes.len()}));
        for (index, part) in bytes.chunks(512 * 1024).enumerate() {
            let reply = real.phone.lever(json!({"type":"append_upload","upload":begun["upload"],
                "offset":index * 512 * 1024,"data_base64":STANDARD.encode(part)}));
            assert_eq!(reply["type"], "upload", "{reply}");
        }
        begun["upload"].clone()
    };
    let uploads = [upload("image", "Desk.png", &png), upload("document", "build.log", &log)];
    let sent = real.phone.lever(
        json!({"type":"send","target":{"type":"thread","thread":id},"text":"/compact","uploads":uploads,
        "quotes":[{"text":"It failed.\n\nTwice.","comment":"Why?"}]}),
    );
    assert_eq!(sent, json!({"type":"sent","thread":id}));
    let turn = ended(2);
    assert_eq!(turn.answer, "Seen.");
    let message = "> It failed.\n>\n> Twice.\n\nWhy?\n\n/compact";
    assert_eq!(turn.message, message);
    let [
        wire::Attachment::Image { image, name, .. },
        wire::Attachment::Document {
            name: file,
            mime_type,
            bytes,
        },
    ] = turn.attachments.as_slice()
    else {
        panic!("{:?}", turn.attachments)
    };
    assert_eq!(name.as_deref(), Some("Desk.png"));
    assert_eq!(
        (file.as_str(), mime_type.as_str(), *bytes as usize),
        ("build.log", "text/plain", log.len())
    );
    let shown = real.phone.lever(json!({"type":"read_image","thread":id,"image":image}));
    assert_eq!(shown["type"], "image", "{shown}");
    assert_eq!(fs::read_dir(real.dir().join("remote/uploads")).unwrap().count(), 0);

    let mut desktop = real.desktop();
    let local = real.dir().join("build.log");
    fs::write(&local, &log).unwrap();
    desktop.ask(&json!({"op":"send","thread":id,"text":message,"has_quotes":true,
        "images":[{"mime_type":"image/png","data_base64":PNG,"label":"Desk.png"}],
        "documents":[{"path":local,"name":"build.log"}]}));
    ended(3);
    let resumed = desktop.ask(&json!({"op":"resume","thread":id}));
    let recorded = |number: u64| {
        let mut turns = resumed["turns"].as_array().unwrap().iter();
        let mut turn = turns.find(|turn| turn["turn"] == number).unwrap().clone();
        let path = turn["documents"][0]["path"].take();
        assert_eq!(fs::read(path.as_str().unwrap()).unwrap(), log);
        turn["documents"][0]["id"].take();
        turn["images"][0]["id"].take();
        ["message", "images", "documents"].map(|field| turn[field].clone())
    };
    assert_eq!(recorded(2), recorded(3));
}
