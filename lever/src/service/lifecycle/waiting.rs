use super::{ErrorCode, Log, RequestOutcome, Service, ThreadEnd, error_outcome};
use crate::service::closing::{End, OpenWindows};
use crate::service::wire::{Effects, ThreadChange, refusal_about, thread_updated};

impl Service {
    pub(in crate::service) fn answer_closing(
        &mut self,
        peer: u64,
        thread: &str,
        end: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(closing) = self.closings_mut().take(&[thread.to_owned()]).pop() else {
            let refused = error_outcome(ErrorCode::Refused, "This thread no longer waits for a window to close.");
            return RequestOutcome {
                reply: refused.reply.map(|reply| refusal_about(reply, thread)),
                ..refused
            };
        };
        if end {
            let (_, wish) = self.finish_closing(closing);
            return self.end_now(peer, wish, OpenWindows::EndNow, log);
        }
        RequestOutcome {
            reply: Some(self.keep_closing(closing, Some(peer)).into()),
            ..RequestOutcome::default()
        }
    }

    pub(in crate::service) fn advance_closings(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if !self.closings().any() {
            return effects;
        }
        let (changed, ready) = self.note_closings();
        effects.broadcasts.extend(
            changed
                .iter()
                .map(|thread| thread_updated(thread, ThreadChange::default())),
        );
        for closing in ready {
            let (peer, wish) = self.finish_closing(closing);
            let outcome = self.end_now(peer, wish, OpenWindows::AskFirst, log);
            effects.push_outcome(Some(peer), outcome);
        }
        effects
    }

    fn end_now(&mut self, peer: u64, end: End, windows: OpenWindows, log: &mut Log) -> RequestOutcome {
        let (thread, how) = match end {
            End::Archive(thread) => (thread, ThreadEnd::Archive { archived: None }),
            End::Delete(thread) => (thread, ThreadEnd::Delete),
            End::Project {
                project,
                revision,
                request,
            } => return self.archive_project(peer, &project, &revision, request, windows, log),
        };
        let outcome = self.handle_lifecycle(peer, &thread, how, windows, log);
        RequestOutcome {
            reply: outcome.reply.map(|reply| refusal_about(reply, &thread)),
            ..outcome
        }
    }
}
