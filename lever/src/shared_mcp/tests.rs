// SPDX-License-Identifier: MIT

mod json_text;
mod payloads;
mod settings;

use super::*;
use crate::keyring::{Keyring, KeyringError, MemoryKeyring};
use crowbar_protocol::lever::{McpChange, McpKeyStatus, McpSetup};
use proptest::prelude::*;
use std::io::{BufReader, Write};
use std::net::TcpListener;

fn check(server: &SharedMcpServer, keyring: &dyn Keyring) -> Result<usize> {
    let values = secrets::read(server, keyring)?;
    discover(server, &values, Instant::now() + CHECK_TIME).map(|tools| tools.len())
}

fn setup() -> McpSetup {
    McpSetup {
        name: "books".into(),
        target: McpTarget::Command {
            program: "books".into(),
            args: vec![],
        },
        variables: vec!["KEY".into()],
        enabled: true,
        start_with_session: false,
        excluded: vec![],
    }
}

fn save(keys: &dyn Keyring, setup: McpSetup, secret: &str) -> SharedMcpServer {
    let edit = McpChange::Save {
        expected: None,
        setup,
        values: [("KEY".into(), secret.into())].into(),
    };
    let mut change = Change::prepare(Vec::new(), edit, keys).unwrap();
    change.cleanup(true, keys).unwrap();
    change.servers.remove(0)
}

proptest! {
    #[test]
    fn shared_mcp_variable_values_cannot_change_a_launch_argument_or_enter_configuration(
        raw in "[a-zA-Z0-9]{12,96}", enabled in any::<bool>(), choices in 0u32..32
    ) {
        let keys = MemoryKeyring::unlocked();
        let value = format!("example-{raw}");
        let mut configured = setup();
        configured.enabled = enabled;
        for index in 0..5 {
            if choices & (1 << index) != 0 {
                configured.excluded.push(format!("instance-{index}"));
            }
        }
        let server = save(keys.as_ref(), configured, &value);
        for index in 0..5 {
            prop_assert_eq!(server.offered_to(&format!("instance-{index}")), enabled && choices & (1 << index) == 0);
        }
        let spec = registration(Path::new("/bin/lever"), &server).unwrap();
        prop_assert_eq!(&spec.args, &[RUN_SERVER]);
        let diagnostic = format!("{spec:?}");
        prop_assert!(!diagnostic.contains(&value));
        prop_assert!(spec.action_permissions.is_empty());
        prop_assert!(!spec.name.starts_with("crowbar"));
        let public = serde_json::to_string(&server).unwrap();
        prop_assert!(!public.contains(&value));
        let setup = &spec.env.iter().find(|(key,_)| key == ENV_SETUP).unwrap().1;
        prop_assert_eq!(STANDARD.decode(setup).unwrap(), public.as_bytes());
        prop_assert!(secrets::read(&server, keys.as_ref()).unwrap()["KEY"].as_str() == value);
    }
}

