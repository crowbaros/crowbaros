// SPDX-License-Identifier: MIT

use super::*;

fn text_result(values: &Values, text: &str, http: bool) -> Result<String> {
    let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":text}]}});
    if http {
        masking::redact_http(&mut reply, values)?;
    } else {
        redact(&mut reply, values)?;
    }
    Ok(reply["result"]["content"][0]["text"].as_str().unwrap().to_owned())
}

#[test]
fn shared_mcp_raw_credentials_spanning_json_syntax_cannot_reappear_after_formatting() {
    let credential = r#"{"token": "dummy-private"}"#;
    let values = [("AUTH_JSON".into(), credential.into())].into();
    for body in [
        credential.to_owned(),
        format!(r#"{{"payload": {credential}}}"#),
        json!({"value":credential}).to_string(),
    ] {
        for http in [true, false] {
            let result = text_result(&values, &body, http);
            assert!(!result.unwrap_or_else(str::to_owned).contains("dummy-private"));
        }
    }
}

#[test]
fn shared_mcp_json_documents_round_trip_byte_for_byte_including_numbers_and_duplicate_keys() {
    let values = [
        ("LOG_LEVEL".into(), "INFO".into()),
        ("KEY".into(), "dummy-private".into()),
    ]
    .into();
    let text = r#" {
    "regex": "\\d+",   "count": 100000000000000000000001,
    "count": 2.00e+00, "unicode": "\u2603", "format": "INFO"
}  "#;
    assert_eq!(text_result(&values, text, false).unwrap(), text);
}

#[test]
fn shared_mcp_json_redacts_escaped_strings_without_reserializing_other_tokens() {
    let values = [("API_KEY".into(), "dummy-private".into())].into();
    let text = r#"{ "nested": ["\u0064ummy-private", "dummy-private"], "count": 100000000000000000000001, "a": 1.00, "a": 2 }"#;
    let expected =
        r#"{ "nested": ["[redacted]", "[redacted]"], "count": 100000000000000000000001, "a": 1.00, "a": 2 }"#;
    assert_eq!(text_result(&values, text, false).unwrap(), expected);
}

#[test]
fn shared_mcp_json_and_binary_ordinary_limits_and_switches_do_not_collide_with_data() {
    let mut refused = Vec::new();
    for (key, value, http) in [
        ("HEADLESS", "true", false),
        ("MAX_RESULTS", "10", false),
        ("PAGE_SIZE", "5", false),
        ("USE_COLOR", "false", false),
        ("NO_COLOR", "1", false),
        ("READ_ONLY", "true", false),
        ("X-MCP-Readonly", "true", true),
    ] {
        let values = [(key.into(), value.into())].into();
        let text = format!(r#"{{ "count": {value} }}"#);
        let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"content":[
            {"type":"image","mimeType":"image/png","data":STANDARD.encode(format!("opaque {value} bytes"))}
        ]}});
        let expected = reply.clone();
        let binary = if http {
            masking::redact_http(&mut reply, &values)
        } else {
            redact(&mut reply, &values)
        };
        if binary.is_err()
            || reply != expected
            || text_result(&values, &text, http).as_deref() != Ok(text.as_str())
            || text_result(&values, value, http).as_deref() != Ok(value)
        {
            refused.push(key);
        }
    }
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn shared_mcp_short_private_credentials_stay_private_even_when_they_are_json_scalars() {
    for (key, value, http) in [
        ("API_KEY", "10", false),
        ("AUTH_LIMIT", "10", false),
        ("CUSTOM", "5", false),
        ("Authorization", "true", true),
        ("X-Key", "true", true),
        ("SECRET_ENABLED", "false", false),
    ] {
        let values = [(key.into(), value.into())].into();
        let text = format!(r#"{{ "field": {value} }}"#);
        assert!(text_result(&values, &text, http).is_err(), "{key}");
        let string = format!(r#"{{ "field": "{value}" }}"#);
        assert!(!text_result(&values, &string, http).unwrap().contains(value), "{key}");
        let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"contents":[{"blob":STANDARD.encode(value)}]}});
        let result = if http {
            masking::redact_http(&mut reply, &values)
        } else {
            redact(&mut reply, &values)
        };
        assert!(result.is_err(), "{key}");
    }
}

