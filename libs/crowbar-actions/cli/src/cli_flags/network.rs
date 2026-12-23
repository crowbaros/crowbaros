// SPDX-License-Identifier: MIT
use super::{absolute_path, parse_bool, split_flag};
use crowbar_actions::describe::ActionId;
use crowbar_actions::error::ActionError;
use serde_json::{Map, Value, json};

const DASHES: &str = "Put -- before a network's name that starts with a dash.";

fn usage(id: ActionId) -> ActionError {
    ActionError::invalid_input(crate::action_help(id).trim_end())
}

pub(super) fn set_flags(flags: &[String]) -> Result<Value, ActionError> {
    let value = match flags {
        [flag, value] if flag == "--powered" => value.as_str(),
        [flag] => flag
            .strip_prefix("--powered=")
            .ok_or_else(|| usage(ActionId::NetworkSet))?,
        _ => return Err(usage(ActionId::NetworkSet)),
    };
    Ok(json!({"powered": parse_bool("--powered", value)?}))
}

/// Reads the options and the network's name of a network action. No message
/// repeats what was given, since a passphrase may be there by mistake.
pub(super) fn flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let mut map = Map::new();
    let mut rest = flags.iter();
    let mut put = |key: &str, value: String| match map.insert(key.to_owned(), value.into()) {
        None => Ok(()),
        Some(_) => Err(usage(id)),
    };
    while let Some(arg) = rest.next() {
        if arg == "--" {
            for name in rest.by_ref() {
                put("ssid", name.clone())?;
            }
            break;
        }
        if !arg.starts_with('-') {
            put("ssid", arg.clone())?;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        let key = match (id, flag) {
            (_, "--adapter") => "adapter",
            (ActionId::NetworkConnect, "--passphrase-file") => "passphrase_file",
            (ActionId::NetworkConnect | ActionId::NetworkDisconnect | ActionId::NetworkForget, "--security") => {
                "security"
            }
            _ => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option. {DASHES}\n\n{}",
                    usage(id).message
                )));
            }
        };
        let value = match inline {
            Some(value) => value.to_owned(),
            None => rest.next().ok_or_else(|| usage(id))?.clone(),
        };
        put(
            key,
            if key == "passphrase_file" {
                absolute_path(&value)?
            } else {
                value
            },
        )?;
    }
    let named = map.contains_key("ssid");
    let wanted = match id {
        ActionId::NetworkScan => !named,
        ActionId::NetworkDisconnect => true,
        _ => named,
    };
    if !wanted {
        return Err(usage(id));
    }
    Ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(id: ActionId, args: &[&str]) -> Result<Value, ActionError> {
        flags(id, &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn any_name_is_taken_as_it_is_after_two_dashes_and_the_options_may_come_first() {
        let connect = ActionId::NetworkConnect;
        for name in [
            "Home",
            "Corner Café",
            "-dash",
            "--json",
            "--security=psk",
            "--",
            "a=b",
            " ",
        ] {
            assert_eq!(parsed(connect, &["--", name]).unwrap(), json!({"ssid": name}));
            assert_eq!(
                parsed(connect, &["--security", "open", "--adapter=wlan1", "--", name]).unwrap(),
                json!({"ssid": name, "security": "open", "adapter": "wlan1"})
            );
        }
        for name in ["Home", "Corner Café", "a=b", " "] {
            assert_eq!(
                parsed(connect, &[name, "--passphrase-file", "/run/secret"]).unwrap(),
                json!({"ssid": name, "passphrase_file": "/run/secret"})
            );
        }
        assert_eq!(parsed(ActionId::NetworkDisconnect, &[]).unwrap(), json!({}));
        assert_eq!(parsed(ActionId::NetworkScan, &[]).unwrap(), json!({}));
        let relative = parsed(connect, &["Home", "--passphrase-file=secret"]).unwrap();
        assert!(relative["passphrase_file"].as_str().unwrap().starts_with('/'));
    }

    #[test]
    fn what_does_not_fit_is_refused_without_being_repeated() {
        const TYPED: &str = "hunter2-hunter2";
        for (id, args) in [
            (ActionId::NetworkConnect, &["Home", TYPED][..]),
            (ActionId::NetworkConnect, &["Home", "--passphrase", TYPED]),
            (ActionId::NetworkConnect, &["Home", "--passphrase=hunter2-hunter2"]),
            (ActionId::NetworkConnect, &["--", "Home", TYPED]),
            (
                ActionId::NetworkConnect,
                &["--security=psk", "--security", TYPED, "Home"],
            ),
            (ActionId::NetworkConnect, &["Home", "--security"]),
            (ActionId::NetworkConnect, &[]),
            (ActionId::NetworkForget, &["Home", "--passphrase-file", TYPED]),
            (ActionId::NetworkForget, &[]),
            (ActionId::NetworkScan, &[TYPED]),
            (ActionId::NetworkScan, &["--security", TYPED]),
        ] {
            let err = parsed(id, args).unwrap_err();
            assert_eq!(err.kind.as_str(), "invalid-input");
            assert!(!err.message.contains(TYPED), "{}", err.message);
        }
    }

    #[test]
    fn the_radio_takes_one_true_or_false() {
        let set = |args: &[&str]| set_flags(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
        assert_eq!(set(&["--powered", "true"]).unwrap(), json!({"powered": true}));
        assert_eq!(set(&["--powered=false"]).unwrap(), json!({"powered": false}));
        for bad in [
            &[][..],
            &["--powered"],
            &["--powered=on"],
            &["on"],
            &["--powered", "true", "now"],
        ] {
            assert!(set(bad).is_err(), "{bad:?}");
        }
    }
}
