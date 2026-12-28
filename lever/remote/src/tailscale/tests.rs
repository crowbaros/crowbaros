// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;

const MACHINE: &[u8] = br#"{
    "BackendState": "Running", "Self": {"DNSName": "desktop.example.org."},
    "CertDomains": ["other.example.org", "desktop.example.org"]
}"#;
const ORIGIN: &str = "https://desktop.example.org:8443";
const SERVING: &[u8] = br#"{
    "TCP": {"443": {"HTTPS":true}, "8443": {"HTTPS":true}},
    "Web": {
        "desktop.example.org:443": {"Handlers": {"/": {"Proxy":"http://127.0.0.1:1234"}}},
        "desktop.example.org:8443": {"Handlers": {"/": {"Proxy":"http://127.0.0.1:8371"}}}
    },
    "AllowFunnel": {"desktop.example.org:443":true},
    "Services": {"svc:other": {"TCP": {"443": {"HTTPS":true}}}}
}"#;

#[test]
fn signed_out_and_missing_https_have_different_remedies() {
    let signed_out: Status = decode(br#"{"BackendState":"NeedsLogin","Self":null,"CertDomains":null}"#).unwrap();
    assert!(signed_out.origin(443).unwrap_err().contains("Sign in"));
    let mut node: Status = decode(MACHINE).unwrap();
    for certificates in [None, Some(vec![]), Some(vec!["another.example.org".to_owned()])] {
        node.certificates = certificates;
        assert_eq!(node.origin(8443), Err(HTTPS));
    }
}

#[test]
fn only_the_person_named_by_tailscale_is_an_operator() {
    let prefs = br#"{"OperatorUser":"alex","Persist":{}}"#;
    assert_eq!(operator(prefs, "alex"), Ok(()));
    assert_eq!(operator(prefs, "someone"), Err(command::OPERATOR));
    assert_eq!(operator(b"{}", "alex"), Err(command::OPERATOR));
    assert_eq!(operator(br#"{"OperatorUser":""}"#, ""), Err(command::OPERATOR));
}

proptest! {
    #[test]
    fn a_port_holder_blocks_only_its_own_port(port in 1u16..=u16::MAX, other in 1u16..=u16::MAX) {
        let machine: Status = decode(MACHINE).unwrap();
        let origin = machine.origin(port).unwrap();
        let route = Route::new(&origin, 8371).unwrap();
        prop_assert_eq!(route.port, port);
        prop_assert_eq!(route.key, format!("desktop.example.org:{port}"));
        for config in [
            json!({"TCP": {port.to_string(): {"TCPForward":"127.0.0.1:1234"}}}),
            json!({"Web": {format!("other.example.org:{port}"): {"Handlers": {}}}}),
            json!({"Foreground": {"session": {"TCP": {port.to_string(): {"HTTPS":true}}}}}),
            json!({"AllowFunnel": {format!("desktop.example.org:{port}"): true}}),
        ] {
            let config = Serve::parse(&serde_json::to_vec(&config).unwrap()).unwrap();
            prop_assert!(config.occupies(port));
            prop_assert_eq!(config.occupies(other), other == port);
        }
    }
}

#[test]
fn setup_skips_mutation_on_conflict_or_unrecognized_settings() {
    for origin in ["https://desktop.example.org", ORIGIN] {
        let route = Route::new(origin, 8371).unwrap();
        for body in [SERVING, b"{", b"[]", br#"{"TCP":[]}"#, br#"{"Handlers":{}}"#] {
            let result = route.enable(
                |args| {
                    assert_eq!(args, SERVE);
                    Ok(body.to_vec())
                },
                || panic!("conflicting port reserved"),
            );
            if body == SERVING {
                assert_eq!(
                    result.unwrap_err(),
                    format!(
                        "Tailscale Serve already uses port {}. Choose a different HTTPS port.",
                        route.port
                    )
                );
            } else {
                assert!(result.is_err());
            }
        }
    }
}

#[test]
fn setup_requests_a_persistent_loopback_proxy_on_the_chosen_port() {
    for empty in [b"null\n".as_slice(), b"{}"] {
        let mut calls = 0;
        Route::new(ORIGIN, 8371)
            .unwrap()
            .enable(
                |args| {
                    calls += 1;
                    if calls == 1 {
                        assert_eq!(args, SERVE);
                        return Ok(empty.to_vec());
                    }
                    assert_eq!(args, ["serve", "--bg", "--https=8443", "http://127.0.0.1:8371"]);
                    Ok(vec![])
                },
                || Ok(()),
            )
            .unwrap();
        assert_eq!(calls, 2);
    }
}

#[test]
fn teardown_removes_only_our_root_even_with_a_sibling_mount() {
    let route = Route::new(ORIGIN, 8371).unwrap();
    assert!(route.check(&Serve::parse(SERVING).unwrap()).is_ok());
    let mut config: Value = serde_json::from_slice(SERVING).unwrap();
    config["Web"][&route.key]["Handlers"]["/metrics"] = json!({"Text":"sibling"});
    let config = serde_json::to_vec(&config).unwrap();
    assert!(route.check(&Serve::parse(&config).unwrap()).is_err());
    let mut calls = 0;
    route
        .disable(|args| {
            calls += 1;
            match args {
                SERVE => Ok(config.clone()),
                STATUS => Ok(MACHINE.to_vec()),
                _ => {
                    assert_eq!(args, ["serve", "--https=8443", "--set-path=/", "off"]);
                    Ok(vec![])
                }
            }
        })
        .unwrap();
    assert_eq!(calls, 4);
}

#[test]
fn teardown_leaves_a_missing_or_replaced_route_alone() {
    for config in [SERVING, b"null"] {
        Route::new(ORIGIN, 9020)
            .unwrap()
            .disable(|args| match args {
                SERVE => Ok(config.to_vec()),
                STATUS => Ok(MACHINE.to_vec()),
                _ => panic!("unexpected mutation"),
            })
            .unwrap();
    }
}

#[test]
fn a_funnel_is_never_a_healthy_private_route() {
    let route = Route::new(ORIGIN, 8371).unwrap();
    let mut config: Value = serde_json::from_slice(SERVING).unwrap();
    config["AllowFunnel"][&route.key] = json!(true);
    let config = Serve::parse(&serde_json::to_vec(&config).unwrap()).unwrap();
    assert_eq!(route.check(&config), Err(MISSING));
}

#[test]
fn teardown_keeps_a_shared_tcp_listener_for_another_hostname() {
    let route = Route::new(ORIGIN, 8371).unwrap();
    let mut config: Value = serde_json::from_slice(SERVING).unwrap();
    config["Web"]["other.example.org:8443"] = json!({"Handlers":{"/":{"Text":"another service"}}});
    let result = route.disable(|args| match args {
        SERVE => Ok(serde_json::to_vec(&config).unwrap()),
        STATUS => Ok(MACHINE.to_vec()),
        _ => panic!("unexpected mutation"),
    });
    assert!(result.unwrap_err().contains("shares this port"));
}

#[test]
fn a_renamed_machine_can_finish_cleanup_once_the_old_handler_is_gone() {
    let route = Route::new(ORIGIN, 8371).unwrap();
    let renamed = br#"{"BackendState":"Running","Self":{"DNSName":"new.example.org."}}"#;
    for (config, expected) in [(SERVING, Err(CHANGED.to_owned())), (b"null".as_slice(), Ok(()))] {
        let result = route.disable(|args| match args {
            STATUS => Ok(renamed.to_vec()),
            SERVE => Ok(config.to_vec()),
            _ => panic!("another machine name must never be targeted"),
        });
        assert_eq!(result, expected);
    }
    let mut renamed_during_read = false;
    let result = route.disable(|args| match args {
        STATUS if renamed_during_read => Ok(renamed.to_vec()),
        STATUS => Ok(MACHINE.to_vec()),
        SERVE => {
            renamed_during_read = true;
            Ok(b"null".to_vec())
        }
        _ => panic!("unexpected mutation"),
    });
    assert_eq!(result.unwrap_err(), CHANGED);
}
