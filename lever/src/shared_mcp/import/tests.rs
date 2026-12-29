// SPDX-License-Identifier: MIT

use super::*;
use crate::keyring::MemoryKeyring;
use crowbar_protocol::lever::McpChoice;
use proptest::prelude::*;
use serde_json::{Value, json};
use std::fs;

fn add(catalog: &mut Catalog, source: &str, name: &str, value: &str, enabled: bool) {
    let document = json!({"servers":{(name):{"command":"books","env":{"KEY":value},"enabled":enabled}}});
    catalog
        .source(source.to_string())
        .servers(&document, "servers", |entry| {
            Definition::command(&entry["command"], None, entry.get("env"))?.switch(entry, "enabled", false)
        });
}

#[test]
fn shared_mcp_only_header_names_are_case_insensitive_when_matching_imports() {
    let keys = MemoryKeyring::unlocked();
    for http in [false, true] {
        let mut catalog = Catalog::default();
        for field in ["Authorization", "authorization"] {
            let entry = json!({"books":{"values":{(field):"example-value"}}});
            catalog
                .source(field.into())
                .servers(&json!({"servers":entry}), "servers", |entry| {
                    if http {
                        Definition::http(&json!("https://example.org/mcp"), entry.get("values"))
                    } else {
                        Definition::command(&json!("books"), None, entry.get("values"))
                    }
                });
        }
        catalog.compare(&[], keys.as_ref());
        let (preview, _) = catalog.preview().unwrap();
        assert_eq!(preview.entries.len(), if http { 1 } else { 2 }, "{preview:?}");
        assert_eq!(preview.entries[0].sources.len(), if http { 2 } else { 1 });
        assert!(preview.entries.iter().all(|e| e.selectable && e.conflict != http));
    }
}

proptest! {
    #[test]
    fn shared_mcp_preview_combines_only_equal_settings_without_exposing_the_values(
        secret in "[a-z0-9]{8,30}", same in any::<bool>(), enabled in any::<bool>(), alias in any::<bool>()
    ) {
        let keys = MemoryKeyring::unlocked();
        let mut catalog = Catalog::default();
        let first = format!("example-{secret}");
        let second = if same { first.clone() } else { format!("other-{secret}") };
        add(&mut catalog, "Source A", "books", &first, true);
        add(&mut catalog, "Source B", if alias { "pages" } else { "books" }, &second, enabled);
        catalog.compare(&[], keys.as_ref());
        let (preview, _) = catalog.preview().unwrap();
        let combined = same && enabled;
        prop_assert_eq!(preview.entries.len(), if combined { 1 } else { 2 });
        prop_assert_eq!(preview.entries[0].sources.len(), if combined { 2 } else { 1 });
        prop_assert!(preview.entries.iter().all(|row| row.conflict == (!combined && !alias)));
        let public = serde_json::to_string(&preview).unwrap();
        prop_assert!(!public.contains(&first));
        prop_assert!(!public.contains(&second));
    }
}

#[test]
fn shared_mcp_unsupported_entries_hide_private_labels_and_keep_a_reason() {
    let mut catalog = Catalog::default();
    add(&mut catalog, "Source", "private-example", "private-example", true);
    add(&mut catalog, "Source", "other-example", "Bearer other-example", true);
    let (preview, _) = catalog.preview().unwrap();
    assert_eq!(preview.entries.len(), 2);
    assert!(
        preview
            .entries
            .iter()
            .all(|row| !row.selectable && !row.detail.is_empty())
    );
    assert!(!serde_json::to_string(&preview).unwrap().contains("-example"));
}

#[test]
fn shared_mcp_an_expired_preview_or_repeated_row_saves_nothing() {
    let make = || {
        let mut catalog = Catalog::default();
        add(&mut catalog, "Source", "books", "example-private", true);
        catalog
    };
    let (preview, mut lease) = make().preview().unwrap();
    let mut selection = McpSelection {
        preview: preview.id,
        selected: ["first", "second"]
            .map(|name| McpChoice {
                index: 0,
                name: name.into(),
            })
            .into(),
    };
    let keys = MemoryKeyring::unlocked();
    assert_eq!(
        make().apply(&lease, selection.clone(), vec![], keys.as_ref()).err(),
        Some(EXPIRED)
    );
    selection.selected.pop();
    lease.expires = Instant::now();
    assert_eq!(
        make().apply(&lease, selection, vec![], keys.as_ref()).err(),
        Some(EXPIRED)
    );
    assert!(!keys.holds_value(r#"{"KEY":"example-private"}"#));
}

#[test]
fn shared_mcp_failed_batch_removes_staged_private_values() {
    let keys = MemoryKeyring::unlocked();
    let edits = ["first-example", "second-example"].map(|secret| McpChange::Save {
        expected: None,
        setup: McpSetup {
            name: "books".into(),
            target: McpTarget::Command {
                program: "books".into(),
                args: Vec::new(),
            },
            variables: vec!["KEY".into()],
            enabled: true,
            excluded: vec![],
        },
        values: [("KEY".into(), secret.into())].into(),
    });
    assert!(Change::batch(Vec::new(), edits, keys.as_ref()).is_err());
    assert!(!keys.holds_value(r#"{"KEY":"first-example"}"#));
    assert!(!keys.holds_value(r#"{"KEY":"second-example"}"#));
}

#[test]
fn shared_mcp_import_reports_invalid_files_without_showing_contents_or_following_links() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("private");
    fs::write(&original, r#"{"servers":{}}"#).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&original, &link).unwrap();
    let big = dir.path().join("large");
    fs::File::create(&big).unwrap().set_len(2 * 1024 * 1024 + 1).unwrap();
    let invalid = dir.path().join("invalid");
    fs::write(&invalid, "private-invalid").unwrap();
    let mut catalog = Catalog::default();
    let mut source = catalog.source("Source".into());
    let parse = |text: &str| serde_json::from_str::<Value>(text).ok();
    assert!(source.file(&original, parse).is_some());
    for path in [&link, &big, &invalid, &dir.path().join("missing")] {
        assert!(source.file(path, parse).is_none());
    }
    let (preview, _) = catalog.preview().unwrap();
    assert_eq!(preview.entries.len(), 3);
    assert!(
        preview
            .entries
            .iter()
            .all(|row| !row.selectable && !row.detail.is_empty())
    );
    assert!(!serde_json::to_string(&preview).unwrap().contains("private-invalid"));
}
