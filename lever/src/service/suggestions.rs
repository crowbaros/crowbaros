use super::wire::Broadcast;
use super::{HarnessKey, Service};
use crowbar_protocol::lever::{Event, PromptSuggestion, TurnState};

#[derive(Default)]
pub(super) struct Suggestion {
    session: String,
    turn: u64,
    message: String,
    done: bool,
    text: Option<String>,
}

impl Suggestion {
    pub(super) fn start(&mut self, session: &str, turn: u64, message: &str, from_person: bool) {
        *self = Self::default();
        let message = message.trim();
        if from_person && !message.is_empty() && !message.starts_with('/') {
            self.session = session.into();
            self.turn = turn;
            self.message = message.chars().take(241).collect();
        }
    }

    pub(super) fn cancel(&mut self, thread: &str) -> Option<Broadcast> {
        let withdraw = self.done && self.text.take().is_some();
        let broadcast = withdraw.then(|| self.broadcast(thread));
        *self = Self::default();
        broadcast
    }

    fn filter(&self, text: &str) -> Option<String> {
        let text = text.trim();
        (!text.starts_with('/')
            && !text.eq_ignore_ascii_case(&self.message)
            && text.chars().take(241).count() <= 240
            && !text.chars().any(char::is_control)
            && text.chars().any(char::is_alphanumeric))
        .then(|| text.to_owned())
    }

    fn broadcast(&self, thread: &str) -> Broadcast {
        Broadcast {
            thread_id: thread.into(),
            message: Event::PromptSuggestion {
                thread: thread.into(),
                turn: self.turn,
                text: self.text.clone(),
            }
            .into(),
        }
    }
}

impl Service {
    fn suggestion_allowed(&self, key: &HarnessKey, turn: u64) -> bool {
        let Some(thread) = key.thread_id() else { return false };
        let Some(source) = self.slot_suggestion(key) else {
            return false;
        };
        let record = self.recorded();
        source.turn == turn
            && !self.thread_busy(thread)
            && self.thread_harness(thread).and_then(|h| h.session_for_thread(thread)) == Some(source.session.as_str())
            && !record.holds_work(thread)
            && !record.stop_stands(thread)
            && record.latest_turn(thread) == Ok(Some((turn, TurnState::Done, None)))
            && record.archived(thread) == Ok(false)
            && matches!(record.meta(thread), Ok(Some(meta)) if !meta.has_pending_move())
            && matches!(record.read_only_thread(thread), Ok(None))
            && record.delegate_count(thread) == Ok(0)
    }

    pub(super) fn suggest_after_turn(&mut self, key: &HarnessKey, turn: u64) -> Option<Broadcast> {
        if !self.suggestion_allowed(key, turn) {
            return None;
        }
        let thread = key.thread_id()?;
        let source = self.slot_suggestion_mut(key)?;
        source.done = true;
        if source.text.is_some() {
            return Some(source.broadcast(thread));
        }
        self.thread_harness_mut(thread)?.request_suggestion(turn);
        None
    }

    pub(super) fn update_suggestion(
        &mut self,
        key: &HarnessKey,
        session: &str,
        turn: u64,
        text: Option<String>,
    ) -> Option<Broadcast> {
        let thread = key.thread_id()?;
        let text = text.filter(|s| !self.secret_files().private_on_this_machine(s));
        let source = self.slot_suggestion(key)?;
        if source.turn != turn || source.session != session {
            return None;
        }
        let text = text
            .and_then(|s| source.filter(&s))
            .filter(|_| !source.done || self.suggestion_allowed(key, turn));
        if source.text == text {
            return None;
        }
        let source = self.slot_suggestion_mut(key)?;
        source.text = text;
        source.done.then(|| source.broadcast(thread))
    }

    pub(super) fn current_suggestion(&self, thread: &str) -> Option<PromptSuggestion> {
        let key = HarnessKey::Thread(thread.into());
        let source = self.slot_suggestion(&key)?;
        let text = source.text.as_ref()?;
        (source.done && self.suggestion_allowed(&key, source.turn)).then(|| PromptSuggestion {
            turn: source.turn,
            text: text.clone(),
        })
    }
}
