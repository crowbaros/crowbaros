// SPDX-License-Identifier: MIT

use super::*;

#[test]
fn shared_mcp_settings_can_overlap_protocol_identifiers_and_choices() {
    let mut rejected = Vec::new();
    for (key, value, name) in [
        ("GITHUB_TOOLSETS", "issues", "list_issues"),
        ("DB_USER", "user", "create_user"),
        ("DEFAULT_BRANCH", "main", "domain"),
        ("PROTOCOL", "http", "read"),
        ("LOG_LEVEL", "INFO", "read"),
        ("LOG_LEVEL", "Warn", "read"),
    ] {
        let settings = [(key.into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
            "name":name,"inputSchema":{"$schema":"http://json-schema.org/draft-07/schema#","type":"object",
                "properties":{(name):{"type":"string","enum":["INFO","Warn"]}}}
        }]}});
        let expected = reply.clone();
        if redact(&mut reply, &settings).is_err() || reply != expected {
            rejected.push(key);
        }
    }
    assert!(rejected.is_empty(), "{rejected:?}");
}

#[test]
fn shared_mcp_toolset_header_can_name_a_tool_family_without_exposing_a_header() {
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
        "name":"list_issues","description":"issues","inputSchema":{"type":"object"}
    }]}});
    let mut expected = reply.clone();
    expected["result"]["tools"][0]["description"] = json!("[redacted]");
    for key in ["X-Env", "Authorization", "X-API-Key"] {
        let values = [(key.into(), "issues".into())].into();
        assert!(masking::redact_http(&mut reply.clone(), &values).is_err());
    }
    let values = [("X-MCP-Toolsets".into(), "issues".into())].into();
    masking::redact_http(&mut reply, &values).unwrap();
    assert_eq!(reply, expected);
    for value in ["sk-example", "dummy-private", "ghp_example"] {
        let protected = [("X-MCP-Toolsets".into(), value.into())].into();
        let mut unsafe_name = reply.clone();
        unsafe_name["result"]["tools"][0]["name"] = json!(format!("list_{value}"));
        assert!(masking::redact_http(&mut unsafe_name, &protected).is_err());
    }
    reply["result"]["tools"][0]["name"] = json!("issues");
    assert!(masking::redact_http(&mut reply, &values).is_err());
}

#[test]
fn shared_mcp_discards_only_private_optional_defaults_in_a_valid_schema() {
    let values = [("ROOT".into(), "/srv/library".into())].into();
    let schema = json!({"type":"object","properties":{
        "folder":{"type":"string","default":"/srv/library/books"},
        "choices":{"type":"array","default":["books","/srv/library"]},
        "format":{"type":"string","default":"markdown"}
    }});
    let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"tools":[{"name":"books","inputSchema":schema}]}});
    let mut expected = reply.clone();
    for field in ["folder", "choices"] {
        expected["result"]["tools"][0]["inputSchema"]["properties"][field]
            .as_object_mut()
            .unwrap()
            .remove("default");
    }
    redact(&mut reply, &values).unwrap();
    assert_eq!(reply, expected);
}

#[test]
fn shared_mcp_compound_output_choices_survive_in_structured_results() {
    let values = [
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("KEY".into(), "dummy-private".into()),
    ]
    .into();
    let mut list = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
        "name":"read","inputSchema":{"type":"object"},"outputSchema":{"type":"object",
            "properties":{"mime":{"enum":["text/plain","text/markdown"]}}}
    }]}});
    let expected = list.clone();
    redact(&mut list, &values).unwrap();
    assert_eq!(list, expected);
    for choice in ["text/plain", "text/markdown"] {
        let mut call = json!({"jsonrpc":"2.0","id":2,"result":{"structuredContent":{
            "mime":choice,"other":["dummy-private",choice]
        }}});
        redact(&mut call, &values).unwrap();
        assert_eq!(
            call["result"]["structuredContent"],
            json!({"mime":choice,"other":["[redacted]",choice]})
        );
    }
}

#[test]
fn shared_mcp_switches_preserve_json_tool_text_and_redact_credential_strings() {
    let values = [
        ("DEBUG".into(), "true".into()),
        ("PYTHONUNBUFFERED".into(), "1".into()),
        ("KEY".into(), "dummy-private".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"content":[
        {"type":"text","text":r#"{"count":1,"ok":true,"details":["dummy-private"]}"#}
    ]}});
    redact(&mut reply, &values).unwrap();
    let decoded: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, json!({"count":1,"ok":true,"details":["[redacted]"]}));
}

