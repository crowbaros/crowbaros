use super::{ErrorCode, Event, Log, RequestOutcome, Service, ThreadEnd, error_outcome};
use crate::service::closing::End;
use crate::service::wire::{
    Effects, PeerReply, ReplyFrame, ThreadChange, error_outcome_for_request, refusal_about, thread_updated,
    without_request,
};
use crowbar_protocol::lever::Reply;
use std::collections::BTreeSet;
use std::time::Instant;

const NOT_ANSWERING: &str =
    "The desktop is not answering, so Lever couldn’t check for open windows. Try again in a moment.";

impl Service {
    fn looks_for_windows(&mut self) -> bool {
        self.fetch_fulcrum_snapshot().is_some() || self.fulcrum.is_gone()
    }

    pub(super) fn check_departure_windows(&mut self, thread: &str) -> Result<(), crate::project::ProjectError> {
        if !self.looks_for_windows() {
            return Err(crate::project::ProjectError::Refused(NOT_ANSWERING));
        }
        let windows = self.fulcrum.windows_of(&[thread.to_owned()]);
        if windows.is_none_or(|open| !open.waited.is_empty()) {
            return Err(crate::project::ProjectError::Refused(
                "Close this thread’s windows before moving it.",
            ));
        }
        Ok(())
    }

    pub(super) fn wait_for_windows(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        log: &mut Log,
    ) -> Option<RequestOutcome> {
        let first = threads.first().cloned();
        let waits = first.as_ref().and_then(|thread| self.closings().of(thread));
        let looked = waits.is_some_and(|closing| closing.ends.is_some());
        let sure = looked || self.looks_for_windows();
        let found = self.fulcrum.windows_of(&threads);
        let Some(open) = found.filter(|open| sure || !open.waited.is_empty()) else {
            return Some(match end {
                End::Project { request: Some(key), .. } => {
                    error_outcome_for_request(ErrorCode::Refused, NOT_ANSWERING, &key)
                }
                _ => error_outcome(ErrorCode::Refused, NOT_ANSWERING),
            });
        };
        let begun = self.fulcrum.begin_closing(peer, end, threads, open, sure);
        for (peer, reply) in begun.kept {
            self.tell(peer, reply);
        }
        self.show_again(begun.changed);
        let waits = begun.waits?;
        if let Reply::Closing { closing, .. } = &waits {
            let (first, count, asked) = (first.unwrap_or_default(), closing.count, closing.asked);
            let said = format!("the end of {first} waits for {count} window(s), asked={asked}");
            let _ = log.write(Event::Harness, &said);
        }
        Some(RequestOutcome {
            reply: Some(waits.into()),
            ..RequestOutcome::default()
        })
    }

    pub(in crate::service) fn keep_thread(&mut self, thread: &str) {
        for closing in self.fulcrum.closings_mut().take(&[thread.to_owned()]) {
            self.tell(closing.peer, closing.kept());
            self.show_again(closing.told.into_keys());
        }
    }

    fn show_again(&mut self, threads: impl IntoIterator<Item = String>) {
        let rows = threads.into_iter();
        self.defer_broadcasts(rows.map(|thread| thread_updated(&thread, ThreadChange::default())));
    }

    fn tell(&mut self, peer_id: u64, message: impl Into<ReplyFrame>) {
        self.reply_later(PeerReply {
            peer_id,
            message: message.into(),
            subscribe: None,
        });
    }

    pub(in crate::service) fn answer_closing(
        &mut self,
        peer: u64,
        thread: &str,
        revision: &str,
        end: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(closing) = self.closings().of(thread) else {
            let refused = error_outcome(ErrorCode::Refused, "This thread no longer waits for a window to close.");
            return RequestOutcome {
                reply: refused.reply.map(|reply| refusal_about(reply, thread)),
                ..refused
            };
        };
        let asked = closing.peer;
        let outcome = if !end {
            let kept = closing.kept();
            for closing in self.fulcrum.closings_mut().take(&[thread.to_owned()]) {
                self.show_again(closing.told.into_keys());
            }
            RequestOutcome {
                reply: Some(kept.into()),
                ..RequestOutcome::default()
            }
        } else if closing.shows(revision) {
            let shown = closing.window_ids();
            if !self.looks_for_windows() {
                let refused = error_outcome(ErrorCode::Refused, NOT_ANSWERING);
                return RequestOutcome {
                    reply: refused.reply.map(|reply| refusal_about(reply, thread)),
                    ..refused
                };
            }
            self.end_waiting(thread, shown, log)
        } else {
            return RequestOutcome {
                reply: Some(without_request(closing.waits().into())),
                ..RequestOutcome::default()
            };
        };
        if asked == peer {
            return outcome;
        }
        if let Some(reply) = &outcome.reply {
            self.tell(asked, reply.clone());
        } else {
            self.turns.tell_of_delete(thread, peer);
        }
        RequestOutcome {
            reply: outcome.reply.map(|reply| refusal_about(without_request(reply), thread)),
            ..outcome
        }
    }

    pub(in crate::service) fn advance_closings(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if !self.closings().any() {
            return effects;
        }
        let now = Instant::now();
        if self.closings().ready(now) && !self.looks_for_windows() {
            self.fulcrum.closings_mut().look_again_later(Instant::now());
        }
        let (changed, ready) = self.fulcrum.note_closings(now);
        effects.broadcasts.extend(
            changed
                .iter()
                .map(|thread| thread_updated(thread, ThreadChange::default())),
        );
        for thread in ready {
            let asked = self.closings().of(&thread).map(|closing| closing.peer);
            let outcome = self.end_waiting(&thread, BTreeSet::new(), log);
            effects.push_outcome(asked, outcome);
        }
        effects
    }

    fn end_waiting(&mut self, thread: &str, losing: BTreeSet<String>, log: &mut Log) -> RequestOutcome {
        self.fulcrum.closings_mut().begin_end(thread, losing);
        let Some((peer, end)) = self
            .fulcrum
            .closings()
            .of(thread)
            .map(|closing| (closing.peer, closing.end.clone()))
        else {
            return RequestOutcome::default();
        };
        let outcome = match end {
            End::Archive(thread) => {
                self.end_thread_after_wait(peer, &thread, ThreadEnd::Archive { archived: None }, log)
            }
            End::Delete(thread) => {
                self.end_thread_after_wait(peer, &thread, ThreadEnd::Delete { reviewed_archive: true }, log)
            }
            End::Project {
                project,
                revision,
                request,
            } => self.archive_project(peer, &project, &revision, request, log),
        };
        for closing in self.fulcrum.closings_mut().take_ended() {
            self.show_again(closing.told.into_keys());
        }
        outcome
    }

    fn end_thread_after_wait(&mut self, peer: u64, thread: &str, how: ThreadEnd, log: &mut Log) -> RequestOutcome {
        let outcome = self.handle_lifecycle(peer, thread, how, log);
        RequestOutcome {
            reply: outcome.reply.map(|reply| refusal_about(reply, thread)),
            ..outcome
        }
    }
}
