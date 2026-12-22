use std::{
    collections::VecDeque,
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

use rustix::io::Errno;

use crate::{
    event_loop::{EventLoop, TimerId, TimerKey, Token},
    json::quote,
};

pub(crate) const QUOTE_NAMESPACE: &str = "crowbaros-global-quote";
pub(crate) const QUOTE_LANDING_NAMESPACE: &str = "crowbaros-quote-landing";

pub(crate) const ITEM_BYTES: usize = 8 * 1024;

pub(crate) const TOTAL_BYTES: usize = 64 * 1024;

pub(crate) const ITEMS: usize = 50;

pub(crate) const QUOTE_TEXT_BYTES: usize = 64 * 1024;

pub(crate) const QUOTE_IMAGE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct History {
    items: VecDeque<String>,
    bytes: usize,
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

struct Capture {
    generation: u64,
    fd: OwnedFd,
    timer: TimerId,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct QuoteMeta {
    pub(crate) output: String,
    pub(crate) pointer_x: i32,
    pub(crate) pointer_y: i32,
    pub(crate) window_id: Option<String>,
    pub(crate) app_id: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) workspace: Option<u32>,
    pub(crate) from_clipboard: bool,
    pub(crate) is_image: bool,
    pub(crate) clipboard_source: Option<(crate::model::ids::ClientId, u32)>,
    pub(crate) try_image_on_text_fail: bool,
}

pub(crate) enum QuoteReadResult {
    Pending,
    Complete {
        meta: QuoteMeta,
        bytes: Vec<u8>,
        fallback_to_clipboard: bool,
    },
    TooLarge {
        meta: QuoteMeta,
    },
    Failed {
        meta: QuoteMeta,
        fallback_to_clipboard: bool,
    },
}

struct QuoteCapture {
    generation: u64,
    fd: OwnedFd,
    timer: TimerId,
    bytes: Vec<u8>,
    max_bytes: usize,
    meta: QuoteMeta,
    fallback_to_clipboard: bool,
}

#[derive(Default)]
pub(crate) struct Clipboard {
    owner: Option<u64>,
    generation: u64,
    quote_generation: u64,
    history: History,
    capture: Option<Capture>,
    quote_capture: Option<QuoteCapture>,
    quote_output: Option<u64>,
}

impl Clipboard {
    /// The control connection `owner` keeps the history from now. What
    /// another kept is forgotten.
    pub(crate) fn start(&mut self, event_loop: &mut EventLoop, owner: u64) {
        if self.owner != Some(owner) {
            self.clear_history(event_loop);
            self.owner = Some(owner);
        }
    }

    /// Whether a control connection keeps the history.
    pub(crate) fn has_owner(&self) -> bool {
        self.owner.is_some()
    }

    /// The control connection `id` is gone: if it kept the history, the
    /// history is forgotten and nobody keeps it.
    pub(crate) fn owner_gone(&mut self, event_loop: &mut EventLoop, id: u64) {
        if self.owner == Some(id) {
            self.clear_history(event_loop);
            self.cancel_quote_capture(event_loop);
            self.owner = None;
        }
    }

    pub(crate) fn history_reply(&self) -> String {
        self.history.reply()
    }

    pub(crate) fn remember(&mut self, text: String) {
        self.history.push(text);
    }

    pub(crate) fn clear_history(&mut self, event_loop: &mut EventLoop) {
        self.cancel_capture(event_loop);
        self.cancel_quote_capture(event_loop);
        self.quote_output = None;
        self.history.clear();
    }

    pub(crate) fn set_quote_output(&mut self, output: Option<u64>) {
        self.quote_output = output;
    }

    pub(crate) fn quote_output(&self) -> Option<u64> {
        self.quote_output
    }

    pub(crate) fn cancel_capture(&mut self, event_loop: &mut EventLoop) {
        if let Some(capture) = self.capture.take() {
            event_loop.remove(capture.fd.as_fd());
            event_loop.cancel_timer(capture.timer);
        }
    }

    /// The capture numbered `generation` took too long: it is given up,
    /// unless a later one has replaced it.
    pub(crate) fn timeout(&mut self, event_loop: &mut EventLoop, generation: u64) {
        if self.capture.as_ref().is_some_and(|c| c.generation == generation) {
            self.cancel_capture(event_loop);
        }
    }

    /// Starts reading the selection from `read`, for two seconds at most.
    /// False if the descriptor could not be watched.
    pub(crate) fn begin_capture(&mut self, event_loop: &mut EventLoop, read: OwnedFd) -> bool {
        if event_loop.add(read.as_fd(), Token::Clipboard, false).is_err() {
            return false;
        }
        self.generation += 1;
        let generation = self.generation;
        let timer = event_loop.set_timer(Instant::now() + Duration::from_secs(2), TimerKey::Clipboard(generation));
        self.capture = Some(Capture {
            generation,
            fd: read,
            timer,
            bytes: Vec::new(),
        });
        true
    }

    /// Reads what the selection's owner has written. Returns the whole of
    /// it once the owner has closed its end; the capture is over then. One
    /// that is too long, or cannot be read, is given up.
    pub(crate) fn read_capture(&mut self, event_loop: &mut EventLoop) -> Option<Vec<u8>> {
        let capture = self.capture.as_mut()?;
        let mut buffer = [0u8; 4096];
        loop {
            match rustix::io::read(&capture.fd, &mut buffer) {
                Ok(0) => {
                    let bytes = std::mem::take(&mut capture.bytes);
                    self.cancel_capture(event_loop);
                    return Some(bytes);
                }
                Ok(n) if capture.bytes.len() + n <= ITEM_BYTES => capture.bytes.extend_from_slice(&buffer[..n]),
                Err(Errno::AGAIN) => return None,
                Err(Errno::INTR) => {}
                _ => {
                    self.cancel_capture(event_loop);
                    return None;
                }
            }
        }
    }

    pub(crate) fn cancel_quote_capture(&mut self, event_loop: &mut EventLoop) {
        if let Some(capture) = self.quote_capture.take() {
            event_loop.remove(capture.fd.as_fd());
            event_loop.cancel_timer(capture.timer);
        }
    }

    pub(crate) fn begin_quote_capture(
        &mut self,
        event_loop: &mut EventLoop,
        read: OwnedFd,
        max_bytes: usize,
        meta: QuoteMeta,
        fallback_to_clipboard: bool,
    ) -> bool {
        self.cancel_quote_capture(event_loop);
        if event_loop.add(read.as_fd(), Token::Quote, false).is_err() {
            return false;
        }
        self.quote_generation += 1;
        let generation = self.quote_generation;
        let timer = event_loop.set_timer(Instant::now() + Duration::from_secs(2), TimerKey::Quote(generation));
        self.quote_capture = Some(QuoteCapture {
            generation,
            fd: read,
            timer,
            bytes: Vec::new(),
            max_bytes,
            meta,
            fallback_to_clipboard,
        });
        true
    }

    pub(crate) fn quote_timeout(&mut self, event_loop: &mut EventLoop, generation: u64) -> Option<(QuoteMeta, bool)> {
        if !self.quote_capture.as_ref().is_some_and(|c| c.generation == generation) {
            return None;
        }
        let capture = self.quote_capture.take()?;
        event_loop.remove(capture.fd.as_fd());
        event_loop.cancel_timer(capture.timer);
        Some((capture.meta, capture.fallback_to_clipboard))
    }

    pub(crate) fn read_quote_capture(&mut self, event_loop: &mut EventLoop) -> QuoteReadResult {
        let Some(capture) = self.quote_capture.as_mut() else {
            return QuoteReadResult::Pending;
        };
        let mut buffer = [0u8; 8192];
        loop {
            match rustix::io::read(&capture.fd, &mut buffer) {
                Ok(0) => {
                    let Some(done) = self.quote_capture.take() else {
                        return QuoteReadResult::Pending;
                    };
                    event_loop.remove(done.fd.as_fd());
                    event_loop.cancel_timer(done.timer);
                    return QuoteReadResult::Complete {
                        meta: done.meta,
                        bytes: done.bytes,
                        fallback_to_clipboard: done.fallback_to_clipboard,
                    };
                }
                Ok(n) if capture.bytes.len() + n <= capture.max_bytes => {
                    capture.bytes.extend_from_slice(&buffer[..n]);
                }
                Ok(_) => {
                    let Some(done) = self.quote_capture.take() else {
                        return QuoteReadResult::Pending;
                    };
                    event_loop.remove(done.fd.as_fd());
                    event_loop.cancel_timer(done.timer);
                    return QuoteReadResult::TooLarge { meta: done.meta };
                }
                Err(Errno::AGAIN) => return QuoteReadResult::Pending,
                Err(Errno::INTR) => {}
                Err(_) => {
                    let Some(done) = self.quote_capture.take() else {
                        return QuoteReadResult::Pending;
                    };
                    event_loop.remove(done.fd.as_fd());
                    event_loop.cancel_timer(done.timer);
                    return QuoteReadResult::Failed {
                        meta: done.meta,
                        fallback_to_clipboard: done.fallback_to_clipboard,
                    };
                }
            }
        }
    }
}

pub(crate) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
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