#[test]
fn shared_mcp_base64_checks_accept_line_breaks_and_url_alphabets_and_keep_the_original() {
    use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
    let values = [("API_KEY".into(), "dummy-private".into())].into();
    for raw in [b"\xfb\xff binary data".as_slice(), b"\xfb\xffdummy-private".as_slice()] {
        for engine in [STANDARD, URL_SAFE, URL_SAFE_NO_PAD] {
            let mut body = engine.encode(raw);
            body.insert_str(4, "\r\n");
            let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"contents":[{"blob":body}]}});
            let original = reply.clone();
            if raw.ends_with(b"dummy-private") {
                assert!(redact(&mut reply, &values).is_err());
            } else {
                assert_eq!(redact(&mut reply, &values), Ok(()));
                assert_eq!(reply, original);
            }
        }
    }
}

#[test]
fn shared_mcp_public_schema_dialects_and_tool_names_coexist_with_matching_settings() {
    let values = [
        ("OUTPUT".into(), "json".into()),
        ("POSTGRES_USER".into(), "postgres".into()),
    ]
    .into();
    let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"tools":[{
        "name":"postgres_query","inputSchema":{"$schema":"http://json-schema.org/draft-07/schema#","type":"object"}
    }]}});
    let original = reply.clone();
    redact(&mut reply, &values).unwrap();
    assert_eq!(reply, original);
    let private = [("POSTGRES_USER".into(), "dummy-private".into())].into();
    reply["result"]["tools"][0]["name"] = json!("dummy-private_query");
    assert!(redact(&mut reply, &private).is_err());
}

#[test]
fn shared_mcp_private_scalar_text_is_hidden_without_a_schema_error() {
    let values = [("ACCOUNT_ID".into(), "12345".into())].into();
    assert_eq!(text_result(&values, "12345", false).as_deref(), Ok("[redacted]"));
}

#[test]
fn shared_mcp_toolset_components_require_boundaries_around_the_entire_name() {
    for (value, name, accepted) in [
        ("pull_requests", "list_pull_requests", true),
        ("pull_requests", "pull_requests.list", true),
        ("code_security", "list_code_security_alerts", true),
        ("pull-requests", "list-pull-requests", true),
        ("pull_requests", "pull_requests", false),
        ("pull_requests", "listpull_requests", false),
        ("pull_requests", "list_pull_requestsraw", false),
        ("pull_requests", "list_pull_requests_rawpull_requests", false),
        ("pull_requests", "list/pull_requests", false),
    ] {
        let values = [("X-MCP-Toolsets".into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
            "name":name,"inputSchema":{"type":"object"},"description":value
        }]}});
        let result = masking::redact_http(&mut reply, &values);
        assert_eq!(result.is_ok(), accepted, "{name}");
        if accepted {
            assert_eq!(reply["result"]["tools"][0]["name"], name);
            assert_eq!(reply["result"]["tools"][0]["description"], "[redacted]");
        }
    }
}

#[test]
fn shared_mcp_typed_limits_are_distinct_from_credentials_and_untrusted_schema_names() {
    for (key, value, allowed) in [
        ("MAX_RESULTS", json!(10), true),
        ("READ_ONLY", json!(true), true),
        ("API_KEY", json!(10), false),
        ("UNLABELED", json!(true), false),
    ] {
        let values = [(key.into(), value.to_string().into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"structuredContent":{"value":value}}});
        let original = reply.clone();
        assert_eq!(redact(&mut reply, &values).is_ok(), allowed, "{key}");
        if allowed {
            assert_eq!(reply, original);
        }
    }
    let values = [("CUSTOM".into(), "dummy-private".into())].into();
    let mut result = json!({"jsonrpc":"2.0","id":7,"result":{"tools":[{
        "name":"books","inputSchema":{"$schema":"https://json-schema.org/dummy-private/schema"}
    }]}});
    assert!(redact(&mut result, &values).is_err());
}

