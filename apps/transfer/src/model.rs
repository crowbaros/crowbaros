// SPDX-License-Identifier: MIT

use crowbar_actions::apps::{FolderApp, OpenFolderArgs};
use crowbar_actions::transfer::{TransferSendArgs, item_from_path};
use crowbar_protocol::{quote, transfer};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Page {
    #[default]
    Send,
    Recent,
    Settings,
    Browser,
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
    pub(crate) page: Page,
    pub(crate) outgoing: Vec<transfer::SendRecord>,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
}

impl TransferModel {
    pub(crate) fn update_config(&mut self, config: transfer::TransferConfig) {
        self.config = config;
        if self.config.discoverable {
            for peer in &mut self.peers {
                peer.trusted = self.config.trusts(&peer.fingerprint);
            }
        } else {
            self.peers.clear();
            self.selected_peer = None;
        }
    }

    pub(crate) fn disconnect(&mut self) {
        self.pending.clear();
        self.active.clear();
        self.peers.clear();
        self.selected_peer = None;
        self.notice = None;
    }

    pub(crate) fn apply_event(&mut self, event: transfer::Event) {
        match event {
            transfer::Event::BrowserDropChanged { .. } | transfer::Event::BrowserProgress { .. } => {}
            transfer::Event::ConfigChanged { config } => self.update_config(config),
            transfer::Event::Discovered { peer } => {
                if !self.config.discoverable || (peer.expires_at != 0 && peer.expires_at <= unix_now()) {
                    return;
                }
                if let Some(existing) = self.peers.iter_mut().find(|item| item.fingerprint == peer.fingerprint) {
                    *existing = peer;
                } else if self.peers.len() < transfer::MAX_ITEMS {
                    self.peers.push(peer);
                }
            }
            transfer::Event::TransferPending { transfer } => {
                if !self.pending.iter().any(|item| item.id == transfer.id) {
                    self.pending.push(transfer);
                }
            }
            transfer::Event::TransferStarted { id, sending } => {
                self.pending.retain(|item| item.id != id);
                if !self.active.iter().any(|item| item.id == id) {
                    self.active.push(transfer::Progress {
                        id,
                        sending,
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
                    self.notice = Some(format!("Received from {}", transfer.sender));
                    self.recent.insert(0, transfer);
                    self.recent.truncate(64);
                } else {
                    self.notice = Some("Transfer sent".into());
                }
            }
            transfer::Event::TransferFailed { id, message } => {
                self.active.retain(|item| item.id != id);
                self.pending.retain(|item| item.id != id);
                self.notice = None;
                self.error = Some(message);
            }
            transfer::Event::TransferCancelled { id } => {
                self.active.retain(|item| item.id != id);
                self.pending.retain(|item| item.id != id);
                self.notice = Some("Transfer cancelled".into());
            }
        }
    }

    pub(crate) fn expire_peers(&mut self, now: u64) -> bool {
        let before = self.peers.len();
        self.peers
            .retain(|peer| self.config.discoverable && (peer.expires_at == 0 || peer.expires_at > now));
        if self
            .selected_peer
            .as_ref()
            .is_some_and(|id| !self.peers.iter().any(|peer| &peer.fingerprint == id))
        {
            self.selected_peer = None;
        }
        before != self.peers.len()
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
        if self.config.discoverable && self.peers.iter().any(|peer| peer.fingerprint == fingerprint) {
            self.selected_peer = Some(fingerprint.to_owned());
            true
        } else {
            false
        }
    }

    pub(crate) fn send_target(&self) -> Result<&str, &'static str> {
        let fingerprint = self.selected_peer.as_deref().ok_or("Choose a device first.")?;
        if !self.config.discoverable
            || !self
                .peers
                .iter()
                .any(|peer| peer.fingerprint == fingerprint && (peer.expires_at == 0 || peer.expires_at > unix_now()))
        {
            return Err("That device is no longer nearby.");
        }
        let count = self.selected_paths.len() + usize::from(!self.snippet.trim().is_empty());
        if count == 0 {
            return Err("Choose files, folders, or text to send.");
        }
        if count > transfer::MAX_ITEMS {
            return Err("Select at most 256 items.");
        }
        if self.snippet.len() > transfer::MAX_TEXT {
            return Err("Text must be at most 32 KiB.");
        }
        Ok(fingerprint)
    }

    pub(crate) fn send_draft(&self) -> Result<SendDraft, &'static str> {
        Ok(SendDraft {
            peer: self.send_target()?.to_owned(),
            paths: self.selected_paths.clone(),
            snippet: self.snippet.clone(),
        })
    }

