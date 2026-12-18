// SPDX-License-Identifier: MIT
use crowbar_protocol::{quote, transfer};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Page {
    Send,
    Recent,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IncomingDecision {
    Accept,
    Trust,
    Decline,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TransferModel {
    pub(crate) config: transfer::TransferConfig,
    pub(crate) peers: Vec<transfer::Peer>,
    pub(crate) active: Vec<transfer::Progress>,
    pub(crate) pending: Vec<transfer::TransferRecord>,
    pub(crate) recent: Vec<transfer::TransferRecord>,
    pub(crate) selected_peer: Option<String>,
    pub(crate) selected_paths: Vec<PathBuf>,
    pub(crate) snippet: String,
    pub(crate) page: Option<Page>,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
}

impl TransferModel {
    pub(crate) fn from_status(status: transfer::TransferStatus) -> Self {
        Self {
            config: status.config,
            active: status.active,
            pending: status.pending,
            recent: status.recent,
            page: Some(Page::Send),
            ..Self::default()
        }
    }

    pub(crate) fn apply_event(&mut self, event: transfer::Event) {
        match event {
            transfer::Event::ConfigChanged { config } => self.config = config,
            transfer::Event::Discovered { peer } => {
                if peer.expires_at != 0 && peer.expires_at <= unix_now() {
                    return;
                }
                if let Some(existing) = self.peers.iter_mut().find(|item| item.fingerprint == peer.fingerprint) {
                    *existing = peer;
                } else {
                    self.peers.push(peer);
                }
            }
            transfer::Event::TransferPending { transfer } => {
                if !self.pending.iter().any(|item| item.id == transfer.id) {
                    self.pending.push(transfer);
                }
            }
            transfer::Event::TransferStarted { id } => {
                if !self.active.iter().any(|item| item.id == id) {
                    self.active.push(transfer::Progress {
                        id,
                        ..transfer::Progress::default()
                    });
                }
            }
            transfer::Event::TransferProgress { id, received, total } => {
                if let Some(progress) = self.active.iter_mut().find(|item| item.id == id) {
                    progress.received = received;
                    progress.total = total;
                } else {
                    self.active.push(transfer::Progress {
                        id,
                        received,
                        total,
                        sending: false,
                    });
                }
            }
            transfer::Event::TransferCompleted { transfer } => {
                self.active.retain(|item| item.id != transfer.id);
                self.pending.retain(|item| item.id != transfer.id);
                if !transfer.paths.is_empty() || transfer.text.is_some() {
                    self.recent.retain(|item| item.id != transfer.id);
                    self.recent.insert(0, transfer);
                }
            }
            transfer::Event::TransferFailed { id, message } => {
                self.active.retain(|item| item.id != id);
                self.error = Some(message);
            }
            transfer::Event::TransferCancelled { id } => self.active.retain(|item| item.id != id),
        }
    }

    pub(crate) fn expire_peers(&mut self, now: u64) {
        self.peers.retain(|peer| peer.expires_at == 0 || peer.expires_at > now);
    }

    pub(crate) fn incoming_request(&self, id: &str, decision: IncomingDecision) -> Result<transfer::Request, String> {
        let record = self
            .pending
            .iter()
            .find(|item| item.id == id)
            .ok_or_else(|| "That transfer is no longer pending.".to_string())?;
        match decision {
            IncomingDecision::Accept => Ok(transfer::Request::Accept {
                id: id.to_owned(),
                trust: false,
            }),
            IncomingDecision::Trust if record.verified => Ok(transfer::Request::Accept {
                id: id.to_owned(),
                trust: true,
            }),
            IncomingDecision::Trust => Err("Trust is available only after the peer is verified.".into()),
            IncomingDecision::Decline => Ok(transfer::Request::Decline { id: id.to_owned() }),
        }
    }

    pub(crate) fn accept_request(&self, id: &str, trust: bool) -> Result<transfer::Request, String> {
        if trust {
            self.incoming_request(id, IncomingDecision::Trust)
        } else {
            self.incoming_request(id, IncomingDecision::Accept)
        }
    }

    pub(crate) fn select_peer(&mut self, fingerprint: &str) -> bool {
        if self.peers.iter().any(|peer| peer.fingerprint == fingerprint) {
            self.selected_peer = Some(fingerprint.to_owned());
            true
        } else {
            false
        }
    }

    pub(crate) fn send_request(&self) -> Result<transfer::Request, String> {
        let peer = self.selected_peer.as_deref().ok_or("Choose a device first.")?;
        let mut items = Vec::with_capacity(self.selected_paths.len() + usize::from(!self.snippet.trim().is_empty()));
        for path in &self.selected_paths {
            items.push(item_for_path(path)?);
        }
        if !self.snippet.trim().is_empty() {
            items.push(text_item(&self.snippet));
        }
        if items.is_empty() {
            return Err("Choose files, folders, or text to send.".into());
        }
        Ok(transfer::Request::Send {
            peer: peer.to_owned(),
            items,
        })
    }

    pub(crate) fn copy_text(text: Option<&str>) -> Result<String, String> {
        text.filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| "There is no received text to copy.".into())
    }

    pub(crate) fn agent_quote(record: &transfer::TransferRecord) -> Result<quote::QuoteRequest, String> {
        if !record.paths.is_empty() {
            return crowbar_ui::quote::paths("com.crowbaros.Transfer", record.paths.iter().map(Path::new));
        }
        let text = record
            .text
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or("This transfer has nothing to ask the Agent about.")?;
        let request = quote::QuoteRequest::Submit {
            text: Some(text.to_owned()),
            images: Vec::new(),
            metadata: quote::QuoteMetadata {
                app: Some("com.crowbaros.Transfer".into()),
                ..Default::default()
            },
        };
        quote::validate_request(&request).map_err(|error| error.to_string())?;
        Ok(request)
    }
}

pub(crate) fn item_for_path(path: &Path) -> Result<transfer::TransferItem, String> {
    if !path.is_absolute() {
        return Err("Transfer paths must be absolute.".into());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| format!("Cannot inspect path: {error}"))?;
    if metadata.is_dir() {
        Ok(transfer::TransferItem::Folder {
            path: path.to_string_lossy().into_owned(),
        })
    } else if metadata.is_file() {
        Ok(transfer::TransferItem::File {
            path: path.to_string_lossy().into_owned(),
        })
    } else {
        Err("Choose a regular file or folder.".into())
    }
}

pub(crate) fn text_item(text: &str) -> transfer::TransferItem {
    let trimmed = text.trim();
    if is_http_url(trimmed) {
        transfer::TransferItem::Url {
            url: trimmed.to_owned(),
        }
    } else {
        transfer::TransferItem::Text { text: text.to_owned() }
    }
}

pub(crate) fn is_http_url(value: &str) -> bool {
    let Some((scheme, host)) = value.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !host.is_empty()
        && !host.starts_with(['/', '?', '#'])
        && !value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn record(id: &str, verified: bool) -> transfer::TransferRecord {
        transfer::TransferRecord {
            id: id.into(),
            verified,
            ..transfer::TransferRecord::default()
        }
    }

    #[test]
    fn incoming_accept_decline_and_trust_follow_verified_policy() {
        let mut model = TransferModel {
            pending: vec![record("one", true), record("two", false)],
            ..TransferModel::default()
        };
        assert_eq!(
            model.incoming_request("one", IncomingDecision::Accept).unwrap(),
            transfer::Request::Accept {
                id: "one".into(),
                trust: false
            }
        );
        assert_eq!(
            model.incoming_request("one", IncomingDecision::Trust).unwrap(),
            transfer::Request::Accept {
                id: "one".into(),
                trust: true
            }
        );
        assert_eq!(
            model.accept_request("one", true).unwrap(),
            transfer::Request::Accept {
                id: "one".into(),
                trust: true
            }
        );
        assert_eq!(
            model.incoming_request("two", IncomingDecision::Decline).unwrap(),
            transfer::Request::Decline { id: "two".into() }
        );
        assert!(model.incoming_request("two", IncomingDecision::Trust).is_err());
        assert!(model.incoming_request("missing", IncomingDecision::Accept).is_err());
        model.apply_event(transfer::Event::TransferCompleted {
            transfer: transfer::TransferRecord {
                paths: vec!["/tmp/received".into()],
                ..record("one", true)
            },
        });
        assert_eq!(
            model.pending.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            vec!["two"]
        );
        assert_eq!(model.recent[0].id, "one");
    }

    #[test]
    fn peer_selection_and_send_validation_require_real_items() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("note.txt");
        fs::write(&file, "hello").unwrap();
        let mut model = TransferModel::default();
        assert!(model.send_request().is_err());
        model.peers.push(transfer::Peer {
            fingerprint: "a".repeat(64),
            alias: "Desk".into(),
            model: "Model".into(),
            device_type: "desktop".into(),
            address: "127.0.0.1".into(),
            port: 53317,
            protocol: "https".into(),
            expires_at: 0,
            trusted: false,
        });
        assert!(model.select_peer(&"a".repeat(64)));
        assert!(!model.select_peer("missing"));
        assert!(model.send_request().is_err());
        model.selected_paths.push(file.clone());
        assert_eq!(
            model.send_request().unwrap(),
            transfer::Request::Send {
                peer: "a".repeat(64),
                items: vec![transfer::TransferItem::File {
                    path: file.to_string_lossy().into_owned()
                }],
            }
        );
    }

    #[test]
    fn text_classification_distinguishes_http_urls_from_plain_text() {
        assert_eq!(
            text_item("https://example.org/a"),
            transfer::TransferItem::Url {
                url: "https://example.org/a".into()
            }
        );
        assert_eq!(
            text_item("HTTP://example.org"),
            transfer::TransferItem::Url {
                url: "HTTP://example.org".into()
            }
        );
        assert_eq!(
            text_item("a sentence https://example.org"),
            transfer::TransferItem::Text {
                text: "a sentence https://example.org".into()
            }
        );
        assert!(!is_http_url("file:///tmp/a"));
        assert!(!is_http_url("https://"));
    }

    #[test]
    fn copy_and_agent_handoff_are_explicit_actions() {
        assert_eq!(TransferModel::copy_text(Some("incoming")).unwrap(), "incoming");
        assert!(TransferModel::copy_text(None).is_err());
        let text = record("text", true);
        let mut text = text;
        text.text = Some("hello".into());
        assert!(TransferModel::agent_quote(&text).is_ok());
        let mut files = record("files", true);
        files.paths = vec!["/tmp/a".into()];
        assert!(TransferModel::agent_quote(&files).is_ok());
    }

    #[test]
    fn completed_outgoing_records_do_not_appear_as_received_recent_items() {
        let mut model = TransferModel::default();
        model.apply_event(transfer::Event::TransferCompleted {
            transfer: record("outgoing", true),
        });
        assert!(model.recent.is_empty());
    }
}