#[test]
fn saving_and_rolling_back_do_not_move_credentials_between_destinations() {
    let keys = MemoryKeyring::unlocked();
    let saved = save(keys.as_ref(), setup(), "first-example");
    let mut changed = saved.clone();
    changed.setup.target = McpTarget::Http {
        address: "https://example.org/mcp".into(),
    };
    assert!(secrets::read(&changed, keys.as_ref()).is_err());
    let edit = |setup, values| McpChange::Save {
        expected: Some(saved.clone()),
        setup,
        values,
    };
    let stage = |change| Change::prepare(vec![saved.clone()], change, keys.as_ref());
    let private_name = McpSetup {
        name: "first-example".into(),
        ..setup()
    };
    assert!(stage(edit(private_name, Values::new())).is_err());
    assert!(stage(edit(changed.setup, Values::new())).is_err());
    let rotate = || edit(setup(), [("KEY".into(), "replacement-example".into())].into());
    keys.fail_next(KeyringError::Failed("example-error-details".into()));
    let failure = stage(rotate()).err().unwrap();
    assert!(!failure.contains("example-error-details"));
    let aborted = stage(rotate()).unwrap();
    assert_eq!(aborted.servers[0].registered_name(), saved.registered_name());
    aborted.cleanup(false, keys.as_ref()).unwrap();
    assert_eq!(key_status(&aborted.servers[0], keys.as_ref()), McpKeyStatus::Missing);
    assert_eq!(key_status(&saved, keys.as_ref()), McpKeyStatus::Set);
    let committed = stage(rotate()).unwrap();
    committed.cleanup(true, keys.as_ref()).unwrap();
    assert!(secrets::read(&saved, keys.as_ref()).is_err());
    let next = &committed.servers[0];
    assert!(secrets::read(next, keys.as_ref()).unwrap()["KEY"].as_str() == "replacement-example");
    keys.set_locked(true);
    assert_eq!(key_status(next, keys.as_ref()), McpKeyStatus::Locked);
    assert!(check(next, keys.as_ref()).unwrap_err().contains("locked"));
    keys.set_locked(false);
    let removal = Change::prepare(
        vec![next.clone()],
        McpChange::Remove { expected: next.clone() },
        keys.as_ref(),
    )
    .unwrap();
    removal.cleanup(true, keys.as_ref()).unwrap();
    assert_eq!(key_status(next, keys.as_ref()), McpKeyStatus::Missing);
}

#[test]
fn shared_mcp_rejects_ambiguous_or_private_targets_before_accessing_the_keyring() {
    for arg in [
        "--api-key",
        "--key",
        "--token=private",
        "Bearer private",
        "--password",
        "--header",
        "sk-example",
        "https://user:pass@example.org",
    ] {
        let target = McpTarget::Command {
            program: "books".into(),
            args: vec![arg.into()],
        };
        assert!(validation::validate_setup(&McpSetup { target, ..setup() }).is_err());
    }
    for url in [
        "http://example.org",
        "https://name@example.org",
        "https://sk-example.example.org/mcp",
        "https://example.org/?key=private",
        "https://example.org/#private",
        "file:///tmp/local",
    ] {
        let target = McpTarget::Http { address: url.into() };
        assert!(validation::validate_setup(&McpSetup { target, ..setup() }).is_err());
    }
    let target = McpTarget::Http {
        address: "https://example.org/mcp".into(),
    };
    for fields in [
        vec!["Authorization", "authorization"],
        vec!["Mcp-Session-Id"],
        vec!["ghp_example"],
        vec!["Host"],
        vec!["\r\n"],
    ] {
        let variables = fields.into_iter().map(str::to_owned).collect();
        assert!(
            validation::validate_setup(&McpSetup {
                target: target.clone(),
                variables,
                ..setup()
            })
            .is_err()
        );
    }
}

#[test]
fn shared_mcp_checks_the_local_protocol_without_calling_tools_or_showing_server_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fixture.py");
    std::fs::write(
        &file,
        r#"import json,os,sys
for line in sys.stdin:
    message = json.loads(line)
    method = message["method"]
    assert os.environ["KEY"] == "private-example"
    assert "CROWBAR_MCP_AUTH" not in os.environ
    print(os.environ["KEY"], file=sys.stderr)
    if method == "notifications/initialized": continue
    if method == "initialize":
        result = {"capabilities":{"tools":{}},"protocolVersion":"2025-06-18"}
    elif method == "tools/list":
        if message["params"] == {}:
            first = message["id"]
            assert isinstance(first, str)
            result = {"tools":[{"name":"read","inputSchema":{"type":"object"}}],"nextCursor":"page2"}
        else:
            assert message["id"] != first and message["params"] == {"cursor":"page2"}
            result = {"tools":[{"name":"list","inputSchema":{"type":"object"}}]}
    else: raise ValueError(method)
    print(json.dumps({"jsonrpc":"2.0","id":message["id"],"result":result}),flush=True)
"#,
    )
    .unwrap();
    let mut configured = setup();
    configured.target = McpTarget::Command {
        program: "python3".into(),
        args: vec![file.display().to_string()],
    };
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), configured, "private-example");
    assert_eq!(check(&server, keys.as_ref()), Ok(2));
    std::fs::write(&file, "import os; print(os.environ['KEY'],flush=True)").unwrap();
    assert_eq!(check(&server, keys.as_ref()), Err(PROTOCOL));
    let deadline = Instant::now() + Duration::from_millis(75);
    std::fs::write(&file, "import time; print('{',end='',flush=True); time.sleep(10)").unwrap();
    assert_eq!(
        local::check("python3", &[file.display().to_string()], &Values::new(), deadline),
        Err(TIMEOUT)
    );
}