    pub(crate) fn copy_text(text: Option<&str>) -> Result<String, String> {
        text.filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| "There is no received text to copy.".into())
    }

    pub(crate) fn received_folder(record: &transfer::TransferRecord) -> Option<OpenFolderArgs> {
        let directory = Path::new(record.paths.first()?).parent()?;
        Some(OpenFolderArgs {
            app: FolderApp::Files,
            path: directory.to_str()?.to_owned(),
            start_for: None,
        })
    }

    pub(crate) fn agent_quote(record: &transfer::TransferRecord) -> Result<quote::QuoteRequest, String> {
        if !record.paths.is_empty() {
            return crowbar_ui::quote::paths(crate::activation::APP_ID, record.paths.iter().map(Path::new));
        }
        let text = record
            .text
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or("This transfer has nothing to ask the Agent about.")?;
        let request = quote::QuoteRequest::Submit {
            destination: None,
            text: Some(text.to_owned()),
            images: Vec::new(),
            metadata: quote::QuoteMetadata {
                app: Some(crate::activation::APP_ID.into()),
                ..Default::default()
            },
        };
        quote::validate_request(&request)?;
        Ok(request)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SendDraft {
    pub(crate) peer: String,
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) snippet: String,
}

impl SendDraft {
    pub(crate) fn args(&self) -> Result<TransferSendArgs, String> {
        let mut items = self
            .paths
            .iter()
            .map(|path| item_for_path(path))
            .collect::<Result<Vec<_>, _>>()?;
        if !self.snippet.trim().is_empty() {
            items.push(text_item(&self.snippet));
        }
        Ok(TransferSendArgs {
            peer: self.peer.clone(),
            items,
        })
    }
}

fn item_for_path(path: &Path) -> Result<transfer::TransferItem, String> {
    let path = path.to_str().ok_or("Choose a file or folder with a UTF-8 name.")?;
    item_from_path(path).map_err(|error| error.message)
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
        && url::Url::parse(value).is_ok_and(|url| url.has_host())
        && !host.starts_with(['/', '?', '#', '\\'])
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
        model.config.discoverable = true;
        assert!(model.send_draft().is_err());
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
        assert!(model.send_draft().is_err());
        model.selected_paths.push(file.clone());
        assert_eq!(
            model.send_draft().unwrap().args().unwrap(),
            TransferSendArgs {
                peer: "a".repeat(64),
                items: vec![transfer::TransferItem::File {
                    path: file.to_string_lossy().into_owned()
                }],
            }
        );
        model.peers[0].expires_at = 1;
        model.expire_peers(1);
        assert_eq!(model.selected_peer, None);
        assert!(model.send_draft().is_err());
    }

    #[test]
    fn expired_and_cancelled_reviews_leave_the_approval_queue() {
        let mut model = TransferModel {
            pending: vec![record("one", true), record("two", false)],
            ..TransferModel::default()
        };
        model.apply_event(transfer::Event::TransferCancelled { id: "one".into() });
        assert!(model.accept_request("one", true).is_err());
        assert!(model.accept_request("two", false).is_ok());
        model.apply_event(transfer::Event::TransferFailed {
            id: "two".into(),
            message: "Expired".into(),
        });
        assert!(model.pending.is_empty());
    }

    #[test]
    fn invalid_utf8_cannot_be_replaced_with_another_path() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempdir().unwrap();
        let path = root.path().join(std::ffi::OsStr::from_bytes(b"\xff"));
        fs::write(&path, b"selected").unwrap();
        fs::write(path.to_string_lossy().as_ref(), b"different").unwrap();
        assert!(item_for_path(&path).is_err());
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
        assert!(!is_http_url("https://@"));
        assert!(!is_http_url("https://["));
        assert!(!is_http_url("http://example.org:invalid/"));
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
        let quote::QuoteRequest::Submit { text, metadata, .. } = TransferModel::agent_quote(&files).unwrap();
        assert_eq!(metadata.app.as_deref(), Some(crate::activation::APP_ID));
        assert_eq!(metadata.file_path.as_deref(), Some("/tmp/a"));
        assert_eq!(text.as_deref(), Some("/tmp/a"));
    }

    #[test]
    fn open_in_files_uses_the_folder_action_for_the_first_received_file() {
        let mut files = record("files", true);
        assert!(TransferModel::received_folder(&files).is_none());
        files.paths = vec!["/downloads/sub/one.txt".into(), "/downloads/two.txt".into()];
        assert_eq!(
            TransferModel::received_folder(&files),
            Some(OpenFolderArgs {
                app: FolderApp::Files,
                path: "/downloads/sub".into(),
                start_for: None,
            })
        );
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
