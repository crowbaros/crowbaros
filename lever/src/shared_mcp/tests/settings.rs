// SPDX-License-Identifier: MIT

use super::*;

#[test]
fn shared_mcp_settings_survive_tool_prompt_and_schema_definitions() {
    for (key, choice) in [
        ("LOG_LEVEL", "info"),
        ("LOG_LEVEL", "warn"),
        ("LOG_LEVEL", "debug"),
        ("OUTPUT_FORMAT", "markdown"),
        ("NODE_ENV", "production"),
        ("AWS_REGION", "us-east-1"),
        ("MODE", "search"),
        ("SEARCH_BY", "date"),
        ("MCP_SERVER_NAME", "my-books"),
        ("DB_NAME", "books"),
        ("FLAG", "required"),
        ("FIELD", "name"),
        ("MODE", "read"),
    ] {
        let values = [(key.into(), choice.into())].into();
        let mut list = json!({"jsonrpc":"2.0","id":7,"result":{
            "tools":[{"name":format!("export_{choice}"),"inputSchema":{
                "type":"object","properties":{(choice):{"type":"string","enum":[choice,"other"],"default":choice}},
                "required":[choice]},"annotations":{"readOnlyHint":true,"destructiveHint":false}}],
            "prompts":[{"name":"ask","arguments":[{"name":choice,"required":true}]}],
            "serverInfo":{"name":"my-books","version":"1"},
            "contents":[{"uri":"note://1","mimeType":"text/markdown","text":"Hello"}]
        }});
        let expected = list.clone();
        assert_eq!(redact(&mut list, &values), Ok(()), "{key}");
        assert_eq!(list, expected, "{key}");
    }
    let values = [
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("FIELD".into(), "name".into()),
        ("FLAG".into(), "required".into()),
    ]
    .into();
    let mut prompts = json!({"jsonrpc":"2.0","id":1,"result":{"prompts":[{"name":"note","arguments":[
        {"name":"text","required":true,"description":"Input text"}
    ]}]}});
    redact(&mut prompts, &values).unwrap();
    assert_eq!(
        prompts["result"]["prompts"][0]["arguments"][0],
        json!({"name":"text","required":true,"description":"Input [redacted]"})
    );
}

#[test]
fn shared_mcp_text_boundaries_preserve_words_but_not_private_substrings() {
    let values = [
        ("LOG_LEVEL".into(), "info".into()),
        ("MODE".into(), "read".into()),
        ("API_KEY".into(), "dummy-private".into()),
        ("UNLABELED".into(), "opaque-example".into()),
        ("ROOT".into(), "/srv/library".into()),
    ]
    .into();
    let mut log = json!({"jsonrpc":"2.0","method":"notifications/message","params":{
        "level":"info","data":"info: read information already in /srv/library/a; xdummy-privatey xopaque-exampley"
    }});
    redact(&mut log, &values).unwrap();
    assert_eq!(
        log["params"],
        json!({"level":"info","data":"[redacted]: [redacted] information already in [redacted]/a; x[redacted]y x[redacted]y"})
    );
}

#[test]
fn shared_mcp_safely_refuses_private_names_and_colliding_dynamic_fields() {
    let values = [
        ("API_KEY".into(), "example-private".into()),
        ("PASSWORD".into(), "other-private".into()),
    ]
    .into();
    for result in [
        json!({"prompts":[{"name":"ask","arguments":[{"name":"example-private","required":true}]}]}),
        json!({"structuredContent":{"example-private":"one","other-private":"two"}}),
        json!({"structuredContent":{"example-private":"one","[redacted]":"two"}}),
    ] {
        let mut msg = json!({"jsonrpc":"2.0","id":1,"result":result});
        let reason = redact(&mut msg, &values).unwrap_err();
        assert!(!reason.contains("example-private") && !reason.contains("other-private"));
    }
}

#[test]
fn shared_mcp_accepts_benign_commands_and_recognizes_credential_labels() {
    for word in ["token-counter", "auth-docs", "secret-santa"] {
        let target = McpTarget::Command {
            program: "npx".into(),
            args: vec![
                "-y".into(),
                word.into(),
                "--no-auth".into(),
                "--token-limit".into(),
                "--header-row".into(),
            ],
        };
        let configured = McpSetup {
            name: word.into(),
            target,
            ..setup()
        };
        assert_eq!(validation::validate_setup(&configured), Ok(()), "{word}");
    }
    for flag in [
        "pass",
        "passphrase",
        "pwd",
        "license-key",
        "app-key",
        "appKey",
        "APIToken",
        "secrets",
        "tokens",
        "jwt",
        "signing-key",
        "encryption-key",
        "account-key",
        "storage-key",
        "session-key",
        "secretKey",
        "API_KEY",
    ] {
        for args in [
            vec![format!("--{flag}"), "dummy".into()],
            vec![format!("--{flag}=dummy")],
            vec![format!("{flag}=dummy")],
        ] {
            let target = McpTarget::Command {
                program: "books".into(),
                args,
            };
            assert!(
                validation::validate_setup(&McpSetup { target, ..setup() }).is_err(),
                "{flag}"
            );
        }
    }
}

