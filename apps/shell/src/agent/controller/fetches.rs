// SPDX-License-Identifier: MIT
use std::collections::HashSet;
use std::sync::Arc;

use super::types::AgentEffect;
use crate::agent::slash::{Menu, MenuKind, Wants};
use crate::agent::state::{AgentState, DelegateTargetsKey, Inherited};
use crate::agent::types::{AgentCommand, CatalogScope};
use crowbar_protocol::lever::{Guidance, GuidanceTarget, ThreadSummary};

#[derive(Clone, Debug, Default)]
pub(crate) enum GuidanceRead {
    #[default]
    Loading,
    Ready {
        guidance: Arc<Guidance>,
        all: bool,
    },
    Unavailable,
}

#[derive(Debug)]
struct OpenGuidance {
    thread: String,
    read: GuidanceRead,
    asking: bool,
    outdated: bool,
}

#[derive(Debug)]
pub(super) struct StartCheck {
    scope: CatalogScope,
    access: Option<String>,
    inherited: Option<Inherited>,
}

impl StartCheck {
    pub(super) fn access_unchanged(&self, state: &AgentState) -> bool {
        self.access.is_some() && self.access == state.shown_mode()
    }

    fn stale(&self, state: &AgentState) -> bool {
        self.scope != state.catalog_scope()
            || self
                .inherited
                .as_ref()
                .is_some_and(|inherited| *inherited != state.inherited())
    }
}

#[derive(Debug)]
struct CommandRead {
    thread: Option<String>,
    instance: Option<String>,
    status: CommandStatus,
    waiting_for_instance: bool,
}

#[derive(Debug)]
enum CommandStatus {
    Reading,
    BeforeSend(String),
    Answered,
    Retry,
}

impl CommandRead {
    fn matches(&self, state: &AgentState) -> bool {
        self.thread.as_deref() == state.thread() && self.instance.as_deref() == state.active_instance()
    }
}

#[derive(Debug)]
pub(super) struct CatalogFetches {
    guidance: Option<OpenGuidance>,
    pub(super) reading_history: bool,
    seen_catalog_epoch: u64,
    checking_start: Option<StartCheck>,
    start_refused: bool,
    asked_offer: bool,
    asked_instances: bool,
    asked_instance_offers: HashSet<String>,
    /// The picker of Model, effort, and mode is up.
    picker_open: bool,
    asked_efforts: HashSet<(Option<String>, String)>,
    asked_commands: Option<CommandRead>,
    asked_delegate_targets: Option<DelegateTargetsKey>,
}

impl CatalogFetches {
    pub(super) fn new(seen_catalog_epoch: u64) -> Self {
        Self {
            guidance: None,
            reading_history: false,
            seen_catalog_epoch,
            checking_start: None,
            start_refused: false,
            asked_offer: false,
            asked_instances: false,
            asked_instance_offers: HashSet::new(),
            picker_open: false,
            asked_efforts: HashSet::new(),
            asked_commands: None,
            asked_delegate_targets: None,
        }
    }

    pub(super) fn drawer_reset(&mut self, state: &AgentState) {
        self.seen_catalog_epoch = state.catalog_epoch();
        self.asked_offer = false;
        self.asked_instances = false;
        self.asked_instance_offers.clear();
        self.asked_efforts.clear();
        self.asked_commands = None;
        self.asked_delegate_targets = None;
        self.picker_open = false;
        self.guidance = None;
    }

    fn open_guidance(&mut self, thread: &str) -> Option<&mut OpenGuidance> {
        self.guidance.as_mut().filter(|open| open.thread == thread)
    }

    pub(super) fn guidance(&self, thread: &str) -> Option<&GuidanceRead> {
        let open = self.guidance.as_ref().filter(|open| open.thread == thread)?;
        Some(&open.read)
    }

    pub(super) fn ask_guidance(&mut self, thread: String, effects: &mut Vec<AgentEffect>) {
        if self.open_guidance(&thread).is_none() {
            self.guidance = Some(OpenGuidance {
                thread,
                read: GuidanceRead::Loading,
                asking: false,
                outdated: false,
            });
        }
        self.refresh_guidance(effects);
    }

