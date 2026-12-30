use super::*;

const REFERENCES: &[&str] = &[
    "$TOKEN",
    "${TOKEN}",
    "$(gh auth token)",
    "${{ secrets.KEY }}",
    "<your token>",
];

#[test]
fn form_parameters_cannot_extend_a_shell_password() {
    let mut missed = Vec::new();
    for reference in REFERENCES {
        for text in [
            format!(r#"export "PASSWORD={reference}&mode=example-private""#),
            format!(r#"tool "client_secret={reference}&mode=example-private""#),
            format!(r#"curl --data-urlencode "password={reference}&mode=example-private""#),
            format!(r#"env 'PASSWORD={reference}&mode=example-private' tool"#),
            format!(r#"bash -c 'export "PASSWORD={reference}&mode=example-private"'"#),
        ] {
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn curl_form_values_and_url_parameters_are_checked_individually() {
    for flag in ["-d", "--data", "--data-raw"] {
        for reference in REFERENCES {
            for prefix in ["", "payload=1&"] {
                let body = format!("curl {flag} \"{prefix}client_secret={reference}&mode=read\"");
                assert!(!in_definition(&body), "{body}");
                let mixed = body.replace("mode=read", "api_key=example-private");
                assert!(in_definition(&mixed), "{mixed}");
            }
        }
    }
    assert!(!in_definition(
        r#"curl "https://example.org/api?token=${TOKEN}&page=1""#
    ));
}

#[test]
fn quoting_a_shell_option_does_not_make_the_next_argument_a_list_entry() {
    let mut missed = Vec::new();
    for option in ["'--password'", r#""--password""#] {
        for reference in REFERENCES {
            for suffix in [r#","example-private""#, ",'example-private'", "]", "}"] {
                let text = format!(r#"tool {option} "{reference}"{suffix}"#);
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
    for args in [
        "args = ['--token', '$TOKEN']",
        r#"{"args":["--token","${TOKEN}","--quiet"]}"#,
        r#"args = [ "tool", "--token", "$TOKEN" ]"#,
    ] {
        assert!(!in_definition(args), "{args}");
    }
}

#[test]
fn only_matched_structural_closers_may_follow_a_shell_reference() {
    for text in [
        "export PASSWORD=${TOKEN}}",
        "export PASSWORD=$(gh auth token)]",
        "export PASSWORD=$TOKEN,",
        "tool --password ${TOKEN}]",
        "tool --password $(gh auth token)}",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

proptest! {
    #[test]
    fn punctuation_alone_is_still_a_literal_shell_suffix(suffix in r"[,}\]]{1,10}") {
        for reference in REFERENCES {
            for prefix in ["export PASSWORD=", "tool --password "] {
                let text = format!("{prefix}{reference}{suffix}");
                prop_assert!(in_definition(&text), "{}", text);
            }
        }
    }
}

#[test]
fn a_command_can_continue_after_a_complete_reference() {
    let mut blocked = Vec::new();
    for text in [
        "bash -c 'GH_TOKEN=$GITHUB_TOKEN gh pr list'",
        r#"{"command":"tool --token $TOKEN --quiet"}"#,
        "sh -c 'tool --token ${TOKEN} --quiet'",
        "bash -c 'GH_TOKEN=$(gh auth token) gh pr list'",
        "alias deploy='TOKEN=$TOKEN ./deploy'",
        r#"{"command":"tool --password <your password> --quiet"}"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"curl -H "Authorization: Bearer $TOKEN example-private""#,
        r#"export "PASSWORD=$TOKEN example-private""#,
        r#"bash -c 'export "PASSWORD=$TOKEN example-private"'"#,
        r#"{"command":"tool --token \"$TOKEN example-private\" --quiet"}"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_remote_command_and_a_database_connection_string_can_contain_several_arguments() {
    let blocked: Vec<_> = [
        r#"ssh host "tool --token $TOKEN --verbose""#,
        r#"{"command":"GH_TOKEN=$(gh auth token) gh pr list"}"#,
        r#"psql "host=db password=$DB_PASSWORD dbname=app""#,
        "Set `gh`'s GH_TOKEN=$GITHUB_TOKEN.",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"ssh host "tool --token example-private --verbose""#,
        r#"{"command":"GH_TOKEN=$(gh auth token)! gh pr list"}"#,
        r#"psql "host=db password=example-private dbname=app""#,
        r#"export "PASSWORD=$TOKEN other=example-private""#,
        r#"curl -d "client_secret=$TOKEN other=example-private""#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_list_item_can_be_a_complete_assignment_or_header() {
    let mut blocked = Vec::new();
    for text in [
        r#""args": ["run", "-e", "GITHUB_TOKEN=$GITHUB_TOKEN", "image"]"#,
        r#"["curl", "-H", "Authorization: Bearer $TOKEN", "https://example.org"]"#,
        r#"["-e", "GITHUB_TOKEN=$GITHUB_TOKEN"]"#,
        "args = ['-e', 'GITHUB_TOKEN=$GITHUB_TOKEN', 'image']",
        "args = ['Authorization: Bearer $TOKEN']",
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(
            in_definition(
                &text
                    .replace("$GITHUB_TOKEN", "example-private")
                    .replace("$TOKEN", "example-private")
            ),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn public_and_private_headers_use_the_same_rules_with_or_without_an_equals_sign() {
    let blocked: Vec<_> = [
        r#"curl --header "Content-Type: application/json" https://example.org"#,
        r#"curl --header "PRIVATE-TOKEN: <your_access_token>" --header "Content-Type: application/json" https://example.org"#,
        r#"wget --header="Authorization: Bearer $TOKEN" https://example.org"#,
        r#"curl --header='Accept: application/json' https://example.org"#,
    ].into_iter().filter(|text| in_definition(text)).collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for header in [
        "Authorization: Bearer example-private",
        "Private-Token: example-private",
        "X-Api-Key: example-private",
        "Cookie: example-private",
    ] {
        for separator in [" ", "="] {
            let text = format!("curl --header{separator}\"{header}\" https://example.org");
            assert!(in_definition(&text), "{text}");
        }
    }
}

#[test]
fn vault_references_and_ellipsis_placeholders_can_end_an_enclosing_argument() {
    let blocked: Vec<_> = [
        r#"export "KEY=op://vault/item/field""#,
        r#"curl -H "Authorization: Bearer ...""#,
        r#"curl --header "Authorization: Bearer op://vault/item/field""#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"export "KEY=op://vault/item/field"!"#,
        r#"export "KEY=op://vault/item/field"example-private"#,
        r#"curl -H "Authorization: Bearer ... example-private""#,
        r#"curl -H "Authorization: Bearer ...!" "#,
        r#"export "KEY=op://one/example-private""#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_command_substitution_has_its_own_quotes() {
    for text in [
        r#"RESPONSE="$(curl -H "Authorization: Bearer $TOKEN" https://example.org)""#,
        r#"RESPONSE="$(curl -H "Authorization: Bearer $TOKEN")""#,
        r#"RESPONSE="$(tool --token "$TOKEN")""#,
        r#"RESPONSE="$(tool --token $TOKEN)""#,
    ] {
        assert!(!in_definition(text), "{text}");
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        assert!(in_definition(&text.replace("$TOKEN", "$TOKEN!")), "{text}");
    }
}

#[test]
fn a_closing_bracket_does_not_discard_appended_text() {
    let missed: Vec<_> = [
        r#"TOKEN = "$TOKEN"}example-private"#,
        r#"TOKEN = "$TOKEN"]example-private"#,
        r#"{"command":"export PASSWORD=$TOKEN"}!example-private"#,
        r#"Run: "PASSWORD=$TOKEN"}!example-private"#,
        r#"Run: "PASSWORD=$TOKEN",mode=example-private"#,
        r#"Password: "$(gh auth token)"}example-private"#,
        r#"TOKEN: "${{ secrets.KEY }}"]example-private"#,
        r#"{"password":"$TOKEN"}!example-private"#,
        r#"["--token","$TOKEN"]example-private"#,
        r#"{"args":["-H","Authorization: Bearer $TOKEN"]}example-private"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn an_argument_list_can_span_lines_and_use_a_trailing_comma() {
    let mut blocked = Vec::new();
    for text in [
        r#"["curl", "-H", "Authorization: Bearer $TOKEN"]"#,
        r#"{"args": ["-H", "Authorization: Bearer $TOKEN"]}"#,
        r#"{
            "args": [
                "-H",
                "Authorization: Bearer $TOKEN",
                "https://example.org"
            ]
        }"#,
        r#"{"args": ["-d", "client_secret=$CLIENT_SECRET"]}"#,
        r#"args = ["-H", "Authorization: Bearer $TOKEN", "https://example.org"]"#,
        r#"environment: ["API_KEY=$API_KEY"]"#,
        "args = ['--header', 'Authorization: Bearer $TOKEN']",
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        let literal = text
            .replace("$TOKEN", "$TOKEN!")
            .replace("$CLIENT_SECRET", "$CLIENT_SECRET!")
            .replace("$API_KEY", "$API_KEY!");
        assert!(in_definition(&literal), "{literal}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

proptest! {
    #[test]
    fn an_unbroken_suffix_must_be_checked_past_the_last_container(
        punctuation in r"[,!?.;)}\[\]]{0,8}",
        suffix in "[a-zA-Z0-9_-]{3,20}",
    ) {
        for prefix in [r#"{"password":"$TOKEN"}"#, r#"["--password","$TOKEN"]"#, r#"{"command":"export PASSWORD=$TOKEN"}"#] {
            let text = format!("{prefix}{punctuation}{suffix}");
            prop_assert!(in_definition(&text), "{}", text);
        }
    }
}

#[test]
fn an_unrelated_command_cannot_supply_the_context_for_a_shell_password() {
    let missed: Vec<_> = [
        "curl https://example.org\ntool -d \"PASSWORD=$TOKEN&mode=example-private\"",
        "curl https://example.org; tool -d \"PASSWORD=$TOKEN&mode=example-private\"",
        "ssh\nexport \"PASSWORD=$TOKEN example-private\"",
        "A note [continued\ntool '--password' \"$TOKEN\",\"example-private\"",
        "Use [tool '--password' \"$TOKEN\",\"example-private\"]",
        r#"echo "[" && tool '--password' "$TOKEN","example-private""#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_trailing_list_comma_still_requires_a_complete_value_and_a_matching_end() {
    for text in ["args = ['--token','$TOKEN',]", "args = ['TOKEN=$TOKEN',]"] {
        assert!(!in_definition(text), "{text}");
        assert!(in_definition(&format!("{text}example-private")));
        assert!(in_definition(&text.replace("$TOKEN", "example-private")));
    }
}
