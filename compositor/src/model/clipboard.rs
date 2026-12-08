use std::{collections::VecDeque, os::fd::OwnedFd};

use crate::{event_loop::TimerId, json::quote};

pub(crate) const ITEM_BYTES: usize = 8 * 1024;

pub(crate) const TOTAL_BYTES: usize = 64 * 1024;

pub(crate) const ITEMS: usize = 50;

#[derive(Default)]
pub(crate) struct History {
    pub(crate) items: VecDeque<String>,
    pub(crate) bytes: usize,
}

impl History {
    pub(crate) fn push(&mut self, text: String) {
        if text.is_empty() || text.len() > ITEM_BYTES || self.items.front() == Some(&text) {
            return;
        }
        self.bytes += text.len();
        self.items.push_front(text);
        while self.items.len() > ITEMS || self.bytes > TOTAL_BYTES {
            let Some(oldest) = self.items.pop_back() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }
    pub(crate) fn reply(&self) -> String {
        let items = self.items.iter().map(|text| quote(text)).collect::<Vec<_>>().join(",");
        format!("{{\"reply\":\"clipboard_history\",\"items\":[{items}]}}")
    }
}

pub(crate) struct Capture {
    pub(crate) generation: u64,
    pub(crate) fd: OwnedFd,
    pub(crate) timer: TimerId,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Clipboard {
    pub owner: Option<u64>,
    pub(crate) generation: u64,
    pub(crate) history: History,
    pub(crate) capture: Option<Capture>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_deduplicates_only_consecutive_items_and_keeps_newest_first() {
        let mut history = History::default();
        for s in ["one", "one", "two", "one", ""] {
            history.push(s.into());
        }
        assert_eq!(history.items, ["one", "two", "one"]);
    }
    #[test]
    fn history_caps_count_and_bytes_and_does_not_truncate_large_text() {
        let mut history = History::default();
        for i in 0..100 {
            history.push(i.to_string());
        }
        assert_eq!(history.items.len(), ITEMS);
        assert_eq!(history.items.back().unwrap(), "50");
        history.push("x".repeat(ITEM_BYTES + 1));
        assert_eq!(history.items.front().unwrap(), "99");
        for i in 0..20 {
            history.push(format!("{i:02}{}", "x".repeat(ITEM_BYTES - 2)));
        }
        assert_eq!(history.bytes, TOTAL_BYTES);
        assert_eq!(history.items.len(), 8);
        history.clear();
        assert_eq!(history.bytes, 0);
        assert!(history.items.is_empty());
    }
}