proptest! {
    #[test]
    fn shared_mcp_json_changes_only_the_string_that_contains_a_credential(
        spaces in "[ \\t\\n]{0,12}",
        digits in "[1-9][0-9]{20,60}",
        word in "[a-z]{5,20}"
    ) {
        let secret=format!("sample-{word}");
        let values=[("API_KEY".into(),secret.clone().into())].into();
        let document=format!(r#"{{"v":{spaces}{digits},"v":{spaces}["\\d+","{secret}",1.00]}}"#);
        let expected=document.replace(&secret,"[redacted]");
        prop_assert_eq!(text_result(&values,&document,false).unwrap(),expected);
    }
}

#[test]
fn shared_mcp_masking_a_json_string_never_restores_a_private_escape_sequence() {
    for secret in [r"north\nsouth", r"north\tsouth", r"north\rsouth"] {
        let values = [("KEY".into(), secret.into()), ("TOKEN".into(), "dummy-private".into())].into();
        for line in [
            format!("{secret} dummy-private"),
            format!("dummy-private {secret}"),
            format!(r"{} dummy-private", secret.replace(r"\n", r"\u000a")),
        ] {
            let text = format!(r#"{{"line":"{line}"}}"#);
            for http in [true, false] {
                let answer = text_result(&values, &text, http).unwrap_or_else(str::to_owned);
                assert!(!answer.contains(secret) && !answer.contains("dummy-private"));
            }
        }
    }
}

#[test]
fn shared_mcp_masked_keys_keep_private_scalars_hidden_at_every_depth() {
    for (key, scalar) in [("ACCOUNT_ID", json!(12345)), ("API_KEY", json!(true))] {
        let values = [
            ("KEY".into(), "example-private".into()),
            (key.into(), scalar.to_string().into()),
        ]
        .into();
        for field in ["row", "example-private"] {
            for child in [scalar.clone(), json!([scalar]), json!({"rows":[{"hidden":scalar}]})] {
                let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"structuredContent":{(field):child}}});
                let reason = redact(&mut reply, &values).unwrap_err();
                assert!(!reason.contains("example-private") && !reason.contains(&scalar.to_string()));
            }
        }
    }
}

#[test]
fn shared_mcp_short_toolset_words_leave_unrelated_names_usable() {
    for (value, name, accepted) in [
        ("all", "list_installations", true),
        ("git", "github_search", true),
        ("all", "list_all", true),
        ("git", "git_status", true),
        ("git", "list/git", false),
        ("all", "all", false),
    ] {
        let values = [("X-MCP-Toolsets".into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
            "name":name,"inputSchema":{"type":"object"}
        }]}});
        let expected = reply.clone();
        assert_eq!(masking::redact_http(&mut reply, &values).is_ok(), accepted, "{name}");
        if accepted {
            assert_eq!(reply, expected);
        }
    }
}

