use super::{RequestTarget, Service, TurnDispatch};
use crate::log::Log;
use crate::service::wire::Broadcast;
use crate::store::NewRequest;
use crowbar_protocol::lever::{CHOOSE_ACCESS, TurnOrigin, full_mode_name};
const REMEMBER: &str = "remember-";

impl Service {
    pub(in crate::service) fn choosing_access(&self, thread: &str) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| matches!(active.dispatch, TurnDispatch::ChoosingAccess))
    }

    pub(in crate::service) fn auto_unavailable(
        &self,
        instance: &str,
        cwd: &str,
        model: Option<&str>,
    ) -> Option<&'static str> {
        let catalog = self.catalog.catalog(instance, &self.models_dir(instance, Some(cwd)))?;
        let auto = self
            .instance_config(instance)
            .and_then(|i| crate::factory::auto_mode(i.kind))
            .unwrap_or("auto");
        if catalog.forbidden.iter().any(|m| m == auto)
            || !catalog.modes.is_empty() && !catalog.modes.iter().any(|m| m == auto)
        {
            return Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO);
        }
        let model = model.or(catalog.default_model.as_deref())?;
        catalog
            .models
            .iter()
            .any(|m| m.id == model && m.auto_unavailable)
            .then_some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
    }

    pub(in crate::service) fn choose_access(
        &mut self,
        thread: &str,
        turn: u64,
        reason: &str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let reason = if crate::service::secrets::can_record_scope(reason) {
            self.secret_files().redact(thread, reason).into_owned()
        } else {
            crowbar_protocol::lever::HARNESS_WITHOUT_AUTO.to_owned()
        };
        let Some(active) = self.turns.working_prompt(thread, turn) else {
            return Vec::new();
        };
        if matches!(active.dispatch, TurnDispatch::ChoosingAccess) {
            return Vec::new();
        }
        let reminder = !active.from_person
            && self
                .recorded()
                .thread_turns(thread, turn, turn)
                .ok()
                .flatten()
                .is_some_and(|saved| saved.turns.first().is_some_and(|t| t.origin == Some(TurnOrigin::Wait)));
        if active.launch.as_ref().is_some_and(|launch| launch.independent)
            || active.delivery.is_some()
            || matches!(
                active.task_context,
                Some(super::TaskContext::Delegate | super::TaskContext::Report(_))
            )
            || active.recovery.is_some()
            || !active.from_person && !reminder
        {
            return self.fail_turn(thread, turn, reason, log);
        }
        let Ok(Some(meta)) = self.recorded().meta(thread) else {
            return self.fail_turn(thread, turn, "Could not read the thread’s access.", log);
        };
        let instance = &meta.harness_instance;
        let catalog = self
            .catalog
            .catalog(instance, &self.models_dir(instance, Some(&meta.cwd)));
        let modes = catalog.filter(|c| !c.modes.is_empty()).map_or_else(
            || self.instance_known_modes(instance).to_vec(),
            |c| c.modes.iter().map(String::as_str).collect(),
        );
        let offered: Vec<_> = modes
            .into_iter()
            .filter(|mode| {
                !crate::factory::is_auto(mode)
                    && self
                        .instance_config(instance)
                        .is_some_and(|i| crate::service::instance_resolve::permits_mode(i.kind, mode))
                    && !self.side_exceeds_parent(thread, mode)
                    && !catalog.is_some_and(|c| c.forbidden.iter().any(|id| id == mode))
            })
            .collect();
        let mut answers: Vec<_> = offered
            .iter()
            .map(|mode| (mode.to_string(), full_mode_name(mode)))
            .collect();
        answers.extend(offered.iter().map(|mode| {
            (
                format!("{REMEMBER}{mode}"),
                format!("{} · remember", full_mode_name(mode)),
            )
        }));
        let detail = if answers.is_empty() {
            format!("{reason}\nNo other modes are available. Stop to keep the message in this thread.")
        } else {
            format!(
                "{reason}\nYour message is waiting. Remember applies to new threads on {}.",
                meta.harness_name
            )
        };
        let request = NewRequest {
            thread_id: thread,
            turn_number: turn,
            act: None,
            subagent: None,
            kind: CHOOSE_ACCESS,
            title: "Choose access",
            detail: Some(&detail),
            path: None,
            answers: &answers,
            questions: &[],
        };
        match self.record().request_waits(&request, RequestTarget::Access, log) {
            Ok(event) => {
                if let Some(active) = self.turns.working_prompt_mut(thread, turn) {
                    active.dispatch = TurnDispatch::ChoosingAccess;
                }
                vec![event]
            }
            Err((_, error)) => self.fail_turn(thread, turn, error, log),
        }
    }
}