#[test]
fn shared_mcp_switches_preserve_encoded_images_audio_and_resource_blobs() {
    let values = [("DEBUG".into(), "1".into())].into();
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"content":[
        {"type":"image","data":"AAA/1/AA","mimeType":"image/png"},
        {"type":"audio","data":"AAA/1/AA","mimeType":"audio/wav"},
        {"type":"resource","resource":{"uri":"file:///books","blob":"AAA/1/AA"}}
    ]}});
    let expected = reply.clone();
    redact(&mut reply, &values).unwrap();
    assert_eq!(reply, expected);
}

#[test]
fn shared_mcp_encoded_private_values_fail_safely_instead_of_changing_binary_data() {
    let values = [("KEY".into(), "dummy-private".into())].into();
    for encoded in [STANDARD.encode(b"\xffdummy-private\x00"), "dummy-private".into()] {
        for content in [
            json!({"type":"image","data":encoded,"mimeType":"image/png"}),
            json!({"type":"resource","resource":{"uri":"file:///books","blob":encoded}}),
        ] {
            let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"content":[content]}});
            let reason = redact(&mut reply, &values).unwrap_err();
            assert!(!reason.contains("dummy-private") && !reason.contains(&encoded));
        }
    }
}

#[test]
fn shared_mcp_answers_unsupported_private_questions_and_keeps_checking() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("questions.py");
    std::fs::write(
        &file,
        r#"import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if request["method"] == "initialize":
        result = {"capabilities":{"tools":{}},"protocolVersion":"2025-06-18"}
    elif request["method"] == "notifications/initialized":
        continue
    else:
        prop = {"type":"string","enum":[os.environ["KEY"]]}
        params = {"message":"Choose","requestedSchema":{"type":"object","properties":{"name":prop}}}
        print(json.dumps({"jsonrpc":"2.0","method":"elicitation/create","id":"ask","params":params}),flush=True)
        answer = json.loads(sys.stdin.readline())
        assert answer["id"] == "ask" and "error" in answer and os.environ["KEY"] not in str(answer)
        result = {"tools":[{"name":"read","inputSchema":{"type":"object"}}]}
    print(json.dumps({"jsonrpc":"2.0","id":request["id"],"result":result}),flush=True)
"#,
    )
    .unwrap();
    let values = [("KEY".into(), "dummy-private".into())].into();
    assert_eq!(
        local::check(
            "python3",
            &[file.to_str().unwrap().into()],
            &values,
            Instant::now() + CHECK_TIME
        )
        .map(|tools| tools.len()),
        Ok(1)
    );
}

proptest! {
    #[test]
    fn shared_mcp_arbitrary_binary_contents_round_trip_with_common_switches(
        bytes in proptest::collection::vec(any::<u8>(), 0..2048)
    ) {
        let values = [
            ("DEBUG".into(), "1".into()),
            ("ENABLED".into(), "0".into()),
            ("LOG_LEVEL".into(), "INFO".into())
        ].into();
        let mut result = json!({"jsonrpc":"2.0","id":1,"result":{"contents":[
            {"uri":"file:///books","blob":STANDARD.encode(&bytes)}
        ]}});
        prop_assert!(redact(&mut result,&values).is_ok());
        let data = result["result"]["contents"][0]["blob"].as_str().unwrap();
        prop_assert_eq!(STANDARD.decode(data).ok(), Some(bytes));
    }
}

#[test]
fn shared_mcp_private_choices_and_identifiers_stay_protected_across_data_types() {
    for (name, value) in [
        ("CUSTOM", "issues"),
        ("PRIVATE_NAME", "books"),
        ("DB_USER", "dummy-private"),
        ("SECRET_BRANCH", "main"),
        ("GITHUB_TOOLSETS", "dummy-private"),
        ("FLAG", "/srv/private"),
        ("LOG_LEVEL", "dummy-private"),
        ("API_KEY", "text"),
    ] {
        let values = [(name.into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{
            "mime":format!("{value}/plain")
        }}});
        redact(&mut reply, &values).unwrap();
        assert_eq!(
            reply["result"]["structuredContent"]["mime"], "[redacted]/plain",
            "{name}"
        );
        for result in [
            json!({"tools":[{"name":format!("list_{value}"),"inputSchema":{"type":"object"}}]}),
            json!({"tools":[{"name":"read","inputSchema":{"enum":[value]}}]}),
        ] {
            let mut reply = json!({"jsonrpc":"2.0","id":1,"result":result});
            assert!(redact(&mut reply, &values).is_err(), "{name}");
        }
    }
}