#[test]
fn shared_mcp_changes_before_listing_do_not_repeat_the_first_page() {
    let mut lists = 0;
    check_exchange(|request, changed| {
        let result = match request["method"].as_str().unwrap() {
            "initialize" => {
                *changed = true;
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}})
            }
            "notifications/initialized" => return Ok(Value::Null),
            "tools/list" => {
                lists += 1;
                json!({"tools":[]})
            }
            _ => panic!("unexpected MCP request"),
        };
        Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
    })
    .unwrap();
    assert_eq!(lists, 1);
}

#[test]
fn shared_mcp_check_stops_on_a_repeated_cursor_without_echoing_it() {
    let mut requests = 0;
    let result = check_exchange(|request, _| {
        requests += 1;
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion":"2025-06-18", "capabilities":{"tools":{}}}),
            "notifications/initialized" => return Ok(Value::Null),
            "tools/list" => json!({"tools":[], "nextCursor":"private-example"}),
            _ => panic!("unexpected MCP request"),
        };
        Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
    });
    assert_eq!(requests, 4);
    let reason = result.unwrap_err();
    assert!(reason.contains("repeated") && !reason.contains("private-example"));
}

#[test]
fn shared_mcp_http_negotiates_a_session_and_lists_tools_over_events() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        for (index, method) in ["initialize", "notifications/initialized", "tools/list", "tools/list"]
            .into_iter()
            .enumerate()
        {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut input = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut headers).unwrap() > 0);
            }
            let headers = headers.to_ascii_lowercase();
            assert!(headers.contains("key: private-example"));
            assert_eq!(headers.contains("mcp-session-id: local"), index != 0);
            assert_eq!(headers.contains("mcp-protocol-version: 2025-06-18"), index != 0);
            let size = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; size];
            input.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["method"], method);
            let (status, kind, body) = match index {
                0 => (
                    "200 OK",
                    "application/json",
                    r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}},"protocolVersion":"2025-06-18","instructions":"Read private-example"}}"#
                        .to_owned(),
                ),
                1 => ("202 Accepted", "text/plain", String::new()),
                2 => (
                    "200 OK",
                    "text/event-stream",
                    format!(
                        "data: {}\n\ndata: {}\n\n",
                        json!({"jsonrpc":"2.0","method":tools::CHANGED}),
                        json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[]}})
                    ),
                ),
                _ => (
                    "200 OK",
                    "text/event-stream",
                    format!(
                        ": keepalive\n\nid: initial\ndata: \n\ndata: {}\n\n",
                        json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[{"name":"read","inputSchema":{}}]}})
                    ),
                ),
            };
            write!(stream,"HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nMcp-Session-Id: local\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let keys = MemoryKeyring::unlocked();
    let server = save(
        keys.as_ref(),
        McpSetup {
            target: McpTarget::Http { address },
            ..setup()
        },
        "private-example",
    );
    let dir = tempfile::tempdir().unwrap();
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    assert_eq!(cache.check(&server, keys.as_ref()), Ok(1));
    worker.join().unwrap();
    let mut messages = Vec::new();
    send(&mut messages, &initialize()).unwrap();
    let mut output = Vec::new();
    session::Waiting::default()
        .wait(
            &server,
            &mut cache.session(&server, &Values::new()),
            &mut &messages[..],
            &mut output,
        )
        .unwrap();
    let response: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(response["result"]["instructions"], "Read [redacted]");
}

