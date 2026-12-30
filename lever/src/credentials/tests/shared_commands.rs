use super::*;

#[test]
fn a_partial_collection_printed_by_an_earlier_command_cannot_terminate_a_password() {
    let mut missed = Vec::new();
    for (fragment, closer) in [
        (r#"{"result":"#, "}"),
        (r#"["result","#, "]"),
        (r#"{"items":["first","#, "]"),
        (r#"{"result":"start"#, "}"),
        (r#"["begin"#, "]"),
    ] {
        for separator in ["\n", "; ", " && "] {
            for command in [
                r#"tool --password "$TOKEN","example-private""#.to_owned(),
                format!("export PASSWORD=${{TOKEN}}{closer}"),
            ] {
                let text = format!("printf '{fragment}'{separator}{command}\nprintf '{closer}'");
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn curl_accepts_complete_references_after_a_continuation_or_attached_option() {
    let mut blocked = Vec::new();
    for option in [
        "curl \\\n  -d ",
        "curl --data=",
        "curl --data-raw=",
        "curl -s \\\n  --data=",
        "curl \\\n  --request POST \\\n  -d ",
        "curl -d \\\n  ",
        "curl -d",
        "curl -X POST https://example.org/oauth/token \\\n  -d ",
        "curl -H \"Accept: application/json; charset=utf-8\" -d ",
    ] {
        let text = format!(r#"{option}"client_secret=$TOKEN&mode=read""#);
        if in_definition(&text) {
            blocked.push(text.clone());
        }
        assert!(in_definition(&text.replace("mode=read", "api_key=example-private")));
        assert!(in_definition(&text.replace("$TOKEN", "example-private")));
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "curl\n  -d \"PASSWORD=$TOKEN&mode=example-private\"",
        "curl \\\\\n  -d \"PASSWORD=$TOKEN&mode=example-private\"",
        r#"curl --data-urlencode="PASSWORD=$TOKEN&mode=example-private""#,
        r#"curl --data=example && export "PASSWORD=$TOKEN&mode=example-private""#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn form_separators_belong_to_the_data_argument_only() {
    let missed: Vec<_> = [
        "psql -U http -d 'password=$TOKEN&mode=example-private'",
        "psql -U curl -d 'password=$TOKEN&mode=example-private'",
        "psql -U POST -d 'password=$TOKEN&mode=example-private'",
        "psql -h https -d 'password=$TOKEN&mode=example-private'",
        "tool --data 'password=$TOKEN&mode=example-private'",
        "tool --data-raw='client_secret=$TOKEN&mode=example-private'",
        "tool -d 'client_secret=$TOKEN&mode=example-private'",
        "curl --version && psql -U curl -d 'password=$TOKEN&mode=example-private'",
        r#"tool -debug="client_secret=$TOKEN&mode=example-private""#,
        r#"curl https://example.org -dir="password=$TOKEN&mode=example-private""#,
        r#"Run `curl https://example.org`; don't use tool -d "password=$TOKEN&mode=example-private""#,
        r#"curl https://example.org && tool don't -d "password=$TOKEN&mode=example-private""#,
        r#"tool -d "password=$TOKEN&mode=example-private""#,
        r#"curl --data=payload "client_secret=$TOKEN&mode=example-private""#,
        r#"curl --data-raw=payload "client_secret=$TOKEN&mode=example-private""#,
        r#"curl --data-urlencode "client_secret=$TOKEN&mode=example-private""#,
        r#"curl -d "payload=example" "client_secret=$TOKEN&mode=example-private""#,
        r#"curl "https://example.org" && tool -d "password=$TOKEN&mode=example-private""#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_login_form_can_precede_or_follow_the_url() {
    let mut blocked = Vec::new();
    for text in [
        r#"curl -d "token=$T&channel=general" https://example.org/api"#,
        r#"curl -s "$URL/oauth/token" -d "password=$P&grant_type=password""#,
        r#"curl "$LOGIN_URL" -d "password=$TOKEN&mode=read""#,
        r#"curl localhost:8080/login -d "password=$TOKEN&mode=read""#,
    ] {
        if in_definition(text) {
            blocked.push(text.to_owned());
        }
    }
    for command in ["curl", "/usr/bin/curl", "curl -sS"] {
        for data in ["-d ", "--data ", "--data-raw="] {
            let body = format!(r#"{data}"password=$PASSWORD&username=$USER""#);
            for text in [
                format!("{command} {body} https://example.org/login"),
                format!("{command} https://example.org/login {body}"),
            ] {
                if in_definition(&text) {
                    blocked.push(text.clone());
                }
                assert!(in_definition(&text.replace("$PASSWORD", "example-private")), "{text}");
            }
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn parentheses_allow_sentence_endings_after_a_complete_reference() {
    let blocked: Vec<_> = [
        "Pass a token (`--token <token>`, or set GH_TOKEN).",
        "- **Auth** (`Authorization: Bearer <token>`, required)",
        "Sign in first (`GH_TOKEN=$GITHUB_TOKEN`, then `gh pr list`).",
        "(Set GH_TOKEN=$GITHUB_TOKEN.)",
        "(Set GH_TOKEN=$GITHUB_TOKEN, then try again.)",
        "(See `export GH_TOKEN=$GITHUB_TOKEN`.)",
        "(e.g. `Authorization: Bearer $TOKEN`, `X-Key: $KEY`)",
        "(Set GH_TOKEN=$GITHUB_TOKEN, then run gh pr list.)",
        r#"(Send {"token":"$TOKEN"}, then read the reply.)"#,
        r#"login(token="$TOKEN", mode="read")"#,
        r#"login(token="$TOKEN", mode = "read")"#,
        r#"login(user="example", token="$TOKEN",)"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"(export PASSWORD="$TOKEN"example-private)"#,
        "(export PASSWORD=$TOKEN,example-private)",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn closing_a_call_or_subshell_must_not_hide_a_suffix() {
    let missed: Vec<_> = [
        r#"(tool --password "$TOKEN")example-private"#,
        r#"login(token="$TOKEN")example-private"#,
        r#"RESULT=$(tool --password "$TOKEN")example-private"#,
        r#"RESULT="$(tool --password "$TOKEN")example-private""#,
        r#"login(token="$TOKEN" "example-private")"#,
        r#"login(token="$TOKEN" + "example-private")"#,
        r#"login(user="example", token = "$TOKEN" + "example-private")"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

proptest! {
    #[test]
    fn a_database_user_name_cannot_make_a_password_a_form(
        user in "[a-zA-Z]{1,16}",
        suffix in "[a-zA-Z0-9_-]{1,20}",
    ) {
        let text = format!("psql -U {user} -d 'password=$TOKEN&mode={suffix}'");
        prop_assert!(in_definition(&text), "{}", text);
    }
}

#[test]
fn a_quoted_dollar_and_parenthesis_cannot_open_a_substitution_in_the_next_line() {
    let mut blocked = Vec::new();
    let mut missed = Vec::new();
    for command in ["grep '$(' file", "Look for `$(` in the file."] {
        let public = format!("{command}\n1) Run export PASSWORD=$TOKEN to set it.");
        if in_definition(&public) {
            blocked.push(public);
        }
        let private = format!("{command}\ntool --password \"$TOKEN\")example-private");
        if !in_definition(&private) {
            missed.push(private);
        }
    }
    assert!(missed.is_empty() && blocked.is_empty(), "{missed:?} {blocked:?}");
}

#[test]
fn whitespace_is_not_a_collection_delimiter() {
    let missed: Vec<_> = [
        r#"curl -d '{"token": "$TOKEN" example-private}'"#,
        "curl -d '{\n  \"token\": \"$TOKEN\" example-private\n}'",
        r#"{"password": "$TOKEN" "example-private"}"#,
        r#"["--password", "$TOKEN" "example-private"]"#,
        "env: { API_KEY: $API_KEY example-private }",
        "args: [--password, $TOKEN example-private]",
        r#"fetch(url, { token: "$TOKEN" + "example-private" })"#,
        r#"{"token": "$TOKEN" }example-private"#,
        r#"curl -d '{"token": "$TOKEN" }'example-private"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
    for text in [
        r#"env: { API_KEY: "$API_KEY" }"#,
        "curl -d '{\n  \"token\": \"$TOKEN\"\n}'",
        r#"["--password", "$TOKEN" , "--quiet"]"#,
        "Usage: deploy [--token <token> --quiet]",
        "Usage: deploy [--token <token> | --offline]",
    ] {
        assert!(!in_definition(text), "{text}");
    }
}

#[test]
fn shell_punctuation_cannot_consume_the_following_example() {
    let mut missed = Vec::new();
    let mut blocked = Vec::new();
    for command in [
        r#"VERSION=$(curl -s https://example.org/latest | grep tag_name | cut -d\" -f4)"#,
        r#"VALUE=$(tool | tr -d \")"#,
        r#"VALUE=$(awk -F'"' '{print $4}' f)"#,
        "Start the command with `$(`.",
    ] {
        for text in [format!("```sh\n{command}\n```\n\n"), format!("{command}\n")] {
            let public = format!("{text}Then set `GH_TOKEN=$GITHUB_TOKEN`.");
            if in_definition(&public) {
                blocked.push(public);
            }
            let private = format!("{text}password: ${{TOKEN}})example-private");
            if !in_definition(&private) {
                missed.push(private);
            }
        }
    }
    assert!(missed.is_empty() && blocked.is_empty(), "{missed:?} {blocked:?}");
}

#[test]
fn the_first_command_in_a_function_is_not_a_table_entry() {
    let mut missed = Vec::new();
    for start in ["deploy() {\n  ", "deploy() { ", "function deploy { ", "{ "] {
        for assignment in [
            r#"PASSWORD="$TOKEN","example-private""#,
            "DB_PASSWORD=$PREFIX,mode=example-private",
        ] {
            let text = format!("{start}{assignment}\n}}");
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_shell_flag_can_take_an_option_name_before_its_command() {
    for options in ["-euo pipefail", "-eu -o pipefail", "-o errexit -o pipefail"] {
        let text = format!("bash {options} -c 'GH_TOKEN=$GITHUB_TOKEN gh pr list'");
        assert!(!in_definition(&text), "{text}");
        assert!(in_definition(&text.replace("$GITHUB_TOKEN", "example-private")));
    }
    assert!(in_definition("bash path -c 'GH_TOKEN=$GITHUB_TOKEN example-private'"));
}

#[test]
fn a_header_assignment_must_have_a_reference_in_every_field() {
    let mut blocked = Vec::new();
    for text in [
        r#"requests.get(url, headers={"Authorization": "Bearer <token>"})"#,
        r#"const headers = { Authorization: `Bearer ${TOKEN}` };"#,
        r#"headers = {"Authorization": "Bearer $TOKEN", "X-Custom": "$OTHER"}"#,
        r#"headers: { X-API-Key: "$API_KEY", Accept: "application/json" }"#,
        r#"headers: {Content-Type: "application/json", Authorization: "Bearer $TOKEN"}"#,
        r#"headers: { Authorization: "Bearer $TOKEN", X-API-Key: "$API_KEY" }"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
    }
    let missed: Vec<_> = [
        r#"requests.get(url, headers={"Authorization": "Bearer example-private"})"#,
        r#"const headers = { Authorization: `Bearer ${TOKEN}`, "X-Custom": "example-private" };"#,
        r#"headers = {"X-Custom":"example-private","X-Custom":"$TOKEN"}"#,
        r#"headers={"X-Custom":"$TOKEN","X-Custom":"example-private"}"#,
        r#"headers: { X-API-Key: "example-private", Accept: "application/json" }"#,
        r#"headers: { Accept: "example-private", Authorization: "Bearer $TOKEN" }"#,
        r#"headers: { Authorization: "Bearer $TOKEN", X-Custom: "example-private" }"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty() && blocked.is_empty(), "{missed:?} {blocked:?}");
}

#[test]
fn a_map_of_custom_header_references_must_still_end_the_value() {
    for assignment in [
        r#"headers={"X-Example":"$TOKEN"}"#,
        r#"headers: { X-Example: "$TOKEN" }"#,
        r#"const headers = { "X-Example": `${TOKEN}` }"#,
    ] {
        assert!(!in_definition(assignment), "{assignment}");
        for suffix in ["example-private", "!example-private", "+example-private"] {
            let text = format!("{assignment}{suffix}");
            assert!(in_definition(&text), "{text}");
        }
    }
}

#[test]
fn hyphens_are_part_of_a_bare_mapping_key_but_end_an_environment_variable() {
    let mut blocked = Vec::new();
    for text in [
        r#"env = { api-key = "$API_KEY", mode = "read" }"#,
        r#"env = { mode = "read", api-key = "$API_KEY"}"#,
        r#"env = {api-key="$API_KEY",read-only=true}"#,
        r#"env: {api-key: "$API_KEY",read-only: true}"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$API_KEY", "example-private")), "{text}");
        assert!(
            in_definition(&text.replace("$API_KEY", "$API_KEY-example-private")),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_quoted_reference_must_end_the_enclosing_argument() {
    let missed: Vec<_> = [
        r#"export "PASSWORD='$TOKEN' example-private""#,
        r#"export 'PASSWORD="$TOKEN" example-private'"#,
        r#"export "PASSWORD=\"$TOKEN\" example-private""#,
        r#"export "PASSWORD=`$TOKEN` example-private""#,
        r#"export "PASSWORD='' example-private""#,
        r#"curl -H "Authorization: Bearer '$TOKEN' example-private""#,
        r#"curl -H "Authorization: Bearer '' example-private""#,
        r#"curl -d "client_secret='$TOKEN' example-private""#,
        r#"bash -c 'export "PASSWORD='$TOKEN' example-private"'"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
    for text in [
        r#"export "PASSWORD='$TOKEN'""#,
        r#"bash -c 'tool --token "$TOKEN" --quiet'"#,
        r#"{"command":"curl -H \"Authorization: Bearer $TOKEN\" https://example.org"}"#,
    ] {
        assert!(!in_definition(text), "{text}");
    }
}

#[test]
fn regexes_in_an_earlier_command_cannot_change_the_end_of_a_value() {
    let mut missed = Vec::new();
    let mut blocked = Vec::new();
    for regex in [
        r#"sed 's/["]//g'"#,
        r#"grep "['\"]" file"#,
        r#"str.replace(/['"]/g, "")"#,
        r#"sed 's/{"//g'"#,
    ] {
        for command in [
            r#"tool '--password' "$TOKEN","example-private""#,
            "export PASSWORD=${TOKEN}]",
            "export PASSWORD=$TOKEN,",
            r#"export "PASSWORD=$TOKEN",mode=example-private"#,
            "export PASSWORD=${TOKEN}}",
        ] {
            let text = format!("{regex}\n{command}");
            if !in_definition(&text) {
                missed.push(text);
            }
        }
        let text = format!("{regex}\nSee [note] and export PASSWORD=$TOKEN");
        if in_definition(&text) {
            blocked.push(text);
        }
    }
    assert!(missed.is_empty() && blocked.is_empty(), "{missed:?} {blocked:?}");
}

#[test]
fn unquoted_mapping_keys_and_usage_options_can_contain_references() {
    let blocked: Vec<_> = [
        r#"env: { API_KEY: "$API_KEY", OTHER: "ok" }"#,
        r#"env: { API_KEY: "$API_KEY"}"#,
        r#"fetch(url, { token: "$TOKEN", mode: "read" })"#,
        r#"fetch(url,{token:"$TOKEN",mode:"read"})"#,
        r#"env: { GH_TOKEN: "${{ secrets.GITHUB_TOKEN }}", CI: true }"#,
        "env: {GH_TOKEN: $GH_TOKEN}",
        "env: {GH_TOKEN: $GH_TOKEN,CI: true}",
        "Usage: deploy [--token <token>] [--env <name>]",
        "deploy [--password=<password>]",
        "args: [--token, $TOKEN]",
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"env: { API_KEY: "$API_KEY", TOKEN: "example-private" }"#,
        r#"fetch(url, { token: "$TOKEN example-private", mode: "read" })"#,
        "args: [--token, example-private]",
        "deploy [--password=<password>example-private]",
        "Usage: deploy [--token <token>]example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn prose_can_continue_after_a_comma_on_the_same_line() {
    let blocked: Vec<_> = [
        "Use Authorization: Bearer $TOKEN, not a static key.",
        "Set GH_TOKEN=$GITHUB_TOKEN, then run gh pr list.",
        "Pass --token <token>, then the name.",
        r#"Send {"token":"$TOKEN"}, then read the reply."#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "export PASSWORD=$TOKEN, ",
        "export PASSWORD=$TOKEN,\nnext",
        "tool --token $TOKEN,example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn command_arguments_can_have_options_wrappers_and_continuations() {
    let blocked: Vec<_> = [
        r#"Run `--header="Content-Type: application/json"`."#,
        r#"["curl", "--header=Content-Type: application/json"]"#,
        r#"["curl", "--header=Authorization: Bearer $TOKEN"]"#,
        r#"["curl", "--header=Private-Token: $TOKEN"]"#,
        r#"RESPONSE="$(tool --token op://vault/item/field)""#,
        r#"bash -eu -c 'GH_TOKEN=$GITHUB_TOKEN gh pr list'"#,
        r#"ssh -p 22 host "tool --token $TOKEN --verbose""#,
        "RESPONSE=$(curl -s \\\n  -H \"Authorization: Bearer $TOKEN\")",
        "RESPONSE=$(\n  curl -H \"Authorization: Bearer $TOKEN\")",
        "RESPONSE=\"$(\n  tool --token \"$TOKEN\")\"",
        "curl -X POST https://example.org/oauth/token \\\n  -d \"client_secret=$CLIENT_SECRET&grant_type=client_credentials\"",
        r#"diff <(tool --token "$TOKEN") old.txt"#,
        r#"login(token="$TOKEN")"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"Run `--header="Authorization: Bearer example-private"`."#,
        r#"["curl", "--header=Authorization: Bearer example-private"]"#,
        r#"["curl", "--header=Authorization: Bearer $TOKEN example-private"]"#,
        r#"["curl", "--header=Private-Token: $TOKEN example-private"]"#,
        r#"RESPONSE="$(tool --token op://one/example-private)""#,
        r#"bash -eu -c 'export "PASSWORD=$TOKEN example-private"'"#,
        r#"ssh -p 22 host "export PASSWORD=example-private""#,
        r#"ssh -p 22 host && export "PASSWORD=$TOKEN example-private""#,
        r#"ssh -p 22 host export "PASSWORD=$TOKEN example-private""#,
        r#"login(token="$TOKEN"example-private)"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_subshell_can_close_after_a_complete_quoted_argument() {
    for text in [
        r#"(cd app && tool --token "$TOKEN")"#,
        r#"(export GH_TOKEN="$(gh auth token)")"#,
        r#"(cd app && (tool --token "$TOKEN"))"#,
        r#"(cd app && curl -H "Authorization: Bearer $TOKEN")"#,
    ] {
        assert!(!in_definition(text), "{text}");
        let suffix = text.replacen(r#"")"#, r#""example-private)"#, 1);
        assert!(in_definition(&suffix), "{suffix}");
    }
}
