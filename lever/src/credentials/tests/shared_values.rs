use super::*;

#[test]
fn quotes_preserve_the_punctuation_in_passwords() {
    let mut missed = Vec::new();
    for value in [
        "$ummer2026!",
        "$TOKEN.",
        "$TOKEN?",
        "$TOKEN;",
        "$TOKEN*",
        "$TOKEN)",
        "$TOKEN#",
    ] {
        for text in [
            serde_json::json!({"password":value}).to_string(),
            format!("PASSWORD='{value}'"),
            format!("Use --password \"{value}\""),
            format!("Authorization: Bearer \"{value}\""),
        ] {
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn url_credentials_are_checked_independently_of_the_user_name() {
    let missed: Vec<_> = [
        r#"curl "https://${USER}:example-private@example.org/repo""#,
        "postgres://${DB_USER}:example-private@db.example.org/app",
        "https://${GIT_USER}:example-private@git.example.org/repo.git",
        "https://<user>:example-private@example.org",
        "https://oauth2:${TOKEN}-example-private@example.org",
        "https://oauth2:$TOKEN!@example.org",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_url_can_use_a_complete_environment_reference_for_its_password() {
    for text in [
        "https://oauth2:${TOKEN}@example.org",
        "https://oauth2:$TOKEN@example.org",
    ] {
        assert!(!in_definition(text), "{text}");
    }
}

#[test]
fn a_map_of_header_references_must_have_no_literal_values() {
    let mut blocked = Vec::new();
    for headers in [
        serde_json::json!({"token":"$TOKEN","key":"$KEY"}),
        serde_json::json!({"Authorization":"Bearer $TOKEN"}),
        serde_json::json!({"Authorization":"Bearer ${TOKEN}","X-Api-Key":"$KEY"}),
    ] {
        let object = serde_json::json!({"headers":headers});
        for text in [object.to_string(), serde_json::to_string_pretty(&object).unwrap()] {
            if in_definition(&text) {
                blocked.push(text);
            }
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for headers in [
        serde_json::json!({"token":"$TOKEN","key":"example-private"}),
        serde_json::json!({"Authorization":"Bearer example-private","key":"$KEY"}),
        serde_json::json!({"token":"$TOKEN","X-Custom":"example-private"}),
    ] {
        let object = serde_json::json!({"headers":headers});
        for text in [object.to_string(), serde_json::to_string_pretty(&object).unwrap()] {
            assert!(in_definition(&text), "{text}");
        }
    }
}

#[test]
fn a_placeholder_needs_a_closing_bracket_on_the_same_line() {
    let blocked: Vec<_> = [
        "API_KEY=<your API key>",
        "Use --password <your password>.",
        "Authorization: Bearer <your token>",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "PASSWORD='<example-private'",
        "PASSWORD=<example-private\n> Continue",
        "PASSWORD=<your password>example-private",
        "Authorization: Bearer <your token>example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_form_parameter_reference_requires_another_field_after_the_ampersand() {
    let blocked: Vec<_> = [
        r#"curl -d "client_secret=$CLIENT_SECRET&grant_type=client_credentials""#,
        r#"curl -d "client_secret=${CLIENT_SECRET}&mode=read""#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "PASSWORD=$TOKEN&example-private",
        "client_secret=example-private&mode=read",
        "client_secret=$TOKEN&api_key=example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn redirection_and_header_wildcards_do_not_look_ahead_to_unrelated_values() {
    let blocked: Vec<_> = [
        "gpg --export-secret-keys > backup.asc",
        "Access-Control-Allow-Headers: *\nContent-Type: text/plain",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    assert!(in_definition("> Password:\n> example-private"));
    assert!(in_definition("Password:\n```\nexample-private\n```"));
}

#[test]
fn complete_references_work_in_authorization_headers_and_wrapped_snippets() {
    let blocked: Vec<_> = [
        "Authorization: Bearer $(gh auth token)",
        "Authorization: Bearer ${{ secrets.GITHUB_TOKEN }}",
        r#"`{"token":"$TOKEN"}`"#,
        r#"'{"token":"$TOKEN"}'"#,
        "Run `GH_TOKEN=$(gh auth token)`.",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "Authorization: Bearer $(gh auth token)-example-private",
        "Authorization: Bearer ${{ secrets.GITHUB_TOKEN }}-example-private",
        "Authorization: Bearer $(echo example-private)",
        "Run `GH_TOKEN=$(gh auth token)-example-private`.",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn sentence_wrappers_and_code_spans_leave_complete_references_intact() {
    let blocked: Vec<_> = [
        r#"Send `{"token":"$TOKEN"}` in the body."#,
        r#"curl -d '{"token":"$TOKEN"}'"#,
        r#"Send {"token":"$TOKEN"}."#,
        r#"Send `{"Authorization":"Bearer $TOKEN"}` in the header."#,
        r#"Use `{"headers":{"token":"$TOKEN"}}` here."#,
        r#"Example: `{"actions":[{"id":"check","name":"Check","command":"tool --token-limit 10"}]}`"#,
        r#"Run `GH_TOKEN=""` gh auth login"#,
        "Authorization: token $(gh auth token)",
        r#"{"token":"${{ secrets.GITHUB_TOKEN }}"}"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn quoted_references_must_cover_the_whole_value() {
    let missed: Vec<_> = [
        r#"PASSWORD="$(gh auth token) example-private""#,
        "TOKEN: '${{ secrets.GITHUB_TOKEN }} example-private'",
        "TOKEN: '$TOKEN example-private'",
        r#"{"token":"${{ secrets.GITHUB_TOKEN }} example-private"}"#,
        r#"{"Authorization":"Bearer $TOKEN example-private"}"#,
        r#"{"password":"$TOKEN,example-private"}"#,
        r#"{"password":"$TOKEN[example-private]"}"#,
        r#"PASSWORD="$TOKEN"example-private"#,
        r#"PASSWORD='$TOKEN!"#,
        r#"PASSWORD='${{ secrets.KEY }}""#,
        r#"PASSWORD="$(gh auth token)'"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

proptest! {
    #[test]
    fn a_private_suffix_never_turns_into_a_complete_quoted_reference(
        suffix in "[!@#?&.,;_!?:*=()@<> \\[\\]A-Za-z0-9]{1,16}",
    ) {
        for reference in ["${TOKEN}", "$(gh auth token)", "${{ secrets.TOKEN }}"] {
            let value = format!("{reference}{suffix}");
            for text in [
                serde_json::json!({"password": &value}).to_string(),
                serde_json::json!({"Authorization": format!("Bearer {value}")}).to_string(),
                format!("PASSWORD='{value}'"),
                format!("--password \"{value}\""),
            ] {
                prop_assert!(in_definition(&text), "{}", text);
            }
        }
    }

    #[test]
    fn url_passwords_stay_private_with_template_usernames(
        username in "[A-Z][A-Z0-9_]{0,14}", password in "[a-zA-Z0-9_-]{1,32}",
    ) {
        for user in [format!("${{{username}}}"), format!("<{username}>"), username] {
            let text = format!("https://{user}:{password}@example.org/repo");
            prop_assert!(in_definition(&text), "{}", text);
        }
    }
}

#[test]
fn a_code_fence_only_skips_its_marker_and_language() {
    let missed: Vec<_> = [
        "```PASSWORD=example-private```",
        "~~~PASSWORD=example-private~~~",
        "```json{\"password\":\"example-private\"}```",
        "Basic\n```text\nYTpi\n```",
        "Password:\n```example-private```",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn code_spans_and_bare_assignments_do_not_discard_literal_punctuation() {
    let missed: Vec<_> = [
        "export PASSWORD=$ummer2026! program",
        "PASSWORD=$(gh auth token)! program",
        "TOKEN=${{ secrets.KEY }}! program",
        "Password: `$ummer2026!`",
        "Password: **$ummer2026!**",
        "Use `--password $ummer2026!`.",
        "Authorization: Bearer `$ummer2026!`",
        "PASSWORD=$TOKEN,example-private program",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn each_written_header_must_be_safe_even_if_a_later_one_has_the_same_name() {
    for text in [
        r#"{"headers":{"X-Custom":"example-private","X-Custom":"$TOKEN"}}"#,
        r#"{"headers":{"X-Custom":"$TOKEN","X-Custom":"example-private"}}"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn quoted_shell_references_must_end_the_assigned_value() {
    let mut missed = Vec::new();
    for reference in ["$(gh auth token)", "$TOKEN", "${TOKEN}", "${{ secrets.KEY }}"] {
        for suffix in [
            "!",
            "?",
            ".",
            "'! example-private'",
            "' example-private'",
            "\" example-private\"",
            "[]",
            ",example-private",
        ] {
            let text = format!("export PASSWORD=\"{reference}\"{suffix}");
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn quoted_authorization_references_are_independent_of_json_spacing_and_wrapping() {
    let mut blocked = Vec::new();
    for separator in [":", ": ", " : ", " :", ":\n  "] {
        for mark in ["", "`", "'"] {
            for token in ["$TOKEN", "${TOKEN}", "$(gh auth token)", "${{ secrets.KEY }}"] {
                let text = format!(r#"Send {mark}{{"Authorization"{separator}"Bearer {token}"}}{mark} in the header."#);
                if in_definition(&text) {
                    blocked.push(text);
                }
            }
            let text =
                format!(r#"Send {mark}{{"Authorization"{separator}"Bearer example-private"}}{mark} in the header."#);
            assert!(in_definition(&text), "{text}");
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}