#[test]
fn shared_mcp_recognizes_public_syntax_only_in_its_expected_context() {
    for (key, value, program, args, expected) in [
        ("DEBUG", "1", "npx", vec!["-y", "book-server@1.2.0"], true),
        ("DEBUG", "1", "npx", vec!["@example/book-server@1"], true),
        ("DEBUG", "1", "uvx", vec!["book-server@1"], true),
        ("PYTHONUNBUFFERED", "1", "npx", vec!["book-server@1"], true),
        ("MCP_TRANSPORT", "stdio", "books", vec!["stdio"], true),
        ("LOG_LEVEL", "info", "server", vec!["--log-level", "info"], true),
        ("LOG_LEVEL", "info", "server", vec!["--other", "info"], false),
        ("PORT", "3000", "server", vec!["--port=3000"], true),
        ("DB_NAME", "books", "server", vec![], true),
        ("KEY", "books", "server", vec![], false),
        ("DB_NAME", "books", "server", vec!["--unknown", "books"], false),
        (
            "CUSTOM",
            "sample-private",
            "server",
            vec!["--mode=sample-private"],
            false,
        ),
        ("KEY", "1", "uvx", vec!["book-server@1.2.0"], false),
        ("ROOT", "/srv/library", "server", vec!["/srv/library/books"], false),
        (
            "LOG_LEVEL",
            "sample-private",
            "server",
            vec!["--log-level", "sample-private"],
            false,
        ),
    ] {
        let target = McpTarget::Command {
            program: program.into(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
        };
        let configured = McpSetup {
            target,
            variables: vec![key.into()],
            ..setup()
        };
        let values = [(key.into(), value.into())].into();
        let allowed = validation::validate_setup(&configured)
            .and_then(|()| validation::validate_values(&configured, &values))
            .is_ok();
        assert_eq!(allowed, expected, "{key} {args:?}");
    }
}

#[test]
fn shared_mcp_keeps_all_headers_private_even_for_a_word_in_the_address() {
    for key in ["X-Env", "Authorization", "MODE"] {
        let server = McpSetup {
            variables: vec![key.into()],
            target: McpTarget::Http {
                address: "https://prod.example.org/mcp".into(),
            },
            ..setup()
        };
        let values = [(key.into(), "prod".into())].into();
        assert!(validation::validate_values(&server, &values).is_err());
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{"prod":"xprody"}}});
        masking::redact_http(&mut reply, &values).unwrap();
        assert_eq!(
            reply["result"]["structuredContent"],
            json!({"[redacted]":"x[redacted]y"})
        );
    }
}

proptest! {
    #[test]
    fn shared_mcp_unknown_variables_cannot_be_copied_as_public_choices(
        key in "(UNLABELED|API_KEY|ACCESS_TOKEN|PASSWORD|SECRET_NAME|PRIVATE_KEY|CUSTOM|COOKIE)",
        word in "[a-z]{4,15}"
    ) {
        let values=[(key.clone(),word.clone().into())].into();
        let mut response=json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":word.clone(),"inputSchema":{"type":"object"}}]}});
        prop_assert!(redact(&mut response,&values).is_err());
        let mut configured=setup();
        configured.name=word.clone();
        configured.variables=vec![key];
        prop_assert!(validation::validate_values(&configured,&values).is_err());
        configured.name="books".into();
        configured.target=McpTarget::Command{program:"server".into(),args:vec![format!("--mode={word}")]};
        prop_assert!(validation::validate_values(&configured,&values).is_err());
    }
}

#[test]
fn shared_mcp_matches_only_credential_words_in_option_names() {
    let mut rejected = Vec::new();
    for args in [
        vec!["--compat"],
        vec!["--compat-mode"],
        vec!["--bypass-cache"],
        vec!["--no-headers"],
        vec!["--max-tokens", "1000"],
        vec!["--max-tokens=20"],
        vec!["--primary-key", "id"],
    ] {
        let target = McpTarget::Command {
            program: "books".into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        };
        if validation::validate_setup(&McpSetup { target, ..setup() }).is_err() {
            rejected.push(args);
        }
    }
    assert!(rejected.is_empty(), "{rejected:?}");
}

proptest! {
    #[test]
    fn shared_mcp_compound_credential_labels_are_private_across_word_styles(
        prefix in "(Http|API|Custom|Service|Session|Client)",
        credential in "(Key|Token|Password|Secret|Passcode|Creds|Credentials|Header|Jwt|Cookie)",
        suffix in "(Raw|Data|Value|Hash|File|Path|Env|Source)",
        separator in "(|_|-|\\.)"
    ) {
        let label = format!("{prefix}{separator}{credential}{separator}{suffix}");
        for args in [
            vec![format!("--{label}"),"dummy-private".into()],
            vec![format!("--{label}=dummy-private")],
            vec![format!("{label}=dummy-private")],
        ] {
            let target=McpTarget::Command{program:"books".into(),args};
            let saved=McpSetup{target,..setup()};
            prop_assert!(validation::validate_setup(&saved).is_err(),"{}",label);
        }
    }
}

