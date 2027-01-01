use super::{ParentCalls, Prompt};
use crate::claude::supports_limited;

impl ParentCalls {
    pub(in crate::claude) fn restore(&mut self, references: Option<Vec<String>>) {
        if let Some(references) = references {
            let seen = self.seen_prompts.get_or_insert_default();
            for reference in references {
                seen.extend(reference.split_ascii_whitespace().map(str::to_owned));
            }
        } else {
            self.close();
            self.seen_prompts = None;
        }
    }

    pub(in crate::claude) fn initialize(&mut self, session: &str, requested_hooks: bool, version: Option<&str>) {
        self.close();
        self.session =
            (requested_hooks && self.seen_prompts.is_some() && supports_limited(version)).then(|| session.into());
    }

    pub(in crate::claude) fn close(&mut self) {
        self.end();
        self.request_calls.clear();
        self.origins = Default::default();
        self.session = None;
    }

    pub(in crate::claude) fn ready(&self) -> bool {
        self.session.is_some()
    }

    pub(in crate::claude) fn begin(&mut self, uuid: &str) {
        self.end();
        self.origins.clear_interruption();
        self.turn_digests.clear();
        self.prompt = Prompt::Sent(uuid.into());
    }

    pub(in crate::claude) fn started(&mut self, uuid: &str, session: Option<&str>, steer: bool) {
        if !self.ready() || self.session.as_deref() != session {
            self.end();
        } else if matches!(&self.prompt, Prompt::Sent(id) if id == uuid) {
            self.prompt = Prompt::Started;
        } else if !steer {
            self.end();
        }
    }

    pub(super) fn end_prompt(&mut self) {
        self.prompt = Prompt::Idle;
        self.origins.end_prompt();
        self.calls.clear();
        self.request_calls.retain(|_, call| call.helper_timer);
    }

    pub(in crate::claude) fn end(&mut self) {
        self.end_prompt();
        self.reports = None;
    }
}
