// SPDX-License-Identifier: MIT

use super::*;
use sha2::{Digest, Sha256};

fn save_at(home: &TempHome, seconds: u64, agent: bool, flags: &[&str]) {
    let mut args = vec!["appearance", "set"];
    args.extend(flags);
    let hint = [("CROWBAR_THREAD_ID", "private-example-thread")];
    let out = home.run_with_env(&args, None, if agent { &hint } else { &[] });
    assert!(out.status.success(), "{out:?}");
    let dir = home.xdg_config.join("crowbaros/appearance");
    let path = dir.join("active.json");
    let mut head: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let record = head["record"].as_str().unwrap();
    let mut edit: Value =
        serde_json::from_slice(&fs::read(dir.join(format!("revision-{record}.json"))).unwrap()).unwrap();
    edit["unix_seconds"] = json!(seconds);
    let bytes = serde_json::to_vec(&edit).unwrap();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    fs::write(dir.join(format!("revision-{digest}.json")), bytes).unwrap();
    head["record"] = json!(digest);
    fs::write(path, serde_json::to_vec(&head).unwrap()).unwrap();
}

fn local(home: &TempHome, flags: &[&str]) -> Value {
    let mut args = vec!["appearance", "history", "--json"];
    args.extend(flags);
    let out = home.run_with_env(&args, None, &[("TZ", "America/New_York")]);
    assert!(out.status.success(), "{out:?}");
    let output = String::from_utf8(out.stdout).unwrap();
    assert!(!output.contains("private-example-thread"));
    assert!(!output.contains(home.root.to_str().unwrap()));
    serde_json::from_str(&output).unwrap()
}

#[test]
fn each_local_day_uses_its_own_boundaries_and_both_occurrences_of_a_repeated_minute() {
    let home = TempHome::new("history-clock");
    for (i, seconds) in [
        1_730_606_399,
        1_730_606_400,
        1_730_611_801,
        1_730_615_459,
        1_730_696_399,
        1_730_696_400,
    ]
    .into_iter()
    .enumerate()
    {
        save_at(
            &home,
            seconds,
            i == 2,
            &[if i % 2 == 0 { "--studio=true" } else { "--studio=false" }],
        );
    }
    let before = result(&home, &["appearance", "history"]);
    let day = local(&home, &["--on", "2024-11-03"]);
    assert_eq!(day["lookup"]["total"], 4);
    assert_eq!(day["lookup"]["current_revision"], 6);
    assert_eq!(day["lookup"]["status"], "choose");
    assert_eq!(day["entries"][0]["revision"], 5);
    assert_eq!(day["entries"][3]["revision"], 2);
    let minute = local(&home, &["--on=2024-11-03", "--at=01:30"]);
    assert_eq!(minute["lookup"]["total"], 2);
    assert_eq!(minute["entries"][0]["local_time"], "2024-11-03T01:30:59-05:00");
    assert_eq!(minute["entries"][1]["local_time"], "2024-11-03T01:30:01-04:00");
    let one = local(&home, &["--input", r#"{"on":"2024-11-03","at":"01:30","agent":true}"#]);
    assert_eq!(one["lookup"]["status"], "single");
    assert_eq!(one["entries"], json!([minute["entries"][1]]));
    let none = local(&home, &["--on=2024-03-10", "--at=02:15"]);
    assert_eq!(none["lookup"]["status"], "missing");
    assert_eq!(none["entries"], json!([]));
    assert_eq!(result(&home, &["appearance", "history"]), before);
}

#[test]
fn an_older_pin_counts_even_after_a_full_page_and_after_the_clock_moves_back() {
    let home = TempHome::new("history-old-match");
    save_at(&home, 1_730_696_399, true, &["--theme=light"]);
    result(&home, &["appearance", "pin", "1"]);
    for i in 0..31 {
        save_at(
            &home,
            1_730_606_400,
            i == 30,
            &[if i % 2 == 0 { "--studio=true" } else { "--studio=false" }],
        );
    }
    let page = local(&home, &["--on=2024-11-03"]);
    assert_eq!(page["entries"].as_array().unwrap().len(), 30);
    assert_eq!(page["lookup"]["total"], 31);
    assert_eq!(page["next_before"], 3);
    let next = local(&home, &["--before=3", "--on=2024-11-03"]);
    assert_eq!(next["lookup"], page["lookup"]);
    assert_eq!(next["entries"][0]["revision"], 1);
    assert_eq!(next["entries"][0]["pinned"], true);
    assert_eq!(next["next_before"], Value::Null);
    let edits = local(&home, &["--agent"]);
    assert_eq!(edits["lookup"]["status"], "choose");
    assert_eq!(edits["lookup"]["total"], 2);
    assert_eq!(edits["entries"][1]["revision"], 1);
    result(&home, &["appearance", "pin", "1", "--remove"]);
    let kept = local(&home, &["--agent"]);
    assert_eq!(kept["lookup"]["status"], "single");
    assert_eq!(kept["entries"][0]["revision"], 32);
}

#[test]
fn missing_matches_and_invalid_dates_never_create_a_desktop_or_restore_a_nearby_entry() {
    let home = TempHome::new("history-missing");
    let missing = run(&home, &["appearance", "history", "--on", "Friday"], None);
    assert!(
        missing.contains("No saved") && missing.contains("30") && missing.contains("pinned"),
        "{missing}"
    );
    for args in [
        &["--on", "2025-02-29"][..],
        &["--on", "2024-2-29"],
        &["--on", "tomorrow"],
        &["--on", "today", "--at", "24:00"],
        &["--on", "today", "--at", "9:00"],
        &["--at", "11:00"],
        &["--on", "today", "--on", "Friday"],
        &["--agent", "--agent"],
        &["--agent=false"],
        &["--input", r#"{"on":null}"#],
        &["--input", r#"{"on":"today","at":null}"#],
        &["--input", r#"{"agent":null}"#],
        &["--input", r#"{"window":"example"}"#],
    ] {
        let mut request = vec!["appearance", "history"];
        request.extend(args);
        refused(&home, &request, ErrorKind::InvalidInput);
    }
    assert!(!home.xdg_config.exists());
}
