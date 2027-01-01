// SPDX-License-Identifier: MIT
use super::super::types::{
    Act, ActState, AgentEvent, DISCONNECTED, ErrorCode, ImageLaunch, LastPick, Mark, QueuedState, RequestState,
    SubagentMessage, SubagentState, SubagentVideo, Thought, Turn, TurnState, VideoCard, calm_turn_error, unix_now,
};
use super::{AgentState, FolderChoice, ThreadCommands};
use crowbar_protocol::lever::{CompactionState, InstanceState, ThreadSummary, TurnOrigin};
use std::sync::Arc;

const MAX_LIVE_ACT_OUTPUT_BYTES: usize = 64 * 1024;

impl AgentState {
    fn apply_commands(
        &mut self,
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<crowbar_protocol::lever::CommandInfo>,
        fallback: bool,
    ) -> bool {
        use crowbar_protocol::lever::CommandKind;

        if matches!((instance.as_deref(), self.active_instance()), (Some(a), Some(b)) if a != b) {
            return false;
        }
        if let Some(thread) = thread {
            if self.thread() != Some(&thread)
                || fallback && self.thread_commands.as_ref().is_some_and(|known| !known.fallback)
            {
                return false;
            }
            let report = ThreadCommands { commands, fallback };
            let changed = self.thread_commands.as_ref() != Some(&report);
            self.thread_commands = Some(report);
            return changed;
        }
        let mut changed = self.commands != commands;
        if let Some(current) = self.thread_commands.as_mut().filter(|known| known.fallback) {
            let mut refreshed = commands.clone();
            if let Some(compact) = current.commands.iter().find(|cmd| cmd.kind == CommandKind::Compact)
                && !refreshed.iter().any(|cmd| cmd.kind == CommandKind::Compact)
            {
                refreshed.insert(0, compact.clone());
            }
            changed |= current.commands != refreshed;
            current.commands = refreshed;
        }
        self.commands = commands;
        changed
    }

    /// The generated images and embedded videos of every reply, by ID, with
    /// how the last opening of each went.
    fn launches_mut(&mut self) -> impl Iterator<Item = (&str, &mut ImageLaunch)> {
        self.turns.iter_mut().flat_map(|turn| {
            let mut acts: Vec<&mut Act> = turn.acts.iter_mut().collect();
            let mut videos: Vec<&mut VideoCard> = turn.videos.iter_mut().collect();
            for sub in &mut turn.subagents {
                acts.extend(&mut sub.acts);
                videos.extend(sub.videos.iter_mut().map(|video| &mut video.card));
            }
            let images = acts
                .into_iter()
                .filter_map(|act| act.generated_image.as_mut())
                .map(|card| (card.image.id.as_str(), &mut card.launch));
            let videos = videos
                .into_iter()
                .map(|card| (card.video.id.as_str(), &mut card.launch));
            images.chain(videos)
        })
    }

    pub(crate) fn begin_launch(&mut self, id: &str, started: std::time::Instant) -> bool {
        let Some((_, launch)) = self.launches_mut().find(|(known, _)| *known == id) else {
            return false;
        };
        if matches!(launch, ImageLaunch::Opening(_)) {
            return false;
        }
        *launch = ImageLaunch::Opening(started);
        true
    }

    pub(crate) fn sign_in_launched(&self) -> bool {
        self.sign_in_launched
    }

    pub(crate) fn begin_choosing_free_models(&mut self, enabled: bool) {
        self.error = None;
        if enabled {
            self.sign_in_launched = false;
        }
    }

    pub(crate) fn begin_sign_in(&mut self) {
        self.error = None;
        self.sign_in_launched = true;
    }

    pub(crate) fn sign_in_launch_failed(&mut self, error: String) {
        self.sign_in_launched = false;
        self.error = Some(error);
    }

    /// Says whose a refused archive or delete is. Asked of the thread in
    /// front, it is that thread's error, as it would be from the thread's
    /// own Archive or Delete. Asked of any other thread from its row, it
    /// is the row's, and ends nothing in the thread in front. Any other
    /// event is given back as it is.
    pub(crate) fn placed(&self, event: AgentEvent) -> AgentEvent {
        match event {
            AgentEvent::EndRefused { thread, code, message } => {
                if self.thread.as_deref() == Some(thread.as_str()) {
                    AgentEvent::Error {
                        code,
                        message,
                        request: None,
                    }
                } else {
                    AgentEvent::RowRefused { thread, message }
                }
            }
            other => other,
        }
    }

    /// Applies an event from Lever. Returns true if visible state changed.
    pub(crate) fn apply(&mut self, event: AgentEvent, drawer_up: bool) -> bool {
        let before = self.mark;
        let refused_while_working = self.waits.refusal.is_some() && self.working();
        let changed = self.apply_event(event, drawer_up);
        self.refresh_mark();
        if refused_while_working && !self.working() {
            self.waits.refusal = None;
            return true;
        }
        changed || self.mark != before
    }