fn http_request(listener: &TcpListener) -> (std::net::TcpStream, Value) {
    use std::os::fd::AsRawFd;
    let mut poll = [libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(crate::sys::poll(&mut poll, 3000).unwrap(), 1, "No request arrived");
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut input = BufReader::new(&stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(input.read_line(&mut headers).unwrap() > 0);
    }
    let size = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; size];
    input.read_exact(&mut body).unwrap();
    (stream, serde_json::from_slice(&body).unwrap())
}

#[test]
fn shared_mcp_http_answers_a_ping_before_the_list_finishes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let (mut stream, list) = http_request(&listener);
        assert_eq!(list["method"], "tools/list");
        let ping = format!("data: {}\n\n", json!({"jsonrpc":"2.0","id":"alive","method":"ping"}));
        let result = format!("data: {}\n\n", json!({"jsonrpc":"2.0","id":42,"result":{"tools":[]}}));
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ping}",ping.len()+result.len()).unwrap();
        let (mut second, answer) = http_request(&listener);
        assert_eq!(answer, json!({"jsonrpc":"2.0","id":"alive","result":{}}));
        write!(
            second,
            "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream.write_all(result.as_bytes()).unwrap();
    });
    let answer = http::Client::new(&address, &Values::new()).exchange(
        &json!({"jsonrpc":"2.0","id":42,"method":"tools/list"}),
        Some(Instant::now() + CHECK_TIME),
        |_| Ok(()),
    );
    worker.join().unwrap();
    assert_eq!(answer.unwrap()["result"]["tools"], json!([]));
}

#[test]
fn shared_mcp_private_values_do_not_change_the_wire_format() {
    let values = [
        ("LOG_FORMAT".into(), "json".into()),
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("EXAMPLE".into(), "sample-private".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":42,"result":{
        "content":[{"type":"text","text":"sample-private"}],
        "structuredContent":{"item":"sample-private","sample-private":"text"}
    }});
    redact(&mut reply, &values).unwrap();
    assert_eq!(
        reply,
        json!({"jsonrpc":"2.0","id":42,"result":{
            "content":[{"type":"text","text":"[redacted]"}],
            "structuredContent":{"item":"[redacted]","[redacted]":"text"}
        }})
    );
}

#[test]
fn shared_mcp_exact_values_and_bearer_tokens_are_hidden_in_nested_output() {
    let values = [
        ("Access".into(), "example".into()),
        ("Authorization".into(), "Bearer example-private".into()),
        ("Page".into(), "2".into()),
    ]
    .into();
    let mut message = json!({"jsonrpc":"2.0","id":1,"result":{
        "content":[{"text":"Bearer example-private and example-private"}],
        "structuredContent":{"jsonrpc":"example-private","protocolVersion":"example-private"}
    }});
    redact(&mut message, &values).unwrap();
    assert_eq!(message["jsonrpc"], "2.0");
    assert_eq!(message["result"]["content"][0]["text"], "[redacted] and [redacted]");
    assert_eq!(
        message["result"]["structuredContent"],
        json!({"jsonrpc":"[redacted]","protocolVersion":"[redacted]"})
    );
}

#[test]
fn shared_mcp_rejects_a_credential_copied_into_an_argument_and_masks_it_in_a_result_key() {
    let mut configured = setup();
    configured.target = McpTarget::Command {
        program: "task-server".into(),
        args: vec!["--option=same-example".into()],
    };
    let values = [("KEY".into(), "same-example".into())].into();
    assert!(validation::validate_setup(&configured).is_ok());
    assert!(validation::validate_values(&configured, &values).is_err());
    let values = [("A".into(), "bearer same-example".into()), ("B".into(), "abc".into())].into();
    let mut response = json!({"jsonrpc":"2.0","id":1,"result":{"same-example":"example abc was echoed"}});
    redact(&mut response, &values).unwrap();
    assert_eq!(response["result"]["[redacted]"], "example [redacted] was echoed");
}

