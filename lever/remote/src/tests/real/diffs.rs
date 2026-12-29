// SPDX-License-Identifier: MIT

use super::*;

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_gives_the_phone_the_diff_of_each_file_a_turn_changed() {
    let real = RealLever::start(|dir| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [{"steps":[
                {"kind":"text","text":"Editing."},
                {"kind":"await_file","path":dir.join("go")}
            ]}]
        })
    });
    let project = real.dir().join("project");
    fs::create_dir(&project).unwrap();
    for (name, text) in [
        ("edited", "one\ntwo\n"),
        ("gone", "old\n"),
        ("private", "not in the turn"),
    ] {
        fs::write(project.join(name), text).unwrap();
    }
    let opened = real.desktop().ask(&json!({"op":"open-project","path":project}));
    let mut view = real.watch();
    let thread = real.send_in(opened["project"].as_str(), "Edit");
    let turn = |snapshot: &wire::Snapshot| snapshot.turns.iter().find(|turn| turn.thread == thread).cloned();
    view.until(|snapshot| turn(snapshot).filter(|turn| !turn.answer.is_empty()));

    let long: String = (0..9000).map(|n| format!("line {n} é\n")).collect();
    fs::write(project.join("edited"), "one\nthree\n").unwrap();
    fs::remove_file(project.join("gone")).unwrap();
    fs::write(project.join("empty"), "").unwrap();
    fs::write(project.join("long"), &long).unwrap();
    fs::write(project.join("photo"), [0, 1, 2]).unwrap();
    fs::write(real.dir().join("go"), "").unwrap();
    view.until(|snapshot| turn(snapshot)?.changes.filter(|changes| changes.files == 5));

    let listed = real
        .phone
        .lever(json!({"type":"turn_changes","thread":thread,"turn":"1"}));
    let files = listed["files"].as_array().unwrap();
    let read = |file: usize, path: &str, offset: u64| {
        real.phone
            .lever(json!({"type":"read_diff","thread":thread,"turn":"1","file":file,"path":path,"offset":offset}))
    };
    let diff = |path: &str, offset| {
        let file = files.iter().position(|file| file["path"] == path).unwrap();
        read(file, path, offset)["diff"].take()
    };
    let whole = |text: &str| json!({"type":"text","text":text,"next_offset":null,"truncated":false});
    assert_eq!(diff("edited", 0), whole("@@ -1,2 +1,2 @@\n one\n-two\n+three\n"));
    assert_eq!(diff("gone", 0), whole("@@ -1 +0,0 @@\n-old\n"));
    assert_eq!(diff("empty", 0), whole(""));
    assert_eq!(diff("photo", 0), json!({"type":"binary"}));

    let (mut text, mut next) = (String::new(), Some(0));
    while let Some(offset) = next {
        let page = diff("long", offset);
        assert_eq!(page["truncated"], true);
        text.push_str(page["text"].as_str().unwrap());
        next = page["next_offset"].as_u64();
    }
    let (head, body) = text.split_once('\n').unwrap();
    assert_eq!(head, "@@ -0,0 +1,9000 @@");
    let added: String = long.lines().map(|line| format!("+{line}\n")).collect();
    assert!(body.len() > 60_000 && added.starts_with(body));

    let outside = project.join("private");
    for path in ["private", outside.to_str().unwrap()] {
        assert_eq!(read(0, path, 0)["type"], "error");
    }
}