    pub(super) fn refresh_guidance(&mut self, effects: &mut Vec<AgentEffect>) {
        let Some(open) = &mut self.guidance else { return };
        if matches!(open.read, GuidanceRead::Unavailable) {
            open.read = GuidanceRead::Loading;
        }
        if open.asking {
            open.outdated = true;
        } else {
            open.asking = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Guidance {
                thread: open.thread.clone(),
            }));
        }
    }

    pub(super) fn threads_changed(
        &mut self,
        changed: &[ThreadSummary],
        removed: Option<&[String]>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some(open) = &self.guidance else { return };
        let listed = changed.iter().any(|row| row.thread == open.thread);
        if removed.map_or(!listed, |removed| removed.contains(&open.thread)) {
            self.guidance = None;
        } else if listed {
            self.refresh_guidance(effects);
        }
    }

    pub(super) fn show_all_guidance(&mut self, thread: &str, shown: bool) {
        if let Some(GuidanceRead::Ready { all, .. }) = self.open_guidance(thread).map(|open| &mut open.read) {
            *all = shown;
        }
    }

    pub(super) fn hide_guidance(&mut self, thread: &str) {
        self.guidance.take_if(|open| open.thread == thread);
    }

    pub(super) fn guidance_arrived(&mut self, guidance: Guidance) -> Vec<AgentEffect> {
        let target = guidance.target.clone();
        self.guidance_answered(&target, |read| GuidanceRead::Ready {
            all: matches!(read, GuidanceRead::Ready { all: true, .. }),
            guidance: Arc::new(guidance),
        })
    }

    pub(super) fn guidance_refused(&mut self, target: &GuidanceTarget) -> Vec<AgentEffect> {
        self.guidance_answered(target, |_| GuidanceRead::Unavailable)
    }

    fn guidance_answered(
        &mut self,
        target: &GuidanceTarget,
        read: impl FnOnce(&GuidanceRead) -> GuidanceRead,
    ) -> Vec<AgentEffect> {
        let GuidanceTarget::Thread(thread) = target else {
            return Vec::new();
        };
        let Some(open) = self.open_guidance(thread) else {
            return Vec::new();
        };
        open.asking = false;
        open.read = read(&open.read);
        let mut effects = vec![AgentEffect::NotifyDrawer];
        if std::mem::take(&mut open.outdated) {
            self.refresh_guidance(&mut effects);
        }
        effects
    }

    pub(super) fn guidance_lost(&mut self) {
        if let Some(open) = &mut self.guidance {
            open.asking = false;
            open.outdated = false;
            if matches!(open.read, GuidanceRead::Loading) {
                open.read = GuidanceRead::Unavailable;
            }
        }
    }

    pub(super) fn picker_open(&self) -> bool {
        self.picker_open
    }

    pub(super) fn picker_opened(&mut self) {
        self.picker_open = true;
    }

    pub(super) fn picker_closed(&mut self, state: &AgentState) {
        self.picker_open = false;
        if state.offer_incomplete() {
            self.asked_offer = false;
        }
        if state.instances().is_empty() {
            self.asked_instances = false;
        }
        self.asked_instance_offers.retain(|id| state.has_instance_offer(id));
        self.asked_efforts
            .retain(|(inst, model)| state.has_efforts_for_instance(inst.as_deref(), model));
    }

    pub(super) fn picker_put_away(&mut self) {
        self.picker_open = false;
    }

    fn ask_for_offer(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        let missing_delegate_offer = state.task_parent().is_some()
            && !state.offer_known()
            && !state.modes_loading()
            && state.modes_error().is_none();
        if self.asked_offer && !missing_delegate_offer {
            return;
        }
        self.asked_offer = true;
        if state.ask_offer() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                scope: state.catalog_scope(),
                instance: state.active_instance().map(str::to_string),
                refresh: false,
            }));
        }
    }

    /// Asks Lever for what the open picker lists and does not have yet:
    /// what the harness offers, and the effort levels of the thread's
    /// Model. Each is asked for once.
    pub(super) fn ask_for_picker(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if !(state.configured() && state.connected() && !state.no_harness()) {
            return;
        }
        self.ask_for_instances(state, effects);
        let active_enabled = state.active_instance_enabled();
        if active_enabled && !state.offer_known() {
            self.ask_for_offer(state, effects);
        }
        if state.task_parent().is_some() && state.limited_turn().is_none() {
            return;
        }
        let active = active_enabled
            .then(|| state.active_instance().map(str::to_string))
            .flatten();
        self.ask_extra_instance_offers(state, active.as_deref(), effects);
        if active_enabled
            && let Some(model) = state.shown_model()
            && !state.has_efforts_for(&model)
        {
            let inst = state.active_instance().map(str::to_string);
            if self.asked_efforts.insert((inst.clone(), model.clone())) {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                    scope: state.catalog_scope(),
                    instance: inst,
                    model,
                }));
            }
        }
    }

    fn ask_extra_instance_offers(
        &mut self,
        state: &AgentState,
        skip_instance: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let extra_instances: Vec<String> = state
            .enabled_instances()
            .into_iter()
            .map(|i| i.config.id.clone())
            .filter(|id| {
                skip_instance != Some(id.as_str())
                    && !state.has_instance_offer(id)
                    && !self.asked_instance_offers.contains(id)
            })
            .collect();
        for inst_id in extra_instances {
            self.asked_instance_offers.insert(inst_id.clone());
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                scope: state.catalog_scope(),
                instance: Some(inst_id),
                refresh: false,
            }));
        }
    }

    pub(super) fn catalog_changed(&mut self, state: &AgentState) {
        if self.seen_catalog_epoch != state.catalog_epoch() {
            self.seen_catalog_epoch = state.catalog_epoch();
            self.asked_offer = false;
            self.asked_instance_offers.clear();
            if state.instances().is_empty() {
                self.asked_instances = false;
            }
            self.asked_efforts.clear();
            self.asked_commands = None;
            self.asked_delegate_targets = None;
        }
    }

    pub(super) fn menu_closed(&mut self, closed: Option<MenuKind>, state: &AgentState, draft: &str) {
        if should_reset_offer_on_menu_close(closed, state) {
            self.asked_offer = false;
            if closed == Some(MenuKind::Models) {
                self.asked_instance_offers.retain(|id| state.has_instance_offer(id));
            }
        }
        if closed == Some(MenuKind::Efforts) {
            self.asked_efforts
                .retain(|(inst, model)| state.has_efforts_for_instance(inst.as_deref(), model));
        }
        if closed == Some(MenuKind::Commands) && state.harness_commands().is_empty() {
            self.asked_commands.take_if(|read| match read.status {
                CommandStatus::Reading => !crowbar_protocol::lever::has_command_candidate(draft),
                CommandStatus::BeforeSend(_) => false,
                CommandStatus::Answered | CommandStatus::Retry => true,
            });
        }
        if closed == Some(MenuKind::Targets) {
            self.asked_delegate_targets = None;
        }
    }

    fn ask_for_instances(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if !self.asked_instances && state.instances().is_empty() {
            self.asked_instances = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchInstances));
        }
    }

    pub(super) fn ask_for_thread_instances(
        &mut self,
        state: &AgentState,
        conversation_draft: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        if state.configured()
            && state.connected()
            && !self.asked_instances
            && state.instances().is_empty()
            && (conversation_draft
                || state.awaiting_instance_access()
                || state.in_side()
                || state.task_parent().is_some()
                || !state.earlier_tasks().is_empty()
                || state.threads().iter().any(|t| t.parent.is_some())
                || state.turns().iter().any(|turn| !turn.tasks.is_empty()))
        {
            self.ask_for_instances(state, effects);
        }
    }

    pub(super) fn cancel_start(&mut self) {
        self.checking_start = None;
        self.start_refused = false;
        if let Some(read) = &mut self.asked_commands {
            read.status = match read.status {
                CommandStatus::BeforeSend(_) | CommandStatus::Reading => CommandStatus::Reading,
                CommandStatus::Answered | CommandStatus::Retry => CommandStatus::Retry,
            };
        }
    }

    pub(super) fn resume_start(&mut self, scope: &CatalogScope) -> Option<StartCheck> {
        self.checking_start.take().filter(|check| &check.scope == scope)
    }

    pub(super) fn checking_start(&self) -> bool {
        self.checking_start.is_some()
    }

    pub(super) fn check_start(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) -> bool {
        if state.modes_error().is_some()
            && let Some(model) = state.shown_model()
        {
            self.asked_efforts
                .remove(&(state.active_instance().map(str::to_owned), model));
        }
        let waiting = self.recheck_destination(state, effects);
        self.start_refused = false;
        self.checking_start = waiting.then(|| StartCheck {
            scope: state.catalog_scope(),
            access: state.shown_mode(),
            inherited: state.draft_project().is_none().then(|| state.inherited()),
        });
        waiting
    }

    pub(super) fn recheck_destination(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) -> bool {
        self.catalog_changed(state);
        if !state.connected() || !state.configured() || state.no_harness() || !state.active_instance_enabled() {
            return false;
        }
        if !state.offer_known() {
            if (!self.asked_offer || !state.modes_loading()) && state.ask_offer() {
                self.asked_offer = true;
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    scope: state.catalog_scope(),
                    instance: state.active_instance().map(str::to_owned),
                    refresh: false,
                }));
            }
            return true;
        }
        if state.new_thread_effort().is_some()
            && let Some(model) = state.shown_model()
            && !state.has_efforts_for(&model)
        {
            let instance = state.active_instance().map(str::to_owned);
            if self.ask_efforts_once(instance.clone(), model.clone()) {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                    scope: state.catalog_scope(),
                    instance,
                    model,
                }));
            }
            return true;
        }
        false
    }

    pub(super) fn cancel_stale_start(&mut self, state: &AgentState) -> bool {
        let stale = self.checking_start.take_if(|check| check.stale(state)).is_some();
        self.start_refused |= stale;
        stale
    }

    pub(super) fn refuse_start(&mut self) {
        self.start_refused = true;
    }

    /// Whether the message in the box was held back, and the person has done
    /// nothing since.
    pub(super) fn start_refused(&self) -> bool {
        self.start_refused
    }

    pub(super) fn prefetch_offer(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if state.destination_chosen() && state.offer_known() {
            if !state.is_busy()
                && !state.sending()
                && !state.list_view()
                && state.modes_error().is_none()
                && state.draft_problem().is_none()
            {
                self.recheck_destination(state, effects);
            }
            return;
        }
        if state.configured()
            && !self.asked_offer
            && state.connected()
            && (state.active_offer_loaded_before() || (state.harness_started() && state.draft_project().is_none()))
            && !state.loading()
            && state.active_instance_enabled()
            && !state.offer_known()
        {
            self.asked_offer = true;
            if state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    scope: state.catalog_scope(),
                    instance: state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }
    }

    pub(super) fn ask_for_open_picker(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if self.picker_open {
            self.ask_for_picker(state, effects);
        } else if state.connected() && state.configured() && !state.list_view() && state.limited_turn().is_some() {
            self.ask_for_instances(state, effects);
            for instance in state.enabled_instances() {
                let id = &instance.config.id;
                if state.can_offer_retry_in(instance)
                    && !state.has_instance_offer(id)
                    && self.asked_instance_offers.insert(id.clone())
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                        scope: state.catalog_scope(),
                        instance: Some(id.clone()),
                        refresh: false,
                    }));
                }
            }
        }
    }

    pub(super) fn ask_for_menu(&mut self, state: &mut AgentState, menu: Option<&Menu>, effects: &mut Vec<AgentEffect>) {
        if let Some(menu) = menu
            && state.configured()
        {
            match &menu.wants {
                Some(Wants::Offer) if state.active_instance_enabled() => self.ask_for_offer(state, effects),
                Some(Wants::Efforts(model)) => {
                    let inst = state.active_instance().map(str::to_string);
                    if self.asked_efforts.insert((inst.clone(), model.clone())) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            scope: state.catalog_scope(),
                            instance: inst,
                            model: model.clone(),
                        }));
                    }
                }
                Some(Wants::DelegateTargets) => {
                    let key = state.delegate_targets_key();
                    if state.connected() && self.asked_delegate_targets.as_ref() != Some(&key) {
                        self.asked_delegate_targets = Some(key.clone());
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchDelegateTargets {
                            key,
                        }));
                    }
                }
                _ => {}
            }
            if menu.kind == MenuKind::Models && state.connected() && !state.no_harness() {
                self.ask_for_instances(state, effects);
                let active_enabled = state.active_instance_enabled();
                let active = active_enabled
                    .then(|| state.active_instance().map(str::to_string))
                    .flatten();
                self.ask_extra_instance_offers(state, active.as_deref(), effects);
            }
            if menu.kind == MenuKind::Commands {
                self.ask_for_commands(state, None, effects);
            }
        }
    }

    pub(super) fn ask_for_commands(
        &mut self,
        state: &AgentState,
        send: Option<&str>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if !state.configured() || !state.connected() || state.no_harness() || !state.active_instance_enabled() {
            return false;
        }
        if self
            .asked_commands
            .as_ref()
            .is_none_or(|read| !read.matches(state) || send.is_some() && matches!(read.status, CommandStatus::Retry))
        {
            let thread = state.thread().map(str::to_owned);
            let instance = state.active_instance().map(str::to_owned);
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchCommands {
                thread: thread.clone(),
                instance: thread.is_none().then(|| instance.clone()).flatten(),
            }));
            self.asked_commands = Some(CommandRead {
                thread,
                instance,
                status: CommandStatus::Reading,
                waiting_for_instance: false,
            });
        }
        if let Some(draft) = send
            && let Some(read) = &mut self.asked_commands
            && !matches!(read.status, CommandStatus::Answered)
        {
            read.status = CommandStatus::BeforeSend(draft.to_owned());
            return true;
        }
        false
    }

    pub(super) fn checking_commands(&self) -> bool {
        self.asked_commands
            .as_ref()
            .is_some_and(|read| matches!(read.status, CommandStatus::BeforeSend(_)))
    }

    pub(super) fn commands_arrived(
        &mut self,
        state: &AgentState,
        thread: Option<&str>,
        instance: Option<&str>,
        known: bool,
    ) -> Option<String> {
        let read = self.asked_commands.as_mut()?;
        if !read.matches(state)
            || thread != state.thread() && !(thread.is_none() && read.waiting_for_instance)
            || matches!((instance, state.active_instance()), (Some(a), Some(b)) if a != b)
        {
            return None;
        }
        read.waiting_for_instance = !known;
        if !known {
            return None;
        }
        match std::mem::replace(&mut read.status, CommandStatus::Answered) {
            CommandStatus::BeforeSend(draft) => Some(draft),
            _ => None,
        }
    }

    pub(super) fn commands_failed(&mut self) {
        if let Some(read) = &mut self.asked_commands
            && !matches!(read.status, CommandStatus::Answered)
        {
            read.status = CommandStatus::Retry;
        }
    }

    pub(super) fn ask_efforts_once(&mut self, instance: Option<String>, model: String) -> bool {
        self.asked_efforts.insert((instance, model))
    }

    pub(super) fn forget_commands(&mut self) {
        self.asked_commands = None;
    }

    pub(super) fn forget_delegate_targets(&mut self) {
        self.asked_delegate_targets = None;
    }
}

/// Whether closing `closed` should reset `asked_offer`.
pub(crate) fn should_reset_offer_on_menu_close(closed: Option<MenuKind>, state: &AgentState) -> bool {
    if closed == Some(MenuKind::Models) {
        return true;
    }
    matches!(
        closed,
        Some(MenuKind::Modes | MenuKind::DefaultModes | MenuKind::Efforts)
    ) && state.offer_incomplete()
}
