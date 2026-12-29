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
            start_with_session: false,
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

#[test]
fn shared_mcp_review_suggests_names_and_distinguishes_packages_and_addresses_without_private_values() {
    let mut catalog = Catalog::default();
    for (name, package) in [
        ("books.example", "book-server@1.0.0"),
        ("My Books", "other-server@9.9.9"),
    ] {
        let doc = json!({"servers":{(name):{"command":["npx","-y",package,"--folder","/private/example"]}}});
        catalog
            .source("Source".into())
            .servers(&doc, "servers", |entry| Definition::argv(&entry["command"], None));
    }
    for path in ["books", "magazines"] {
        let doc = json!({"servers":{"shelf":{"url":format!("https://example.org/{path}/mcp")}}});
        catalog
            .source("Source".into())
            .servers(&doc, "servers", |entry| Definition::http(&entry["url"], None));
    }
    for flag in [
        "--accessToken",
        "--clientSecret",
        "--pat",
        "--githubToken=example-private",
    ] {
        let doc = json!({"servers":{"bad":{"command":["server",flag,"example-private"]}}});
        catalog
            .source("Source".into())
            .servers(&doc, "servers", |entry| Definition::argv(&entry["command"], None));
    }
    add(&mut catalog, "Source", "sk-private.example", "example-key", true);
    let (preview, _) = catalog.preview().unwrap();
    let rows = &preview.entries;
    for row in &rows[..4] {
        assert!(row.selectable && is_valid_instance_id(&row.name), "{row:?}");
    }
    assert!(rows[0].detail.contains("book-server@1.0.0"));
    assert!(rows[1].detail.contains("other-server@9.9.9"));
    assert_ne!(rows[2].detail, rows[3].detail);
    assert!(rows[4..].iter().all(|row| !row.selectable));
    let public = serde_json::to_string(&preview).unwrap();
    for hidden in ["example-private", "/private/example", "sk-private", "example-key"] {
        assert!(!public.contains(hidden));
    }
}

#[test]
fn shared_mcp_review_saved_header_matches_and_locked_comparisons_leave_unrelated_choices_valid() {
    let keys = MemoryKeyring::unlocked();
    let saved = Change::prepare(
        vec![],
        McpChange::Save {
            expected: None,
            setup: McpSetup {
                name: "books".into(),
                target: McpTarget::Http {
                    address: "https://example.org/mcp".into(),
                },
                enabled: true,
                start_with_session: false,
                variables: vec!["Authorization".into()],
                excluded: vec![],
            },
            values: [("Authorization".into(), "Bearer example-private".into())].into(),
        },
        keys.as_ref(),
    )
    .unwrap()
    .servers;
    let inspect = |field: &str| {
        let mut catalog = Catalog::default();
        let doc = json!({"servers":{
            "books":{"url":"https://example.org/mcp","headers":{(field):"Bearer example-private"}},
            "plain":{"url":"https://example.org/public"}
        }});
        catalog.source("Source".into()).servers(&doc, "servers", |entry| {
            Definition::http(&entry["url"], entry.get("headers"))
        });
        catalog.compare(&saved, keys.as_ref());
        catalog
    };
    let (preview, _) = inspect("authorization").preview().unwrap();
    assert!(!preview.entries[0].selectable && preview.entries[0].detail.contains("Already"));
    keys.set_locked(true);
    let (preview, lease) = inspect("Authorization").preview().unwrap();
    let row = &preview.entries[0];
    assert!(!row.selectable && !row.conflict && row.detail.to_lowercase().contains("unlock"));
    keys.set_locked(false);
    let select = |index| McpSelection {
        preview: preview.id.clone(),
        selected: vec![McpChoice {
            index,
            name: "new".into(),
        }],
    };
    assert!(
        inspect("Authorization")
            .apply(&lease, select(0), saved.clone(), keys.as_ref())
            .is_err()
    );
    assert!(
        inspect("Authorization")
            .apply(&lease, select(1), saved.clone(), keys.as_ref())
            .is_ok()
    );
    keys.seed(
        &secrets::keyring_entry(&saved[0]).unwrap(),
        "variables",
        r#"{"Authorization":"Bearer different-example"}"#,
    );
    let (changed, _) = inspect("Authorization").preview().unwrap();
    assert!(changed.entries[0].selectable && changed.entries[0].conflict);
    assert_eq!(
        inspect("Authorization")
            .apply(&lease, select(0), saved.clone(), keys.as_ref())
            .err(),
        Some(EXPIRED)
    );
}

