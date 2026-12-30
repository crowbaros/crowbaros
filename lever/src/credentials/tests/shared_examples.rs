use super::*;

#[test]
fn an_environment_value_cannot_choose_the_command_for_a_data_option() {
    let mut missed = Vec::new();
    for prefix in [
        r#"PGAPPNAME="curl""#,
        "PGAPPNAME='curl'",
        r#"PGAPPNAME="/usr/bin/curl""#,
        r#"LANG=C PGAPPNAME="curl client""#,
        r#"env PGAPPNAME="curl""#,
        r#"PGAPPNAME="curl; check""#,
    ] {
        let text = format!("{prefix} psql -d 'password=$TOKEN&mode=example-private'");
        if !in_definition(&text) {
            missed.push(text);
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_quoted_setting_does_not_turn_a_password_into_a_remote_command() {
    let missed: Vec<_> = [
        r#"APP="ssh" export "PASSWORD=$TOKEN example-private""#,
        r#"APP='/usr/bin/ssh' export "PASSWORD=$TOKEN example-private""#,
        r#"APP="ssh" tool "PASSWORD=$TOKEN example-private""#,
        r#"tool --label "ssh" host "PASSWORD=$TOKEN example-private""#,
        r#"tool --label "bash" -c "PASSWORD=$TOKEN example-private""#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_quoted_command_may_contain_a_complete_substitution() {
    let mut blocked = Vec::new();
    for prefix in ["bash -c", "ssh host", "env LANG='C' /usr/bin/bash -c"] {
        let text = format!(r#"{prefix} 'RESPONSE=$(tool --token "$TOKEN")'"#);
        if in_definition(&text) {
            blocked.push(text.clone());
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        assert!(in_definition(&text.replace(")'", ")example-private'")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_quoted_environment_value_can_precede_a_form_command() {
    let mut blocked = Vec::new();
    for prefix in [
        r#"LANG="C""#,
        "LANG='C'",
        "LANG='C' LC_ALL=C",
        r#"env NOTE="two words""#,
        r#"NOTE="a; b | c & d""#,
        r#"NOTE="a \"quoted\" name""#,
    ] {
        let text = format!(r#"{prefix} curl -d "client_secret=$TOKEN&mode=read""#);
        if in_definition(&text) {
            blocked.push(text.clone());
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn inline_examples_can_contain_a_balanced_substitution() {
    let mut blocked = Vec::new();
    for text in [
        r#"Use `RESPONSE=$(tool --token "$TOKEN")` here."#,
        r#"Use `RESPONSE=$(tool --token '${TOKEN}')` here."#,
        r#"Use `RESPONSE=$(tool --token "$TOKEN")`, then inspect the output."#,
        r#"Run `OUT=$(tool --token "$TOKEN")`."#,
        r#"Run `RESPONSE=$(curl -H "Authorization: Bearer $TOKEN")`."#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("TOKEN", "TOKEN-example-private")), "{text}");
        assert!(in_definition(&text.replace(")`", ")example-private`")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn code_spans_can_hold_calls_and_subshells() {
    let mut blocked = Vec::new();
    for text in [
        r#"Run `RESPONSE=$(tool --token op://vault/item/field)`."#,
        r#"Run `requests.get(url, headers={"Authorization": "Bearer $TOKEN"})`."#,
        r#"Run `login(token="$TOKEN", mode="read")`."#,
        r#"Run `login(token="$TOKEN", mode=choose(")"))`."#,
        r#"Run `print(login(name="example", token="$TOKEN"), "ok")`."#,
        r#"Run `(cd app && tool --token "$TOKEN")`."#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace(")`", ")example-private`")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for mark in ["$(", "("] {
        let text = format!("Start with `{mark}`. Then use `tool --password \"$TOKEN\")example-private`.");
        assert!(in_definition(&text), "{text}");
    }
}

#[test]
fn authentication_maps_check_their_nested_values() {
    let mut blocked = Vec::new();
    for text in [
        r#"auth: { token: "$TOKEN" }"#,
        "auth: { token: $TOKEN }",
        r#"auth: {token:"$TOKEN"}"#,
        r#"auth: { api-key: "$TOKEN", secret: "$OTHER" }"#,
        r#"credentials: { token: "$TOKEN" }"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"auth: { token: "$TOKEN", password: "example-private" }"#,
        r#"credentials: { service: "example-private" }"#,
        r#"credentials: { service: "$TOKEN" }example-private"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn ordinary_command_prefixes_preserve_the_program_and_its_data_option() {
    let mut blocked = Vec::new();
    for prefix in [
        "1.",
        "-",
        "- run:",
        "if !",
        "if",
        "exec",
        "nohup",
        ">>",
        "do",
        "time",
        "timeout 10",
        "RUN",
        "#",
        "$",
        "env",
        "sudo",
        "command",
    ] {
        for body in [
            r#"--data "password=$PASSWORD&username=$USER" https://example.org/login"#,
            r#"-d "client_secret=$CLIENT_SECRET&grant_type=client_credentials" https://example.org/token"#,
            r#"-d "client_secret=$S&grant_type=x" https://example.org; then"#,
        ] {
            let text = format!("{prefix} curl {body}");
            if in_definition(&text) {
                blocked.push(text);
            }
        }
        let private = format!("{prefix} psql -U curl -d 'password=$TOKEN&mode=example-private'");
        assert!(in_definition(&private), "{private}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_command_and_its_argument_list_can_be_separate_fields() {
    let mut blocked = Vec::new();
    for text in [
        r#"{"command":"curl","args":["-d","client_secret=$S&grant_type=x"]}"#,
        r#"{"command": "curl", "args": ["-s", "--data", "client_secret=$S&grant_type=x"]}"#,
        r#"{"scripts":{"login":"curl -d 'client_secret=$S&grant_type=x' https://example.org"}}"#,
        r#"["curl", "-d", "client_secret=$S&grant_type=x"]"#,
        r#"{"args": ["curl", "-d", "client_secret=$S&grant_type=x"]}"#,
        r#"args = ["curl", "-d", "client_secret=$S&grant_type=x"]"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$S", "example-private")), "{text}");
        assert!(in_definition(&text.replace("curl", "psql")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"{"command":"psql","args":["-U","curl","-d","password=$TOKEN&mode=example-private"]}"#,
        r#"{"command":"psql","args":["curl","-d","password=$TOKEN&mode=example-private"]}"#,
        r#"{"args":["curl","-d","password=$TOKEN&mode=example-private"],"command":"psql"}"#,
        r#"{"command":"curl","args":["-d","","password=$TOKEN&mode=example-private"]}"#,
        r#"curl -d "" "password=$TOKEN&mode=example-private""#,
        r#"{"command":"curl","args":["-d","a"]} {"command":"psql","args":["-d","password=$TOKEN&mode=example-private"]}"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn shorthand_fields_spreads_and_comments_can_follow_a_reference() {
    let mut blocked = Vec::new();
    for text in [
        r#"connect({ password: "$PASSWORD", host, port })"#,
        r#"fetch(url, { token: "$TOKEN", ...rest })"#,
        r#"fetch(url, {
    headers: { Authorization: `Bearer ${TOKEN}` },
    body,
})"#,
        "{\n  \"token\": \"$TOKEN\", // from the environment\n  \"mode\": \"read\"\n}",
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(
            in_definition(
                &text
                    .replace("TOKEN", "TOKEN-example-private")
                    .replace("PASSWORD", "PASSWORD-example-private")
            ),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    assert!(in_definition(
        r#"connect({ token: "$TOKEN", host, password: "example-private" })"#
    ));
}

#[test]
fn a_closed_call_can_be_used_in_an_expression() {
    let blocked: Vec<_> = [
        r#"fetch(url, { headers: { "Authorization": "Bearer $TOKEN" } }).then(r => r.json())"#,
        r#"Client(api_key="<key>").run()"#,
        r#"if login(token="$TOKEN"):"#,
        r#"print(login(token="$TOKEN"), "ok")"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"login(token="$TOKEN"),example-private"#,
        r#"Client(api_key="$API_KEY").example-private"#,
        r#"Client(api_key="$API_KEY").login(password="example-private")"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn ordinary_public_request_headers_can_accompany_a_reference() {
    let blocked: Vec<_> = [
        r#"headers: { Accept: "application/vnd.github+json" }"#,
        r#"headers: { "Content-Type": "application/json; charset=utf-8" }"#,
        r#"headers: { Accept: "text/event-stream" }"#,
        r#"headers: { "User-Agent": "example", Authorization: "Bearer $TOKEN" }"#,
        r#"headers: { Authorization: "Bearer $TOKEN", "X-GitHub-Api-Version": "2022-11-28" }"#,
    ]
    .into_iter()
    .filter(|text| in_definition(text))
    .collect();
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"headers: { "Content-Type": "application/json; password=example-private" }"#,
        r#"headers: { "X-GitHub-Api-Version": "example-private" }"#,
        r#"headers: { "X-Custom": "example-private" }"#,
        r#"headers: { Accept: "application/json", "X-Api-Key": "example-private" }"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_named_argument_can_start_on_the_next_line() {
    for args in [
        "    api_key=\"$API_KEY\",\n    timeout=30,",
        "    timeout=30,\n    api_key=\"$API_KEY\",",
        "    api_key=\"$API_KEY\"",
    ] {
        let text = format!("client = Client(\n{args}\n)");
        assert!(!in_definition(&text), "{text}");
        assert!(in_definition(&text.replace("$API_KEY", "example-private")));
        assert!(in_definition(
            &text.replace("\"$API_KEY\"", "\"$API_KEY\" + \"example-private\"")
        ));
    }
}

#[test]
fn a_reference_can_be_in_a_table_inside_an_array() {
    let mut blocked = Vec::new();
    for text in [
        r#"servers = [{ api_key = "$API_KEY", mode = "read" }]"#,
        r#"servers = [{api_key = "$API_KEY"}]"#,
        r#"servers = [{mode="read"}, {api_key = "$API_KEY"}]"#,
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
fn positional_arguments_must_not_concatenate_a_literal_to_a_reference() {
    let mut missed = Vec::new();
    for prefix in [
        r#"run("tool", "--password", "$TOKEN""#,
        r#"send("x", "Authorization: Bearer $TOKEN""#,
        r#"f("PASSWORD=$TOKEN""#,
    ] {
        for join in [" + ", " ", " +\n    "] {
            let text = format!("{prefix}{join}\"example-private\")");
            if !in_definition(&text) {
                missed.push(text);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn calls_can_take_positional_arguments_or_nested_collections() {
    let mut blocked = Vec::new();
    for text in [
        r#"requests.get(url, json={"token": "$TOKEN"},)"#,
        r#"requests.get(url, json={"token": "$TOKEN"},timeout=10)"#,
        r#"subprocess.run(args=["--token", "$TOKEN"],check=True)"#,
        r#"run("tool", "--password", "$TOKEN", "--mode", "read")"#,
        r#"send("x", "Authorization: Bearer $TOKEN", "ok")"#,
        r#"f("PASSWORD=$TOKEN",)"#,
        r#"send("x", {"token": "$TOKEN"}, "ok")"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn usage_can_put_a_short_flag_or_placeholder_after_a_reference() {
    let mut blocked = Vec::new();
    for next in ["-v", "<url>", "-v <url>", "-v | --verbose", "<url> --quiet"] {
        let text = format!("Usage: deploy [--token <token> {next}]");
        if in_definition(&text) {
            blocked.push(text);
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for suffix in ["-example-private", "-vexample-private", "<url>example-private", "<url"] {
        let text = format!("Usage: deploy [--token <token> {suffix}]");
        assert!(in_definition(&text), "{text}");
    }
}

#[test]
fn a_quoted_command_in_an_argument_list_keeps_its_program() {
    let mut blocked = Vec::new();
    for text in [
        r#"["bash", "-c", "GH_TOKEN=$GITHUB_TOKEN gh pr list"]"#,
        r#"["/bin/bash","-euo","pipefail","-c","GH_TOKEN=$GITHUB_TOKEN gh pr list"]"#,
        r#"{"command":"bash","args":["-c","GH_TOKEN=$GITHUB_TOKEN gh pr list"]}"#,
        r#"{"args":["-c","GH_TOKEN=$GITHUB_TOKEN gh pr list"],"command":"sh"}"#,
        r#"{"args":["sh","-c","GH_TOKEN=$GITHUB_TOKEN gh pr list"]}"#,
        r#"args = ["ssh", "-p", "22", "host", "GH_TOKEN=$GITHUB_TOKEN gh pr list"]"#,
        r#"["psql", "-d", "password=$GITHUB_TOKEN dbname=example"]"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(
            in_definition(&text.replace("$GITHUB_TOKEN", "example-private")),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn an_argument_cannot_change_the_program_that_owns_a_list() {
    let missed: Vec<_> = [
        r#"["tool","bash","-c","PASSWORD=$TOKEN example-private"]"#,
        r#"["env","APP=bash","-c","PASSWORD=$TOKEN example-private"]"#,
        r#"["bash","-c","true","PASSWORD=$TOKEN example-private"]"#,
        r#"["bash","-c","export \"PASSWORD=$TOKEN example-private\""]"#,
        r#"{"command":"tool","args":["bash","-c","PASSWORD=$TOKEN example-private"]}"#,
        r#"{"args":["bash","-c","PASSWORD=$TOKEN example-private"],"command":"tool"}"#,
        r#"["psql","-U","curl","-d","password=$TOKEN&mode=example-private"]"#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_wrapper_option_and_its_value_precede_the_command() {
    let mut blocked = Vec::new();
    for prefix in [
        "sudo -u deploy",
        "sudo -n -u deploy -g staff --",
        "sudo --user deploy",
        "sudo --user=deploy",
        "/usr/bin/sudo -H -u deploy",
        "sudo -udeploy",
        "env -i -u APP",
        "env --unset=APP",
        "sudo -u deploy env LANG=C",
    ] {
        for command in [
            "bash -c 'GH_TOKEN=$GITHUB_TOKEN gh pr list'",
            "curl -d 'password=$GITHUB_TOKEN&mode=read'",
        ] {
            let text = format!("{prefix} {command}");
            if in_definition(&text) {
                blocked.push(text.clone());
            }
            assert!(
                in_definition(&text.replace("$GITHUB_TOKEN", "example-private")),
                "{text}"
            );
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_wrapper_option_value_cannot_stand_in_for_the_command() {
    for prefix in ["sudo -u", "sudo --user", "env -u", "env --unset"] {
        for text in [
            format!(r#"{prefix} "curl" psql -d 'password=$TOKEN&mode=example-private'"#),
            format!(r#"{prefix} "ssh" export "PASSWORD=$TOKEN example-private""#),
            format!(r#"{prefix} bash -c "PASSWORD=$TOKEN example-private""#),
        ] {
            assert!(in_definition(&text), "{text}");
        }
    }
}
