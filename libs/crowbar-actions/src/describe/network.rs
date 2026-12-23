// SPDX-License-Identifier: MIT
use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

fn text(description: &str) -> Value {
    json!({"type":"string", "minLength":1, "description":description})
}

fn security() -> Value {
    text(
        "The security network get gives for the network, such as psk or open. Needed only when two networks share the name.",
    )
}

fn adapter() -> Value {
    text("The adapter network get gave. The change is refused if another is in use by now.")
}

fn object(required: &[&str], properties: &Value) -> Value {
    json!({"type":"object", "additionalProperties":false, "required":required, "properties":properties})
}

fn addresses() -> Value {
    json!({"type":"array", "items":{"type":"string"}, "description":"Addresses with their prefix length."})
}

fn output() -> Value {
    let network = object(
        &["ssid", "security", "connected", "joining", "known"],
        &json!({
            "ssid":{"type":"string", "description":"The network's name."},
            "security":{"type":"string", "description":"open, psk or 8021x, or another name iwd gives."},
            "signal_dbm":{"type":"integer", "description":"Signal strength in dBm. Closer to 0 is stronger."},
            "connected":{"type":"boolean"},
            "joining":{"type":"boolean", "description":"Whether iwd is joining the network and is not on it yet."},
            "known":{"type":"boolean", "description":"Whether iwd has the network and its passphrase saved."}
        }),
    );
    let ethernet = object(
        &["name", "state", "addresses"],
        &json!({
            "name":{"type":"string"},
            "state":{"type":"string", "enum":["up","down","unknown"]},
            "addresses":addresses(),
            "mac":{"type":"string"}
        }),
    );
    let available = object(
        &["status", "adapter", "powered", "scanning", "addresses", "networks"],
        &json!({
            "status":{"type":"string", "enum":["available"]},
            "adapter":{"type":"string"},
            "powered":{"type":"boolean", "description":"Whether the radio is on."},
            "scanning":{"type":"boolean", "description":"Whether a scan is still under way."},
            "connected_ssid":{"type":"string", "description":"The network in use. Left out when there is none."},
            "addresses":addresses(),
            "networks":{"type":"array", "items":network, "description":"The networks in range."}
        }),
    );
    let unavailable = object(
        &["status", "reason"],
        &json!({"status":{"type":"string", "enum":["unavailable"]}, "reason":{"type":"string"}}),
    );
    object(
        &["ethernet", "wifi"],
        &json!({
            "ethernet":{"type":"array", "items":ethernet, "description":"The wired interfaces."},
            "wifi":{"oneOf":[available, unavailable]}
        }),
    )
}

pub(super) fn describe(action: ActionId) -> ActionDescriptor {
    let (summary, description, input_schema) = match action {
        ActionId::NetworkSet => (
            "Turn the Wi-Fi radio on or off.",
            "Turning Wi-Fi off ends its connection. Succeeds once iwd reports the new state. Returns the network state.",
            object(
                &["powered"],
                &json!({"powered":{"type":"boolean", "description":"Whether the radio is to be on."}}),
            ),
        ),
        ActionId::NetworkScan => (
            "Look for Wi-Fi networks in range.",
            "Starts a scan and returns the networks known as it begins. While wifi.scanning is true, results are still coming in. Read network get a few seconds later.",
            object(&[], &json!({"adapter":adapter()})),
        ),
        ActionId::NetworkConnect => (
            "Join a Wi-Fi network in range.",
            "Choose a network from network get. A saved or open network takes no passphrase, and one given for it is refused. For another psk network, first call request_secret to ask the person privately, then give the path it returns as passphrase_file. Never ask for a passphrase in chat or put one in an argument. At a terminal, crowbar asks for it without showing it. Succeeds once iwd reports the network as the one in use, and gives up after 45 seconds. iwd is then asked to stop and joins no network by itself, so join another or try again. If iwd is joining the network already, waits for that instead and takes no passphrase. network disconnect stops it. An address can take a few seconds more. Hidden networks are not supported.",
            object(
                &["ssid"],
                &json!({
                    "ssid":text("The network's exact name from network get."),
                    "security":security(),
                    "adapter":adapter(),
                    "passphrase_file":{"type":"string", "pattern":"^/", "description":"Absolute path of a private file with the passphrase on its one line, as request_secret returns. Never the passphrase itself."}
                }),
            ),
        ),
        ActionId::NetworkDisconnect => (
            "Leave the Wi-Fi network in use, or stop joining one.",
            "Give ssid to leave only that network. The network stays saved. With or without one in use, iwd joins no network by itself again until you join one or turn Wi-Fi off and on. Returns the network state.",
            object(
                &[],
                &json!({
                    "ssid":text("The network to leave. The change is refused if it is neither in use nor being joined."),
                    "security":security(),
                    "adapter":adapter()
                }),
            ),
        ),
        ActionId::NetworkForget => (
            "Remove a saved Wi-Fi network and its passphrase.",
            "The network need not be in range. If it is the one in use, Wi-Fi leaves it. Joining it again takes the passphrase. Returns the network state.",
            object(
                &["ssid"],
                &json!({
                    "ssid":text("The saved network's exact name."),
                    "security":security(),
                    "adapter":adapter()
                }),
            ),
        ),
        _ => (
            "Show wired and Wi-Fi connections and the networks in range.",
            "Reads the wired interfaces and iwd's Wi-Fi state. Without a Wi-Fi adapter or service, wifi says why it is unavailable. A network is told from another by its ssid and security.",
            empty_input_schema(),
        ),
    };
    ActionDescriptor {
        thing: action.thing().into(),
        act: action.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates: action != ActionId::NetworkGet,
        needs_root: false,
        input_schema,
        output_schema: output(),
    }
}