#[test]
fn shared_mcp_import_shows_public_packages_and_hides_unknown_arguments() {
    for (program, left, right) in [
        (
            "npx",
            vec!["-y", "book-server@1.0.0-beta.1"],
            vec!["-y", "other-server@2.0.0-rc.1"],
        ),
        (
            "npx",
            vec!["--package", "@example/book-server@1", "serve"],
            vec!["--package", "other-server", "serve"],
        ),
        ("uvx", vec!["book-server@1"], vec!["other-server@1"]),
        ("bunx", vec!["book-server"], vec!["other-server"]),
        (
            "docker",
            vec!["run", "-i", "example/books"],
            vec!["run", "-i", "example/other"],
        ),
        ("node", vec!["/opt/books/index.js"], vec!["/opt/other/index.js"]),
        ("python3", vec!["/opt/books.py"], vec!["/opt/other.py"]),
    ] {
        let mut catalog = Catalog::default();
        for args in [&left, &right] {
            let mut args = args.clone();
            args.extend(["--folder", "/private/example", "--other=hidden-value"]);
            let doc = json!({"servers":{"Basic Memory":{"command":program,"args":args}}});
            catalog.source("Source".into()).servers(&doc, "servers", |entry| {
                Definition::command(&entry["command"], entry.get("args"), None)
            });
        }
        let (preview, _) = catalog.preview().unwrap();
        let rows = &preview.entries;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter().all(|row| row.selectable && row.name == "Basic-Memory"),
            "{program}"
        );
        for (row, args) in rows.iter().zip([left, right]) {
            let expected = match program {
                "npx" => args[1],
                "docker" => args[2],
                "node" | "python3" => args[0].rsplit('/').next().unwrap(),
                _ => args[0],
            };
            assert!(
                row.detail.contains(expected) && row.detail.contains("--folder"),
                "{program}"
            );
        }
        assert_ne!(rows[0].detail, rows[1].detail, "{program}");
        let text = serde_json::to_string(&preview).unwrap();
        for part in ["/opt/", "/private/example", "hidden-value"] {
            assert!(!text.contains(part));
        }
    }
}

#[test]
fn shared_mcp_rejects_password_flags_before_preview_or_storage() {
    let keys = MemoryKeyring::unlocked();
    for flag in [
        "--pass",
        "--passphrase",
        "--pwd",
        "--APIToken",
        "--license-key",
        "--app-key",
        "--jwt",
        "--password-hash",
        "--session-key-data",
        "--http-header-value",
    ] {
        let inspect = || {
            let mut catalog = Catalog::default();
            let doc = json!({"servers":{"books":{"command":"books","args":[flag,"dummy-private"]}}});
            catalog.source("Source".into()).servers(&doc, "servers", |entry| {
                Definition::command(&entry["command"], entry.get("args"), None)
            });
            catalog
        };
        let (preview, lease) = inspect().preview().unwrap();
        assert!(!preview.entries[0].selectable, "{flag}");
        assert!(!serde_json::to_string(&preview).unwrap().contains("dummy-private"));
        let choice = McpSelection {
            preview: preview.id,
            selected: vec![McpChoice {
                index: 0,
                name: "books".into(),
            }],
        };
        assert!(inspect().apply(&lease, choice, vec![], keys.as_ref()).is_err());
    }
}

#[test]
fn shared_mcp_import_keeps_basic_credentials_out_of_renamed_servers() {
    use base64::Engine;
    let mut catalog = Catalog::default();
    let name = format!("Basic {}", super::super::STANDARD.encode("dummy:sample"));
    add(&mut catalog, "Source", &name, "example-private", true);
    let (preview, _) = catalog.preview().unwrap();
    assert!(!preview.entries[0].selectable);
    assert!(!serde_json::to_string(&preview).unwrap().contains(&name));
}