#[test]
fn shared_mcp_an_http_authentication_error_or_redirect_does_not_echo_the_server_reply() {
    for (status, message) in [
        ("403 Forbidden", "refused access"),
        ("301 Moved Permanently", "redirected"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/mcp", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            let mut request = BufReader::new(&stream);
            while !line.ends_with("\r\n\r\n") {
                assert!(request.read_line(&mut line).unwrap() > 0);
            }
            let length: usize = line
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .unwrap()
                .parse()
                .unwrap();
            request.read_exact(&mut vec![0; length]).unwrap();
            write!(stream,"HTTP/1.1 {status}\r\nContent-Length: 15\r\nLocation: /secret\r\nConnection: close\r\n\r\nprivate-example").unwrap();
        });
        let keys = MemoryKeyring::unlocked();
        let server = save(
            keys.as_ref(),
            McpSetup {
                target: McpTarget::Http { address },
                ..setup()
            },
            "private-example",
        );
        let reason = check(&server, keys.as_ref()).unwrap_err();
        assert!(reason.contains(message), "{reason}");
        assert!(!reason.contains("private-example"));
        worker.join().unwrap();
    }
}

#[test]
fn shared_mcp_review_flags_and_attached_credentials_never_reach_public_settings() {
    for arg in [
        "--accessToken",
        "--clientSecret",
        "--githubToken=example-private",
        "--pat",
        "--pAt:example-private",
        "--apiKey",
        "--authHeader",
        "--httpHeaders",
        "--privateKey",
        "--password-file",
        "-HAuthorization: example-private",
        "-uuser:example-private",
    ] {
        let target = McpTarget::Command {
            program: "books".into(),
            args: vec![arg.into()],
        };
        assert!(
            validation::validate_setup(&McpSetup { target, ..setup() }).is_err(),
            "{arg}"
        );
    }
    for address in ["https://example.org/mcp-auth", "https://example.org/v1/auth/mcp"] {
        let target = McpTarget::Http {
            address: address.into(),
        };
        assert!(validation::validate_setup(&McpSetup { target, ..setup() }).is_ok());
    }
    for address in [
        "https://example.org/sk-example",
        "https://example.org/apiKey=example-private",
    ] {
        let target = McpTarget::Http {
            address: address.into(),
        };
        assert!(validation::validate_setup(&McpSetup { target, ..setup() }).is_err());
    }
}

#[test]
fn shared_mcp_echoed_header_credentials_stay_private_after_trimming_and_splitting() {
    let values = [
        ("Authorization".into(), "  bEaReR   example-private  ".into()),
        ("cookie".into(), "id=first-example; pref=second-example".into()),
    ]
    .into();
    for part in ["example-private", "first-example", "second-example"] {
        let mut message = json!({"jsonrpc":"2.0","id":"id","result":{
            "structuredContent":{(part):[{"name":part}]}
        }});
        redact(&mut message, &values).unwrap();
        assert_eq!(
            message["result"]["structuredContent"],
            json!({"[redacted]":[{"name":"[redacted]"}]})
        );
        let setup = McpSetup {
            variables: values.keys().cloned().collect(),
            target: McpTarget::Http {
                address: format!("https://example.org/{part}"),
            },
            ..setup()
        };
        assert!(validation::validate_values(&setup, &values).is_err());
    }
}

#[test]
fn shared_mcp_rejects_malformed_server_envelopes_before_forwarding_them() {
    for mut message in [
        json!({"jsonrpc":"2.0","id":1,"method":"ping","result":{}}),
        json!({"jsonrpc":"2.0","id":{},"result":{}}),
        json!({"jsonrpc":"2.0","id":1,"error":"bad"}),
        json!({"jsonrpc":"2.0","id":1,"error":{},"result":{}}),
        json!({"jsonrpc":"2.0","id":1,"method":""}),
    ] {
        assert_eq!(redact(&mut message, &Values::new()), Err(PROTOCOL));
    }
}

