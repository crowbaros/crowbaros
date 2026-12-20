// SPDX-License-Identifier: MIT

use super::LauncherClient;
use crate::channel::Sender;
use crowbar_protocol::launcher::{LauncherUsage, usage_token};
use std::{
    sync::mpsc::{SyncSender, sync_channel},
    time::SystemTime,
};

const QUEUE: usize = 32;

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug)]
pub(crate) struct Choice {
    id: String,
    token: Option<String>,
    time: u64,
}

impl Choice {
    pub(crate) fn new(id: &str, query: &str) -> Self {
        Self {
            id: id.to_owned(),
            token: usage_token(query),
            time: now(),
        }
    }

    fn apply(&self, usage: &mut LauncherUsage) -> bool {
        usage.record(&self.id, self.token.as_deref(), self.time).is_ok()
    }
}

#[derive(Default)]
pub(crate) struct History {
    pub(crate) usage: LauncherUsage,
    writer: Option<SyncSender<Choice>>,
    loading: bool,
}

impl History {
    pub(crate) fn start(client: LauncherClient, loaded: Sender<LauncherUsage>) -> Self {
        if !client.is_configured() {
            return Self::default();
        }
        let (writer, choices) = sync_channel::<Choice>(QUEUE);
        std::thread::spawn(move || {
            let saved = client.launcher_usage().unwrap_or_else(|_| {
                log::warn!("SHELL could not load launcher history");
                LauncherUsage::default()
            });
            let _ = loaded.send(saved);
            for choice in choices {
                if client.record_launcher_use(choice.id, choice.token).is_err() {
                    log::warn!("SHELL could not save launcher history");
                }
            }
        });
        Self {
            writer: Some(writer),
            loading: true,
            ..Self::default()
        }
    }

    pub(crate) fn record(&mut self, choice: Choice) {
        if !choice.apply(&mut self.usage) {
            return;
        }
        if let Some(writer) = &self.writer {
            let _ = writer.try_send(choice);
        }
    }

    pub(crate) fn restore(&mut self, saved: LauncherUsage) {
        if std::mem::take(&mut self.loading) {
            self.usage.include_older(saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_write_queue_preserves_the_session_and_older_choices_on_restore() {
        let mut saved = LauncherUsage::default();
        saved.record("earlier", None, 100).unwrap();
        saved.record("repeat", Some("term"), 100).unwrap();
        let (writer, _choices) = sync_channel(QUEUE);
        let mut history = History {
            writer: Some(writer),
            loading: true,
            ..Default::default()
        };
        for _ in 0..=QUEUE {
            history.record(Choice {
                id: "repeat".into(),
                token: Some("term".into()),
                time: 100,
            });
        }
        history.restore(saved);
        let entries = history.usage.entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].id, "repeat");
        assert_eq!(entries[1].query.as_deref(), Some("term"));
        assert_eq!(entries[2].id, "earlier");
        for entry in &entries[..2] {
            assert_eq!(entry.weight(100).to_bits(), ((QUEUE + 2) as f64).to_bits());
        }
    }

    #[test]
    fn a_late_read_does_not_erase_a_choice_or_duplicate_it_when_replayed() {
        let mut saved = LauncherUsage::default();
        saved.record("one", None, 100).unwrap();
        let mut history = History {
            loading: true,
            ..Default::default()
        };
        history.record(Choice {
            id: "two".into(),
            token: Some("abc".into()),
            time: 101,
        });
        history.restore(saved.clone());
        history.restore(saved);
        let entries = history.usage.entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].id, "two");
        assert_eq!(entries[0].weight(101).to_bits(), 1_f64.to_bits());
        assert_eq!(entries[2].id, "one");
    }
}
