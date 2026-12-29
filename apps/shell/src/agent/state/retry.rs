// SPDX-License-Identifier: MIT
use super::{AgentState, HarnessInstanceStatus, ModelInfo, Turn};

impl AgentState {
    pub(crate) fn limited_turn(&self) -> Option<&Turn> {
        self.retry_turn().filter(|turn| {
            turn.failure.as_ref().is_some_and(|failure| {
                failure.cause == crowbar_protocol::lever::FailureCause::UsageLimit
                    && failure.instance.is_some()
                    && failure.instance.as_deref() == self.thread_instance()
            }) && self.pending_move().is_none()
        })
    }

    pub(crate) fn retry_wait(&self, turn: u64) -> Option<&crowbar_protocol::lever::WaitWire> {
        self.waits_of(self.thread()?)
            .into_iter()
            .find(|wait| wait.retry_turn == Some(turn))
    }

    pub(crate) fn retry_restriction(&self, turn: &Turn) -> Option<&'static str> {
        crowbar_protocol::lever::retry_restriction(self.task_parent(), self.side(), turn.delegate.as_ref())
    }

    pub(crate) fn retry_move_restriction(&self, turn: &Turn) -> Option<&'static str> {
        self.retry_restriction(turn)
            .or_else(|| crowbar_protocol::lever::WaitWire::move_restriction(&self.waits.items, self.thread()?))
    }

    pub(crate) fn retry_at(&self, turn: u64, now: i64) -> Option<i64> {
        self.limited_turn()
            .filter(|current| {
                current.turn == turn
                    && self.retry_restriction(current).is_none()
                    && current.retry.as_ref().is_some_and(|offer| offer.reset_hold.is_none())
                    && self.retry_wait(turn).is_none()
            })?
            .failure
            .as_ref()?
            .reset_after(now)
    }

    fn retry_source_mode(&self) -> Option<&str> {
        self.mode_of(self.thread()?)
    }

    pub(crate) fn can_offer_retry_in(&self, instance: &HarnessInstanceStatus) -> bool {
        self.limited_turn()
            .is_some_and(|turn| self.retry_move_restriction(turn).is_none())
            && !self.selection_busy()
            && self.cwd().is_some()
            && self.thread_instance() != Some(instance.config.id.as_str())
            && self
                .retry_source_mode()
                .and_then(|mode| instance.retry_mode(mode))
                .is_some()
            && self.access_problem().is_none()
    }

    pub(crate) fn retry_harnesses(&self) -> Vec<&HarnessInstanceStatus> {
        self.instances()
            .iter()
            .filter(|instance| self.can_offer_retry_in(instance) && self.retry_models(instance).next().is_some())
            .collect()
    }

    pub(crate) fn retry_models<'a>(
        &'a self,
        instance: &'a HarnessInstanceStatus,
    ) -> impl Iterator<Item = &'a ModelInfo> {
        self.instance_offer(&instance.config.id)
            .into_iter()
            .flat_map(move |offer| instance.retry_models(self.retry_source_mode().unwrap_or_default(), offer))
    }

    pub(crate) fn retry_destination(
        &self,
        id: &str,
        selected: Option<&str>,
    ) -> Option<Box<crowbar_protocol::lever::RetryMove>> {
        let instance = self
            .instances()
            .iter()
            .find(|instance| instance.config.id == id && self.can_offer_retry_in(instance))?;
        let default = self.instance_offer(id)?.default_model.as_deref();
        let model = match selected {
            Some(id) => self.retry_models(instance).find(|m| m.id == id)?,
            None => self
                .retry_models(instance)
                .min_by_key(|m| Some(m.id.as_str()) != default)?,
        };
        self.retry_choice(id.to_owned(), model.id.clone())
    }

    pub(crate) fn retry_choice(
        &self,
        instance: String,
        model: String,
    ) -> Option<Box<crowbar_protocol::lever::RetryMove>> {
        Some(Box::new(crowbar_protocol::lever::RetryMove {
            instance,
            model,
            cwd: self.cwd()?.to_owned(),
            mode: self.retry_source_mode()?.to_owned(),
        }))
    }
}