#[test]
fn shared_mcp_attached_user_and_basic_credentials_leave_python_unbuffered_mode_usable() {
    for (args, allowed) in [
        (vec!["-u", "books.py"], true),
        (vec!["--user", "reader"], true),
        (vec!["-u", "reader:example-private"], false),
        (vec!["--user", "reader:example-private"], false),
        (vec!["--user=reader:example-private"], false),
        (vec!["--option=Basic example-private"], false),
    ] {
        let target = McpTarget::Command {
            program: "python3".into(),
            args: args.into_iter().map(str::to_owned).collect(),
        };
        assert_eq!(
            validation::validate_setup(&McpSetup { target, ..setup() }).is_ok(),
            allowed
        );
    }
}

#[test]
fn shared_mcp_review_common_values_leave_ids_envelopes_and_schema_identifiers_intact() {
    let values = [
        ("LOG_LEVEL".into(), "error".into()),
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("DB_NAME".into(), "books".into()),
        ("X-Type".into(), "object".into()),
        ("X-Id".into(), "id".into()),
        ("PAGE".into(), "2".into()),
        ("KEY".into(), "example-private".into()),
    ]
    .into();
    let mut message = json!({"jsonrpc":"2.0","id":"id","result":{"tools":[
        {"name":"list_books","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]},
        "description":"example-private page 2 of 200"}
    ]}});
    let mut expected = message.clone();
    expected["result"]["tools"][0]["description"] = json!("[redacted] page [redacted] of 200");
    redact(&mut message, &values).unwrap();
    assert_eq!(message, expected);
    let mut error = json!({"jsonrpc":"2.0","id":5,"error":{"code":-32000,"message":"error 2 of 200"}});
    redact(&mut error, &values).unwrap();
    assert_eq!(
        error,
        json!({"jsonrpc":"2.0","id":5,"error":{"code":-32000,"message":"[redacted] [redacted] of 200"}})
    );
    let mut content = json!({"jsonrpc":"2.0","id":5,"result":{"structuredContent":{"id":{"text":"text","type":"id"},"page":"2 and 200"}}});
    redact(&mut content, &values).unwrap();
    assert_eq!(
        content["result"]["structuredContent"],
        json!({"[redacted]":{"text":"text","type":"[redacted]"},"page":"[redacted] and 200"})
    );
}

#[test]
fn shared_mcp_preserves_structured_fields_advertised_in_the_tool_schema() {
    let values = [
        ("LOG_LEVEL".into(), "error".into()),
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("API_KEY".into(), "example-private".into()),
    ]
    .into();
    let mut list = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
        "name":"list_books","inputSchema":{"type":"object"},
        "outputSchema":{"type":"object","required":["text","error"],
            "properties":{"text":{"type":"string"},"error":{"type":"boolean"}}}
    }]}});
    let schema = list.clone();
    redact(&mut list, &values).unwrap();
    assert_eq!(list, schema);
    let mut reply = json!({"jsonrpc":"2.0","id":2,"result":{
        "content":[], "structuredContent":{"text":"Dune example-private","error":false}
    }});
    redact(&mut reply, &values).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"],
        json!({"text":"Dune [redacted]","error":false})
    );
}

#[test]
fn shared_mcp_a_log_level_survives_masking_the_log_message() {
    let values = [("LOG_LEVEL".into(), "error".into())].into();
    let mut log = json!({"jsonrpc":"2.0","method":"notifications/message","params":{
        "level":"error","data":"An error occurred"
    }});
    redact(&mut log, &values).unwrap();
    assert_eq!(log["params"]["level"], "error");
    assert_eq!(log["params"]["data"], "An [redacted] occurred");
}

#[test]
fn shared_mcp_keeps_negotiation_fields_and_masks_private_paths_in_returned_text() {
    let values = [
        ("ROOT".into(), "/srv/library".into()),
        ("X-Section".into(), "tools".into()),
        ("X-Field".into(), "listChanged".into()),
        ("PAGE".into(), "2".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":"2","result":{
        "protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":true}},
        "instructions":"Look in /srv/library/dune.txt"
    }});
    let mut expected = reply.clone();
    expected["result"]["instructions"] = json!("Look in [redacted]/dune.txt");
    redact(&mut reply, &values).unwrap();
    assert_eq!(reply, expected);
}

