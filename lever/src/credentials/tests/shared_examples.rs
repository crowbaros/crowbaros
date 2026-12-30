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
