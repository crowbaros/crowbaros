use super::projects::{pair, request, review_in_terminal, works};
use super::*;
use crowbar_protocol::lever::CHOOSE_ACCESS;

#[test]
fn paired_threads_show_the_verified_owner_and_require_a_fresh_yes_to_move() {
    let script = json!({"modes":true,"turns":[{"steps":[{"kind":"text","text":"The heading is ready."}]}]});
    let source = Lab::with_script(script.clone());
    let destination = Lab::with_script(script);
    let sent = request(&source, &json!({"op":"send","text":"Choose a heading"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let id = sent["thread"].as_str().unwrap();
    super::super::wait_for("the conversation", || {
        request(&source, &json!({"op":"resume","thread":id}))["turns"][0]["state"] == "done"
    });
    let (here, there) = pair(&source, &destination);
    let before = works(&source, &["fleet", "all"]);
    for part in [id, &here, &there, "No project", "Offline"] {
        assert!(before.contains(part), "{before}");
    }
    let mut sharing =
        Running::start(destination.agent(&["fleet", "share-threads", &here, "127.0.0.1:0", "--accept-moves"]));
    sharing.wait_for_err("also accepts moves");
    let output = sharing.err.lock().unwrap().clone();
    let address = output
        .split_once("ordinary messages at ")
        .unwrap()
        .1
        .split_once(". Ctrl+C")
        .unwrap()
        .0;
    let connected = works(&source, &["fleet", "connect", &there, address]);
    assert!(
        connected.contains("No threads") && connected.contains(&there),
        "{connected}"
    );
    let args = ["fleet", "move", id, &there];
    let piped = source.run(&args, "yes\n");
    assert_ne!(piped.status, 0);
    assert!(piped.err.contains("terminal"));
    let declined = review_in_terminal(&source, &args, b"yes\n", b"no\n");
    for part in [
        id,
        &here,
        &there,
        "No project",
        "read-only archive",
        "permissions",
        "Choose access",
    ] {
        assert!(declined.contains(part), "{declined}");
    }
    assert!(
        request(&destination, &json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    review_in_terminal(&source, &args, b"no\n", b"yes\n");
    let threads = request(&destination, &json!({"op":"list"}));
    let rows = threads["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{threads}");
    let target = rows[0]["thread"].as_str().unwrap();
    let moved = request(&destination, &json!({"op":"resume","thread":target}));
    assert_eq!(moved["mode"], CHOOSE_ACCESS);
    assert_eq!(moved["turns"][0]["message"], "Choose a heading");
    let live = works(&source, &["fleet", "all"]);
    assert!(live.contains("Moved to Reader") && live.contains(target), "{live}");
    let read = works(&source, &["fleet", "read", &there, target]);
    for part in [&there, "Read only", "Choose a heading", "The heading is ready."] {
        assert!(read.contains(part), "{read}");
    }
    assert!(destination.rpc_messages().is_empty());
    sharing.child.kill().unwrap();
    sharing.ended();
    let saved = works(&source, &["fleet", "all"]);
    assert!(
        saved.contains("Offline · last known threads") && saved.contains(target),
        "{saved}"
    );
    let lost = source.run(&["fleet", "read", &there, target], "");
    assert_ne!(lost.status, 0);
    assert!(!lost.out.contains("The heading is ready."));
}
