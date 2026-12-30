use super::*;

#[test]
fn a_partial_collection_printed_by_an_earlier_command_cannot_terminate_a_password() {
    let mut missed = Vec::new();
    for (fragment, closer) in [
        (r#"{"result":"#, "}"),
        (r#"["result","#, "]"),
        (r#"{"items":["first","#, "]"),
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
