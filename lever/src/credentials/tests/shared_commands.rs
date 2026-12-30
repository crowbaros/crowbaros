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
