// SPDX-License-Identifier: MIT

use crate::transfer::{TransferDevices, TransferView};
use crowbar_protocol::transfer::{SendOutcome, TransferConfig, TransferRecord, TransferStatus};
use serde_json::Value;
use std::fmt::Write;

fn settings(config: &TransferConfig) -> String {
    let mut text = format!(
        "Device: {}\nDiscoverable: {}\nDownload folder: {}\nTrusted devices: {}",
        config.alias.escape_debug(),
        config.discoverable,
        config.download_dir.escape_debug(),
        config.trusted_peers.len()
    );
    for device in &config.trusted_peers {
        let _ = write!(
            text,
            "\n  {}  {}",
            device.alias.escape_debug(),
            device.fingerprint.escape_debug()
        );
    }
    text
}

fn show<T: serde::de::DeserializeOwned>(output: &Value, format: impl FnOnce(&T) -> String) -> String {
    let Ok(view) = serde_json::from_value::<TransferView<T>>(output.clone()) else {
        return output.to_string();
    };
    let mut text = format(&view.value);
    if view.truncated {
        text.push_str("\nSome details or entries were omitted to fit the reply.");
    }
    text
}

pub(super) fn config(output: &Value) -> String {
    show(output, settings)
}

fn records(text: &mut String, label: &str, items: &[TransferRecord]) {
    let _ = write!(text, "\n{label}: {}", items.len());
    for item in items {
        let _ = write!(
            text,
            "\n  {}  {}  {} bytes",
            item.id.escape_debug(),
            item.sender.escape_debug(),
            item.total_bytes
        );
        if item.text.is_some() {
            text.push_str("  text");
        }
        for path in &item.paths {
            let _ = write!(text, "\n    {}", path.escape_debug());
        }
    }
}

pub(super) fn status(output: &Value) -> String {
    show(output, |status: &TransferStatus| {
        let mut text = settings(&status.config);
        if status.browser_drop.active {
            let _ = write!(
                text,
                "\nBrowser Drop: active ({} staged)",
                status.browser_drop.staged_count
            );
        } else {
            text.push_str("\nBrowser Drop: off");
        }
        let _ = write!(text, "\nActive: {}", status.active.len());
        for progress in &status.active {
            let direction = if progress.sending { "sending" } else { "receiving" };
            let _ = write!(
                text,
                "\n  {}  {direction}  {} bytes",
                progress.id.escape_debug(),
                progress.received
            );
            if let Some(total) = progress.total {
                let _ = write!(text, " of {total}");
            }
        }
        records(&mut text, "Pending", &status.pending);
        records(&mut text, "Recent", &status.recent);
        let _ = write!(text, "\nFinished sends: {}", status.outgoing.len());
        for item in &status.outgoing {
            let _ = write!(text, "\n  {}  {}  ", item.id.escape_debug(), item.alias.escape_debug());
            match &item.outcome {
                SendOutcome::Completed => text.push_str("completed"),
                SendOutcome::Cancelled => text.push_str("cancelled"),
                SendOutcome::Failed { message } => {
                    let _ = write!(text, "failed  {}", message.escape_debug());
                }
            }
        }
        text
    })
}

pub(super) fn devices(output: &Value) -> String {
    show(output, |list: &TransferDevices| {
        if list.devices.is_empty() {
            return "No nearby transfer devices.".into();
        }
        list.devices
            .iter()
            .map(|device| {
                let trust = if device.trusted { "trusted" } else { "untrusted" };
                format!(
                    "{}  {}  {trust}  {}",
                    device.alias.escape_debug(),
                    device.model.escape_debug(),
                    device.fingerprint.escape_debug()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}
