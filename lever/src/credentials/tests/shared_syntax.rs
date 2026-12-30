use super::*;

#[test]
fn lists_in_prose_and_block_quotes_cannot_separate_a_label_from_its_value() {
    let mut missed = Vec::new();
    for marker in ["*", "-", "+", "1."] {
        for quote in ["", "> "] {
            for (label, value) in [
                ("Credentials:", "example-private"),
                ("Tokens:", "example2"),
                ("Basic", "YTpi"),
                ("Bearer", "example-private"),
                ("Password:", "example-private"),
            ] {
                let text = format!("{quote}{label}\n{quote}{marker} {value}");
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn complete_references_can_end_commands_links_and_sentences() {
    let blocked: Vec<_> = [
        r#"Run `curl https://example.org -H "Authorization: Bearer $TOKEN"`."#,
        "export GH_TOKEN=$GITHUB_TOKEN; gh pr list",
        "[API](https://example.org/api?token=$TOKEN)",
        "Set GH_TOKEN=$GITHUB_TOKEN.",
        "Have you set GH_TOKEN=$GITHUB_TOKEN?",
        r#"`{"Authorization": "Bearer $TOKEN"}`"#,
        r#"'{"Authorization": "Bearer $TOKEN"}'"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn script_arguments_vault_paths_and_parameter_placeholders_are_references() {
    let blocked: Vec<_> = [
        r#"TOKEN="$1""#,
        r#"TOKEN="${1}""#,
        r#"TOKEN="op://My Vault/GitHub/token""#,
        r#"TOKEN="op://My Vault/Example account/token""#,
        "https://example.org/api?token=<token>&page=1",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"TOKEN="$1 example-private""#,
        r#"TOKEN="op://My Vault/example-private""#,
        "https://example.org/api?token=<token>&access_token=example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn url_authorities_distinguish_complete_references_from_literal_userinfo() {
    let blocked: Vec<_> = [
        "git clone https://${GITHUB_TOKEN}@github.com/example/repo.git",
        "postgres://<user>:<password>@<host>/<db>",
        "postgres://app:${DB_PASSWORD}@db.example.org:5432/app",
        "https://${USER}:${TOKEN}@example.org:8080/repo",
        "https://<token>@example.org",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "postgres://<user>:example-private@db.example.org:5432/app",
        "https://${TOKEN}-example-private@example.org/repo.git",
        "https://<user>:<password>example-private@example.org",
        "https://example-private@example.org:443/repo.git",
        "postgres://app:${DB_PASSWORD}@db.example.org:5432/app?token=example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn ellipses_cors_wildcards_and_quoted_headings_are_examples() {
    let blocked: Vec<_> = [
        "export API_KEY=...",
        "Authorization: Bearer ...",
        r#"{"Access-Control-Allow-Headers": "*"}"#,
        r#"Add a "Headers:" section."#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "export API_KEY=...example-private",
        "Authorization: Bearer ...example-private",
        r#"{"Access-Control-Allow-Headers": "*example-private"}"#,
        r#"Set "Password:" example-private"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn adjacent_quoted_text_remains_part_of_a_shell_argument() {
    let missed: Vec<_> = [
        r#"export PASSWORD=$(gh auth token)'! example-private'"#,
        r#"TOKEN=${{ secrets.KEY }}" example-private""#,
        r#"export PASSWORD="$TOKEN"' example-private'"#,
        r#"--password "$TOKEN"' example-private'"#,
        r#"--password "on""#,
        r#"--password "--example-private""#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_quote_after_a_bare_environment_reference_cannot_hide_more_of_the_argument() {
    let missed: Vec<_> = [
        "export PASSWORD=$TOKEN' example-private'",
        r#"export PASSWORD=$TOKEN"! example-private""#,
        r#"PASSWORD=${TOKEN}" example-private""#,
        r#"--password $TOKEN" example-private""#,
        "PASSWORD=$TOKEN'! example-private'",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
    for text in [
        r#"curl -d "client_secret=$CLIENT_SECRET""#,
        r#"curl -d "grant_type=client_credentials&client_secret=${CLIENT_SECRET}""#,
        r#"curl -H "Authorization: Bearer $TOKEN" -d "name=example""#,
    ] {
        assert!(!in_definition(text), "{text}");
    }
}

#[test]
fn backticked_multiword_references_need_their_own_matching_end() {
    let blocked: Vec<_> = [
        "TOKEN: `$(gh auth token)`",
        "TOKEN: `${{ secrets.GITHUB_TOKEN }}`",
        "GH_TOKEN=`$(gh auth token)`",
        "Authorization: Bearer `$(gh auth token)`",
        "Authorization: Bearer `${{ secrets.GITHUB_TOKEN }}`",
        "Authorization: Bearer `<your token>`",
        "Use --password `<your password>`.",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "TOKEN: `$(gh auth token) example-private`",
        "TOKEN: `${{ secrets.KEY }} example-private`",
        "TOKEN: `$TOKEN example-private`",
        "TOKEN: `$(gh auth token)\n`",
        "PASSWORD=`$ummer2026!`",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn bare_references_cannot_discard_unmatched_markers_or_adjacent_text() {
    let missed: Vec<_> = [
        "export PASSWORD=$ummer2026\"",
        "PASSWORD=$ummer2026'",
        "PASSWORD=$ummer2026`",
        "PASSWORD=$TOKEN]example-private",
        "PASSWORD=$TOKEN[example-private",
        "PASSWORD=$TOKEN,example-private",
        "PASSWORD=$TOKEN\"!",
        "PASSWORD=$TOKEN`.",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn complete_header_and_url_references_accept_their_outer_syntax() {
    for text in [
        r#"curl -d '{"Authorization": "Bearer $TOKEN"}'"#,
        r#"Use `{"headers": {"Authorization": "Bearer $TOKEN"}}` here."#,
        r#"Run `curl -H "Authorization: Bearer $TOKEN"`"#,
        "Run `curl -H 'Authorization: Bearer $TOKEN'`",
        "postgres://app:${DB_PASS}@db.example.org:5432/app",
        "https://oauth2:${TOKEN}@git.example.org:8443/org/repo.git",
    ] {
        assert!(!in_definition(text), "{text}");
    }
}

#[test]
fn separating_punctuation_must_end_before_a_reference_is_complete() {
    let missed: Vec<_> = [
        "export PASSWORD=$TOKEN[!example-private]",
        "PASSWORD=$TOKEN,.example-private",
        "PASSWORD=${TOKEN}],.example-private",
        "PASSWORD=$TOKEN,.!example-private",
        "PASSWORD=$TOKEN.],example-private",
        "PASSWORD=${TOKEN},...example-private",
        "PASSWORD=${TOKEN},.\u{00a1}example-private",
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn enclosing_argument_quotes_can_close_a_complete_command_reference() {
    let blocked: Vec<_> = [
        r#"curl -H "Authorization: Bearer $(gh auth token)""#,
        r#"curl -d "client_secret=$(gh auth token)""#,
        r#"Run `curl -H "Authorization: Bearer $(gh auth token)"`."#,
        r#"curl -H "Authorization: Bearer ${{ secrets.KEY }}""#,
        "curl -H 'Authorization: Bearer <your token>'",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_reference_must_fill_the_whole_quoted_header_or_form_value() {
    let mut missed = Vec::new();
    for prefix in [r#"curl -H "Authorization: Bearer "#, r#"curl -d "client_secret="#] {
        for reference in [
            "$(gh auth token)",
            "${{ secrets.KEY }}",
            "$TOKEN",
            "${TOKEN}",
            "<your token>",
        ] {
            for suffix in [
                r#" example-private""#,
                r#"!"#,
                r#""!"#,
                r#""'! example-private'"#,
                r#"!example-private""#,
            ] {
                let text = format!("{prefix}{reference}{suffix}");
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}
