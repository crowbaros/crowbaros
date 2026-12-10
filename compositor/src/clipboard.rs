//! Bounded, volatile history for the shell alone (ADR 0039), plus global
//! `Super+Q` primary-selection / clipboard capture for quoting into the Agent.

use crate::{
    State,
    json::quote,
    model::clipboard::{QUOTE_IMAGE_BYTES, QUOTE_TEXT_BYTES, QuoteMeta, QuoteReadResult, encode_base64},
};
use fulcrum_wire::protocol::{primary_selection_unstable_v1::zwp_primary_selection_source_v1, wayland::wl_data_source};
use rustix::pipe::{PipeFlags, pipe_with};

pub(crate) const QUOTE_NAMESPACE: &str = "crowbaros-global-quote";
pub(crate) const QUOTE_LANDING_NAMESPACE: &str = "crowbaros-quote-landing";

const TEXT_MIMES: &[&str] = &["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
const PNG_MIME: &str = "image/png";

fn format_quote_fields(
    meta: &QuoteMeta,
    text: Option<&str>,
    image_base64: Option<&str>,
    empty: bool,
    too_large: bool,
) -> String {
    let mut parts = vec![
        format!("\"output\":{}", quote(&meta.output)),
        format!("\"x\":{}", meta.pointer_x),
        format!("\"y\":{}", meta.pointer_y),
    ];
    if let Some(id) = meta.window_id.as_deref() {
        parts.push(format!("\"window_id\":{}", quote(id)));
    }
    if let Some(app_id) = meta.app_id.as_deref()
        && !app_id.is_empty()
    {
        parts.push(format!("\"app_id\":{}", quote(app_id)));
    }
    if let Some(title) = meta.title.as_deref()
        && !title.is_empty()
    {
        parts.push(format!("\"title\":{}", quote(title)));
    }
    if let Some(workspace) = meta.workspace {
        parts.push(format!("\"workspace\":{workspace}"));
    }
    if meta.from_clipboard {
        parts.push("\"from_clipboard\":true".to_string());
    }
    if let Some(text) = text {
        parts.push(format!("\"text\":{}", quote(text)));
    }
    if let Some(b64) = image_base64 {
        parts.push(format!("\"image_mime\":{}", quote(PNG_MIME)));
        parts.push(format!("\"image_base64\":{}", quote(b64)));
    } else if too_large && meta.is_image {
        parts.push(format!("\"image_mime\":{}", quote(PNG_MIME)));
    }
    if empty {
        parts.push("\"empty\":true".to_string());
    }
    if too_large {
        parts.push("\"too_large\":true".to_string());
    }
    parts.join(",")
}

impl State {
    pub(crate) fn clipboard_start(&mut self, owner: u64) {
        self.clipboard.start(&mut self.event_loop, owner);
    }
    pub(crate) fn clipboard_history(&self) -> String {
        self.clipboard.history_reply()
    }
    pub(crate) fn clear_clipboard_history(&mut self) {
        self.clipboard.clear_history(&mut self.event_loop);
    }
    pub(crate) fn cancel_clipboard_capture(&mut self) {
        self.clipboard.cancel_capture(&mut self.event_loop);
    }
    pub(crate) fn clipboard_timeout(&mut self, generation: u64) {
        self.clipboard.timeout(&mut self.event_loop, generation);
    }
    pub(crate) fn capture_clipboard(&mut self) {
        self.cancel_clipboard_capture();
        if self.locked() || !self.clipboard.has_owner() {
            return;
        }
        let Some(source) = self.data.selection_source() else {
            return;
        };
        let Some(mime) = TEXT_MIMES
            .iter()
            .copied()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        else {
            return;
        };
        let (client_id, object) = (source.client, source.object);
        if self.may_hold_descriptor(client_id).is_err() {
            return;
        }
        let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC) else {
            return;
        };
        // Only our end is nonblocking: clients may write with ordinary I/O.
        if rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).is_err() {
            return;
        }
        if !self.clipboard.begin_capture(&mut self.event_loop, read) {
            return;
        }
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                object,
                wl_data_source::Event::Send {
                    mime_type: mime.into(),
                    fd: write,
                },
            );
        }
    }
    pub(crate) fn clipboard_ready(&mut self) {
        let Some(bytes) = self.clipboard.read_capture(&mut self.event_loop) else {
            return;
        };
        if !self.locked()
            && let Ok(text) = String::from_utf8(bytes)
        {
            self.clipboard.remember(text);
            self.control_event("clipboard_changed");
        }
    }

    pub(crate) fn output_for_quote_surface(&self) -> Option<u64> {
        self.clipboard
            .quote_output()
            .filter(|number| self.outputs().iter().any(|o| o.number == *number))
            .or_else(|| self.output_for_new_window())
    }

    /// Global `Super+Q` gesture: routes to the Agent's surface when focused,
    /// otherwise captures the focused window's primary selection or falls back
    /// to clipboard text/PNG and sends a `quote` event to the shell.
    pub(crate) fn quote_selection(&mut self) {
        if self.locked() {
            return;
        }
        self.clipboard.cancel_quote_capture(&mut self.event_loop);
        let target_output = self
            .output_for_new_window()
            .and_then(|number| self.outputs().iter().find(|o| o.number == number));
        let (output, out_number, ox, oy) = match target_output {
            Some(o) => {
                let rect = o.rect();
                (o.name.clone(), Some(o.number), rect.x, rect.y)
            }
            None => (String::new(), None, 0, 0),
        };
        self.clipboard.set_quote_output(out_number);
        let (px, py) = (
            self.pointer_at().0.floor() as i32 - ox,
            self.pointer_at().1.floor() as i32 - oy,
        );

        if self.agent_has_keyboard() {
            let fields = format!("\"in_agent\":true,\"output\":{},\"x\":{px},\"y\":{py}", quote(&output));
            self.control_event_with("quote", &fields);
            return;
        }

        let focused = self.focused_window();
        let focused_client = focused.and_then(|s| self.surface(s)).map(|s| s.client);
        let (window_id, app_id, title, workspace) = if let Some(surface) = focused {
            let id = crate::control::window_id(surface);
            let (app_id, title) = self.xdg_surface(surface).map_or((None, None), |xdg| {
                (Some(xdg.toplevel.app_id.clone()), Some(xdg.toplevel.title.clone()))
            });
            let workspace = self
                .window_stack()
                .iter()
                .find(|w| w.surface == surface)
                .map(|w| crate::agent_workspaces::wire_workspace(w.workspace));
            (Some(id), app_id, title, workspace)
        } else {
            (None, None, None, None)
        };

        let clipboard_source = self.data.selection_source().map(|s| (s.client, s.object));
        let meta = QuoteMeta {
            output,
            pointer_x: px,
            pointer_y: py,
            window_id,
            app_id,
            title,
            workspace,
            from_clipboard: false,
            is_image: false,
            clipboard_source,
            try_image_on_text_fail: false,
        };

        if let Some(client_id) = focused_client
            && let Some((src_client, object, mime)) = self.primary_selection_for_client(client_id)
            && self.may_hold_descriptor(src_client).is_ok()
            && let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC)
            && rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).is_ok()
            && self
                .clipboard
                .begin_quote_capture(&mut self.event_loop, read, QUOTE_TEXT_BYTES, meta.clone(), true)
        {
            if let Some(client) = self.client_mut(src_client) {
                client.send(
                    object,
                    zwp_primary_selection_source_v1::Event::Send {
                        mime_type: mime,
                        fd: write,
                    },
                );
            }
            return;
        }

        self.start_quote_clipboard_capture(meta, false);
    }

    fn start_quote_clipboard_capture(&mut self, mut meta: QuoteMeta, image_only: bool) {
        meta.from_clipboard = true;
        meta.try_image_on_text_fail = false;
        let target = self.data.selection_source().and_then(|source| {
            let expected = meta.clipboard_source?;
            if (source.client, source.object) != expected {
                return None;
            }
            let has_png = source.mime_types.iter().any(|m| m == PNG_MIME);
            if !image_only
                && let Some(mime) = TEXT_MIMES
                    .iter()
                    .copied()
                    .find(|mime| source.mime_types.iter().any(|m| m == mime))
            {
                Some((source.client, source.object, mime, false, QUOTE_TEXT_BYTES, has_png))
            } else if has_png {
                Some((source.client, source.object, PNG_MIME, true, QUOTE_IMAGE_BYTES, false))
            } else {
                None
            }
        });
        let Some((client_id, object, mime, is_image, max_bytes, has_png_fallback)) = target else {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
            return;
        };
        meta.is_image = is_image;
        meta.try_image_on_text_fail = has_png_fallback;
        if self.may_hold_descriptor(client_id).is_err() {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
            return;
        }
        let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC) else {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
            return;
        };
        if rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).is_err() {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
            return;
        }
        if !self
            .clipboard
            .begin_quote_capture(&mut self.event_loop, read, max_bytes, meta.clone(), false)
        {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
            return;
        }
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                object,
                wl_data_source::Event::Send {
                    mime_type: mime.into(),
                    fd: write,
                },
            );
        }
    }

    pub(crate) fn quote_ready(&mut self) {
        if self.locked() {
            self.clipboard.cancel_quote_capture(&mut self.event_loop);
            return;
        }
        match self.clipboard.read_quote_capture(&mut self.event_loop) {
            QuoteReadResult::Pending => {}
            QuoteReadResult::Complete {
                meta,
                bytes,
                fallback_to_clipboard,
            } => {
                if meta.is_image {
                    if !bytes.is_empty() {
                        let b64 = encode_base64(&bytes);
                        let fields = format_quote_fields(&meta, None, Some(&b64), false, false);
                        self.control_event_with("quote", &fields);
                    } else {
                        let fields = format_quote_fields(&meta, None, None, true, false);
                        self.control_event_with("quote", &fields);
                    }
                } else if let Ok(text) = String::from_utf8(bytes)
                    && !text.trim().is_empty()
                {
                    let fields = format_quote_fields(&meta, Some(&text), None, false, false);
                    self.control_event_with("quote", &fields);
                } else if fallback_to_clipboard {
                    self.start_quote_clipboard_capture(meta, false);
                } else if meta.try_image_on_text_fail {
                    self.start_quote_clipboard_capture(meta, true);
                } else {
                    let fields = format_quote_fields(&meta, None, None, true, false);
                    self.control_event_with("quote", &fields);
                }
            }
            QuoteReadResult::TooLarge { meta } => {
                let fields = format_quote_fields(&meta, None, None, false, true);
                self.control_event_with("quote", &fields);
            }
            QuoteReadResult::Failed {
                meta,
                fallback_to_clipboard,
            } => {
                if fallback_to_clipboard {
                    self.start_quote_clipboard_capture(meta, false);
                } else if meta.try_image_on_text_fail {
                    self.start_quote_clipboard_capture(meta, true);
                } else {
                    let fields = format_quote_fields(&meta, None, None, true, false);
                    self.control_event_with("quote", &fields);
                }
            }
        }
    }

    pub(crate) fn quote_timeout(&mut self, generation: u64) {
        let Some((meta, fallback_to_clipboard)) = self.clipboard.quote_timeout(&mut self.event_loop, generation) else {
            return;
        };
        if self.locked() {
            return;
        }
        if fallback_to_clipboard {
            self.start_quote_clipboard_capture(meta, false);
        } else if meta.try_image_on_text_fail {
            self.start_quote_clipboard_capture(meta, true);
        } else {
            let fields = format_quote_fields(&meta, None, None, true, false);
            self.control_event_with("quote", &fields);
        }
    }
}