    fn live_turn(&mut self, turn: u64) -> &mut Turn {
        if let Some(index) = self.turns.iter().position(|t| t.turn == turn) {
            return &mut self.turns[index];
        }
        let index = self.turns.len();
        self.turns.push(Turn {
            turn,
            message: String::new(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            subagents: Vec::new(),
            tasks: Vec::new(),
            mode: self.mode.clone(),
            answer: String::new(),
            videos: Vec::new(),
            state: TurnState::Working,
            started: Some(unix_now()),
            ended: None,
            from_harness: false,
            from_wait: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            from_task: false,
            assignment: false,
            steered: Vec::new(),
            queued: Vec::new(),
        });
        &mut self.turns[index]
    }

    fn turn_began(&mut self, number: u64) {
        if let Some(previous) = self.turns.iter_mut().rev().find(|turn| !turn.from_harness)
            && previous.turn < number
        {
            previous.retry = None;
        }
        self.active_turn = Some(number);
        self.thread_instance.current_turn = Some(number);
        self.thread_instance.suggestion = None;
        self.thread_mark = Mark::Working;
    }

    fn turn_ended(&mut self, number: u64, drawer_up: bool, done: bool) {
        if self.active_turn == Some(number) {
            self.active_turn = self.working_turn().map(|turn| turn.turn);
            let interrupted_report = self.turns.last().filter(|report| {
                report.turn > number
                    && report.from_harness
                    && report.state == TurnState::Interrupted
                    && self
                        .current_record()
                        .is_some_and(|prompt| prompt.turn == number && prompt.state == TurnState::Stopped)
            });
            self.thread_instance.current_turn = self
                .active_turn
                .or_else(|| interrupted_report.map(|report| report.turn))
                .or(Some(number));
        }
        self.thread_mark = self.mark_after_turn_ends(drawer_up, done);
    }

    fn update_threads(
        &mut self,
        threads: Vec<ThreadSummary>,
        removed: Option<Vec<String>>,
        finished: bool,
        drawer_up: bool,
    ) -> bool {
        let updated: std::collections::HashMap<_, _> = threads.iter().map(|t| (t.thread.as_str(), t.working)).collect();
        let ended = self
            .threads
            .iter()
            .any(|old| old.working && updated.get(old.thread.as_str()) == Some(&false));
        if let Some(selected) = threads
            .iter()
            .find(|t| Some(t.thread.as_str()) == self.thread.as_deref())
        {
            self.cwd.choice = FolderChoice::Unset;
            if selected
                .closing
                .as_ref()
                .is_some_and(|closing| closing.project.is_none())
            {
                self.loading = false;
            }
            if selected.archived
                || selected.project.is_none()
                || !selected.project_choices.is_empty()
                || self
                    .threads
                    .iter()
                    .any(|old| old.thread == selected.thread && old.project != selected.project)
            {
                self.forget_changes();
            }
            self.thread_instance.parent = selected.parent.clone();
            self.thread_instance.side = selected.side.clone();
            self.title = (!selected.title.is_empty()).then(|| selected.title.clone());
            if !selected.cwd.is_empty() {
                self.set_cwd(Some(selected.cwd.clone()));
            }
            if selected.model.is_some() {
                self.model = selected.model.clone();
            }
            if selected.instance.is_some() && self.thread_instance.as_deref() != selected.instance.as_deref() {
                let prev_active = self.active_instance().map(str::to_string);
                self.thread_instance.set_target(selected.instance.clone());
                self.thread_commands = None;
                self.reset_catalog_for_instance_switch(prev_active);
            }
            if selected.harness_name.is_some() {
                self.thread_harness_name = selected.harness_name.clone();
            }
        } else if let Some(active) = &self.thread
            && removed.as_ref().map_or_else(
                || self.threads.iter().any(|old| &old.thread == active),
                |ids| ids.contains(active),
            )
        {
            self.cwd.choice = FolderChoice::Unset;
            self.forget_changes();
        }
        if let Some(removed) = removed {
            let removed: std::collections::HashSet<_> = removed.into_iter().collect();
            let list = Arc::make_mut(&mut self.threads);
            list.retain(|t| !removed.contains(&t.thread) && !updated.contains_key(t.thread.as_str()));
            list.extend(threads);
            list.sort_by_key(|t| std::cmp::Reverse((t.updated, t.order)));
        } else {
            self.threads = Arc::new(threads);
        }
        self.list_received = self.list_received.saturating_add(1);
        if (finished || ended) && !drawer_up && !self.threads.iter().any(|t| t.working || t.waiting) {
            self.thread_mark = Mark::Done;
        }
        true
    }

    fn apply_event(&mut self, event: AgentEvent, drawer_up: bool) -> bool {
        match event {
            AgentEvent::Threads { threads, finished } => self.update_threads(threads, None, finished, drawer_up),
            AgentEvent::ThreadChanges {
                threads,
                removed,
                finished,
            } => self.update_threads(threads, Some(removed), finished, drawer_up),
            // The controller puts it on the clipboard: nothing on screen changes.
            AgentEvent::Transcript { .. }
            | AgentEvent::Attachment { .. }
            | AgentEvent::ActivityReport { .. }
            | AgentEvent::ViewedImage(_)
            | AgentEvent::ViewedImageLaunch { .. }
            | AgentEvent::ProjectScript(_)
            | AgentEvent::TaskParent { .. } => false,
            AgentEvent::History(_)
            | AgentEvent::DecisionSource { .. }
            | AgentEvent::RequestSource { .. }
            | AgentEvent::FilesReviewed { .. }
            | AgentEvent::Changes { .. }
            | AgentEvent::TaskEvidence { .. }
            | AgentEvent::Guidance(_)
            | AgentEvent::GuidanceRefused(_)
            | AgentEvent::SubagentControlled { .. }
            | AgentEvent::DraftStorage { .. }
            | AgentEvent::DraftRetired(_)
            | AgentEvent::DraftResolved { .. } => false,
            AgentEvent::MessageSlice(part) => {
                self.thread() == Some(&part.thread)
                    && self
                        .turns
                        .iter_mut()
                        .find(|t| t.turn == part.turn)
                        .is_some_and(|turn| turn.append_message(part))
            }
            AgentEvent::AnswerSlice(part) => {
                self.thread() == Some(&part.thread)
                    && self.task_parent().is_some()
                    && self
                        .turns
                        .iter_mut()
                        .find(|t| t.turn == part.turn)
                        .is_some_and(|turn| turn.append_answer(part))
            }
            AgentEvent::ThoughtSlice(part) => {
                self.thread() == Some(&part.thread)
                    && self
                        .turns
                        .iter_mut()
                        .find(|t| t.turn == part.turn)
                        .is_some_and(|turn| turn.append_thought_slice(part))
            }
            AgentEvent::ActSlice(part) => {
                self.thread() == Some(&part.thread)
                    && self
                        .turns
                        .iter_mut()
                        .find(|t| t.turn == part.turn)
                        .is_some_and(|turn| turn.append_act_slice(part))
            }
            AgentEvent::ThreadRestored(thread) => {
                let Some(row) = Arc::make_mut(&mut self.threads)
                    .iter_mut()
                    .find(|row| row.thread == thread)
                else {
                    return false;
                };
                row.archived = false;
                true
            }
            AgentEvent::ThreadFinished {
                thread,
                turns,
                finished,
            } => {
                let Some(row) = Arc::make_mut(&mut self.threads)
                    .iter_mut()
                    .find(|row| row.thread == thread && row.turns == turns && !row.archived)
                else {
                    return false;
                };
                row.finished = finished;
                true
            }
            AgentEvent::Lifecycle {
                thread,
                deleted,
                warning,
                announced,
            } => {
                let open = self.thread.as_deref() == Some(thread.as_str());
                if open {
                    self.loading = false;
                }
                if warning.is_some() && (open || !announced) {
                    self.error = warning;
                }
                if deleted {
                    Arc::make_mut(&mut self.threads).retain(|t| t.thread != thread);
                } else if let Some(t) = Arc::make_mut(&mut self.threads).iter_mut().find(|t| t.thread == thread) {
                    t.archived = true;
                }
                if self.thread.as_deref() == Some(&thread) {
                    let done = !drawer_up && self.thread_mark == Mark::Done;
                    self.clear_thread();
                    if done {
                        self.thread_mark = Mark::Done;
                    }
                    self.pending_mode = None;
                    self.list_view = true;
                }
                true
            }
            AgentEvent::Connected {
                status,
                resumed,
                preserved_thread,
                resume_error,
            } => {
                let mut changed = !self.connected || self.error != resume_error || self.missing_model.is_some();
                self.connected = true;
                self.sending.unanswered.clear();
                self.sending.opening.clear();
                self.error = resume_error;
                self.missing_model = None;
                self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                changed |= self.apply_status(status);
                if let Some(resumed) = resumed {
                    if self.thread.is_none() {
                        self.list_view = false;
                    }
                    self.apply_resumed(*resumed, drawer_up);
                    changed = true;
                } else if let Some(tid) = preserved_thread {
                    if self.working_before_disconnect.as_deref() != Some(tid.as_str()) {
                        self.working_before_disconnect = None;
                    }
                    if self.thread.as_deref() != Some(tid.as_str()) {
                        self.clear_thread();
                        self.thread = Some(tid);
                        self.thread_instance.awaiting_history = true;
                        changed = true;
                    } else {
                        if self.active_turn.take().is_some() || self.thread_mark != Mark::Idle {
                            self.thread_mark = Mark::Idle;
                            changed = true;
                        }
                        for turn in &mut self.turns {
                            if matches!(turn.state, TurnState::Working) {
                                turn.state = TurnState::Interrupted;
                                changed = true;
                            }
                            let mut gone = Vec::new();
                            for sub in &mut turn.subagents {
                                if sub.state.is_working() {
                                    sub.state = SubagentState::Interrupted;
                                    gone.push(sub.id.clone());
                                    changed = true;
                                }
                            }
                            for compaction in &mut turn.compactions {
                                if compaction.state == CompactionState::InProgress {
                                    compaction.state = CompactionState::Cancelled;
                                    changed = true;
                                }
                            }
                            for req in &mut turn.requests {
                                if req.state == RequestState::Waiting
                                    && (req.private() || req.subagent.as_ref().is_some_and(|s| gone.contains(s)))
                                {
                                    req.state = RequestState::Withdrawn;
                                    req.secret = None;
                                    req.sending = None;
                                    changed = true;
                                }
                            }
                        }
                    }
                } else if self.thread.is_some() {
                    self.clear_thread();
                    self.working_before_disconnect = None;
                    changed = true;
                } else {
                    self.working_before_disconnect = None;
                }
                changed
            }
            AgentEvent::Disconnected => {
                for (_, launch) in self.launches_mut() {
                    if matches!(launch, ImageLaunch::Opening(_)) {
                        *launch = ImageLaunch::Unavailable;
                    }
                }
                self.loading = false;
                let changed = self.connected
                    || self.sends_unanswered()
                    || self.lever_version.is_some()
                    || self.harness_started
                    || !self.harnesses.is_empty()
                    || !self.commands.is_empty()
                    || self.thread_commands.is_some()
                    || self.no_harness
                    || self.missing_model.is_some()
                    || self.modes_loading
                    || self.thread_mark != Mark::Idle;
                if self.working()
                    && let Some(thread) = self.thread.clone()
                {
                    self.working_before_disconnect = Some(thread);
                }
                self.watching = false;
                self.working_threads.clear();
                self.waiting_threads.clear();
                if self.threads.iter().any(|row| !row.decisions.is_empty()) {
                    for row in Arc::make_mut(&mut self.threads)
                        .iter_mut()
                        .filter(|row| !row.decisions.is_empty())
                    {
                        row.waiting = false;
                        row.pending.clear();
                        row.result_on_hold = false;
                        row.decisions.clear();
                    }
                }
                self.waits = Default::default();
                self.modes_loading = false;
                self.modes_error = None;
                self.offer_known = false;
                self.offer_unsupported = false;
                self.sign_in_launched = false;
                self.efforts.clear();
                self.commands.clear();
                self.thread_commands = None;
                self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                self.thread_instance.suggestion = None;
                self.connected = false;
                self.sending.unanswered.clear();
                self.sending.opening.clear();
                self.active_turn = None;
                self.lever_version = None;
                self.harness_started = false;
                self.harnesses.clear();
                self.enabled_instance_ids.clear();
                self.instances.reset();
                self.instance_offers.clear();
                if !self.destination_chosen() {
                    self.pending_instance = None;
                }
                self.default_instance = None;
                self.server_last_pick = LastPick::default();
                self.offer_instance = None;
                self.free_hosted_models = false;
                self.models_chosen = false;
                self.no_harness = false;
                self.missing_model = None;
                self.thread_mark = Mark::Idle;
                changed
            }
            AgentEvent::PromptSuggestion { thread, turn, text } => {
                if self.thread() != Some(&thread)
                    || self
                        .current_record()
                        .is_none_or(|t| t.turn != turn || !matches!(t.state, TurnState::Done))
                {
                    return false;
                }
                self.thread_instance.suggestion =
                    text.map(|text| crowbar_protocol::lever::PromptSuggestion { turn, text });
                true
            }
            AgentEvent::Status(status) => self.apply_status(status),
            AgentEvent::Recovered(ref resumed) if self.thread.as_deref() != Some(resumed.thread.as_str()) => false,
            AgentEvent::Resumed(resumed) | AgentEvent::Recovered(resumed) => {
                self.error = (self.loading
                    && self.thread_instance.needs_history
                    && resumed.needs_history
                    && self.thread() == Some(&resumed.thread))
                .then(|| "The latest messages are unavailable. Try loading history again.".into());
                self.instances.clear_delegate_targets();
                self.apply_resumed(resumed, drawer_up);
                true
            }
            AgentEvent::EarlierTurns {
                thread,
                mut turns,
                more,
            } => {
                let Some(before) = self.earlier_before() else {
                    return false;
                };
                if self.thread() != Some(thread.as_str())
                    || turns.last().is_some_and(|turn| turn.turn != before - 1)
                    || !turns.windows(2).all(|pair| pair[0].turn < pair[1].turn)
                {
                    return false;
                }
                self.thread_instance.reached_start = !more || turns.is_empty();
                if let Some(first) = turns.first() {
                    self.thread_instance.earlier_tasks.retain(|task| task.turn < first.turn);
                    turns.append(&mut self.turns);
                    self.turns = turns;
                }
                true
            }
            AgentEvent::Sent { thread, turn } => {
                let from = self.send_that_became(&thread).map(|sent| sent.thread.clone());
                let sent = from
                    .and_then(|from| self.end_sending(from.as_deref()))
                    .map(|sent| sent.message)
                    .filter(|_| self.thread().is_none_or(|current| current == thread));
                self.working_before_disconnect = None;
                if self.thread.as_deref() != Some(thread.as_str()) {
                    self.turns.clear();
                    self.title = None;
                    let start = self.resolved_start();
                    let access_source = self
                        .access_source()
                        .filter(|_| self.thread.is_none() && !self.in_side());
                    self.cwd.choice = if self.thread.is_none()
                        && sent.is_some()
                        && !self.in_side()
                        && !self.threads.iter().any(|row| row.thread == thread)
                    {
                        FolderChoice::Sent(self.draft_project().map(|project| project.id.clone()))
                    } else {
                        FolderChoice::Unset
                    };
                    self.mode = start.mode.filter(|_| !self.in_side());
                    let target = start.instance;
                    let side = self.side_draft().map(|source| {
                        self.threads
                            .iter()
                            .find(|t| t.thread == thread)
                            .and_then(|t| t.side.clone())
                            .unwrap_or_else(|| {
                                Box::new(crowbar_protocol::lever::SideOrigin {
                                    turn: self
                                        .threads
                                        .iter()
                                        .find(|t| t.thread == source.thread)
                                        .map_or(0, |t| t.turns),
                                    thread: source.thread.clone(),
                                    independent: false,
                                    context: crowbar_protocol::lever::SideContext::Checking,
                                })
                            })
                    });
                    self.thread_instance.clear();
                    self.thread_instance.side = side;
                    self.thread_instance.set_target(target.clone());
                    self.thread_instance.access_source = access_source;
                    self.thread_instance.session = target;
                    self.thread_harness_name = self
                        .thread_instance
                        .as_deref()
                        .and_then(|id| self.instances.iter().find(|i| i.config.id == id))
                        .map(|i| i.config.name.clone());
                    self.model = start.model;
                    self.effort = start.effort;
                    self.thread_instance.switches = start.switches;
                    self.pending_instance = None;
                    self.pending_model = None;
                    self.pending_effort = None;
                    self.new_thread.switches.clear();
                    self.thread_commands = None;
                    self.pending_mode = None;
                } else {
                    self.pending_instance = None;
                }
                self.turn_began(turn);
                if let Some(message) = sent
                    && !message.is_empty()
                    && self.turns.last().is_none_or(|t| t.turn < turn)
                {
                    if self.thread.is_none() && !self.in_side() {
                        self.title = message
                            .lines()
                            .next()
                            .map(|line| line.trim().chars().take(80).collect());
                    }
                    self.live_turn(turn).message = message.to_string();
                }
                self.thread = Some(thread);
                self.new_thread.project = None;
                self.error = None;
                self.missing_model = None;
                true
            }
            AgentEvent::Message {
                thread,
                turn,
                text,
                origin,
                images,
                documents,
                delegate,
                sender,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.turn_began(turn);
                let from_harness = matches!(origin, Some(TurnOrigin::Harness | TurnOrigin::PrivateInput));
                let from_wait = origin == Some(TurnOrigin::Wait);
                let from_task = origin == Some(TurnOrigin::TaskResult);
                let assignment = origin.as_ref().is_some_and(TurnOrigin::is_assignment);
                let existing = self.live_turn(turn);
                existing.message = text;
                existing.from_wait = from_wait;
                existing.from_task = from_task;
                existing.assignment = assignment;
                if !images.is_empty() {
                    existing.images = images;
                }
                if !documents.is_empty() {
                    existing.documents = documents;
                }
                if delegate.is_some() {
                    existing.delegate = delegate;
                }
                if sender.is_some() {
                    existing.sender = sender;
                }
                if from_harness {
                    existing.from_harness = true;
                    existing.state = TurnState::Working;
                    existing.ended = None;
                }
                self.error = None;
                true
            }
            AgentEvent::TurnChanges { thread, turn, changes } => {
                if self.thread() != Some(&thread) {
                    return false;
                }
                self.turns
                    .iter_mut()
                    .find(|t| t.turn == turn)
                    .is_some_and(|t| t.changes.replace(changes) != Some(changes))
            }
            AgentEvent::TurnShares { thread, turn, shares } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.shares = shares;
                    true
                } else {
                    false
                }
            }
            AgentEvent::MessageSaved { thread, .. } => {
                self.end_sending(Some(&thread));
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.error = None;
                true
            }
            AgentEvent::Queued { thread, turn, queued } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let gone = matches!(queued.state, QueuedState::Sent | QueuedState::Removed);
                match existing.queued.iter().position(|q| q.id == queued.id) {
                    Some(at) if gone => {
                        existing.queued.remove(at);
                    }
                    Some(at) => existing.queued[at] = queued,
                    None if gone => {}
                    None => existing.queued.push(queued),
                }
                true
            }
            AgentEvent::Steered {
                thread,
                turn,
                queued,
                mut steer,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.queued.retain(|waiting| Some(&waiting.id) != queued.as_ref());
                    steer.at = existing.answer_bytes();
                    steer.seq = steer.seq.or_else(|| Some(existing.next_local_seq()));
                    existing.steered.push(steer);
                    return true;
                }
                false
            }
            AgentEvent::Text { thread, turn, text } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    if self.thread_instance.parent.is_some()
                        && let Some(bytes) = &mut existing.cut_answer
                    {
                        *bytes = bytes.saturating_add(text.len() as u64);
                    } else {
                        existing.answer.push_str(&text);
                    }
                    return true;
                }
                false
            }
            AgentEvent::GeneratedImageLaunch {
                thread,
                id,
                started,
                status,
            }
            | AgentEvent::VideoLaunch {
                thread,
                id,
                started,
                status,
            } => {
                if self.thread() != Some(&thread) {
                    return false;
                }
                let Some((_, launch)) = self
                    .launches_mut()
                    .find(|(known, launch)| *known == id && **launch == ImageLaunch::Opening(started))
                else {
                    return false;
                };
                *launch = status.into();
                true
            }
            AgentEvent::Video {
                thread,
                turn,
                message,
                video,
            } => {
                if self.thread() != Some(&thread) {
                    return false;
                }
                let Some(turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let Some((subagent, message)) = message else {
                    match turn.videos.iter_mut().find(|card| card.video.id == video.id) {
                        Some(card) => card.video = Arc::new(*video),
                        None => turn.videos.push((*video).into()),
                    }
                    return true;
                };
                let Some(sub) = turn.subagents.iter_mut().find(|sub| sub.id == subagent) else {
                    return false;
                };
                match sub.videos.iter_mut().find(|known| known.card.video.id == video.id) {
                    Some(known) => known.card.video = Arc::new(*video),
                    None => sub.videos.push(SubagentVideo {
                        message,
                        card: (*video).into(),
                    }),
                }
                true
            }
            AgentEvent::Act { thread, turn, mut act } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    let mut background = act.state == ActState::Background;
                    let done = act.state == ActState::Done;
                    // Anchor placeless acts at the current answer offset on first sight so updates stay put.
                    if let Some(existing_act) = existing_turn.acts.iter_mut().find(|a| a.id == act.id) {
                        act.at = act.at.or(existing_act.at);
                        act.seq = act.seq.or(existing_act.seq);
                        if act.detail.is_none() && matches!(act.state, ActState::Working | ActState::Pending) {
                            act.detail = existing_act.detail.take();
                        }
                        background |= existing_act.state == ActState::Background;
                        *existing_act = act;
                    } else {
                        act.at = act.at.or(Some(existing_turn.answer_bytes()));
                        act.seq = act.seq.or_else(|| Some(existing_turn.next_local_seq()));
                        existing_turn.acts.push(act);
                    }
                    if background && self.active_turn.is_none() {
                        self.thread_mark = self.mark_after_turn_ends(drawer_up, done);
                    }
                    return true;
                }
                false
            }
            AgentEvent::ActOutput {
                thread,
                turn,
                act,
                text,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) || text.is_empty() {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let Some(existing_act) = existing_turn.acts.iter_mut().find(|a| a.id == act) else {
                    return false;
                };
                if !matches!(existing_act.state, ActState::Working | ActState::Pending) {
                    return false;
                }
                existing_act.cut_bytes = None;
                let buf = existing_act.detail.get_or_insert_with(String::new);
                buf.push_str(&text);
                if buf.len() > MAX_LIVE_ACT_OUTPUT_BYTES {
                    let mut cut = buf.len() - MAX_LIVE_ACT_OUTPUT_BYTES;
                    while cut < buf.len() && !buf.is_char_boundary(cut) {
                        cut += 1;
                    }
                    buf.drain(..cut);
                }
                true
            }
            AgentEvent::Thought {
                thread,
                turn,
                thought,
                text,
                at,
                seq,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.thoughts.iter_mut().find(|t| t.id == thought) {
                    if let Some(bytes) = &mut existing.cut_bytes {
                        *bytes = bytes.saturating_add(text.len() as u64);
                    } else {
                        existing.text.push_str(&text);
                    }
                    if existing.seq.is_none() {
                        existing.seq = seq;
                    }
                } else {
                    let pos = at.or_else(|| Some(existing_turn.answer_bytes()));
                    let seq = seq.or_else(|| Some(existing_turn.next_local_seq()));
                    existing_turn.thoughts.push(Thought {
                        id: thought,
                        text,
                        at: pos,
                        seq,
                        cut_bytes: None,
                    });
                }
                true
            }
            AgentEvent::Compaction {
                thread,
                turn,
                mut compaction,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.compactions.iter_mut().find(|c| c.id == compaction.id) {
                    compaction.at = compaction.at.or(existing.at);
                    compaction.seq = compaction.seq.or(existing.seq);
                    compaction.started = compaction.started.or(existing.started);
                    *existing = compaction;
                } else {
                    compaction.at = compaction.at.or_else(|| Some(existing_turn.answer_bytes()));
                    compaction.seq = compaction.seq.or_else(|| Some(existing_turn.next_local_seq()));
                    existing_turn.compactions.push(compaction);
                }
                true
            }
            AgentEvent::Note { thread, turn, note } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    if let Some(existing_note) = existing_turn.notes.iter_mut().find(|n| n.id == note.id) {
                        existing_note.text = note.text;
                    } else {
                        existing_turn.notes.push(note);
                    }
                    return true;
                }
                false
            }
            AgentEvent::NoteGone { thread, turn, note } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let before = turn.notes.len();
                turn.notes.retain(|kept| kept.id != note);
                turn.notes.len() != before
            }
            AgentEvent::Request { thread, turn, request } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.requests.iter_mut().find(|r| r.id == request.id) {
                    *existing = request;
                } else {
                    existing_turn.requests.push(request);
                }
                true
            }
            AgentEvent::ShareRequest { thread, turn, request } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.share_requests.iter_mut().find(|r| r.id == request.id) {
                    *existing = request;
                } else {
                    existing_turn.share_requests.push(request);
                }
                true
            }
            AgentEvent::Task { thread, mut task } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let is_earlier = self.turns.first().is_some_and(|first| task.turn < first.turn);
                let (tasks, anchor) = if is_earlier {
                    (&mut self.thread_instance.earlier_tasks, None)
                } else if let Some(turn) = self.turns.iter_mut().find(|turn| turn.turn == task.turn) {
                    let has_timeline_context = turn.answer_bytes() > 0
                        || !turn.acts.is_empty()
                        || !turn.thoughts.is_empty()
                        || !turn.compactions.is_empty()
                        || turn.subagents.iter().any(|sub| sub.at.is_some() || sub.seq.is_some());
                    let anchor = has_timeline_context.then(|| (turn.answer_bytes() as u64, turn.next_local_seq()));
                    (&mut turn.tasks, anchor)
                } else {
                    return false;
                };
                if let Some(existing) = tasks.iter_mut().find(|old| old.id == task.id) {
                    if task.at.is_none() {
                        task.at = existing.at;
                    }
                    if task.seq.is_none() {
                        task.seq = existing.seq;
                    }
                    if !task.supersedes(existing) {
                        return false;
                    }
                    *existing = task;
                } else {
                    if let Some((fallback_at, fallback_seq)) = anchor {
                        task.at = task.at.or(Some(fallback_at));
                        task.seq = task.seq.or(Some(fallback_seq));
                    }
                    if let Some(start) = tasks.iter().position(|old| old.group == task.group) {
                        let offset = tasks[start..]
                            .iter()
                            .take_while(|old| old.group == task.group && old.position < task.position)
                            .count();
                        tasks.insert(start + offset, task);
                    } else {
                        let after = tasks.partition_point(|old| old.turn <= task.turn);
                        tasks.insert(after, task);
                    }
                }
                true
            }
            AgentEvent::Subagent {
                thread,
                turn,
                mut subagent,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let previous = self.turns.iter_mut().filter(|t| t.turn != turn).find_map(|old| {
                    let index = old.subagents.iter().position(|s| s.id == subagent.id)?;
                    let requests = old
                        .requests
                        .extract_if(.., |req| req.subagent.as_ref() == Some(&subagent.id))
                        .collect::<Vec<_>>();
                    Some((old.subagents.remove(index), requests))
                });
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return previous.is_some();
                };
                if let Some((mut row, requests)) = previous {
                    row.at = subagent.at;
                    row.seq = subagent.seq;
                    existing_turn.subagents.push(row);
                    existing_turn.requests.extend(requests);
                }
                let is_working = subagent.state.is_working();
                let is_done = matches!(subagent.state, SubagentState::Done);
                if let Some(existing) = existing_turn.subagents.iter_mut().find(|s| s.id == subagent.id) {
                    if !subagent.title.trim().is_empty() {
                        existing.title = subagent.title;
                    }
                    existing.parent = subagent.parent.or_else(|| existing.parent.take());
                    existing.controls = subagent.controls;
                    existing.state = subagent.state;
                    if subagent.started.is_some() {
                        existing.started = subagent.started;
                    }
                    if subagent.ended.is_some() {
                        existing.ended = subagent.ended;
                    } else if is_working {
                        existing.ended = None;
                    }
                    if existing.at.is_none() {
                        existing.at = subagent.at;
                    }
                    if existing.seq.is_none() {
                        existing.seq = subagent.seq;
                    }
                } else {
                    subagent.at = subagent.at.or_else(|| Some(existing_turn.answer_bytes()));
                    subagent.seq = subagent.seq.or_else(|| Some(existing_turn.next_local_seq()));
                    existing_turn.subagents.push(subagent);
                }
                if is_working {
                    self.thread_mark = Mark::Working;
                } else {
                    self.thread_mark = self.mark_after_turn_ends(drawer_up, is_done);
                }
                true
            }
            AgentEvent::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
                seq,
            } => {
                let Some(existing_sub) = self.subagent_mut(&thread, turn, &subagent) else {
                    return false;
                };
                if let Some(last) = existing_sub.messages.last_mut()
                    && last.role == role
                    && last.seq == seq
                {
                    last.text.push_str(&text);
                } else {
                    existing_sub.messages.push(SubagentMessage {
                        role,
                        text,
                        seq,
                        videos: Vec::new(),
                    });
                }
                true
            }
            AgentEvent::SubagentAct {
                thread,
                turn,
                subagent,
                mut act,
            } => {
                let Some(existing_sub) = self.subagent_mut(&thread, turn, &subagent) else {
                    return false;
                };
                let mut background = act.state == ActState::Background;
                let done = act.state == ActState::Done;
                // Anchor placeless subagent acts at the current answered offset so updates stay put.
                if let Some(existing_act) = existing_sub.acts.iter_mut().find(|a| a.id == act.id) {
                    background |= existing_act.state == ActState::Background;
                    act.at = act.at.or(existing_act.at);
                    act.seq = act.seq.or(existing_act.seq);
                    *existing_act = act;
                } else {
                    act.at = act.at.or(Some(existing_sub.answered_len()));
                    existing_sub.acts.push(act);
                }
                if background && self.active_turn.is_none() {
                    self.thread_mark = self.mark_after_turn_ends(drawer_up, done);
                }
                true
            }
            AgentEvent::ThreadUpdated {
                thread,
                title,
                cwd,
                instance,
                session_instance,
                harness_name,
                mode,
                access_source,
                model,
                effort,
                switches,
                pending_move,
            } => {
                let mut changed = false;
                if let Some(summary) = Arc::make_mut(&mut self.threads).iter_mut().find(|t| t.thread == thread) {
                    if let Some(ref title_val) = title
                        && summary.title != *title_val
                    {
                        summary.title.clone_from(title_val);
                        changed = true;
                    }
                    if let Some(ref cwd_val) = cwd
                        && summary.cwd != *cwd_val
                    {
                        summary.cwd.clone_from(cwd_val);
                        changed = true;
                    }
                    if let Some(ref inst_val) = instance
                        && summary.instance.as_deref() != Some(inst_val.as_str())
                    {
                        summary.instance = Some(inst_val.clone());
                        changed = true;
                    }
                    if let Some(ref name_val) = harness_name
                        && summary.harness_name.as_deref() != Some(name_val.as_str())
                    {
                        summary.harness_name = Some(name_val.clone());
                        changed = true;
                    }
                    if let Some(ref mode_val) = mode
                        && summary.mode.as_deref() != Some(mode_val.as_str())
                    {
                        summary.mode = Some(mode_val.clone());
                        changed = true;
                    }
                    if let Some(ref model_val) = model
                        && summary.model.as_deref() != Some(model_val.as_str())
                    {
                        summary.model = Some(model_val.clone());
                        changed = true;
                    }
                    if let Some(ref effort_val) = effort
                        && summary.effort != *effort_val
                    {
                        summary.effort.clone_from(effort_val);
                        changed = true;
                    }
                }
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return changed;
                }
                let prev_active = self.active_instance().map(str::to_string);
                if let Some(cwd) = cwd {
                    if self.cwd() == Some(cwd.as_str()) {
                        self.forget_folder_catalog();
                    } else {
                        self.set_cwd(Some(cwd));
                    }
                    changed = true;
                }
                let mut instance_changed = false;
                if let Some(instance) = instance
                    && self.thread_instance.as_deref() != Some(instance.as_str())
                {
                    self.thread_instance.set_target(Some(instance));
                    self.thread_commands = None;
                    instance_changed = true;
                    changed = true;
                }
                if let Some(session_inst) = session_instance {
                    changed |= self.set_session_instance(session_inst);
                }
                if let Some(harness_name) = harness_name {
                    if self.thread_harness_name.as_deref() != Some(harness_name.as_str()) {
                        self.thread_harness_name = Some(harness_name);
                        changed = true;
                    }
                } else if instance_changed
                    && let Some(tid) = self.thread_instance.as_deref()
                    && let Some(inst) = self.instances.iter().find(|i| i.config.id == tid)
                {
                    self.thread_harness_name = Some(inst.config.name.clone());
                }
                if let Some(model) = model
                    && self.model.as_deref() != Some(model.as_str())
                {
                    self.model = Some(model);
                    changed = true;
                }
                if let Some(effort) = effort
                    && self.effort != effort
                {
                    self.effort = effort;
                    changed = true;
                }
                if let Some(switches) = switches
                    && self.thread_instance.switches != switches
                {
                    self.thread_instance.switches = switches;
                    changed = true;
                }
                if let Some(title) = title {
                    let next = if title.is_empty() { None } else { Some(title) };
                    if self.title != next {
                        self.title = next;
                        changed = true;
                    }
                }
                if let Some(mode) = mode
                    && (self.mode.as_deref() != Some(mode.as_str())
                        || self.thread_instance.access_source != access_source)
                {
                    self.thread_instance.access_source = access_source;
                    self.mode = Some(mode);
                    changed = true;
                }
                if let Some(next_pending) = pending_move {
                    changed |= self.apply_pending_move_update(next_pending);
                }
                self.reset_catalog_for_instance_switch(prev_active);
                changed
            }
            AgentEvent::ThreadMoved { thread, moved } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.thread_instance.suggestion = None;
                self.apply_thread_moved(moved)
            }
            AgentEvent::ProjectMade { thread, cwd, .. } => {
                self.loading &= self.thread.as_deref() != Some(thread.as_str());
                self.error = None;
                if let Some(summary) = Arc::make_mut(&mut self.threads).iter_mut().find(|t| t.thread == thread) {
                    summary.cwd.clone_from(&cwd);
                }
                if self.thread.as_deref() == Some(thread.as_str()) {
                    self.set_cwd(Some(cwd));
                }
                true
            }
            AgentEvent::ForkFolder { thread, cwd, copy } => {
                if let Some(row) = Arc::make_mut(&mut self.threads)
                    .iter_mut()
                    .find(|row| row.thread == thread)
                {
                    row.cwd.clone_from(&cwd);
                    if let Some(fork) = &mut row.fork {
                        fork.copy = copy;
                    }
                }
                if self.thread.as_deref() == Some(&thread) {
                    self.set_cwd(Some(cwd));
                }
                true
            }
            AgentEvent::PairedThreads { .. }
            | AgentEvent::LinkedProject { .. }
            | AgentEvent::LaunchFinished { .. }
            | AgentEvent::Forked { .. }
            | AgentEvent::CopiesChecked { .. }
            | AgentEvent::ProjectCopies { .. }
            | AgentEvent::CopyFinished { .. }
            | AgentEvent::CopyFound(_)
            | AgentEvent::WorkFolder { .. }
            | AgentEvent::Dirs(_)
            | AgentEvent::Projects(..)
            | AgentEvent::ProjectSaved(_)
            | AgentEvent::Goals(_)
            | AgentEvent::Notes(_)
            | AgentEvent::FilesEdited(_)
            | AgentEvent::ProjectArchivePreview(_)
            | AgentEvent::ProjectArchived { .. }
            | AgentEvent::ProjectUpdated { .. }
            | AgentEvent::CloneChecked(..)
            | AgentEvent::CloneFinished(..) => false,
            AgentEvent::ModeSet { thread, mode } => {
                if self.thread.as_deref() != Some(thread.as_str())
                    || (self.mode.as_deref() == Some(mode.as_str()) && self.thread_instance.access_source.is_none())
                {
                    return false;
                }
                self.thread_instance.access_source = None;
                self.mode = Some(mode);
                self.instances.clear_delegate_targets();
                true
            }
            AgentEvent::DefaultMode(mode) => {
                if self.new_thread.settings.mode.as_deref() == Some(mode.as_str())
                    && self.default_mode.as_deref() == Some(mode.as_str())
                {
                    return false;
                }
                self.new_thread.settings.mode = Some(mode.clone());
                self.default_mode = Some(mode);
                true
            }
            AgentEvent::Catalog { scope, instance, reply } => {
                if self.catalog_scope() != scope || !self.connected {
                    return false;
                }
                match *reply {
                    AgentEvent::Error { code, message, .. } => {
                        if instance.is_some() && instance.as_deref() != self.active_instance() {
                            return false;
                        }
                        self.modes_loading = false;
                        self.modes_error = Some(super::CatalogError {
                            message: message.clone(),
                            project: code == ErrorCode::ProjectError,
                        });
                        if self.destination_chosen() {
                            self.error = Some(message);
                        }
                        true
                    }
                    AgentEvent::Offer(mut offer) => {
                        self.filter_project_offer(&mut offer, scope.hidden_project_model);
                        self.apply_event(AgentEvent::Offer(offer), drawer_up)
                    }
                    event => self.apply_event(event, drawer_up),
                }
            }
            AgentEvent::HomeOffer(offer) | AgentEvent::Offer(offer) => {
                self.remember_model_names(&offer);
                if let Some(ref offer_inst) = offer.instance
                    && let Some(active) = self.active_instance()
                    && offer_inst != active
                {
                    if self
                        .instances
                        .iter()
                        .any(|i| i.config.id == *offer_inst && i.config.enabled)
                    {
                        let changed = self.instance_offers.get(offer_inst) != Some(&offer);
                        self.instance_offers.insert(offer_inst.clone(), offer);
                        return changed;
                    }
                    return false;
                }
                if let Some(ref offer_inst) = offer.instance {
                    self.instance_offers.insert(offer_inst.clone(), offer.clone());
                }
                let was_choosing = self.needs_model_choice();
                self.modes_loading = false;
                self.modes_error = None;
                let prev_ids: Vec<String> = self.models.iter().map(|m| m.id.clone()).collect();
                self.offer_instance = offer.instance;
                self.modes = offer.modes;
                if !self.destination_chosen()
                    && !self.configured_access(self.active_instance())
                    && !self.modes.is_empty()
                    && self.pending_mode.as_deref().is_some_and(|m| {
                        !crowbar_protocol::lever::is_auto_mode(m) && !self.modes.iter().any(|o| o.id == m)
                    })
                {
                    self.pending_mode = None;
                }
                self.models = offer.models;
                self.default_model = offer.default_model;
                self.free_hosted_models = offer.free_hosted_models;
                self.steering = offer.steering;
                self.offer_known = true;
                self.offer_unsupported = !offer.supported;
                let other_instance_ready = self.instances.iter().any(|i| {
                    i.config.enabled
                        && Some(i.config.id.as_str()) != self.offer_instance.as_deref()
                        && matches!(
                            i.state.for_work(i.config.kind),
                            InstanceState::Ready | InstanceState::SignedIn
                        )
                }) || self.instance_offers.iter().any(|(id, cached)| {
                    Some(id.as_str()) != self.offer_instance.as_deref() && !cached.models.is_empty()
                });
                self.models_chosen =
                    !offer.supported || !self.models.is_empty() || self.free_hosted_models || other_instance_ready;
                let new_ids: Vec<String> = self.models.iter().map(|m| m.id.clone()).collect();
                if new_ids != prev_ids {
                    let target_inst = self.offer_instance.as_deref();
                    self.efforts.retain(|(inst, id), _| {
                        inst.as_deref() != target_inst || self.models.iter().any(|m| &m.id == id)
                    });
                }
                if !self.models.is_empty() {
                    self.missing_model = None;
                    self.error = None;
                    self.sign_in_launched = false;
                }
                if was_choosing && !self.needs_model_choice() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                }
                true
            }
            AgentEvent::FreeModels {
                instance,
                enabled,
                models_chosen,
            } => {
                if instance.is_some() && instance.as_deref() != self.last_pick_instance() {
                    return false;
                }
                let was_choosing = self.needs_model_choice();
                let next_chosen = models_chosen.unwrap_or(enabled || self.models_chosen);
                let changed = self.free_hosted_models != enabled || self.models_chosen != next_chosen;
                self.free_hosted_models = enabled;
                self.models_chosen = next_chosen;
                if enabled {
                    self.missing_model = None;
                    self.error = None;
                    self.sign_in_launched = false;
                }
                if changed {
                    self.offer_known = false;
                    self.offer_unsupported = false;
                    self.models.clear();
                    self.default_model = None;
                    if let Some(id) = instance {
                        self.instance_offers.remove(&id);
                        self.efforts.retain(|(inst, _), _| inst.as_deref() != Some(&id));
                    } else {
                        self.efforts.clear();
                    }
                    self.modes_loading = false;
                    self.modes_error = None;
                    self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                }
                if was_choosing && !self.needs_model_choice() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                }
                changed || was_choosing != self.needs_model_choice()
            }
            AgentEvent::Efforts {
                instance,
                model,
                efforts,
            } => {
                let is_active = instance.is_none() || instance.as_deref() == self.active_instance();
                if is_active && self.offer_known && self.shown_model().as_ref() == Some(&model) {
                    if self.error() == self.modes_error() {
                        self.error = None;
                    }
                    self.modes_error = None;
                }
                let key_instance = instance.or_else(|| self.active_instance().map(str::to_string));
                let key = (key_instance, model);
                let changed = self.efforts.get(&key) != Some(&efforts);
                self.efforts.insert(key, efforts);
                is_active && changed
            }
            AgentEvent::CommandFallback {
                thread,
                instance,
                commands,
            } => self.apply_commands(Some(thread), instance, commands, true),
            AgentEvent::Commands {
                thread,
                instance,
                commands,
                known,
            } => known && self.apply_commands(thread, instance, commands, false),
            AgentEvent::DelegateTargets {
                saved,
                key,
                parent_mode,
                capacity,
                targets,
            } => {
                if key != self.delegate_targets_key() {
                    return false;
                }
                self.instances
                    .set_delegate_targets(key, parent_mode, capacity, targets, saved)
            }
            AgentEvent::DelegateTargetsError { key, message } => {
                if key != self.delegate_targets_key() {
                    return false;
                }
                self.instances.set_delegate_targets_error(key, message)
            }
            AgentEvent::ModelSet {
                thread,
                model,
                instance,
                harness_name,
                mode,
            } => {
                let mut changed = false;
                if let Some(summary) = Arc::make_mut(&mut self.threads).iter_mut().find(|t| t.thread == thread) {
                    if summary.model.as_deref() != Some(model.as_str()) {
                        summary.model = Some(model.clone());
                        changed = true;
                    }
                    if let Some(ref inst) = instance
                        && summary.instance.as_deref() != Some(inst.as_str())
                    {
                        summary.instance = Some(inst.clone());
                        changed = true;
                    }
                    if let Some(ref name) = harness_name
                        && summary.harness_name.as_deref() != Some(name.as_str())
                    {
                        summary.harness_name = Some(name.clone());
                        changed = true;
                    }
                    if let Some(ref mode_val) = mode
                        && summary.mode.as_deref() != Some(mode_val.as_str())
                    {
                        summary.mode = Some(mode_val.clone());
                        changed = true;
                    }
                }
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return changed;
                }
                let prev_active = self.active_instance().map(str::to_string);
                let mut instance_changed = false;
                if let Some(inst) = instance
                    && self.thread_instance.as_deref() != Some(inst.as_str())
                {
                    self.thread_instance.set_target(Some(inst));
                    self.thread_commands = None;
                    instance_changed = true;
                    changed = true;
                }
                if let Some(name) = harness_name {
                    if self.thread_harness_name.as_deref() != Some(name.as_str()) {
                        self.thread_harness_name = Some(name);
                        changed = true;
                    }
                } else if instance_changed
                    && let Some(tid) = self.thread_instance.as_deref()
                    && let Some(inst) = self.instances.iter().find(|i| i.config.id == tid)
                {
                    self.thread_harness_name = Some(inst.config.name.clone());
                }
                if self.model.as_deref() != Some(model.as_str()) {
                    self.model = Some(model);
                    changed = true;
                }
                if let Some(mode_val) = mode
                    && self.mode.as_deref() != Some(mode_val.as_str())
                {
                    self.thread_instance.access_source = None;
                    self.mode = Some(mode_val);
                    changed = true;
                }
                self.reset_catalog_for_instance_switch(prev_active);
                changed
            }
            AgentEvent::EffortSet { thread, effort } => {
                if self.thread.as_deref() != Some(thread.as_str()) || self.effort == effort {
                    return false;
                }
                self.effort = effort;
                true
            }
            AgentEvent::SwitchesSet { thread, switches } => {
                if self.thread.as_deref() != Some(thread.as_str()) || self.thread_instance.switches == switches {
                    return false;
                }
                self.thread_instance.switches = switches;
                true
            }
            AgentEvent::Waits(waits) => {
                let mut scheduled = false;
                for wait in &waits {
                    scheduled |= self.sending.retry_scheduled(wait);
                }
                self.waits.replace(waits) || scheduled
            }
            AgentEvent::WaitChanged { ended, wait } => {
                let scheduled = !ended && self.sending.retry_scheduled(&wait);
                self.waits.update(ended, wait) || scheduled
            }
            AgentEvent::Activity { working, waiting } => {
                let was_busy = self.watching && (!self.working_threads.is_empty() || !self.waiting_threads.is_empty());
                let busy = !working.is_empty() || !waiting.is_empty();
                if was_busy && !busy && !drawer_up {
                    self.thread_mark = Mark::Done;
                } else if busy && self.thread_mark != Mark::Working {
                    self.thread_mark = Mark::Idle;
                }
                let changed = !self.watching || self.working_threads != working || self.waiting_threads != waiting;
                self.watching = true;
                self.working_threads = working;
                self.waiting_threads = waiting;
                changed
            }
            AgentEvent::Done { thread, turn } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Done;
                    existing.ended.get_or_insert_with(unix_now);
                }
                self.turn_ended(turn, drawer_up, true);
                true
            }
            AgentEvent::Stopped { thread, turn } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Stopped;
                    existing.ended.get_or_insert_with(unix_now);
                }
                self.turn_ended(turn, drawer_up, false);
                true
            }
            AgentEvent::Failed {
                thread,
                turn,
                message,
                failure,
                retry,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Failed(calm_turn_error(&message));
                    existing.failure = failure;
                    existing.retry = retry;
                    existing.ended.get_or_insert_with(unix_now);
                }
                self.turn_ended(turn, drawer_up, false);
                true
            }
            AgentEvent::Interrupted {
                thread,
                turn,
                failure,
                retry,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Interrupted;
                    existing.failure = failure;
                    existing.retry = retry;
                    existing.ended.get_or_insert_with(unix_now);
                }
                self.turn_ended(turn, drawer_up, false);
                true
            }
            AgentEvent::Instances(snapshot) => {
                let was_first_run = self.needs_first_run_card();
                let prev_active = self.active_instance().map(str::to_string);
                let prev_default = self.default_instance.clone();
                let enabled_ids: Vec<String> = snapshot
                    .instances
                    .iter()
                    .filter(|i| i.config.enabled)
                    .map(|i| i.config.id.clone())
                    .collect();
                let enabled_names: Vec<String> = snapshot
                    .instances
                    .iter()
                    .filter(|i| i.config.enabled)
                    .map(|i| i.config.name.clone())
                    .collect();
                let sign_in: super::SignInChecks = snapshot
                    .instances
                    .iter()
                    .filter(|i| i.config.enabled)
                    .map(|i| (i.config.id.as_str(), i.state))
                    .collect();
                let keep_choice = self.models_chosen && sign_in.pending.iter().any(|id| self.instances.checking(id));
                let no_harness = enabled_names.is_empty();
                let mut changed = !self.instances.known()
                    || self.harnesses != enabled_names
                    || self.enabled_instance_ids != enabled_ids
                    || self.instances.as_slice() != snapshot.instances.as_slice()
                    || self.no_harness != no_harness
                    || self.new_thread.settings != snapshot.new_thread
                    || self.settings_error != snapshot.settings_error;
                let owner = self.offer_instance.as_ref().or(prev_active.as_ref());
                let unavailable = owner.map_or(no_harness, |id| !enabled_ids.contains(id));
                let mut active_offer_invalidated =
                    unavailable && (self.offer_known || self.modes_loading || !self.models.is_empty());
                let mut catalog_invalidated = active_offer_invalidated;
                for next in &snapshot.instances {
                    if prev_active.as_deref() == Some(&next.config.id) && !next.config.prompt_suggestions {
                        self.thread_instance.suggestion = None;
                    }
                    let prev = self.instances.iter().find(|p| p.config.id == next.config.id);
                    let offer_changed = match prev {
                        Some(old) => {
                            old.config.kind != next.config.kind
                                || old.config.models != next.config.models
                                || old.config.free_hosted_models != next.config.free_hosted_models
                                || old.config.program != next.config.program
                                || old.config.config_dir != next.config.config_dir
                                || old.config.args != next.config.args
                                || old.config.env != next.config.env
                                || old.state != next.state
                                || (!old.config.enabled && next.config.enabled)
                        }
                        None => next.config.enabled,
                    };
                    if offer_changed {
                        if self
                            .new_thread
                            .checked_hidden
                            .as_ref()
                            .is_some_and(|(id, _)| id == &next.config.id)
                        {
                            self.new_thread.checked_hidden = None;
                        }
                        self.instance_offers.remove(&next.config.id);
                        self.efforts
                            .retain(|(inst, _), _| inst.as_deref() != Some(next.config.id.as_str()));
                        catalog_invalidated = true;
                        if owner == Some(&next.config.id) {
                            active_offer_invalidated = true;
                        }
                    }
                }
                self.harnesses = enabled_names;
                self.enabled_instance_ids.clone_from(&enabled_ids);
                changed |= self.instances.update_sign_in(sign_in);
                self.instances.update(snapshot.instances.clone());
                if !self.destination_chosen()
                    && let Some(ref pending) = self.pending_instance
                    && !enabled_ids.iter().any(|id| id == pending)
                {
                    self.pending_instance = None;
                    self.pending_model = None;
                    self.pending_effort = None;
                    self.new_thread.switches.clear();
                    changed = true;
                }
                self.instance_offers.retain(|id, _| enabled_ids.iter().any(|e| e == id));
                self.no_harness = no_harness;
                let next_models_chosen = keep_choice || self.compute_models_chosen_from_instances();
                if self.models_chosen != next_models_chosen {
                    self.models_chosen = next_models_chosen;
                    changed = true;
                }
                self.settings_error = snapshot.settings_error;
                changed |= self.apply_new_thread_defaults(&snapshot.new_thread, &snapshot.last_pick, None);
                if let Some(inst) = self.active_free_models_instance()
                    && self.free_hosted_models != inst.config.free_hosted_models
                {
                    self.free_hosted_models = inst.config.free_hosted_models;
                    changed = true;
                }
                let pinned_fell_back = self.new_thread.settings.instance.is_some()
                    && self.default_instance.is_some()
                    && self.new_thread.settings.instance != self.default_instance;
                if (pinned_fell_back
                    || (prev_default != self.default_instance
                        && self.new_thread.settings.model.is_none()
                        && self.server_last_pick.instance != self.default_instance))
                    && (self.last_model.is_some() || self.last_effort.is_some())
                {
                    self.last_model = None;
                    self.last_effort = None;
                    changed = true;
                }
                if active_offer_invalidated {
                    self.offer_known = false;
                    self.offer_unsupported = false;
                    self.models.clear();
                    self.modes.clear();
                    self.default_model = None;
                    self.modes_loading = false;
                    self.modes_error = None;
                }
                self.reset_catalog_for_instance_switch(prev_active);
                if catalog_invalidated {
                    self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                    changed = true;
                }
                if was_first_run && !self.needs_first_run_card() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                    changed = true;
                }
                if let Some(tid) = self.thread_instance.as_deref()
                    && let Some(inst) = snapshot.instances.iter().find(|i| i.config.id == tid)
                    && self.thread_harness_name.as_deref() != Some(inst.config.name.as_str())
                {
                    self.thread_harness_name = Some(inst.config.name.clone());
                    changed = true;
                }
                changed
            }
            // Row/title refusals surface the error without interrupting in-flight state in the open thread.
            AgentEvent::RowRefused { message, .. } => {
                self.error = Some(message);
                true
            }
            AgentEvent::StillWaits => {
                let answered = self.sending.answered.take();
                self.loading &= answered.is_none() || answered != self.thread;
                true
            }
            AgentEvent::Kept { thread, .. } => {
                if self.thread.as_deref() == Some(thread.as_str()) {
                    self.loading = false;
                }
                true
            }
            AgentEvent::EndRefused { .. } => {
                let placed = self.placed(event);
                self.apply(placed, drawer_up)
            }
            AgentEvent::Error {
                code: ErrorCode::Working | ErrorCode::StorageError,
                message,
                request: Some(id),
            } if self.waits.is_session(&id) => {
                self.waits.refusal = Some((id, calm_turn_error(&message)));
                true
            }
            AgentEvent::Error { code, message, request } => {
                let refused = request
                    .as_deref()
                    .and_then(|key| self.unanswered_send(key))
                    .map(|sent| sent.thread.clone());
                let lost = (request.is_none() && code.as_str() == DISCONNECTED).then(|| self.thread.clone());
                let was_sending = refused
                    .or(lost)
                    .is_some_and(|from| self.end_sending(from.as_deref()).is_some());
                let refuses_view = was_sending || request.is_some() && request.as_deref() == self.thread();
                // Request-scoped `answer-share` errors return early so unrelated loading/sending state stays intact.
                if let Some(req_id) = request.as_deref().filter(|_| !refuses_view) {
                    let card_error = if code == ErrorCode::NoRequest {
                        "That request no longer waits for an answer.".to_string()
                    } else {
                        calm_turn_error(&message)
                    };
                    let mut matched_card = false;
                    for turn in &mut self.turns {
                        if let Some(req) = turn
                            .requests
                            .iter_mut()
                            .find(|r| r.id == req_id && (r.private() || r.chooses_thread() || r.suggests_note()))
                        {
                            req.sending = None;
                            if code == ErrorCode::NoRequest {
                                if req.state == RequestState::Waiting {
                                    req.state = RequestState::Withdrawn;
                                    req.secret = None;
                                    req.choice = None;
                                    req.note = None;
                                }
                                if let Some(choice) = &mut req.choice {
                                    choice.readable = false;
                                }
                                matched_card = true;
                            }
                        }
                        for share_req in &mut turn.share_requests {
                            if share_req.id == req_id {
                                share_req.sending = None;
                                share_req.error = Some(card_error.clone());
                                matched_card = true;
                            }
                        }
                    }
                    if !matched_card {
                        self.error = Some(card_error);
                    }
                    return true;
                }
                self.loading &= self.is_opening();
                let mut answering = false;
                for turn in &mut self.turns {
                    for request in &mut turn.requests {
                        answering |= request.sending.take().is_some();
                    }
                    for request in &mut turn.share_requests {
                        request.sending = None;
                    }
                }
                if self.modes_loading
                    && !was_sending
                    && !(matches!(code, ErrorCode::NoModel | ErrorCode::NoThread) || code.as_str() == DISCONNECTED)
                {
                    self.modes_loading = false;
                    self.modes_error = Some(super::CatalogError {
                        message: "Models and modes are not available right now.".into(),
                        project: false,
                    });
                    return true;
                }
                self.modes_loading = false;
                match code {
                    ErrorCode::NoModel => {
                        self.missing_model = Some(message);
                        self.error = None;
                    }
                    ErrorCode::NoThread => {
                        self.clear_thread();
                        self.working_before_disconnect = None;
                        self.error = None;
                    }
                    ErrorCode::MayRepeat => {
                        if let Some(index) = self.current_record_index()
                            && !self.turns[index].from_harness
                            && let Some(offer) = self.turns[index].retry.as_mut()
                        {
                            offer.ask = Some(message);
                        }
                        self.error = None;
                    }
                    ErrorCode::NoQueued => self.error = Some("That message no longer waits.".into()),
                    ErrorCode::NoRequest => {
                        self.error = Some("That request no longer waits for an answer.".into());
                    }
                    ErrorCode::InvalidMode if was_sending && self.thread().is_some() => {
                        self.error = Some("Choose access from the available modes before sending.".into());
                    }
                    ErrorCode::InvalidMode if self.task_parent().is_some() && !message.trim().is_empty() => {
                        self.error = Some(calm_turn_error(&message));
                    }
                    ErrorCode::InvalidMode => self.error = Some("The Agent does not offer that mode.".into()),
                    ErrorCode::InvalidModel => self.error = Some("The Agent does not offer that Model.".into()),
                    ErrorCode::InvalidEffort => {
                        self.error = Some("This thread's Model does not offer that effort.".into());
                    }
                    ErrorCode::Working if !answering => {
                        self.error = Some("The Agent is working on this thread. /stop ends the turn.".into());
                    }
                    _ => self.error = Some(calm_turn_error(&message)),
                }
                true
            }
        }
    }
}
