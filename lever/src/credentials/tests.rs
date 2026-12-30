mod shared_arguments;
mod shared_commands;
mod shared_context;
mod shared_examples;
mod shared_invocations;
mod shared_syntax;
mod shared_values;

use super::*;
use proptest::prelude::*;

#[test]
fn shared_quoted_assignments_keep_delimiters_inside_the_value() {
    let mut missed = Vec::new();
    for delimiter in ['&', ';', '#', ',', '[', ']', '?', '!', '.', '*'] {
        for text in [
            format!("export PASSWORD='{delimiter}example-private'"),
            format!("export PASSWORD=\"{delimiter}example-private\""),
            serde_json::json!({"password":format!("{delimiter}example-private")}).to_string(),
        ] {
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_project_actions_allow_the_same_public_options_in_compact_and_pretty_json() {
    for option in [
        "--token-limit 10",
        "--header-row 1",
        "--primary-key user_id",
        "--max-tokens 9",
    ] {
        let action = serde_json::json!({
            "name":"Guide","icon":"pencil","pinned":false,
            "actions":[{"id":"check","name":"Check","command":format!("tool {option}")}]
        });
        let preferences = crowbar_protocol::lever::ProjectPreferences::read(&action.to_string()).unwrap();
        for text in [
            serde_json::to_string_pretty(&preferences).unwrap(),
            serde_json::to_string(&preferences).unwrap(),
        ] {
            assert!(!in_definition(&text), "{text}");
        }
    }
}

#[test]
fn shared_fields_keep_plain_and_quoted_passwords_across_markup() {
    let missed: Vec<_> = [
        "DB_PASSWORD=\"#example-private\"",
        "PASSWORD=#example-private",
        "Password:\n```\nexample-private\n```",
        "> Password:\n> example-private",
        "> Bearer\n> example-private",
        "Basic\n```\nYTpi\n```",
        "password: true",
        "Password: false",
        "Authorization: token example-private",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_examples_allow_headings_switches_empty_arguments_and_references() {
    let blocked: Vec<_> = [
        "Passwords: never write them down.",
        "Passphrases: choose several words.",
        "Cookies: accept only essential ones.",
        "requires_auth: false",
        "show_headers: true",
        "GH_TOKEN=\"\" gh auth login",
        "GH_TOKEN='' gh auth login",
        "Authorization: token $GITHUB_TOKEN",
        "GH_TOKEN=$(gh auth token)",
        "GH_TOKEN=\"$(gh auth token)\"",
        "TOKEN: ${{ secrets.GITHUB_TOKEN }}",
        "TOKEN: '${{ secrets.GITHUB_TOKEN }}'",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn shared_references_do_not_exempt_literals_in_a_password() {
    let missed: Vec<_> = [
        "PASSWORD='<example-private'",
        "PASSWORD='>example-private'",
        "PASSWORD=\">example-private\"",
        "PASSWORD=$(printf example-private)",
        "PASSWORD=$(gh auth token)-example-private",
        "PASSWORD=$(gh auth token-other)",
        "PASSWORD=${{ secrets.GITHUB_TOKEN }}-example-private",
        "PASSWORD=${{ 'example-private' }}",
        "PASSWORD=$TOKEN#example-private",
        "PASSWORD=$TOKEN;example-private",
        r#"{"headers":{"token":"example-private"}}"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_jwt_markers_are_independent_of_field_order() {
    for header in ["eyJhbGciOiJleGFtcGxlIn0", "eyJ0eXAiOiJKV1QifQ"] {
        assert!(in_definition(&format!("Use {header}.example.signature.")), "{header}");
    }
}

#[test]
fn shared_json_references_end_at_the_closing_quote() {
    let blocked: Vec<_> = [
        r#"{"token":"$TOKEN"}"#,
        r#"{"token": "$TOKEN"}"#,
        r#"{"token":"${TOKEN}"}"#,
        r#"{"Authorization": "Bearer $TOKEN"}"#,
        r#"{"Authorization":"Bearer $TOKEN"}"#,
        r#"{"headers":{"token":"$TOKEN"}}"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    assert!(in_definition(r#"{"token":"example-private"}"#));
    assert!(in_definition(r#"{"Authorization":"Bearer example-private"}"#));
}

#[test]
fn shared_url_credentials_end_before_an_unrelated_address() {
    let blocked: Vec<_> = [
        "[https://example.org](mailto:alice@example.org)",
        r#"{"url":"https://example.org","email":"alice@example.org"}"#,
        "https://[::1]/example",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for url in [
        "https://person:example-private@[::1]/example",
        "[https://example.org](https://person:example-private@example.org)",
        "https://person:example,private@example.org",
    ] {
        assert!(in_definition(url), "{url}");
    }
}

#[test]
fn shared_option_warnings_end_at_the_sentence_boundary() {
    for text in [
        "Never use `--password`. Read credentials from stdin.",
        "Avoid `--password`! Read credentials from stdin.",
        "Why pass `--password`? Use a file instead.",
    ] {
        assert!(!in_definition(text), "{text}");
    }
    for text in ["Run `--password example-private`.", "Run `--password` example-private."] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn shared_prose_references_and_public_identifiers_are_not_credentials() {
    let blocked: Vec<_> = [
        "Headers: use level-2 headings.",
        "Shortcut keys: Ctrl+K",
        "Secrets: keep them in the password manager.",
        "Never put a bearer token in a URL.",
        "Never share a bearer token.",
        "Use bearer tokens.",
        "Refer to bearer auth or bearer authentication.",
        "Authorization: Bearer $TOKEN",
        "Authorization: Basic `${AUTH}`",
        "A standard-bearer for the team.",
        "https://git.example.org",
        "Never pass --password on the command line.",
        "gh auth login --with-token < \"$file\"",
        "KEY=op://vault/item/field op run -- program",
        "TOKEN=$TOKEN",
        "Use --password <password>.",
        "Use --no-auth or --no-headers.",
        "Usage: --token-limit 10 --max-tokens 100 --header-row 1 --primary-key user_id",
        "ssh://git@example.org/org/repo.git",
        "https://example.org/commit/0123456789abcdef0123456789abcdef01234567",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "machine/agent1234567890123456789012345678900/instructions/style.md",
        "0123456789012345678901234567890123456789012",
        r#"{"switches": {"show_headers": true, "fast_pass": false}}"#,
        r#"{"switches":{"fast_pass":true,"show_headers":false}}"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn shared_prose_still_rejects_values_and_password_urls() {
    for text in [
        "Bearer example-private",
        "Set password: example-private",
        "Set password: example",
        "Set service_token: example",
        "email: private; password=example-private",
        "Use --password example-private",
        "Use --user=person:example-private",
        "Use --token-limit example-private",
        "https://example.org/#access_token=example-private",
        "https://example-private@example.org/repo",
        "ssh://git:example-private@example.org/org/repo.git",
        "Authorization: Bearer example-private",
        "alias deploy='TOKEN=example-private ./deploy'",
        "TOKEN = 0123456789abcdef0123456789abcdef01234567",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn shared_private_values_stay_private_when_the_label_is_formatted() {
    for marker in ["**", "*", "_", "__", "`", "~~"] {
        for label in ["Password", "service_token", "Authorization"] {
            for field in [format!("{marker}{label}:{marker}"), format!("{marker}{label}{marker}:")] {
                for value in ["example-private", "example"] {
                    let text = format!("{field} {value}");
                    assert!(in_definition(&text), "{text}");
                }
            }
        }
    }
}

#[test]
fn shared_tokens_with_recognized_prefixes_need_no_label() {
    let missed: Vec<_> = ["gho_", "ghu_", "ghs_", "ghr_", "glpat-", "npm_"]
        .into_iter()
        .filter(|prefix| !in_definition(&format!("Sign in with {prefix}{}.", "abc123".repeat(6))))
        .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_emphasis_keeps_prefixed_tokens_private() {
    for marker in ["", "*", "**", "_", "__", "`"] {
        for prefix in ["gho_", "npm_", "glpat-", "ghp_"] {
            let text = format!("Use {marker}{prefix}{}{marker}.", "abc123".repeat(6));
            assert!(in_definition(&text), "{marker} {prefix}");
        }
    }
}

#[test]
fn shared_emphasis_keeps_options_private() {
    for marker in ["", "*", "**", "_", "__", "`"] {
        assert!(in_definition(&format!("{marker}--password example-private{marker}")));
        assert!(in_definition(&format!("{marker}--password{marker} example-private")));
    }
}

#[test]
fn shared_emphasis_keeps_environment_references_distinct_from_basic_credentials() {
    for marker in ["", "*", "**", "_", "__", "`"] {
        assert!(!in_definition(&format!("Authorization: Basic {marker}$YTpi{marker}")));
    }
}

#[test]
fn shared_url_parameters_and_documented_options_are_checked_individually() {
    let blocked: Vec<_> = [
        "https://example.org/api?token=$TOKEN&page=1",
        "https://example.org/api?token=&page=1",
        "https://example.org/api?token=${TOKEN}&page=1",
        "Authorization: Bearer <token>",
        "Authorization: Bearer op://vault/item/field",
        "Use Bearer headers.",
        "Use --token-limit=10.",
        "Pass `--token-limit=10`.",
        "Use --primary-key user_id.",
        "Use NPM_TOKEN=$NPM_TOKEN and npm_config_registry.",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn shared_camel_case_labels_and_individual_url_parameters_do_not_hide_credentials() {
    let missed: Vec<_> = [
        "serviceApiKey: example",
        "AccessToken: example",
        "APIKey: example",
        "https://example.org/api?token=example-private&page=1",
        "https://example.org/api?token=$TOKEN&otherToken=example-private",
        "https://example.org/api?token=&page=1#access_token=example-private",
        "Use `--token-limit=example-private`.",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_options_links_and_labelled_values_are_checked_inside_markdown_and_json() {
    let missed: Vec<_> = [
        "**Password:** example2",
        "**API key:** 8f3a91c2",
        "**password**: example",
        "`password: example`",
        "`--password example2`",
        r#""args": ["--token", "example2"]"#,
        r#"{"args":["--token","example2"]}"#,
        "[https://git.example.org](https://person:example-private@git.example.org/a)",
        "Authorization: Bearer example-private",
        "Authorization: Basic YTpi",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn shared_basic_credentials_stay_private_in_prose_and_markdown() {
    for text in [
        "Use Basic YTpi.",
        "Use (Basic YTpi), then stop.",
        "Use `Basic YTpi`.",
        "Use **Basic** _YTpi_.",
        "Use Basic YTpiZQ==!",
        "Use Basic YTpi…",
    ] {
        assert!(in_definition(text), "{text}");
    }
    assert!(!in_definition("Review the Basic steps and run the check."));
}

proptest! {
    #[test]
    fn shared_explicit_passwords_stay_private_across_block_markup(value in "[#&;,!?_][A-Za-z0-9]{1,40}") {
        for prefix in ["Password:\n```\n", "> Password:\n> ", "Password: ", "export DB_PASSWORD="] {
            for quote in ["", "\"", "'"] {
                let text = format!("{prefix}{quote}{value}{quote}");
                prop_assert!(in_definition(&text), "{}", text);
            }
        }
    }

    #[test]
    fn shared_labelled_passwords_cannot_be_hidden_by_emphasis(value in "[a-zA-Z0-9]{1,64}") {
        for marker in ["*", "**", "`"] {
            prop_assert!(in_definition(&format!("{marker}Password:{marker} {value}")), "value after emphasis");
            prop_assert!(in_definition(&format!("{marker}Password{marker}: {value}")), "emphasized label");
        }
    }

    #[test]
    fn shared_assignments_stay_private_after_a_delimiter(prefix in r"\S{0,64}") {
        for delimiter in ['=', ':', '#'] {
            let text = format!("{prefix}{delimiter}TOKEN=example-private");
            prop_assert!(in_definition(&text));
        }
    }
}
