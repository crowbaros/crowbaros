use super::*;

#[test]
fn a_quoted_command_in_an_argument_list_keeps_its_program() {
    let mut blocked = Vec::new();
    for text in [
        r#"["bash", "-c", "GH_TOKEN=$GITHUB_TOKEN gh pr list"]"#,
        r#"args = ["bash", "-c", "GH_TOKEN=$GITHUB_TOKEN gh pr list"]"#,
        r#"["sh", "-c", "tool --token $GITHUB_TOKEN --quiet"]"#,
        r#"{"args": ["ssh", "host", "tool --token $GITHUB_TOKEN --verbose"]}"#,
        r#"{"args": ["psql", "-d", "host=db password=$GITHUB_TOKEN dbname=app"]}"#,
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
        r#"["tool","--label","bash","-c","PASSWORD=$TOKEN example-private"]"#,
        r#"{"command":"psql","args":["bash","-c","PASSWORD=$TOKEN example-private"]}"#,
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

#[test]
fn a_shell_or_connection_string_can_run_through_a_known_wrapper() {
    let mut blocked = Vec::new();
    for text in [
        r#"docker exec app sh -c 'curl -H "Authorization: Bearer $TOKEN" https://example.org'"#,
        r#"kubectl exec pod -- sh -c "tool --token $TOKEN --verbose""#,
        r#"sudo -u app bash -c "tool --token $TOKEN --verbose""#,
        r#"sudo -E bash -c "tool --token $TOKEN --verbose""#,
        r#"env -i bash -c "tool --token $TOKEN --verbose""#,
        r#"ssh host bash -c "tool --token $TOKEN --verbose""#,
        r#"sudo -u postgres psql "host=db password=$DB_PASSWORD dbname=app""#,
        r#"docker exec db psql "host=db password=$DB_PASSWORD dbname=app""#,
        r#"command: bash -c "tool --token $TOKEN --verbose""#,
        r#"docker exec -it -u app db sh -c "tool --token $TOKEN --verbose""#,
        r#"kubectl exec -it pod -c app -- bash -c "tool --token $TOKEN --verbose""#,
        r#"ssh -p 22 host sudo -u deploy sh -c "tool --token $TOKEN --verbose""#,
        r#"["sudo", "-u", "app", "bash", "-c", "GH_TOKEN=$TOKEN gh pr list"]"#,
        r#"['bash', '-c', 'GH_TOKEN=$TOKEN gh pr list']"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(
            in_definition(
                &text
                    .replace("$TOKEN", "example-private")
                    .replace("$DB_PASSWORD", "example-private")
            ),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn a_container_or_remote_host_cannot_choose_the_command() {
    let missed: Vec<_> = [
        r#"docker exec app sh -c 'export "PASSWORD=$TOKEN example-private"'"#,
        r#"docker exec bash -c "PASSWORD=$TOKEN example-private""#,
        r#"docker exec -u bash app -c "PASSWORD=$TOKEN example-private""#,
        r#"docker exec app tool --label bash -c "PASSWORD=$TOKEN example-private""#,
        r#"kubectl exec pod -c bash -- tool -c "PASSWORD=$TOKEN example-private""#,
        r#"kubectl exec pod -- export "PASSWORD=$TOKEN example-private""#,
        r#"ssh bash -c "PASSWORD=$TOKEN example-private""#,
        r#"ssh host export "PASSWORD=$TOKEN example-private""#,
        r#"ssh host tool --label bash -c "PASSWORD=$TOKEN example-private""#,
        r#"tool app sh -c "PASSWORD=$TOKEN example-private""#,
    ]
    .into_iter()
    .filter(|text| !in_definition(text))
    .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn form_data_can_be_an_argument_in_a_command_field_or_quoted_list() {
    let mut blocked = Vec::new();
    for text in [
        r#"command: curl -d "client_secret=$S&grant_type=x" https://example.org"#,
        r#"['curl', '-d', 'client_secret=$S&grant_type=x']"#,
        r#"['curl', "-d", 'client_secret=$S&grant_type=x']"#,
        r#"["sudo", "-u", "app", "curl", "-d", "client_secret=$S&grant_type=x"]"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$S", "example-private")), "{text}");
        assert!(in_definition(&text.replace("curl", "psql")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"['psql', '-U', 'curl', '-d', 'password=$TOKEN&mode=example-private']"#,
        r#"['curl' '-d', 'password=$TOKEN&mode=example-private']"#,
        r#"['curl', '-d', '', 'password=$TOKEN&mode=example-private']"#,
        r#"['curl', '-d',, 'password=$TOKEN&mode=example-private']"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn command_labels_can_start_a_sentence() {
    let mut blocked = Vec::new();
    for label in ["Run:", "run:", "Command:", "command:"] {
        for command in [
            "bash -c 'GH_TOKEN=$TOKEN gh pr list'",
            r#"ssh host "tool --token $TOKEN --verbose""#,
            r#"psql "host=db password=$TOKEN dbname=app""#,
            r#"curl -d "client_secret=$TOKEN&grant_type=x""#,
        ] {
            let text = format!("{label} {command}");
            if in_definition(&text) {
                blocked.push(text.clone());
            }
            assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        }
        let private = format!(r#"{label} tool --label "bash" -c "PASSWORD=$TOKEN example-private""#);
        assert!(in_definition(&private), "{private}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn an_unclosed_call_cannot_borrow_a_list_number_as_its_closing_parenthesis() {
    let mut missed = Vec::new();
    for start in ["See `foo(", "Call helper(", "client = Client("] {
        for line in ["\n", "\r\n", "\r"] {
            for gap in ["", " ", "\t"] {
                for example in [
                    r#"export PASSWORD="$TOKEN",example-private"#,
                    r#"tool --password "$TOKEN","example-private""#,
                    r#"PASSWORD="$TOKEN",mode=example-private"#,
                ] {
                    let text = format!("{start}{line}{example}{line}{gap}{line}1) Next step.");
                    if !in_definition(&text) {
                        missed.push(text);
                    }
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn the_next_instruction_cannot_close_a_call_after_a_shell_assignment() {
    let mut missed = Vec::new();
    for line in ["\n", "\r\n", "\r"] {
        for suffix in [
            "mode=example-private".to_owned(),
            format!("#example-private{line}mode=read"),
            format!(" # comment{line}mode=example-private"),
            "mode=example-private,".to_owned(),
        ] {
            for next in [
                "1) Next step.",
                "  17) Next step.",
                "\t23)\tNext step.",
                "> 3) Next step.",
            ] {
                let text = format!("Call helper({line}PASSWORD=\"$TOKEN\",{suffix}{line}{next}");
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn the_last_argument_can_be_a_number_or_contain_a_quoted_list_marker() {
    for text in [
        "Client(\n  api_key=\"$TOKEN\",\n  timeout=30)",
        "Client(\n  api_key=\"$TOKEN\", # set in the environment\n  timeout=choose(\n    1)\n)",
        "Client(\n  api_key=\"$TOKEN\",\n  mode=\"1) Next step.\")",
        "run(\"tool\", \"--token\", \"$TOKEN\",\n  1)",
        "run(\"tool\", \"--token\", \"$TOKEN\",\n  1)  # retry once",
        "Client(\n  api_key=\"$TOKEN\",\n  mode=choose(1, 2),\n)\n1) Next step.",
    ] {
        assert!(!in_definition(text), "{text}");
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    for text in [
        "Call helper(\nPASSWORD=\"$TOKEN\",mode=example-private\n  1)  # retry once",
        "run(\"tool\", \"--token\", \"$TOKEN\" + \"example-private\",\n  1)  # retry once",
        "run(\"tool\", \"--token\", \"$TOKEN\",\n  1)example-private",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_shell_assignment_cannot_be_a_positional_argument_of_an_old_call() {
    for start in ["See `foo(", "Call helper("] {
        for example in [
            r#"export PASSWORD="$TOKEN",example-private"#,
            r#"tool --password "$TOKEN","example-private""#,
        ] {
            let text = format!("{start}\n{example}\n1) Next step.");
            assert!(in_definition(&text), "{text}");
        }
    }
    for args in [
        "api_key=\"$TOKEN\",\n  timeout=30",
        "api_key=\"$TOKEN\",\n  timeout=choose(10, 20),",
        "user=\"example\",\n  api_key=\"$TOKEN\"",
    ] {
        let text = format!("client = Client(\n  {args}\n)");
        assert!(!in_definition(&text), "{text}");
    }
}

#[test]
fn reference_only_examples_can_include_a_named_argument_spread_or_comment() {
    let mut blocked = Vec::new();
    for text in [
        r#"Client(api_key="$TOKEN", **kwargs)"#,
        "Client(\n  api_key=\"$TOKEN\", # set in the environment\n  timeout=30,\n)",
        "{\n  \"token\": \"$TOKEN\" // set in the environment\n}",
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        assert!(
            in_definition(&text.replace("$TOKEN", "$TOKEN-example-private")),
            "{text}"
        );
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"Client(api_key="$TOKEN", **kwargs-example-private)"#,
        "Client(api_key=\"$TOKEN\", # comment\n password=\"example-private\")",
        "{\n  \"token\": \"$TOKEN\" // comment\n example-private\n}",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn reference_only_examples_can_chain_methods_in_an_outer_call() {
    let mut blocked = Vec::new();
    for text in [
        r#"print(Client(api_key="$TOKEN").run())"#,
        r#"print(Client(api_key="$TOKEN").run().read())"#,
        r#"console.log(fetch(url, { headers: { "Authorization": "Bearer $TOKEN" } }).then(r => r.json()))"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        assert!(in_definition(&format!("{text}example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"print(Client(api_key="$TOKEN").run()example-private)"#,
        r#"print(Client(api_key="$TOKEN").login(password="example-private"))"#,
        r#"print(Client(api_key="$TOKEN") + "example-private")"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn reference_only_examples_can_name_an_authentication_scheme_or_collection() {
    let mut blocked = Vec::new();
    for text in [
        r#"auth: { type: "bearer", token: "$TOKEN" }"#,
        r#"{"auth": {"type": "bearer", "token": "$TOKEN"}}"#,
        r#"auth: {type: "bearer", token: "$TOKEN"}"#,
        r#"secrets: { api_key: "$TOKEN" }"#,
        r#"tokens: { github: "$TOKEN" }"#,
        r#"cookies: { session: "$TOKEN" }"#,
        r#"keys: { app: "$TOKEN" }"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
        assert!(in_definition(&format!("{text}example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"{"auth": {"type": "bearer" example-private, "token": "$TOKEN"}}"#,
        r#"auth: {type: "bearer", token: "$TOKEN-example-private"}"#,
        r#"auth: { type: "example-private", token: "$TOKEN" }"#,
        r#"auth: { type: "bearer", value: "example-private" }"#,
        r#"secrets: { app: "example-private" }"#,
        r#"secrets: { type: "bearer" }"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn colon_arguments_can_precede_a_comment_or_a_keyword_spread() {
    let mut blocked = Vec::new();
    for text in [
        "Client(\n  apiKey: \"$API_KEY\", // set in the environment\n  timeout: 30,\n)",
        "Client.new(\n  api_key: \"$API_KEY\",\n  # seconds\n  timeout: 30\n)",
        r#"Client.new(api_key: "$API_KEY", **options)"#,
        r#"request(params: { api_key: "$TOKEN" }, **options)"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        for replacement in ["example-private", "$TOKEN-example-private"] {
            let private = text.replace("$TOKEN", replacement).replace("$API_KEY", replacement);
            assert!(in_definition(&private), "{private}");
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        "Client(apiKey: \"$API_KEY\", // comment\n  example-private)",
        "Client.new(api_key: \"$API_KEY\",\n  # seconds\n  password: \"example-private\")",
        r#"Client.new(api_key: "$API_KEY", **options-example-private)"#,
        r#"request(params: { api_key: "$TOKEN" }, **options-example-private)"#,
        r#"login(token: "$TOKEN",example-private)"#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_bare_map_value_cannot_discard_a_literal_as_a_comment() {
    let mut missed = Vec::new();
    for field in ["API_KEY: $API_KEY", "DB_PASSWORD: <password>", "TOKEN: ${TOKEN}"] {
        for line in ["\n", "\r\n", "\r"] {
            for separator in ["//", " //"] {
                let text = format!("env: {{ {field}{separator}example-private{line}}}");
                if !in_definition(&text) {
                    missed.push(text);
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
    assert!(!in_definition(
        "{\n  \"token\": \"$TOKEN\" // set in the environment\n}"
    ));
}

#[test]
fn a_bearer_type_in_prose_cannot_hide_a_literal() {
    let mut missed = Vec::new();
    for text in [
        r#"Auth type: "Bearer" example-private"#,
        r#"Auth type: 'bearer' example-private"#,
        r#"Auth type: "Bearer"  example-private"#,
    ] {
        if !in_definition(text) {
            missed.push(text);
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
    for text in [
        r#"auth: { type: "bearer", token: "$TOKEN" }"#,
        r#"auth: { token: "$TOKEN", type: "Bearer" }"#,
    ] {
        assert!(!in_definition(text), "{text}");
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
}

#[test]
fn named_arguments_can_use_a_colon_without_loosening_reference_boundaries() {
    let mut blocked = Vec::new();
    for text in [
        r#"Client.new(api_key: "$TOKEN", timeout: 30)"#,
        r#"login(token: "$TOKEN", mode: "read")"#,
        r#"get(url, headers: { Authorization: "Bearer $TOKEN" }, x: 1)"#,
        r#"login(token: "$TOKEN",)"#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"login(token: "$TOKEN",example-private)"#,
        r#"login(token: "$TOKEN" + "example-private", mode: 1)"#,
        "Call helper(\nPASSWORD: \"$TOKEN\",example-private\n1) Next step.",
    ] {
        assert!(in_definition(text), "{text}");
    }
}

#[test]
fn a_blank_line_can_separate_indented_arguments_or_callback_statements() {
    let mut blocked = Vec::new();
    for text in [
        "client = Client(\n    api_key=\"$TOKEN\",\n\n    timeout=30,\n)",
        "client = Client(\n    api_key=\"$TOKEN\",\n\n)",
        "https.get(url, { headers: { Authorization: \"Bearer $TOKEN\" } }, (res) => {\n  let body = \"\";\n\n  res.on(\"end\", done);\n});",
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

#[test]
fn an_invocation_can_follow_container_options_or_combined_flags() {
    let mut blocked = Vec::new();
    for text in [
        r#"kubectl -n prod exec pod -- sh -c "tool --token $TOKEN --verbose""#,
        r#"kubectl --namespace=prod exec pod -- sh -c "tool --token $TOKEN --verbose""#,
        r#"docker compose exec app sh -c "tool --token $TOKEN --verbose""#,
        r#"docker compose exec -T app sh -c "tool --token $TOKEN --verbose""#,
        r#"docker run --rm alpine sh -c "tool --token $TOKEN --verbose""#,
        r#"docker run --rm -it -e MODE=read alpine sh -c "tool --token $TOKEN --verbose""#,
        r#"sudo -iu postgres psql "host=db password=$TOKEN dbname=app""#,
        r#"sudo -nHu deploy sh -c "tool --token $TOKEN --verbose""#,
    ] {
        if in_definition(text) {
            blocked.push(text);
        }
        assert!(in_definition(&text.replace("$TOKEN", "example-private")), "{text}");
    }
    assert!(blocked.is_empty(), "{blocked:?}");
    for text in [
        r#"kubectl -n bash exec pod -- tool -c "PASSWORD=$TOKEN example-private""#,
        r#"docker run --rm bash -c "PASSWORD=$TOKEN example-private""#,
        r#"docker compose exec bash -c "PASSWORD=$TOKEN example-private""#,
        r#"sudo -iu bash -c "PASSWORD=$TOKEN example-private""#,
        r#"sudo -iu curl psql -d "password=$TOKEN&mode=example-private""#,
    ] {
        assert!(in_definition(text), "{text}");
    }
}