#[test]
fn shared_mcp_json_masks_field_names_in_place() {
    for (key, value, http, text) in [
        ("X-MCP-Toolsets", "issues", true, r#"{"issues":[],"totalCount":0}"#),
        ("X-MCP-Toolsets", "repos", true, r#"{"login":"a","repos_url":"u"}"#),
        ("POSTGRES_USER", "postgres", false, r#"{"postgres":{"size":1}}"#),
        ("ROOT", "/srv/library", false, r#"{"/srv/library/a.md":"text"}"#),
    ] {
        let values = [(key.into(), value.into())].into();
        assert_eq!(
            text_result(&values, text, http).unwrap(),
            text.replace(value, "[redacted]")
        );
    }
}

#[test]
fn shared_mcp_json_rejects_only_new_collisions_in_the_same_object() {
    let values = [
        ("KEY".into(), "dummy-private".into()),
        ("TOKEN".into(), "other-private".into()),
    ]
    .into();
    for text in [
        r#"{"dummy-private":1,"other-private":2}"#,
        r#"{"[redacted]":1,"dummy-private":2}"#,
        r#"{"dummy-private":1,"\u005bredacted]":2}"#,
        r#"{"dummy-private":{"x":[]}, "outer":{}, "other-private":2}"#,
    ] {
        assert!(text_result(&values, text, false).is_err());
    }
    for text in [
        r#"{"dummy-private":1, "dummy-private":2}"#,
        r#"{"dummy-private":{"other-private":2}}"#,
        r#"[{"dummy-private":"}"},{"other-private":"{"}]"#,
        r#"{"x": {"dummy-private":1}, "y":{"[redacted]":2}}"#,
    ] {
        let expected = text
            .replace("dummy-private", "[redacted]")
            .replace("other-private", "[redacted]");
        assert_eq!(text_result(&values, text, false).unwrap(), expected);
    }
    let text = r#"{"\u0064ummy-private": 1, "dummy-private": 2}"#;
    assert_eq!(
        text_result(&values, text, false).unwrap(),
        r#"{"[redacted]": 1, "[redacted]": 2}"#
    );
}

#[test]
fn shared_mcp_json_escapes_are_not_exposed_setting_values() {
    for (key, value, text) in [
        ("LOG_LEVEL", "INFO", r#"{"snippet":"cut \ud83d"}"#),
        ("TAX_YEAR", "2026", r#"{"title":"More\u2026"}"#),
        ("MAX_RESULTS", "10", r#"{"10":"title"}"#),
    ] {
        let values = [(key.into(), value.into())].into();
        assert_eq!(text_result(&values, text, false).as_deref(), Ok(text));
    }
}

#[test]
fn shared_mcp_schema_constraints_allow_matching_numbers_and_booleans() {
    for (key, value, constraint) in [
        (
            "VERBOSE",
            "0",
            json!({"type":"number","exclusiveMinimum":0,"multipleOf":1}),
        ),
        ("VERBOSE", "1", json!({"type":"integer","multipleOf":1})),
        (
            "ANONYMIZED_TELEMETRY",
            "false",
            json!({"type":"string","nullable":false,"deprecated":false}),
        ),
        ("MAX_LENGTH", "50", json!({"type":"string","pattern":"^[a-z]{1,50}$"})),
        ("READ_ONLY", "true", json!({"type":"string","enum":["true","false"]})),
    ] {
        let values = [(key.into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"tools":[{
            "name":"books","inputSchema":{"type":"object","properties":{"choice":constraint}}
        }]}});
        let expected = reply.clone();
        assert_eq!(redact(&mut reply, &values), Ok(()), "{key}");
        assert_eq!(reply, expected);
    }
}

#[test]
fn shared_mcp_camel_case_credentials_are_never_treated_as_limits_or_switches() {
    let mut leaked = Vec::new();
    for (key, value, http) in [
        ("X-MCP-AuthOnly", "true", true),
        ("X-MCP-SecretOnly", "true", true),
        ("X-MCP-KeyOnly", "true", true),
        ("X-MCP-PrivateOnly", "true", true),
        ("X-MCP-PasswordLess", "true", true),
        ("apiKeyMax_limit", "10", false),
        ("secretFlag_max", "10", false),
    ] {
        let values = [(key.into(), value.into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"contents":[{"blob":STANDARD.encode(value)}]}});
        let data = if http {
            masking::redact_http(&mut reply, &values)
        } else {
            redact(&mut reply, &values)
        };
        if data.is_ok() || text_result(&values, &format!(r#"{{"value":{value}}}"#), http).is_ok() {
            leaked.push(key);
        }
    }
    assert!(leaked.is_empty(), "{leaked:?}");
}

#[test]
fn shared_mcp_switches_and_limits_can_be_part_of_public_fields_and_schemas() {
    for (key, value, field, http) in [
        ("HEADLESS", "true", "is_true", false),
        ("READ_ONLY", "true", "truetype", false),
        ("USE_COLOR", "false", "false_positives", false),
        ("REQUEST_TIMEOUT", "1000", "port_10000", false),
        ("X-MCP-Readonly", "true", "is_true", true),
        ("MAX_RESULTS", "10", "10", false),
    ] {
        let values = [(key.into(), value.into())].into();
        let text = format!(r#"{{"{field}":{value}}}"#);
        assert_eq!(text_result(&values, &text, http).as_deref(), Ok(text.as_str()), "{key}");
        let mut reply = json!({"jsonrpc":"2.0","id":7,"result":{"tools":[{
            "name":"books","inputSchema":{"type":"object","properties":{(field):{"enum":[value,"other"]}},"required":[field]}
        }]}});
        let expected = reply.clone();
        let result = if http {
            masking::redact_http(&mut reply, &values)
        } else {
            redact(&mut reply, &values)
        };
        assert_eq!(result, Ok(()), "{key}");
        assert_eq!(reply, expected);
    }
}

proptest! {
    #[test]
    fn shared_mcp_only_colliding_original_names_in_one_object_are_refused(
        leaf in "[a-z]{1,12}",
        secret in "example-[a-z]{4,12}",
        together in any::<bool>(),
        reverse in any::<bool>(),
        escaped in any::<bool>(),
    ) {
        let values=[("API_KEY".into(),secret.clone().into())].into();
        let protected=format!(r#""{secret}/{leaf}": 1"#);
        let marker=if escaped {r"\u005bredacted]"} else {"[redacted]"};
        let public=format!(r#""{marker}/{leaf}": 2"#);
        let (first,second)=if reverse { (public,protected) } else { (protected,public) };
        let document=if together {
            format!("{{{first}, {second}}}")
        } else {
            format!("[{{{first}}}, {{{second}}}]")
        };
        let result=text_result(&values,&document,false);
        if together {
            prop_assert!(result.is_err());
        } else {
            prop_assert_eq!(result.unwrap(),document.replace(&secret,"[redacted]"));
        }
    }

    #[test]
    fn shared_mcp_json_unicode_escape_digits_stay_syntax_while_strings_stay_private(
        year in 1000u16..=9999,
        trailing in "[a-z]{1,8}",
    ) {
        let year=year.to_string();
        let values=[("TAX_YEAR".into(),year.clone().into())].into();
        let text=format!(r#"{{"glyph":"\u{year}{trailing}","account":"{year}"}}"#);
        let expected=format!(r#"{{"glyph":"\u{year}{trailing}","account":"[redacted]"}}"#);
        prop_assert_eq!(text_result(&values,&text,false).unwrap(),expected);
    }
}

fn path_and_limits() -> Values {
    [
        ("ROOT".into(), "/srv/library".into()),
        ("MIN_RESULTS".into(), "1".into()),
        ("MAX_RESULTS".into(), "10".into()),
    ]
    .into()
}

#[test]
fn shared_mcp_masking_json_paths_preserves_numeric_name_components() {
    let text = r#"{"/srv/library/1":"first","/srv/library/10":"last"}"#;
    assert_eq!(
        text_result(&path_and_limits(), text, false).unwrap(),
        r#"{"[redacted]/1":"first","[redacted]/10":"last"}"#
    );
}

#[test]
fn shared_mcp_masking_structured_paths_preserves_numeric_child_names() {
    let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{
        "/srv/library":{"1":"first","10":"last"},
        "/srv/library/1":"first","/srv/library/10":"last"
    }}});
    redact(&mut reply, &path_and_limits()).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"],
        json!({
            "[redacted]":{"1":"first","10":"last"},
            "[redacted]/1":"first","[redacted]/10":"last"
        })
    );
}

#[test]
fn shared_mcp_boolean_subschemas_keep_their_meaning_and_check_nested_choices() {
    let values = [
        ("ANONYMIZED_TELEMETRY".into(), "false".into()),
        ("KEY".into(), "dummy-private".into()),
    ]
    .into();
    for keyword in [
        "additionalProperties",
        "unevaluatedProperties",
        "unevaluatedItems",
        "additionalItems",
    ] {
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"read",
            "inputSchema":{"type":"object",(keyword):false}
        }]}});
        let original = reply.clone();
        assert_eq!(redact(&mut reply, &values), Ok(()), "{keyword}");
        assert_eq!(reply, original);
        reply["result"]["tools"][0]["inputSchema"][keyword] = json!({"enum":["dummy-private"]});
        assert!(redact(&mut reply, &values).is_err(), "{keyword}");
    }
}

#[test]
fn shared_mcp_json_checks_truncated_unicode_without_rewriting_clean_strings() {
    let values = [("API_KEY".into(), "dummy-private".into())].into();
    for text in [
        r#"{"snippet":"cut \ud83d"}"#,
        r#"{"snippet":"cut \ude00"}"#,
        r#"{"snippet":"cut \ud83d","token":"dummy-private"}"#,
        r#"{"snippet":"cut \ud83d\ude00 \ud83d","token":"dummy-private"}"#,
    ] {
        assert_eq!(
            text_result(&values, text, false).unwrap(),
            text.replace("dummy-private", "[redacted]")
        );
    }
    for text in [
        r#"{"snippet":"cut \ud83d \u0064ummy-private"}"#,
        r#"{"snippet":"\u0064ummy-private\ud83d"}"#,
    ] {
        let safe = text_result(&values, text, false).unwrap_or_else(str::to_owned);
        assert!(!safe.contains("ummy-private"));
    }
    assert!(text_result(&values, r#"{"dummy-private\ud83d":"x"}"#, false).is_err());
    let switches = [("HEADLESS".into(), "true".into())].into();
    let text = r#"{"snippet":"cut \ud83d"}"#;
    assert_eq!(text_result(&switches, text, false).as_deref(), Ok(text));
}

#[test]
fn shared_mcp_single_character_escape_letters_are_syntax_but_literal_values_stay_private() {
    for letter in ["n", "r", "t", "b", "f"] {
        let values = [("CONFIRM".into(), letter.into())].into();
        let text = format!(r#"{{"body":"\{letter}\{letter}","answer":"{letter}"}}"#);
        let expected = format!(r#"{{"body":"\{letter}\{letter}","answer":"[redacted]"}}"#);
        assert_eq!(text_result(&values, &text, false).unwrap(), expected);
    }
    let values = [("CONFIRM".into(), "n".into())].into();
    let text = r#"{"answer":"\\n","other":"\u006e"}"#;
    assert_eq!(
        text_result(&values, text, false).unwrap(),
        r#"{"answer":"\\[redacted]","other":"[redacted]"}"#
    );
}

#[test]
fn shared_mcp_local_schema_references_accept_the_same_names_as_definitions() {
    for (key, value, name, http) in [
        ("HEADLESS", "true", "is_true", false),
        ("USE_COLOR", "false", "false_positives", false),
        ("REQUEST_TIMEOUT", "1000", "port_10000", false),
        ("X-MCP-Readonly", "true", "is_true", true),
    ] {
        let values = [(key.into(), value.into()), ("KEY".into(), "dummy-private".into())].into();
        let mut reply = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
            "name":"read","inputSchema":{"$defs":{(name):{"type":"boolean"}},"$ref":format!("#/$defs/{name}")}
        }]}});
        let original = reply.clone();
        let mask = |message: &mut Value| {
            if http {
                masking::redact_http(message, &values)
            } else {
                redact(message, &values)
            }
        };
        assert_eq!(mask(&mut reply), Ok(()), "{key}");
        assert_eq!(reply, original);
        reply["result"]["tools"][0]["inputSchema"]["$ref"] = json!("#/$defs/dummy-private");
        assert!(mask(&mut reply).is_err());
    }
}