#[test]
fn shared_mcp_import_refuses_compound_credential_labels_with_attached_or_separate_values() {
    let mut accepted = Vec::new();
    for flag in [
        "--passwordHash",
        "--sessionKeyData",
        "--apiTokenRaw",
        "--APITokenRaw",
        "--api-keys",
        "--keys",
        "--creds",
        "--passcode",
        "--session_key_data",
        "--httpHeaderValue",
    ] {
        for args in [json!([flag, "dummy-private"]), json!([format!("{flag}=dummy-private")])] {
            let mut catalog = Catalog::default();
            let doc = json!({"servers":{"books":{"command":"books","args":args}}});
            catalog.source("Source".into()).servers(&doc, "servers", |entry| {
                Definition::command(&entry["command"], entry.get("args"), None)
            });
            let (preview, _) = catalog.preview().unwrap();
            assert!(!serde_json::to_string(&preview).unwrap().contains("dummy-private"));
            if preview.entries[0].selectable {
                accepted.push(flag);
            }
        }
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[test]
fn shared_mcp_import_explains_docker_environment_references_and_hides_unknown_flags() {
    let mut catalog = Catalog::default();
    let doc = json!({"servers":{
        "books":{"command":["docker","run","-i","--rm","-e","API_TOKEN","example/books"]},
        "pages":{"command":["server","--arg-dummy-private=hidden","--folder","/srv/example"]},
    }});
    catalog
        .source("Source".into())
        .servers(&doc, "servers", |entry| Definition::argv(&entry["command"], None));
    let (preview, _) = catalog.preview().unwrap();
    let docker = preview.entries.iter().find(|row| row.name == "books").unwrap();
    assert!(
        !docker.selectable && docker.detail.contains("variable"),
        "{}",
        docker.detail
    );
    let text = serde_json::to_string(&preview).unwrap();
    assert!(!text.contains("dummy-private") && !text.contains("API_TOKEN") && !text.contains("hidden"));
}

fn check_command(program: &str, args: Vec<String>, allowed: bool) {
    let keys = MemoryKeyring::unlocked();
    let mut catalog = Catalog::default();
    let doc = json!({"servers":{"books":{"command":program,"args":args}}});
    catalog.source("Source".into()).servers(&doc, "servers", |entry| {
        Definition::command(&entry["command"], entry.get("args"), None)
    });
    let (preview, _) = catalog.preview().unwrap();
    assert!(!serde_json::to_string(&preview).unwrap().contains("dummy-private"));
    let setup = McpSetup {
        name: "books".into(),
        target: McpTarget::Command {
            program: program.into(),
            args,
        },
        variables: vec![],
        enabled: true,
        start_with_session: false,
        excluded: vec![],
    };
    let save = Change::prepare(
        vec![],
        McpChange::Save {
            expected: None,
            setup,
            values: Values::new(),
        },
        keys.as_ref(),
    );
    assert_eq!(preview.entries[0].selectable, allowed);
    assert_eq!(save.is_ok(), allowed);
}

#[test]
fn shared_mcp_assignments_next_to_paths_stay_private_on_import_and_save() {
    for argument in [
        "Data Source=/srv/books.sqlite;Password=dummy-private",
        "--connection=Host=/var/run/postgresql;Password=dummy-private",
        "--options=path=/srv/books,password=dummy-private",
        "--options=path=/srv/books&password=dummy-private",
        "--set=auth/token=dummy-private",
    ] {
        check_command("books", vec![argument.into()], false);
    }
    for mount in [
        vec!["-v", "/srv/auth/books:/books"],
        vec!["--volume=/srv/auth/books:/books"],
    ] {
        let args = std::iter::once("run")
            .chain(mount)
            .chain(["books"])
            .map(str::to_owned)
            .collect();
        check_command("docker", args, true);
    }
}

#[test]
fn shared_mcp_joined_password_and_auth_labels_cannot_be_imported_or_saved() {
    for label in [
        "dbpass",
        "userpass",
        "rootpass",
        "dbpwd",
        "userpwd",
        "oauth",
        "basicauth",
        "httpauth",
        "ghpat",
        "githubpat",
        "DBPASS",
        "clientjwt",
        "servicecreds",
        "dbPass",
        "db-pass",
    ] {
        for args in [
            vec![format!("--{label}"), "dummy-private".into()],
            vec![format!("--{label}=dummy-private")],
        ] {
            check_command("books", args, false);
        }
    }
}

proptest! {
    #[test]
    fn shared_mcp_connection_options_detect_private_assignments_after_a_path(
        path in "/srv/[a-z]{3,16}(/[a-z]{1,12}){0,3}",
        delimiter in "(;|,|&)",
        label in "(Password|secret|SessionKey|token|dbpwd|auth/token)",
    ) {
        let argument=format!("--connection=path={path}{delimiter}{label}=dummy-private");
        check_command("books",vec![argument],false);
    }
}

#[test]
fn shared_mcp_scoped_service_packages_validate_the_name_separately_from_the_scope() {
    for (arg, allowed) in [
        ("@example/postgres-mcp", true),
        ("@postgres-tools/books", true),
        ("@postgres-tools/postgres-mcp", true),
        ("@my-postgres/books", false),
        ("--package=@example/postgres-mcp@1.2.3", true),
        ("@postgres/books", false),
        ("@mypostgres/postgres-mcp", false),
        ("@example/mypostgres-mcp", false),
        ("@example/postgres-mcp@postgres", false),
    ] {
        let mut catalog = Catalog::default();
        let doc = json!({"servers":{"books":{"command":"npx","args":[arg],"env":{"POSTGRES_USER":"postgres"}}}});
        catalog.source("Source".into()).servers(&doc, "servers", |entry| {
            Definition::command(&entry["command"], entry.get("args"), entry.get("env"))
        });
        let (preview, _) = catalog.preview().unwrap();
        let setup = McpSetup {
            name: "books".into(),
            target: McpTarget::Command {
                program: "npx".into(),
                args: vec![arg.into()],
            },
            variables: vec!["POSTGRES_USER".into()],
            enabled: true,
            start_with_session: false,
            excluded: vec![],
        };
        let edit = McpChange::Save {
            expected: None,
            setup,
            values: [("POSTGRES_USER".into(), "postgres".into())].into(),
        };
        let keys = MemoryKeyring::unlocked();
        let saved = Change::prepare(vec![], edit, keys.as_ref()).is_ok();
        assert_eq!((preview.entries[0].selectable, saved), (allowed, allowed), "{arg}");
    }
}
