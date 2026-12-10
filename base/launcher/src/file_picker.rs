// SPDX-License-Identifier: MIT
//! Opens the person's desktop file chooser (`org.freedesktop.portal.FileChooser`)
//! over their session D-Bus so the shell (running as `crowbar-shell`) can let
//! the person pick files to attach without connecting to the person's session bus.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crowbar_fs::parse_file_uri;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator, Proxy, connection::Builder};
use zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_handle_token() -> String {
    let seq = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    format!("crowbar_attach_{}_{}", std::process::id(), seq)
}

fn predicted_request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

pub(super) fn decode_portal_uris(uris: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    for uri in uris {
        if let Ok(Some(path)) = parse_file_uri(uri.as_ref())
            && path.is_absolute()
            && let Some(text) = path.to_str()
        {
            paths.push(text.to_string());
        }
    }
    paths
}

pub(super) fn pick_files_on_bus(bus_address: &str, multiple: bool) -> Result<Vec<String>, String> {
    let conn: Connection = Builder::address(bus_address)
        .map_err(|e| format!("Invalid session bus address: {e}"))?
        .build()
        .map_err(|e| format!("Could not connect to the session bus: {e}"))?;

    let unique_name = conn
        .unique_name()
        .ok_or_else(|| "Session bus connection has no unique name".to_string())?
        .to_string();
    let token = next_handle_token();
    let expected_path = predicted_request_path(&unique_name, &token);

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL_DEST)
        .map_err(|e| format!("Invalid portal sender: {e}"))?
        .interface(REQUEST_IFACE)
        .map_err(|e| format!("Invalid portal request interface: {e}"))?
        .member("Response")
        .map_err(|e| format!("Invalid portal Response member: {e}"))?
        .build();
    let mut signals = MessageIterator::for_match_rule(rule, &conn, None)
        .map_err(|e| format!("Could not subscribe to file picker response: {e}"))?;

    let proxy = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, FILE_CHOOSER_IFACE)
        .map_err(|e| format!("Could not open file chooser portal proxy: {e}"))?;

    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("multiple", Value::from(multiple));
    options.insert("directory", Value::from(false));
    options.insert("modal", Value::from(true));
    options.insert("accept_label", Value::from("Attach"));

    let handle: OwnedObjectPath = proxy
        .call("OpenFile", &("", "Attach files", options))
        .map_err(|e| format!("Could not open file picker: {e}"))?;
    let target_path = ObjectPath::try_from(handle.as_str()).map_or(expected_path, |p| p.to_string());

    for item in &mut signals {
        let msg = item.map_err(|e| format!("File picker signal failed: {e}"))?;
        let header = msg.header();
        if header.path().map(ObjectPath::as_str) != Some(target_path.as_str()) {
            continue;
        }
        let (response, results): (u32, HashMap<String, OwnedValue>) = msg
            .body()
            .deserialize()
            .map_err(|e| format!("Could not decode file picker response: {e}"))?;
        if response != 0 {
            return Ok(Vec::new());
        }
        let uris = results
            .get("uris")
            .and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok())
            .unwrap_or_default();
        return Ok(decode_portal_uris(&uris));
    }

    Err("File picker closed without answering".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_local_file_uris_and_skips_remote_or_invalid_entries() {
        let uris = vec![
            "file:///home/alex/My%20Spec.pdf".to_string(),
            "https://example.org/doc.pdf".to_string(),
            "file://localhost/tmp/photo.png".to_string(),
            "file://other-host/share/doc.txt".to_string(),
        ];
        assert_eq!(
            decode_portal_uris(&uris),
            vec!["/home/alex/My Spec.pdf".to_string(), "/tmp/photo.png".to_string()]
        );
    }

    #[test]
    fn builds_expected_portal_request_path() {
        assert_eq!(
            predicted_request_path(":1.42", "crowbar_attach_1_1"),
            "/org/freedesktop/portal/desktop/request/1_42/crowbar_attach_1_1"
        );
    }
}
