//! One request that gives work to the real Codex, Claude Code and OpenCode
//! at once, each in its own copy of the project.

use super::groups::copies::{assignment, at_work, changed, files, in_copies};
use super::groups::report;
use super::real_client::{self, heard, instance_ready};
use super::*;
use crate::projects::copies::{git, repo};
use std::fs;

const HARNESSES: [&str; 3] = ["codex", "claude", "opencode"];

fn edits(met: &Path, name: &str) -> String {
    let met = met.display();
    format!(
        "pwd > text; echo {name} > added; rm remove; touch '{met}/{name}'; \
         for try in $(seq 300); do [ $(ls '{met}' | wc -l) = 3 ] && break; sleep 0.1; done; \
         ls '{met}' | wc -l; cat text added idea"
    )
}

#[test]
#[ignore = "needs CROWBAR_CODEX, CROWBAR_CLAUDE and CROWBAR_OPENCODE, releases Lever accepts"]
fn three_real_harnesses_change_the_same_files_at_once_each_in_its_own_copy() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let met = dir.0.join("met");
    fs::create_dir(&met).unwrap();
    let first = repo(&book);
    fs::write(book.join("text"), "edited").unwrap();
    fs::write(book.join("idea"), "untracked").unwrap();

    let homes = HARNESSES.map(|name| dir.0.join(name));
    for home in &homes {
        fs::create_dir(home).unwrap();
    }
    let [codex, claude, opencode] = HARNESSES.map(|name| edits(&met, name));
    let codex = json!([{"name":"exec_command","native":true,"arguments":{"cmd":codex,"yield_time_ms":30000}}]);
    let run = |name: &str, command| json!([{"name":name,"arguments":{"command":command,"description":"Edit it"}}]);
    let started = [
        real_client::real_codex(&homes[0], real_client::PLAIN_CALLS, &codex),
        real_claude::real_claude(&homes[1], &run("Bash", claude)),
        real_opencode::real_opencode(&homes[2], &run("shell", opencode)),
    ];
    let mut models = Vec::new();
    let mut instances = Vec::new();
    for ((model, mut instance), name) in started.into_iter().zip(HARNESSES) {
        instance["id"] = json!(name);
        instance["name"] = json!(name);
        models.push(model);
        instances.push(instance);
    }
    let (_lever, mut peer, parent) = at_work(&dir.0, instances, &book);
    instance_ready(&mut peer, &book, "codex", "signed-in");
    let claude = instance_ready(&mut peer, &book, "claude", "signed-in");
    let claude = real_claude::large_model(&claude);
    instance_ready(&mut peer, &book, "opencode", "not-signed-in");
    let free = real_opencode::MODEL;
    call(
        &mut peer,
        json!({"op":"efforts","instance":"opencode","model":free,"cwd":book}),
    );

    let before = files(&book);
    let own = json!({"type":"copy","compare_with":first});
    let three = [
        ("codex", real_client::PLAIN_CALLS),
        ("claude", claude.as_str()),
        ("opencode", free),
    ];
    let three = three.map(|(instance, model)| assignment(instance, model, "Make the calls.", &own));
    let n = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("three", &three)]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let results = report(&mut peer, &parent, n);
    assert_eq!(files(&book), before);
    for (name, result) in HARNESSES.into_iter().zip(&results) {
        let child = result["child"]["thread"].as_str().unwrap_or_else(|| panic!("{result}"));
        let heard = heard(&mut peer, child);
        assert_eq!(result["state"], "done", "{result}");
        let copy = result["copy"]["copy_path"].as_str().unwrap();
        for said in ["3", copy, name, "untracked"] {
            assert!(
                heard[0].as_str().unwrap().lines().any(|line| line.trim() == said),
                "{said}: {heard:?}"
            );
        }
        let copy = Path::new(copy);
        let mut now = files(copy);
        now.retain(|path, _| !path.starts_with(".git"));
        let expected = [
            ("added", format!("{name}\n")),
            ("idea", "untracked".to_owned()),
            ("text", format!("{}\n", copy.display())),
        ];
        let expected = expected.map(|(path, text)| (PathBuf::from(path), text.into_bytes()));
        assert_eq!(now, expected.into(), "{name}");
        assert_eq!(changed(copy), ["A added", "D remove", "M text"], "{name}");
        let given = git(copy, &["diff", "--name-status", "lever-base", "lever-start"]);
        assert_eq!(given.replace('\t', " "), "A idea\nM text", "{name}");
    }
}
