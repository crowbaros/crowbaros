// SPDX-License-Identifier: MIT
use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::bluetooth::{DEFAULT_SCAN_SECONDS, MAX_SCAN_SECONDS};
use serde_json::{Value, json};

const ADDRESS: &str = "^[0-9A-Fa-f]{2}:[0-9A-Fa-f]{2}:[0-9A-Fa-f]{2}:[0-9A-Fa-f]{2}:[0-9A-Fa-f]{2}:[0-9A-Fa-f]{2}$";

fn address(description: &str) -> Value {
    json!({"type":"string", "pattern":ADDRESS, "description":description})
}

fn device_input() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["address"],
        "properties":{
            "address":address("The device's address from bluetooth get or bluetooth scan, in any letter case."),
            "name":{"type":"string", "minLength":1, "description":"The device's exact name from the same list. A device with another name at that address is left alone."}
        }
    })
}

fn output() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["adapter","devices"],
        "properties":{
            "adapter":{
                "type":["object","null"], "additionalProperties":false,
                "required":["name","address","powered","scanning"],
                "description":"The Bluetooth adapter, or null when the machine has none.",
                "properties":{
                    "name":{"type":"string"},
                    "address":{"type":"string"},
                    "powered":{"type":"boolean"},
                    "scanning":{"type":"boolean", "description":"Whether any program is scanning."}
                }
            },
            "devices":{
                "type":"array", "items":{
                    "type":"object", "additionalProperties":false,
                    "required":["address","name","icon","paired","trusted","connected","signal_dbm","battery_percent"],
                    "properties":{
                        "address":{"type":"string"},
                        "name":{"type":"string", "description":"The device chooses its own name."},
                        "icon":{"type":["string","null"], "description":"The kind of device, such as audio-headset."},
                        "paired":{"type":"boolean"},
                        "trusted":{"type":"boolean", "description":"Whether the device may connect by itself."},
                        "connected":{"type":"boolean"},
                        "signal_dbm":{"type":["integer","null"], "description":"The signal of a device seen in the current scan."},
                        "battery_percent":{"type":["integer","null"], "minimum":0, "maximum":100}
                    }
                }
            }
        }
    })
}

pub(super) fn describe(action: ActionId) -> ActionDescriptor {
    let (summary, description, input_schema) = match action {
        ActionId::BluetoothSet => (
            "Turn the Bluetooth adapter on or off.",
            "Turn the adapter on or off and wait until BlueZ reports it. Turning it off disconnects every device, which can be the person's keyboard, mouse or headphones.".to_owned(),
            json!({
                "type":"object", "additionalProperties":false, "required":["powered"],
                "properties":{
                    "powered":{"type":"boolean"},
                    "adapter":address("The adapter's address from bluetooth get. Another adapter in its place is left alone.")
                }
            }),
        ),
        ActionId::BluetoothScan => (
            "Look for Bluetooth devices nearby and list them.",
            format!("Scan for {DEFAULT_SCAN_SECONDS} seconds, or as long as asked, and list the devices found beside the paired ones. The adapter must be on. A device must be in pairing mode to be found. Pair right after the scan: BlueZ forgets a device that is not paired after about 30 seconds. This stops only its own scan: scanning in the answer means another program is still scanning."),
            json!({
                "type":"object", "additionalProperties":false,
                "properties":{"seconds":{"type":"integer", "minimum":1, "maximum":MAX_SCAN_SECONDS}}
            }),
        ),
        ActionId::BluetoothPair => (
            "Pair with a Bluetooth device, trust it and connect to it.",
            "Pair with a device that bluetooth scan found, let it connect by itself from then on and connect to it. A device that needs a PIN typed cannot be paired this way. Read connected and trusted in the answer: a device can pair and not connect, or need asking each time. Some devices show another address once paired, so take it from the answer. A device already paired is left as it is.".to_owned(),
            device_input(),
        ),
        ActionId::BluetoothConnect => (
            "Connect to a paired Bluetooth device.",
            "Connect to a device that is paired. A device already connected is left as it is.".to_owned(),
            device_input(),
        ),
        ActionId::BluetoothDisconnect => (
            "Disconnect from a Bluetooth device and keep its pairing.",
            "Disconnect from a device, which stays paired. A device that is not connected is left as it is.".to_owned(),
            device_input(),
        ),
        ActionId::BluetoothRemove => (
            "Forget a paired Bluetooth device.",
            "Disconnect from a device and forget its pairing. It must be paired again before it can connect. A device that is not paired is left as it is.".to_owned(),
            device_input(),
        ),
        _ => (
            "Read the Bluetooth adapter, the paired devices and those in range.",
            "Read whether there is an adapter and whether it is on, and list the paired devices and those seen in a scan. Use bluetooth scan to look for more.".to_owned(),
            empty_input_schema(),
        ),
    };
    ActionDescriptor {
        thing: action.thing().into(),
        act: action.act().into(),
        summary: summary.into(),
        description,
        mutates: action != ActionId::BluetoothGet,
        needs_root: false,
        input_schema,
        output_schema: output(),
    }
}
