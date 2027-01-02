use super::{
    Broadcast, CheckedStarts, ErrorCode, Log, ReplyFrame, SendOrigin, SendRequest, Service, StartFolder, TurnOrigin,
    instance_unavailable, store_failed,
};
use crate::harness::PromptAttachments;
use crate::service::record::InputSource;
use crate::service::secrets::PendingInput;
use crate::service::thread_access;
use crowbar_protocol::lever::SecretRequest;

impl Service {
    pub(in crate::service) fn same_input_goal(&self, thread: &str, source: u64, turn: u64) -> bool {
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
        let (origin, recipient, context) = self.secret_files().input_context(request)?;
        (origin.thread == thread
            && self.private_recipient_change(&origin, &recipient).is_none()
            && self.same_input_goal(thread, origin.turn, turn)
            && thread_access::writable_turn(self, thread, turn).is_some())
        .then_some(context)
    }

    pub(in crate::service) fn begin_private_delivery(&mut self, request: &str, log: &mut Log) -> bool {
        match self.record().private_delivery(request, "delivering") {
            Ok(record) => record.is_some(),
            Err(error) => {
                store_failed(log, &error);
                false
            }
        }
    }

    pub(in crate::service) fn private_receipts(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        while let Some(receipt) = self.secret_files().next_receipt() {
            match self.record().private_delivery(&receipt.request, receipt.outcome) {
                Ok(Some(event)) if receipt.outcome != "submitted" => {
                    events.push(event);
                    if let Some((origin, reason)) = receipt.unconfirmed {
                        let mut note = String::new();
                        if reason != "uncertain" {
                            note.push_str(SecretRequest::receipt(Some(reason)));
                            note.push_str(". ");
                        }
                        note.push_str("Lever couldn’t confirm that the Agent received the private input.");
                        events.extend(self.record().note(&origin.thread, origin.turn, "{}", &note, true, log));
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    store_failed(log, &error);
                    self.secret_files().retry_receipt(receipt);
                    break;
                }
            }
        }
        events
    }

    fn steer_private_input(&mut self, input: &PendingInput, log: &mut Log) {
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
        if self.begin_private_delivery(&input.request, log)
            && let Some(context) = self.secret_files().steer_input(&input.request, steer, turn)
            && let Some(harness) = self.thread_harness_mut(thread)
        {
            let empty = PromptAttachments {
                images: &[],
                documents: &[],
            };
            harness.steer(thread, steer, &session, None, empty, &context);
        }
    }

    fn undelivered_input(&mut self, input: &PendingInput, log: &mut Log) -> Vec<Broadcast> {
        self.secret_files().finish_input(&input.request, "undelivered");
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
            if let Some(why) = self.private_recipient_change(&input.origin, &input.recipient) {
                self.secret_files().finish_input(&input.request, why);
                continue;
            }
            if self.session_change_pending(thread) {
                continue;
            }
            let steering = !self.ready_for_machine_turn(thread, false);
            if steering && (!input.can_steer || self.steerable_prompt(thread).is_none()) {
                continue;
            }
            let work = super::AutomaticWork::Delivery { steering };
            let folder = match self.automatic_folder(thread, work, checked) {
                StartFolder::Checking | StartFolder::Retry => continue,
                StartFolder::Changed | StartFolder::Denied => {
                    events.extend(self.undelivered_input(&input, log));
                    continue;
                }
                StartFolder::Ready(folder) => folder,
            };
            if steering {
                match self.recorded().input_source(thread, input.origin.turn) {
                    Ok(InputSource::Assigned(_) | InputSource::Personal) => self.steer_private_input(&input, log),
                    Ok(InputSource::Withdrawn) => events.extend(self.undelivered_input(&input, log)),
                    Err(error) => store_failed(log, &error),
                }
                continue;
            }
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
            if let Some(turn) = reply.and_then(ReplyFrame::sent_turn) {
                self.secret_files().start_input(&input.request, turn);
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
