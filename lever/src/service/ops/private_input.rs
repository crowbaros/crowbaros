use super::{
    Broadcast, CheckedStarts, ErrorCode, Log, ReplyFrame, SendOrigin, SendRequest, Service, StartFolder, TurnOrigin,
    instance_unavailable,
};
use crate::harness::PromptAttachments;
use crate::service::secrets::{Origin, PendingInput};
use crate::service::thread_access;

impl Service {
    fn same_input_goal(&self, thread: &str, source: u64, turn: u64) -> bool {
        source == turn
            || matches!(
                (self.recorded().integration_turn(thread, source), self.recorded().integration_turn(thread, turn)),
                (Ok(first), Ok(second)) if first == second
            )
    }

    pub(in crate::service) fn private_input_prompt(
        &mut self,
        thread: &str,
        turn: u64,
        request: &str,
    ) -> Option<String> {
        let (origin, recipient, context) = self.secret_files().take_input(request)?;
        (origin.thread == thread
            && self.private_recipient_matches(&origin, &recipient)
            && self.same_input_goal(thread, origin.turn, turn)
            && thread_access::writable_turn(self, thread, turn).is_some())
        .then_some(context)
    }

    fn steer_private_input(&mut self, input: &PendingInput) {
        let thread = &input.origin.thread;
        let Some((turn, session)) = self.steerable_prompt(thread) else {
            return;
        };
        if !self.same_input_goal(thread, input.origin.turn, turn)
            || thread_access::writable_turn(self, thread, turn).is_none()
            || self
                .thread_harness(thread)
                .is_none_or(crate::harness::Harness::has_pending_events)
        {
            return;
        }
        let steer = self.next_notice_number();
        if let Some(context) = self.secret_files().steer_input(&input.request, steer)
            && let Some(harness) = self.thread_harness_mut(thread)
        {
            let empty = PromptAttachments {
                images: &[],
                documents: &[],
            };
            harness.steer(thread, steer, &session, None, empty, &context);
        }
    }

    pub(in crate::service) fn uncertain_input(&mut self, origin: &Origin, log: &mut Log) -> Vec<Broadcast> {
        self.record().note(
            &origin.thread,
            origin.turn,
            "{}",
            "Lever couldn’t confirm that the Agent received the private input.",
            true,
            log,
        )
    }

    fn undelivered_input(&mut self, input: &PendingInput, log: &mut Log) -> Vec<Broadcast> {
        self.secret_files().take_input(&input.request);
        self.record().note(
            &input.origin.thread,
            input.origin.turn,
            "{}",
            "Lever couldn’t deliver the private input. Check the thread’s access and Model before trying again.",
            true,
            log,
        )
    }

    pub(super) fn deliver_private_inputs(&mut self, checked: &CheckedStarts, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        for input in self.secret_files().pending_inputs() {
            let thread = &input.origin.thread;
            if !self.private_recipient_matches(&input.origin, &input.recipient) {
                events.extend(self.undelivered_input(&input, log));
                continue;
            }
            if !self.ready_for_machine_turn(thread) {
                if input.can_steer {
                    self.steer_private_input(&input);
                }
                continue;
            }
            let folder = match self.automatic_folder(thread, None, None, checked) {
                StartFolder::Checking | StartFolder::Retry => continue,
                StartFolder::Changed => {
                    events.extend(self.undelivered_input(&input, log));
                    continue;
                }
                StartFolder::Ready(folder) => folder,
            };
            let message = format!("Private input provided for turn {}.", input.origin.turn);
            let Ok(mut request) = SendRequest::to_thread(thread, &message) else {
                events.extend(self.undelivered_input(&input, log));
                continue;
            };
            request.catalog_folder = folder;
            request.origin = Some(TurnOrigin::PrivateInput);
            let origin = SendOrigin::PrivateInput {
                source: input.origin.turn,
                request: &input.request,
            };
            let result = self.send_message(origin, &request, None, None, log);
            events.extend(result.broadcasts);
            let reply = result.reply.as_ref();
            if reply.and_then(ReplyFrame::sent_turn).is_some() {
                self.secret_files().start_input(&input.request);
            } else if !instance_unavailable(reply)
                && !matches!(
                    reply.and_then(ReplyFrame::refusal_code),
                    Some(ErrorCode::Working | ErrorCode::StorageError)
                )
            {
                events.extend(self.undelivered_input(&input, log));
            }
        }
        events
    }
}
