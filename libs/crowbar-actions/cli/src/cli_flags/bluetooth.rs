// SPDX-License-Identifier: MIT
use super::{parse_bool, parse_u32, split_flag};
use crowbar_actions::ActionError;
use crowbar_actions::bluetooth::{BluetoothDeviceArgs, BluetoothScanArgs, BluetoothSetArgs};
use crowbar_actions::describe::ActionId;
use serde_json::{Value, json};

fn usage(id: ActionId) -> ActionError {
    ActionError::invalid_input(crate::action_help(id).trim_end())
}

/// Each option with its value, for an action that takes nothing else.
fn options(id: ActionId, flags: &[String]) -> Result<Vec<(&str, &str)>, ActionError> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    let mut rest = flags.iter();
    while let Some(flag) = rest.next() {
        let (name, inline) = split_flag(flag);
        let value = inline
            .or_else(|| rest.next().map(String::as_str))
            .ok_or_else(|| usage(id))?;
        if found.iter().any(|(earlier, _)| *earlier == name) {
            return Err(usage(id));
        }
        found.push((name, value));
    }
    Ok(found)
}

pub(super) fn set_flags(flags: &[String]) -> Result<Value, ActionError> {
    let id = ActionId::BluetoothSet;
    let mut powered = None;
    let mut adapter = None;
    for (name, value) in options(id, flags)? {
        match name {
            "--powered" => powered = Some(parse_bool(name, value)?),
            "--adapter" => adapter = Some(value.to_owned()),
            _ => return Err(usage(id)),
        }
    }
    let powered = powered.ok_or_else(|| usage(id))?;
    Ok(json!(BluetoothSetArgs { powered, adapter }))
}

pub(super) fn scan_flags(flags: &[String]) -> Result<Value, ActionError> {
    let id = ActionId::BluetoothScan;
    let mut args = BluetoothScanArgs::default();
    for (name, value) in options(id, flags)? {
        match name {
            "--seconds" => args.seconds = Some(parse_u32(name, value)?),
            _ => return Err(usage(id)),
        }
    }
    Ok(json!(args))
}

pub(super) fn device_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let (address, name) = match flags {
        [address] => (address, None),
        [address, name] => (address, Some(name.clone())),
        _ => return Err(usage(id)),
    };
    Ok(json!(BluetoothDeviceArgs {
        address: address.clone(),
        name,
    }))
}
