// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;
use serde_json::{from_value, json};

proptest! {
    #[test]
    fn a_finished_run_carries_the_end_of_its_output_and_says_when_it_is_cut(
        text in "[aé漢]{0,20}", repeat in 1..900usize, finished: bool, truncated: bool
    ) {
        let text = text.repeat(repeat);
        let record = from_value(json!({"run_id":"a","project":"p","script_id":"s","name":"n","command":"c","cwd":"/secret",
            "setup":false,"status":if finished {"succeeded"} else {"running"},"elapsed_ms":u64::MAX,"stdout":text,"stderr":"",
            "stdout_truncated":truncated,"stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0})).unwrap();
        let sent = run(&record, None, None);
        prop_assert!(!serde_json::to_string(&sent).unwrap().contains("/secret"));
        prop_assert!(sent.stdout.len() <= OUTPUT && text.ends_with(&sent.stdout));
        prop_assert_eq!(sent.stdout.is_empty(), !finished || text.is_empty());
        prop_assert_eq!(sent.cut, finished && (truncated || sent.stdout.len() < text.len()));
    }
}

#[test]
fn a_note_names_a_file_outside_the_project_without_its_folder() {
    for (source, shown) in [
        ("/home/ann/private/plan.md", "plan.md"),
        ("notes/plan.md", "notes/plan.md"),
        ("https://example.org/a/b", "https://example.org/a/b"),
    ] {
        let record = from_value(
            json!({"note":"n","kind":"fact","text":"t","source":source,"created":1,"updated":2,"revision":1}),
        );
        assert_eq!(note(&record.unwrap()).source.as_deref(), Some(shown));
    }
}