#[test]
fn shared_mcp_common_arguments_have_no_general_exemption_for_matching_values() {
    for (key, value, args, allowed) in [
        ("MCP_TRANSPORT", "stdio", vec!["--transport", "stdio"], true),
        ("MCP_TRANSPORT", "stdio", vec!["--transport=stdio"], true),
        ("MCP_TRANSPORT", "stdio", vec!["--other=stdio"], false),
        ("KEY", "stdio", vec!["--transport=stdio"], false),
        ("MCP_TRANSPORT", "stdio", vec!["--other", "stdio"], false),
        ("KEY", "stdio", vec!["--transport", "stdio"], false),
        (
            "MCP_TRANSPORT",
            "example-private",
            vec!["--transport", "example-private"],
            false,
        ),
        ("DEBUG", "1", vec!["book-server@1"], true),
        ("DEBUG", "1", vec!["-y", "book-server@1"], true),
        ("DEBUG", "1", vec!["1"], false),
        ("DEBUG", "1", vec!["book-server", "extra@1"], false),
        ("KEY", "1", vec!["book-server@1"], false),
    ] {
        let server = McpSetup {
            variables: vec![key.into()],
            target: McpTarget::Command {
                program: "npx".into(),
                args: args.into_iter().map(str::to_owned).collect(),
            },
            ..setup()
        };
        let values = [(key.into(), value.into())].into();
        assert_eq!(validation::validate_values(&server, &values).is_ok(), allowed);
    }
}

#[test]
fn shared_mcp_check_refuses_identifiers_containing_a_credential_on_both_transports() {
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), setup(), "abc");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list.py");
    std::fs::write(&path,r#"import json, os, sys
for line in sys.stdin:
    request=json.loads(line)
    if request["method"] == "notifications/initialized": continue
    if request["method"] == "initialize":
        result={"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}
    else:
        result={"tools":[{"name":"read","inputSchema":{"type":"object","properties":{os.environ["KEY"]:{"type":"string"}}}}]}
    print(json.dumps({"jsonrpc":"2.0","id":request["id"],"result":result}),flush=True)
"#).unwrap();
    let values = secrets::read(&server, keys.as_ref()).unwrap();
    let reason = local::check(
        "python3",
        &[path.display().to_string()],
        &values,
        Instant::now() + CHECK_TIME,
    )
    .unwrap_err();
    assert!(reason.contains("private value") && !reason.contains("abc"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let (mut stream, request) = http_request(&listener);
        let body=json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[{"name":"list_abc","inputSchema":{"type":"object"}}]}}).to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let mut client = http::Client::new(&address, &values);
    let result = client.exchange(
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        Some(Instant::now() + CHECK_TIME),
        |_| Ok(()),
    );
    assert_eq!(result, Err(reason));
    worker.join().unwrap();
}

proptest! {
    #[test]
    fn shared_mcp_masks_each_short_private_word_without_replacing_parts_of_larger_words(
        private in "[a-z0-9]{1,3}", left in "[a-z0-9]{1,3}", right in "[a-z0-9]{1,3}"
    ) {
        let values = [("KEY".into(), private.clone().into())].into();
        let mut reply=json!({"jsonrpc":"2.0","id":"match","result":{
            "content":[{"type":"text","text":format!("{private} {left}{private}{right} {private}")}],
            "structuredContent":{(private.clone()):private.clone()}
        }});
        redact(&mut reply,&values).unwrap();
        let expected=format!("[redacted] {left}{private}{right} [redacted]");
        prop_assert_eq!(reply["result"]["content"][0]["text"].as_str(),Some(expected.as_str()));
        prop_assert_eq!(&reply["result"]["structuredContent"],&json!({"[redacted]":"[redacted]"}));
    }
}