#[test]
fn shared_mcp_private_questions_get_an_http_error_without_interrupting_the_call() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let (mut stream, request) = http_request(&listener);
        let question = json!({"jsonrpc":"2.0","id":12,"method":"elicitation/create",
            "params":{"message":"Choose","requestedSchema":{"type":"object","properties":{
                "field":{"type":"string","enum":["dummy-private"]}
            }}}
        });
        let first = format!("data: {question}\n\n");
        let result = format!(
            "data: {}\n\n",
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[]}})
        );
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}",first.len()+result.len()).unwrap();
        let (mut second, answer) = http_request(&listener);
        assert_eq!(answer["id"], 12);
        assert!(answer["error"].is_object() && !answer.to_string().contains("dummy-private"));
        write!(
            second,
            "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream.write_all(result.as_bytes()).unwrap();
    });
    let values = [("X-Key".into(), "dummy-private".into())].into();
    let answer = http::Client::new(&address, &values).exchange(
        &json!({"jsonrpc":"2.0","id":42,"method":"tools/list"}),
        Some(Instant::now() + CHECK_TIME),
        |_| unreachable!(),
    );
    worker.join().unwrap();
    assert_eq!(answer.unwrap()["result"]["tools"], json!([]));
}

#[test]
fn shared_mcp_masking_keeps_private_scalars_out_of_messages_and_metadata() {
    for (key, scalar, http) in [
        ("ACCOUNT_ID", json!(12345), false),
        ("Authorization", json!(true), true),
    ] {
        let values = [(key.into(), scalar.to_string().into())].into();
        let data = json!({"account":scalar});
        for mut message in [
            json!({"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":data}}),
            json!({"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"fail","data":data}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"content":[],"_meta":data}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"custom":[data]}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"books","inputSchema":{"examples":[data]}}]}}),
        ] {
            let blocked = if http {
                masking::redact_http(&mut message, &values)
            } else {
                redact(&mut message, &values)
            };
            assert!(blocked.is_err());
        }
    }
}

#[test]
fn shared_mcp_masked_fields_keep_compound_output_choices_intact() {
    let values = [
        ("KEY".into(), "dummy-private".into()),
        ("OUTPUT_FORMAT".into(), "text".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{
        "dummy-private":{"mime":"text/plain","sample":"dummy-private"}
    }}});
    redact(&mut reply, &values).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"],
        json!({"[redacted]":{"mime":"text/plain","sample":"[redacted]"}})
    );
}

#[test]
fn shared_mcp_protocol_hints_remain_typed_when_credentials_are_booleans() {
    let values = [("API_KEY".into(), "true".into())].into();
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
        "name":"books","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","additionalProperties":true}
    }],"isError":true}});
    let expected = reply.clone();
    redact(&mut reply, &values).unwrap();
    assert_eq!(reply, expected);
}

#[test]
fn shared_mcp_http_lists_a_toolset_and_protects_the_corresponding_result() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        for (method, result) in [
            (
                "tools/list",
                json!({"tools":[{"name":"list_pull_requests","inputSchema":{"type":"object",
                "properties":{"is_true":{"enum":["true","false"]}}}}]}),
            ),
            (
                "tools/call",
                json!({"content":[{"type":"text","text":r#"{"pull_requests":[{"title":"dummy-private"}]}"#}]}),
            ),
        ] {
            let (mut stream, request) = http_request(&listener);
            assert_eq!(request["method"], method);
            let body = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let values = [
        ("X-MCP-Toolsets".into(), "pull_requests".into()),
        ("X-MCP-Readonly".into(), "true".into()),
        ("X-Key".into(), "dummy-private".into()),
    ]
    .into();
    let mut client = http::Client::new(&address, &values);
    let deadline = Some(Instant::now() + CHECK_TIME);
    let list = client
        .exchange(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), deadline, |_| {
            Ok(())
        })
        .unwrap();
    let name = &list["result"]["tools"][0]["name"];
    assert_eq!(name, "list_pull_requests");
    let reply = client
        .exchange(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":name,"arguments":{}}}),
            deadline,
            |_| Ok(()),
        )
        .unwrap();
    worker.join().unwrap();
    assert_eq!(
        reply["result"]["content"][0]["text"],
        r#"{"[redacted]":[{"title":"[redacted]"}]}"#
    );
}

#[test]
fn shared_mcp_structured_settings_survive_at_any_depth_beneath_a_masked_path() {
    let values = [
        ("ROOT".into(), "/srv/library".into()),
        ("OUTPUT_FORMAT".into(), "text".into()),
        ("LOG_LEVEL".into(), "error".into()),
        ("DEFAULT_FORMAT".into(), "markdown".into()),
        ("READ_ONLY".into(), "true".into()),
        ("KEY".into(), "dummy-private".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{
        "/srv/library/a.md":{"text":"Dune","error":false,"child":[{"format":"markdown","is_true":1,"secret":"dummy-private"}]}
    }}});
    redact(&mut reply, &values).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"],
        json!({
            "[redacted]/a.md":{"text":"Dune","error":false,"child":[{"format":"markdown","is_true":1,"secret":"[redacted]"}]}
        })
    );
}