#[test]
fn shared_mcp_limit_flags_do_not_exempt_private_values_or_compound_credentials() {
    for arg in [
        "--max-tokens=dummy-private",
        "--no-auth=dummy-private",
        "--primary-key=dummy-private",
        "--primary-key=sk-example_id",
        "--vendorKeyHash=dummy-private",
        "--vendorkey=dummy-private",
        "--auth-token-limit=100",
        "--header-row=dummy-private",
    ] {
        let target = McpTarget::Command {
            program: "books".into(),
            args: vec![arg.into()],
        };
        assert!(
            validation::validate_setup(&McpSetup { target, ..setup() }).is_err(),
            "{arg}"
        );
    }
}

#[test]
fn shared_mcp_paths_and_ordinary_flag_words_are_not_credential_labels() {
    let mut rejected = Vec::new();
    for arg in [
        "--compat",
        "--bypass-cache",
        "--compass",
        "--hotkey",
        "--hotkeys",
        "--keyboard",
        "--enable-hotkeys",
        "--monkey",
        "/srv/auth/books:/books",
        "/srv/keys/books:/books",
        "--volume=/srv/auth/books:/books",
    ] {
        let target = McpTarget::Command {
            program: "docker".into(),
            args: vec!["run".into(), arg.into(), "books".into()],
        };
        if validation::validate_setup(&McpSetup { target, ..setup() }).is_err() {
            rejected.push(arg);
        }
    }
    assert!(rejected.is_empty(), "{rejected:?}");
}

#[test]
fn shared_mcp_saving_service_labels_requires_a_matching_name_or_recognized_package() {
    for (key, value, name, program, args, accepted) in [
        ("POSTGRES_USER", "postgres", "postgres", "books", vec![], true),
        (
            "POSTGRES_USER",
            "postgres",
            "books",
            "npx",
            vec!["-y", "postgres-mcp"],
            true,
        ),
        (
            "POSTGRES_USER",
            "postgres",
            "postgres",
            "npx",
            vec!["postgres-mcp@1.2.3"],
            true,
        ),
        (
            "POSTGRES_USER",
            "postgres",
            "books",
            "npx",
            vec!["mypostgres-mcp"],
            false,
        ),
        (
            "POSTGRES_USER",
            "postgres",
            "books",
            "books",
            vec!["postgres-mcp"],
            false,
        ),
        (
            "POSTGRES_USER",
            "postgres",
            "books",
            "npx",
            vec!["books", "--arg=postgres"],
            false,
        ),
        ("POSTGRES_USER", "someone", "someone", "books", vec![], false),
        ("LATEST_USER", "latest", "books", "npx", vec!["books@latest"], false),
        ("POSTGRES_USER", "postgres", "mypostgres", "books", vec![], false),
        (
            "POSTGRES_PRIVATE_USER",
            "postgres",
            "postgres",
            "npx",
            vec!["postgres-mcp"],
            false,
        ),
        (
            "POSTGRES_TOKEN",
            "postgres",
            "postgres",
            "npx",
            vec!["postgres-mcp"],
            false,
        ),
    ] {
        let keys = MemoryKeyring::unlocked();
        let setup = McpSetup {
            name: name.into(),
            target: McpTarget::Command {
                program: program.into(),
                args: args.iter().map(|s| (*s).into()).collect(),
            },
            variables: vec![key.into()],
            ..setup()
        };
        let edit = McpChange::Save {
            expected: None,
            setup,
            values: [(key.into(), value.into())].into(),
        };
        assert_eq!(
            Change::prepare(vec![], edit, keys.as_ref()).is_ok(),
            accepted,
            "{key} {args:?}"
        );
    }
}

#[test]
fn shared_mcp_server_names_allow_only_known_service_components() {
    for (key, value, name, accepted) in [
        ("POSTGRES_USER", "postgres", "postgres-mcp", true),
        ("POSTGRES_USER", "postgres", "postgres", true),
        ("POSTGRES_USER", "postgres", "mypostgres-mcp", false),
        ("POSTGRES_USER", "someone", "someone-mcp", false),
        ("POSTGRES_PRIVATE_USER", "postgres", "postgres-mcp", false),
        ("POSTGRES_TOKEN", "postgres", "postgres-mcp", false),
    ] {
        let values = [(key.into(), value.into())].into();
        let mut init = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},
            "serverInfo":{"name":name,"version":"1.0"}}});
        let expected = init.clone();
        assert_eq!(redact(&mut init, &values).is_ok(), accepted, "{key}");
        if accepted {
            assert_eq!(init, expected);
        }
    }
}
