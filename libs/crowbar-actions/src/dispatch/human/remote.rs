// SPDX-License-Identifier: MIT

use super::printable;
use crowbar_protocol::remote::{
    Scope, Scopes,
    auth::{DeviceList, PairingGrant},
    control::Status,
};
use qrcode::{QrCode, render::unicode::Dense1x2};
use serde_json::Value;
use std::{fmt::Write as _, io::IsTerminal as _};

fn scope_names(scopes: Scopes) -> String {
    [
        Scope::LeverRead,
        Scope::LeverOperate,
        Scope::LeverSecrets,
        Scope::RemoteManage,
    ]
    .into_iter()
    .filter(|scope| scopes.contains(*scope))
    .map(Scope::as_str)
    .collect::<Vec<_>>()
    .join(" ")
}

pub(super) fn status(output: &Value) -> String {
    let Ok(status) = serde_json::from_value::<Status>(output.clone()) else {
        return "Could not read remote access status.".into();
    };
    let mut text = format!(
        "Remote access is {}.\nMachine: {}\nMachine ID: {}\nActive sessions: {}",
        if status.enabled { "on" } else { "off" },
        printable(&status.machine.name),
        status.machine.id.as_str(),
        status.sessions,
    );
    if let Some(origin) = status.origin {
        let _ = write!(text, "\nHTTPS address: {}", printable(&origin));
    }
    if let Some(diagnostic) = status.diagnostic {
        let _ = write!(text, "\n{}", printable(&diagnostic));
    }
    text
}

pub(super) fn devices(output: &Value) -> String {
    let Ok(list) = serde_json::from_value::<DeviceList>(output.clone()) else {
        return "Could not read paired devices.".into();
    };
    if list.devices.is_empty() {
        return "No devices paired. Run crowbar remote pair to pair a device.".into();
    }
    list.devices
        .iter()
        .map(|device| {
            format!(
                "{}\n  ID: {}\n  Scopes: {}",
                printable(&device.device_name),
                printable(&device.device_id),
                scope_names(device.scopes),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn pair(output: &Value) -> String {
    let Ok(grant) = serde_json::from_value::<PairingGrant>(output.clone()) else {
        return "Could not read the pairing code. Run crowbar remote pair again.".into();
    };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("host", &grant.origin)
        .append_pair("code", grant.grant.as_str())
        .finish();
    let link = format!("crowbar://pair?{query}");
    let mut text = String::new();
    if let Ok(qr) = QrCode::new(&link) {
        let terminal = std::io::stdout().is_terminal();
        for row in qr.render::<Dense1x2>().build().lines() {
            if terminal {
                let _ = writeln!(text, "\x1b[38;2;0;0;0;48;2;255;255;255m{row}\x1b[0m");
            } else {
                let _ = writeln!(text, "{row}");
            }
        }
    }
    let _ = write!(
        text,
        "Pair one device within 5 minutes. Keep this code private.\nScopes: {}\n{link}\nHost: {}\nCode: {}",
        scope_names(grant.scopes),
        printable(&grant.origin),
        printable(grant.grant.as_str()),
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_qr_contains_the_copyable_link_and_its_four_module_border() {
        let host = "https://desktop.example.org:8443";
        let code = "a-sample_pairing_code";
        let text = pair(&json!({
            "origin":host, "grant":code, "scopes":Scopes::READ_ONLY, "expires_at":300,
            "machine":{"id":"0123456789abcdef0123456789abcdef","name":"Desk"}
        }));
        let link = "crowbar://pair?host=https%3A%2F%2Fdesktop.example.org%3A8443&code=a-sample_pairing_code";
        assert!(text.contains(&format!("Scopes: lever:read\n{link}\nHost: {host}\nCode: {code}")));
        assert!(text.contains("5 minutes"));
        let qr = QrCode::new(link).unwrap();
        let size = qr.width() + 8;
        let mut rows = text.lines();
        for y in (0..size).step_by(2) {
            let row = rows.next().unwrap();
            let pixels = row
                .trim_start_matches("\x1b[38;2;0;0;0;48;2;255;255;255m")
                .trim_end_matches("\x1b[0m");
            assert_eq!(pixels.chars().count(), size);
            for (x, c) in pixels.chars().enumerate() {
                for (dy, filled) in [matches!(c, '█' | '▀'), matches!(c, '█' | '▄')].into_iter().enumerate() {
                    let inside = (4..size - 4).contains(&x) && (4..size - 4).contains(&(y + dy));
                    assert_eq!(filled, inside && qr[(x - 4, y + dy - 4)] == qrcode::Color::Dark);
                }
            }
        }
    }

    #[test]
    fn remote_status_and_devices_escape_the_names_and_show_next_steps() {
        let text = status(&json!({
            "machine":{"id":"0123456789abcdef0123456789abcdef","name":"Desk\u{1b}[2J"},
            "enabled":false,"origin":null,"sessions":0,"diagnostic":"Install Tailscale."
        }));
        assert!(!text.contains('\u{1b}'));
        for part in [
            "off",
            "Desk",
            "0123456789abcdef0123456789abcdef",
            "Active sessions: 0",
            "Install Tailscale.",
        ] {
            assert!(text.contains(part), "{text}");
        }
        let empty = devices(&json!({"devices":[]}));
        assert!(empty.contains("crowbar remote pair"));
        let listed = devices(&json!({"devices":[{
            "device_id":"id1","device_name":"Phone\u{202e}","scopes":Scopes::READ_ONLY,
            "created_at":123,"last_used_at":456
        }]}));
        assert_eq!(listed, "Phone\\u{202e}\n  ID: id1\n  Scopes: lever:read");
    }
}
