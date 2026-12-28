// SPDX-License-Identifier: MIT

use super::split_flag;
use crowbar_actions::ActionError;
use crowbar_protocol::remote::{Scope, Scopes};
use serde_json::{Value, json};

pub(super) fn enable(flags: &[String]) -> Result<Value, ActionError> {
    let value = match flags {
        [] => return Ok(json!({})),
        [flag, value] if flag == "--port" => Some(value.as_str()),
        [flag] => flag.strip_prefix("--port="),
        _ => None,
    };
    let port = value
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| ActionError::invalid_input("Give --port once with an HTTPS port from 1 to 65535."))?;
    Ok(json!({"port":port}))
}

pub(super) fn pair(flags: &[String]) -> Result<Value, ActionError> {
    if flags.is_empty() {
        return Ok(json!({}));
    }
    if flags == ["--read-only"] {
        return Ok(json!({"scopes":Scopes::READ_ONLY}));
    }
    let usage = || {
        ActionError::invalid_input(
            "Use --read-only or give --scope with lever:read, lever:operate, lever:secrets or remote:manage.",
        )
    };
    let mut scopes = Vec::new();
    let mut rest = flags.iter();
    while let Some(arg) = rest.next() {
        let (flag, inline) = split_flag(arg);
        let value = match flag {
            "--scope" => inline.or_else(|| rest.next().map(String::as_str)).ok_or_else(usage)?,
            _ if !scopes.is_empty() => arg,
            _ => return Err(usage()),
        };
        let scope = value.parse::<Scope>().map_err(|_| usage())?;
        if scope.is_reserved() || scopes.contains(&scope) {
            return Err(usage());
        }
        scopes.push(scope);
    }
    Ok(json!({"scopes":scopes}))
}

#[cfg(test)]
mod tests {
    use super::super::{ActionId, parse_action_flags};
    use super::*;
    use crowbar_actions::remote::RemotePairArgs;

    fn parse(id: ActionId, flags: &str) -> Result<Value, ActionError> {
        parse_action_flags(id, &flags.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn remote_pair_offers_exactly_the_chosen_scopes() {
        let offered = |flags: &str| {
            serde_json::from_value::<RemotePairArgs>(parse(ActionId::RemotePair, flags).unwrap())
                .unwrap()
                .scopes
        };
        assert_eq!(offered(""), Scopes::PAIRING);
        assert_eq!(offered("--read-only"), Scopes::READ_ONLY);
        let all = [
            Scope::LeverRead,
            Scope::LeverOperate,
            Scope::LeverSecrets,
            Scope::RemoteManage,
        ];
        for bits in 1..16 {
            let chosen: Vec<_> = all
                .into_iter()
                .enumerate()
                .filter_map(|(i, scope)| (bits & (1 << i) != 0).then_some(scope))
                .collect();
            let names: Vec<_> = chosen.iter().map(|scope| scope.as_str()).collect();
            let wanted: Scopes = chosen.into_iter().collect();
            for separator in [" ", " --scope ", " --scope="] {
                assert_eq!(offered(&format!("--scope {}", names.join(separator))), wanted);
            }
        }
        for invalid in [
            "--scope",
            "--scope os:read",
            "--scope not-a-scope",
            "--scope=lever:read --scope lever:read",
            "--read-only --scope lever:operate",
            "--scope lever:read --read-only",
            "--read-only --read-only",
        ] {
            assert!(parse(ActionId::RemotePair, invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn remote_flags_require_the_right_number_and_kind_of_arguments() {
        for port in [1, 443, 8443, 65535] {
            for separator in [" ", "="] {
                assert_eq!(
                    parse(ActionId::RemoteEnable, &format!("--port{separator}{port}")).unwrap(),
                    json!({"port":port})
                );
            }
        }
        for flags in [
            "--port",
            "--port=0",
            "--port=65536",
            "--port=443 --port=8443",
            "--port https",
        ] {
            assert!(parse(ActionId::RemoteEnable, flags).is_err());
        }
        for id in [ActionId::RemoteDisable, ActionId::RemoteStatus, ActionId::RemoteDevices] {
            assert_eq!(parse(id, "").unwrap(), json!({}));
            assert!(parse(id, "extra").is_err());
        }
        assert_eq!(parse(ActionId::RemoteEnable, "").unwrap(), json!({}));
        assert_eq!(
            parse(ActionId::RemoteRevoke, "-- -device_id").unwrap(),
            json!({"id":"-device_id"})
        );
        assert_eq!(
            parse(ActionId::RemoteRevoke, "-device_id").unwrap(),
            json!({"id":"-device_id"})
        );
        assert_eq!(
            parse_action_flags(ActionId::RemoteName, &["Writing desk".into()]).unwrap(),
            json!({"name":"Writing desk"})
        );
        for id in [ActionId::RemoteRevoke, ActionId::RemoteName] {
            assert!(parse(id, "").is_err());
            assert!(parse(id, "one two").is_err());
        }
    }
}
