// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;

const NAMES: [&str; 6] = [
    "lever:read",
    "lever:operate",
    "lever:secrets",
    "remote:manage",
    "os:read",
    "os:operate",
];

#[test]
fn pairing_defaults_exclude_management_and_os_controls() {
    assert_eq!(
        serde_json::to_value(Scopes::PAIRING).unwrap(),
        serde_json::json!(NAMES[..3])
    );
    assert_eq!(
        serde_json::to_value(Scopes::READ_ONLY).unwrap(),
        serde_json::json!(NAMES[..1])
    );
    let manage = Scopes::from_iter([Scope::RemoteManage]);
    assert!(Scopes::PAIRING.narrow(manage).is_empty());
    assert_eq!(Scopes::PAIRING.narrow(Scopes::READ_ONLY), Scopes::READ_ONLY);
}

#[test]
fn v1_never_issues_reserved_scopes() {
    #[derive(Serialize, Deserialize)]
    struct Issued(#[serde(with = "v1")] Scopes);

    for scope in [Scope::OsRead, Scope::OsOperate] {
        let scopes = Scopes::from_iter([Scope::LeverRead, scope]);
        let wire = serde_json::to_string(&scopes).unwrap();
        assert_eq!(serde_json::from_str::<Scopes>(&wire).unwrap(), scopes);
        assert!(scope.is_reserved());
        assert!(serde_json::from_str::<Issued>(&wire).is_err());
        assert!(serde_json::to_string(&Issued(scopes)).is_err());
    }
}

#[test]
fn scopes_require_an_array_of_distinct_exact_names() {
    for invalid in [
        r#"null"#,
        r#""lever:read""#,
        r#"["lever:read","lever:read"]"#,
        r#"[{"lever:read":null}]"#,
        r#"["lever:read",0]"#,
        r#"["lever:read","lever:*"]"#,
        r#"["Lever:read"]"#,
        r#"["lever:read "]"#,
        r#"[""]"#,
    ] {
        assert!(serde_json::from_str::<Scopes>(invalid).is_err(), "{invalid}");
    }
}

proptest! {
    #[test]
    fn parsing_accepts_only_the_six_names(
        name in prop_oneof![any::<String>(), prop::sample::select(&NAMES[..]).prop_map(str::to_owned)],
    ) {
        let parsed = name.parse::<Scope>();
        prop_assert_eq!(parsed.is_ok(), NAMES.contains(&name.as_str()));
        let wire = serde_json::to_string(&name).unwrap();
        prop_assert_eq!(serde_json::from_str::<Scope>(&wire).ok(), parsed.ok());
        if let Ok(scope) = parsed {
            prop_assert_eq!(serde_json::to_string(&scope).unwrap(), wire);
        }
    }

    #[test]
    fn the_wire_is_canonical_and_narrowing_only_keeps_shared_active_names(
        offered in prop::collection::vec(prop::sample::select(&NAMES[..]), 0..12),
        requested in prop::collection::vec(prop::sample::select(&NAMES[..]), 0..12),
    ) {
        let collect = |names: &[&str]| Scopes::from_iter(names.iter().map(|name| name.parse::<Scope>().unwrap()));
        let grant = collect(&offered);
        let request = collect(&requested);
        let issued = grant.narrow(request);
        let expected: Vec<_> = NAMES.into_iter().filter(|name| offered.contains(name)).collect();
        let decoded = serde_json::from_value::<Scopes>(serde_json::to_value(&offered).unwrap());
        prop_assert_eq!(decoded.ok(), (offered.len() == expected.len()).then_some(grant));
        prop_assert_eq!(serde_json::to_value(grant).unwrap(), serde_json::to_value(&expected).unwrap());
        for name in NAMES {
            let shared = offered.contains(&name) && requested.contains(&name);
            let scope = name.parse::<Scope>().unwrap();
            prop_assert_eq!(grant.intersection(request).contains(scope), shared);
            prop_assert_eq!(issued.contains(scope), shared && !name.starts_with("os:"));
        }
    }
}
