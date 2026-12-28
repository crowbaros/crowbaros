// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crowbar_protocol::remote::{
    Scope,
    control::{HTTPS_PORT, MAX_NAME_BYTES},
};
use serde_json::{Value, json};

pub(super) enum Action {
    Enable,
    Disable,
    Status,
    Pair,
    Devices,
    Revoke,
    Name,
}

fn machine() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id","name"],
        "properties":{"id":{"type":"string"},"name":{"type":"string"}}
    })
}

fn scopes() -> Value {
    json!({
        "type":"array","minItems":1,"maxItems":4,
        "items":{"type":"string","enum":[Scope::LeverRead, Scope::LeverOperate, Scope::LeverSecrets, Scope::RemoteManage]},
        "description":"Give each scope at most once."
    })
}

fn status() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["enabled","machine","sessions"],
        "properties":{
            "enabled":{"type":"boolean"},"machine":machine(),"origin":{"type":["string","null"]},
            "sessions":{"type":"integer","minimum":0},"diagnostic":{"type":["string","null"]}
        }
    })
}

fn grant() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["machine","origin","grant","scopes","expires_at"],
        "properties":{
            "machine":machine(),"origin":{"type":"string"},"grant":{"type":"string","description":"Keep this pairing code private."},
            "scopes":scopes(),"expires_at":{"type":"integer","description":"Unix time in seconds."}
        }
    })
}

fn devices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["devices"],
        "properties":{"devices":{"type":"array","items":{
            "type":"object","additionalProperties":false,
            "required":["device_id","device_name","scopes","created_at","last_used_at"],
            "properties":{
                "device_id":{"type":"string"},"device_name":{"type":"string"},"scopes":scopes(),
                "created_at":{"type":"integer"},"last_used_at":{"type":"integer"}
            }
        }}}
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Enable => (
            "Turn on remote access to Lever.",
            format!("Use Tailscale Serve over HTTPS on port {HTTPS_PORT} by default. Choose another port if it is in use."),
            true,
            json!({"type":"object","additionalProperties":false,"properties":{"port":{"type":"integer","minimum":1,"maximum":65535}}}),
            empty_input_schema(),
        ),
        Action::Disable => (
            "Turn off remote access to Lever.",
            "Disconnect remote devices and remove this machine’s remote access route from Tailscale Serve.".into(),
            true,
            empty_input_schema(),
            empty_input_schema(),
        ),
        Action::Status => (
            "Check remote access and Tailscale.",
            "Show the machine name, ID, HTTPS address, active session count and any setup steps.".into(),
            false,
            empty_input_schema(),
            status(),
        ),
        Action::Pair => (
            "Create a one-time pairing code for a device.",
            "Scan the QR code or enter the host and code within 5 minutes. Keep the code private. The default scopes are lever:read, lever:operate and lever:secrets. Use --read-only for lever:read alone, or repeat --scope to choose scopes. Add remote:manage only to let this device list and revoke devices.".into(),
            true,
            json!({"type":"object","additionalProperties":false,"properties":{"scopes":scopes()}}),
            grant(),
        ),
        Action::Devices => (
            "List devices paired with this machine.",
            "Show each device’s ID, name and scopes without credentials.".into(),
            false,
            empty_input_schema(),
            devices(),
        ),
        Action::Revoke => (
            "Revoke a paired device’s access.",
            "Give one ID from crowbar remote devices. This disconnects the device immediately.".into(),
            true,
            json!({"type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"string","minLength":1}}}),
            empty_input_schema(),
        ),
        Action::Name => (
            "Set the machine name shown to paired devices.",
            format!("Give a name of up to {MAX_NAME_BYTES} bytes. Put names with spaces in quotes. The machine ID stays the same."),
            true,
            json!({"type":"object","additionalProperties":false,"required":["name"],"properties":{"name":{"type":"string","minLength":1}}}),
            empty_input_schema(),
        ),
    };
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description,
        mutates,
        needs_root: false,
        input_schema,
        output_schema,
    }
}
