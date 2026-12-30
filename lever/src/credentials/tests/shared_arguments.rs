use super::*;

#[test]
fn a_reference_can_end_a_quoted_argument_without_starting_it() {
    let blocked: Vec<_> = [
        r#"curl -H "Authorization: Bearer <token>" https://example.org"#,
        r#"curl -H "Authorization: Bearer $(gh auth token)" https://example.org"#,
        r#"curl -H "Authorization: Bearer ${{ secrets.GITHUB_TOKEN }}" https://example.org"#,
        r#"curl "https://example.org/api?token=<token>""#,
        r#"{"command":"tool --token $(gh auth token)"}"#,
        r#"bash -c 'export GH_TOKEN="$GITHUB_TOKEN"'"#,
        r#"bash -c 'curl -H "Authorization: Bearer $TOKEN" https://example.org'"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"curl -H "Authorization: Bearer $(gh auth token)-example-private""#,
        r#"bash -c 'export GH_TOKEN="$GITHUB_TOKEN"example-private'"#,
        r#"bash -c 'curl -H "Authorization: Bearer $TOKEN example-private" https://example.org'"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn colon_fields_must_check_the_entire_reference_suffix() {
    let missed: Vec<_> = [
        "Password: $(gh auth token),example-private",
        "Authorization: Bearer $(gh auth token)}example-private",
        "TOKEN: ${{ secrets.KEY }}]example-private",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn complete_quoted_options_are_supported_in_substitutions_lists_and_tables() {
    let blocked: Vec<_> = [
        r#"OUT=$(tool --token "$TOKEN")"#,
        "args = ['--token', '$TOKEN']",
        r#"env = { A_TOKEN = "$A", B_TOKEN = "$B" }"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"OUT=$(tool --token "example-private")"#,
        "args = ['--token', 'example-private']",
        r#"env = { A_TOKEN = "$A", B_TOKEN = "example-private" }"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn long_and_json_escaped_headers_use_the_same_reference_check() {
    let blocked: Vec<_> = [
        r#"curl --header "Authorization: Bearer $TOKEN" https://example.org"#,
        r#"{"command":"curl -H \"Authorization: Bearer $TOKEN\" https://example.org"}"#,
        r#"{"command":"curl --header \"Authorization: Bearer ${TOKEN}\" https://example.org"}"#,
        r#"curl --header "X-Api-Key: ${TOKEN}" https://example.org"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"curl --header "Authorization: Bearer example-private" https://example.org"#,
        r#"{"command":"curl -H \"Authorization: Bearer $TOKEN example-private\" https://example.org"}"#,
        r#"curl --header "X-Api-Key: example-private" https://example.org"#,
        r#"curl --header "Authorization: Bearer $TOKEN"example-private"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_list_number_needs_an_item_on_the_same_line() {
    for text in [
        "Password:\n123456.",
        "Password:\n123456.\n",
        "Password:\n123456.   \n",
        "Password:\n123456)",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn an_ellipsis_can_be_quoted_like_other_placeholders() {
    assert!(!in_definition(r#"API_KEY="...""#));
    assert!(in_definition(r#"API_KEY="...example-private""#));
}

#[test]
fn the_header_with_quotes_in_json_is_an_instruction_example_only() {
    let example = serde_json::json!({
        "name":"Guide","icon":"pencil","pinned":false,
        "actions":[{"id":"check","name":"Check","command": r#"curl -H "Authorization: Bearer $TOKEN" https://example.org"#}]
    });
    assert!(crowbar_protocol::lever::ProjectPreferences::read(&example.to_string()).is_err());
}

#[test]
fn nested_quotes_and_json_closers_can_follow_a_whole_reference() {
    let blocked: Vec<_> = [
        r#"curl -H "Authorization: Bearer <your token>""#,
        r#"curl -d "client_secret=<your secret>""#,
        r#"alias deploy='TOKEN="$TOKEN"'"#,
        r#"sh -c 'GH_TOKEN="$(gh auth token)"'"#,
        r#"{"actions":[{"id":"login","name":"Login","command":"GH_TOKEN=$(gh auth token)"}]}"#,
        r#"{"actions":[{"id":"login","name":"Login","command":"tool --password <password>"}]}"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn complete_assignments_cannot_discard_suffixes_after_their_outer_quote() {
    let missed: Vec<_> = [
        r#"export "PASSWORD=$TOKEN"!"#,
        r#"curl -d "client_secret=$CLIENT_SECRET"!"#,
        r#"curl -H "Authorization: Bearer $TOKEN"!"#,
        r#"curl -H "Authorization: Bearer $(gh auth token)"!"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

proptest! {
    #[test]
    fn adjacent_text_never_completes_a_reference(
        punctuation in r"[,!?.;)}\[\]]{1,12}",
        suffix in "[A-Za-z0-9_-]{3,20}",
    ) {
        for header in ["Password: ", "PASSWORD=", "Authorization: Bearer "] {
            for reference in ["$TOKEN", "${TOKEN}", "$(gh auth token)", "${{ secrets.KEY }}", "<your token>"] {
                let text = format!("{header}{reference}{punctuation}{suffix}");
                prop_assert!(in_definition(&text), "{}", text);
            }
        }
    }
}

#[test]
fn form_separators_and_json_fields_are_not_boundaries_in_a_header_or_shell_assignment() {
    let mut missed = Vec::new();
    for token in [
        "$TOKEN",
        "${TOKEN}",
        "$(gh auth token)",
        "${{ secrets.KEY }}",
        "<your token>",
    ] {
        for text in [
            format!(r#"curl -H "Authorization: Bearer {token}&mode=example-private""#),
            format!(r#"export "PASSWORD={token}",mode=example-private"#),
            format!(r#"curl -d "client_secret={token}","example-private""#),
            format!(r#"curl -H "Authorization: Bearer {token}"}}!example-private"#),
            format!(r#"curl -H "Authorization: Bearer {token}"}}!"#),
        ] {
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn each_supported_reference_can_fill_a_complete_argument_in_scripts_and_examples() {
    let mut blocked = Vec::new();
    for token in [
        "$TOKEN",
        "${TOKEN}",
        "$(gh auth token)",
        "${{ secrets.KEY }}",
        "<your token>",
    ] {
        for command in [
            format!(r#"curl -H "Authorization: Bearer {token}" https://example.org"#),
            format!(r#"curl --header "Authorization: Bearer {token}""#),
            format!(r#"curl -d "client_secret={token}&mode=read""#),
            format!(r#"tool --token "{token}""#),
        ] {
            for text in [
                format!("Run `{command}`."),
                format!("bash -c '{command}'"),
                serde_json::json!({"command": &command, "name":"Check"}).to_string(),
            ] {
                if in_definition(&text) {
                    blocked.push(text);
                }
            }
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}
