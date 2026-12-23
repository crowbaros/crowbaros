use super::{ErrorCode, Log, RequestOutcome, Service, ThreadEnd, error_outcome};
use crate::service::closing::{End, Ends, NOT_ANSWERING};
use crate::service::wire::{Effects, ThreadChange, refusal_about, thread_updated, without_request};
use std::time::Instant;

impl Service {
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
            for closing in self.closings_mut().take(&[thread.to_owned()]) {
                self.show_as_it_was(&closing);
            }
            RequestOutcome {
                reply: Some(kept.into()),
                ..RequestOutcome::default()
            }
        } else if closing.revision() == revision {
            let shown = closing.window_ids();
            if !self.looks_for_windows() {
                let refused = error_outcome(ErrorCode::Refused, NOT_ANSWERING);
                return RequestOutcome {
                    reply: refused.reply.map(|reply| refusal_about(reply, thread)),
                    ..refused
                };
            }
            self.end_waiting(thread, Ends::Losing(shown), log)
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
            self.closings_mut().look_again_later();
        }
        let (changed, ready) = self.note_closings(now);
        effects.broadcasts.extend(
            changed
                .iter()
                .map(|thread| thread_updated(thread, ThreadChange::default())),
        );
        for thread in ready {
            let asked = self.closings().of(&thread).map(|closing| closing.peer);
            let outcome = self.end_waiting(&thread, Ends::ByItself, log);
            effects.push_outcome(asked, outcome);
        }
        effects
    }

    fn end_waiting(&mut self, thread: &str, how: Ends, log: &mut Log) -> RequestOutcome {
        self.closings_mut().begin_end(thread, how);
        let Some((peer, end)) = self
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
            End::Delete(thread) => self.end_thread_after_wait(peer, &thread, ThreadEnd::Delete, log),
            End::Project {
                project,
                revision,
                request,
            } => self.archive_project(peer, &project, &revision, request, log),
        };
        for closing in self.closings_mut().take_ended() {
            self.show_as_it_was(&closing);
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
