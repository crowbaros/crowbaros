use std::os::fd::OwnedFd;

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_ops_v1},
    primary_selection_unstable_v1::zwp_primary_selection_source_v1,
    wayland::wl_data_source,
};
use rustix::pipe::{PipeFlags, pipe_with};

use super::{MAX_SHARE_TOKEN_BYTES, PNG_MIME, TEXT_MIMES};
use crate::{State, client::ClientId};

impl State {
    pub(super) fn send_clipboard_refused(&mut self, client_id: ClientId, object_id: u32, reason: u32, message: &str) {
        if let Some(client) = self.clients.get_mut(&client_id)
            && client.objects.contains_key(&object_id)
        {
            client.send(
                object_id,
                crowbar_agent_clipboard_read_v1::Event::Refused {
                    reason,
                    message: message.to_string(),
                },
            );
        }
    }

    fn resolve_clipboard_target(
        &self,
        source_id: Option<crate::data_device::SourceId>,
    ) -> Option<(ClientId, u32, String)> {
        let source = source_id.and_then(|id| self.data.sources.get(&id))?;
        let client = self.clients.get(&source.client)?;
        if client.doomed {
            return None;
        }
        let mime = if let Some(text_mime) = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        {
            text_mime.to_string()
        } else if source.mime_types.iter().any(|m| m == PNG_MIME) {
            PNG_MIME.to_string()
        } else {
            return None;
        };
        Some((source.client, source.object, mime))
    }

