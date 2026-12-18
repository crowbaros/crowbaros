// SPDX-License-Identifier: MIT
//! The person's file transfer actions. The service owns discovery, trust and the network.

use crate::error::ActionError;
use crowbar_protocol::transfer::{
    self, Peer, Reply, Request, TransferConfig, TransferItem, TransferRecord, TransferStatus,
};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferStatusArgs {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferDevicesArgs {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferSetArgs {
    pub discoverable: Option<bool>,
    pub alias: Option<String>,
    pub download_dir: Option<String>,
    pub revoke_peer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferSendArgs {
    pub peer: String,
    pub items: Vec<TransferItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferDevices {
    pub devices: Vec<Peer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSent {
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferView<T> {
    #[serde(flatten)]
    pub value: T,
    pub truncated: bool,
}

const MAX_OUTPUT_BYTES: usize = 256 * 1024;

fn size(value: &impl Serialize) -> Result<usize, ActionError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|error| ActionError::internal(error.to_string()))
}

fn trim_tail<T: Serialize>(items: &mut Vec<T>, excess: &mut usize) -> Result<(), ActionError> {
    while *excess > 0
        && let Some(item) = items.pop()
    {
        *excess = excess.saturating_sub(size(&item)? + usize::from(!items.is_empty()));
    }
    Ok(())
}

fn trim_details(records: &mut [TransferRecord], excess: &mut usize) -> Result<(), ActionError> {
    for record in records.iter_mut().rev() {
        if *excess == 0 {
            break;
        }
        if let Some(text) = record.text.take_if(|text| text.len() > 2) {
            *excess = excess.saturating_sub(size(&text)?.saturating_sub("null".len()));
        }
        trim_tail(&mut record.paths, excess)?;
    }
    Ok(())
}

fn bounded<T: Serialize>(
    value: T,
    trim: impl FnOnce(&mut T, &mut usize) -> Result<(), ActionError>,
) -> Result<TransferView<T>, ActionError> {
    let mut view = TransferView {
        value,
        truncated: false,
    };
    let mut excess = (size(&view)? + 1).saturating_sub(MAX_OUTPUT_BYTES);
    if excess > 0 {
        view.truncated = true;
        trim(&mut view.value, &mut excess)?;
        if size(&view)? >= MAX_OUTPUT_BYTES {
            return Err(ActionError::io("The transfer service returned an oversized result."));
        }
    }
    Ok(view)
}

fn status_view(mut status: TransferStatus) -> Result<TransferView<TransferStatus>, ActionError> {
    for offer in &mut status.pending {
        offer.text = None;
    }
    bounded(status, |value, excess| {
        trim_details(&mut value.recent, excess)?;
        trim_details(&mut value.pending, excess)?;
        trim_tail(&mut value.recent, excess)?;
        trim_tail(&mut value.config.trusted_peers, excess)?;
        trim_tail(&mut value.outgoing, excess)?;
        trim_tail(&mut value.pending, excess)
    })
}

fn request(request: &Request) -> Result<Reply, ActionError> {
    let reply = transfer::exchange(request).map_err(|error| match error.kind() {
        io::ErrorKind::InvalidInput => ActionError::invalid_input(error.to_string()),
        io::ErrorKind::PermissionDenied => ActionError::permission_denied(error.to_string()),
        io::ErrorKind::InvalidData => ActionError::io(format!("Invalid transfer service reply: {error}")),
        _ => ActionError::unavailable(format!("Transfer service is unavailable: {error}")),
    })?;
    match reply {
        Reply::Error { message } => Err(ActionError::invalid_input(message)),
        other => Ok(other),
    }
}

fn unexpected() -> ActionError {
    ActionError::io("Unexpected reply from the transfer service.")
}

pub fn status(_: &TransferStatusArgs) -> Result<TransferView<TransferStatus>, ActionError> {
    match request(&Request::Status)? {
        Reply::Status { status } => status_view(status),
        _ => Err(unexpected()),
    }
}

pub fn devices(_: &TransferDevicesArgs) -> Result<TransferView<TransferDevices>, ActionError> {
    match request(&Request::Devices)? {
        Reply::Devices { devices } => bounded(TransferDevices { devices }, |value, excess| {
            trim_tail(&mut value.devices, excess)
        }),
        _ => Err(unexpected()),
    }
}

pub fn set(args: &TransferSetArgs) -> Result<TransferView<TransferConfig>, ActionError> {
    let update = Request::Set {
        discoverable: args.discoverable,
        alias: args.alias.clone(),
        download_dir: args.download_dir.clone(),
        trust_peer: None,
        revoke_peer: args.revoke_peer.clone(),
    };
    match request(&update)? {
        Reply::Config { config } => bounded(config, |value, excess| trim_tail(&mut value.trusted_peers, excess)),
        _ => Err(unexpected()),
    }
}

pub fn send(args: &TransferSendArgs) -> Result<TransferSent, ActionError> {
    let send = Request::Send {
        peer: args.peer.clone(),
        items: args.items.clone(),
    };
    send.validate().map_err(ActionError::invalid_input)?;
    for item in &args.items {
        if let TransferItem::File { path } | TransferItem::Folder { path } = item
            && item != &item_from_path(path)?
        {
            return Err(ActionError::invalid_input(
                "The path does not match its file or folder kind.",
            ));
        }
    }
    match request(&send)? {
        Reply::Sent { id } => Ok(TransferSent { id }),
        _ => Err(unexpected()),
    }
}

pub fn item_from_path(path: &str) -> Result<TransferItem, ActionError> {
    if !Path::new(path).is_absolute() || Path::new(path).file_name().is_none() {
        return Err(ActionError::invalid_input(
            "Provide an absolute path to a named file or folder.",
        ));
    }
    crowbar_fs::refuse_symlink_ancestors(Path::new(path))
        .map_err(|_| ActionError::invalid_input("Transfer paths must not traverse symbolic links."))?;
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| ActionError::io(format!("Cannot inspect transfer path: {error}")))?;
    if metadata.is_dir() {
        Ok(TransferItem::Folder { path: path.into() })
    } else if metadata.is_file() {
        Ok(TransferItem::File { path: path.into() })
    } else {
        Err(ActionError::invalid_input(
            "Transfer path must be a regular file or folder.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;
    use std::os::unix::fs::symlink;

    #[test]
    fn settings_and_items_are_validated_before_contacting_the_service() {
        for update in [
            TransferSetArgs::default(),
            TransferSetArgs {
                alias: Some("bad\nalias".into()),
                ..TransferSetArgs::default()
            },
            TransferSetArgs {
                download_dir: Some("relative".into()),
                ..TransferSetArgs::default()
            },
            TransferSetArgs {
                revoke_peer: Some("Phone".into()),
                ..TransferSetArgs::default()
            },
        ] {
            assert_eq!(set(&update).unwrap_err().kind, ErrorKind::InvalidInput);
        }
        for items in [
            vec![],
            vec![TransferItem::Text {
                text: "x".repeat(transfer::MAX_TEXT + 1),
            }],
            vec![TransferItem::File {
                path: "../outside".into(),
            }],
            vec![TransferItem::Url {
                url: "file:///tmp/a".into(),
            }],
        ] {
            let args = TransferSendArgs {
                peer: "Desk".into(),
                items,
            };
            assert_eq!(send(&args).unwrap_err().kind, ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn path_arguments_reject_symlinks_and_mismatched_types() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Folder");
        std::fs::create_dir(&sub).unwrap();
        let file = sub.join("file");
        std::fs::write(&file, b"ok").unwrap();
        symlink(&sub, dir.path().join("link")).unwrap();
        assert!(item_from_path(dir.path().join("link/file").to_str().unwrap()).is_err());
        assert!(matches!(
            item_from_path(file.to_str().unwrap()),
            Ok(TransferItem::File { .. })
        ));
        assert!(matches!(
            item_from_path(sub.to_str().unwrap()),
            Ok(TransferItem::Folder { .. })
        ));
        let args = TransferSendArgs {
            peer: "Desk".into(),
            items: vec![TransferItem::Folder {
                path: file.to_str().unwrap().into(),
            }],
        };
        assert_eq!(send(&args).unwrap_err().kind, ErrorKind::InvalidInput);
    }
}
