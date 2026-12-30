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
}