    fn resolve_primary_selection_target(
        &self,
        primary_id: Option<crate::primary_selection::PrimarySourceId>,
    ) -> Option<(ClientId, u32, String)> {
        let source = primary_id.and_then(|id| self.primary.sources.get(&id))?;
        let client = self.clients.get(&source.client)?;
        if client.doomed {
            return None;
        }
        let mime = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))?;
        Some((source.client, source.object, mime.to_string()))
    }

    pub(super) fn handle_wayland_read_clipboard(
        &mut self,
        client_id: ClientId,
        read_obj: u32,
        thread: Option<String>,
        kind: u32,
        source: u32,
        token: Option<String>,
    ) {
        use crowbar_agent_clipboard_read_v1::{Event as ReadEvent, reason};
        use crowbar_agent_ops_v1::{clipboard_kind, clipboard_source};

        let Some(thread) = thread else {
            self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, "thread socket is closed");
            return;
        };
        let want_clip = match kind {
            clipboard_kind::CLIPBOARD => (true, false),
            clipboard_kind::PRIMARY_SELECTION => (false, true),
            clipboard_kind::CLIPBOARD_AND_SELECTION => (true, true),
            _ => {
                self.send_clipboard_refused(client_id, read_obj, reason::INVALID_REQUEST, "invalid clipboard kind");
                return;
            }
        };
        let is_person = match source {
            clipboard_source::PERSON => true,
            clipboard_source::AGENT => false,
            _ => {
                self.send_clipboard_refused(
                    client_id,
                    read_obj,
                    reason::INVALID_REQUEST,
                    "source must be person (0) or agent (1)",
                );
                return;
            }
        };
        if let Some(ref tok) = token
            && (tok.is_empty() || tok.len() > MAX_SHARE_TOKEN_BYTES)
        {
            self.send_clipboard_refused(
                client_id,
                read_obj,
                reason::INVALID_REQUEST,
                "token must be a non-empty string",
            );
            return;
        }
        if self.locked() {
            self.send_clipboard_refused(client_id, read_obj, reason::LOCKED, "the desktop is locked");
            return;
        }
        if is_person
            && !self
                .shares
                .is_authorized_clipboard(self.shares.agent_session, &thread, token.as_deref())
        {
            let msg = if want_clip.0 {
                "clipboard is not shared with this thread"
            } else {
                "primary selection is not shared with this thread"
            };
            self.send_clipboard_refused(client_id, read_obj, reason::NOT_SHARED, msg);
            return;
        }

        let clip_source_id = if is_person {
            self.data.selection
        } else {
            self.agent_input.threads.get(&thread).and_then(|t| t.clipboard)
        };
        let prim_source_id = if is_person {
            self.primary.selection
        } else {
            self.agent_input.threads.get(&thread).and_then(|t| t.primary)
        };

        let clip_target = if want_clip.0 {
            self.resolve_clipboard_target(clip_source_id)
        } else {
            None
        };
        let sel_target = if want_clip.1 {
            self.resolve_primary_selection_target(prim_source_id)
        } else {
            None
        };

        // Budget both pipes (2 fds each) before creating either so a dual read cannot partially fire.
        let needed_fds = (usize::from(clip_target.is_some()) + usize::from(sel_target.is_some())) * 2;
        if needed_fds > 0 {
            if let Err(over) = self.may_hold_descriptors(client_id, needed_fds) {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
            if let Some((src_client, _, _)) = &clip_target
                && let Err(over) = self.may_hold_descriptors(*src_client, needed_fds)
            {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
            if let Some((src_client, _, _)) = &sel_target
                && let Err(over) = self.may_hold_descriptors(*src_client, needed_fds)
            {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
        }

        let clip_pipe: Option<(ClientId, u32, String, OwnedFd, OwnedFd)> = match clip_target {
            Some((src_client, src_obj, mime)) => match pipe_with(PipeFlags::CLOEXEC) {
                Ok((read_fd, write_fd)) => Some((src_client, src_obj, mime, read_fd, write_fd)),
                Err(err) => {
                    self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &err.to_string());
                    return;
                }
            },
            None => None,
        };
        let sel_pipe: Option<(ClientId, u32, String, OwnedFd, OwnedFd)> = match sel_target {
            Some((src_client, src_obj, mime)) => match pipe_with(PipeFlags::CLOEXEC) {
                Ok((read_fd, write_fd)) => Some((src_client, src_obj, mime, read_fd, write_fd)),
                Err(err) => {
                    drop(clip_pipe);
                    self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &err.to_string());
                    return;
                }
            },
            None => None,
        };

        let clip_read = clip_pipe.map(|(src_client, src_obj, mime, read_fd, write_fd)| {
            if let Some(client) = self.clients.get_mut(&src_client) {
                client.send(
                    src_obj,
                    wl_data_source::Event::Send {
                        mime_type: mime.clone(),
                        fd: write_fd,
                    },
                );
            }
            (mime, read_fd)
        });
        let sel_read = sel_pipe.map(|(src_client, src_obj, mime, read_fd, write_fd)| {
            if let Some(client) = self.clients.get_mut(&src_client) {
                client.send(
                    src_obj,
                    zwp_primary_selection_source_v1::Event::Send {
                        mime_type: mime.clone(),
                        fd: write_fd,
                    },
                );
            }
            (mime, read_fd)
        });

        if is_person {
            let session_id = self.shares.agent_session;
            self.shares.authorize_clipboard(session_id, &thread, token.as_deref());
            if clip_read.is_some() {
                self.emit_share_take(&thread, "clipboard", None);
            }
            if sel_read.is_some() {
                self.emit_share_take(&thread, "selection", None);
            }
        }

        if let Some(client) = self.clients.get_mut(&client_id)
            && client.objects.contains_key(&read_obj)
        {
            if want_clip.0 {
                match clip_read {
                    Some((mime_type, fd)) => client.send(read_obj, ReadEvent::Clipboard { mime_type, fd }),
                    None => client.send(read_obj, ReadEvent::ClipboardEmpty),
                }
            }
            if want_clip.1 {
                match sel_read {
                    Some((mime_type, fd)) => client.send(read_obj, ReadEvent::Selection { mime_type, fd }),
                    None => client.send(read_obj, ReadEvent::SelectionEmpty),
                }
            }
            client.send(read_obj, ReadEvent::Done);
        }
    }
}
