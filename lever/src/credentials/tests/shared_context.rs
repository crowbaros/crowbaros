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
    for flag in ["-d", "--data", "--data-raw", "--data-urlencode"] {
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
