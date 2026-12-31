use super::*;

pub(super) fn server_config(server: &McpServerSpec) -> Value {
    let mut env: BTreeMap<_, _> = server.env.iter().cloned().collect();
    if server.name == mcp::MCP_SERVER_NAME {
        env.extend([mcp::only_meta_session_key("threadId")]);
    }
    json!({
        "command":server.command,"args":server.args,"env":env,
        "tool_timeout_sec":mcp::BRIDGE_LONG_CALL_TIMEOUT.as_secs()+5,
        "enabled":true
    })
}

impl Codex {
    pub(super) fn next_probe(&mut self) {
        let p = &mut self.protocol;
        while p.work.is_none() {
            let Some(probe) = p.probes.pop_front() else { return };
            match &probe {
                Work::Effort(target) if p.cwd == target.cwd && !p.models.is_empty() => {
                    p.report_efforts(target.clone());
                    continue;
                }
                Work::Effort(target) => p.cwd.clone_from(&target.cwd),
                Work::Probe(cwd) => p.cwd.clone_from(cwd),
                _ => {}
            }
            p.cursors.clear();
            p.pending.retain(|_, task| !matches!(task, Pending::Extra(_)));
            p.work = Some(probe);
            self.models(None);
            return;
        }
    }

    pub(super) fn receive(&mut self, frame: Frame) {
        if let Some(method) = frame.method {
            if let Some(id) = frame.id {
                self.request(id, &method, &frame.params);
            } else {
                self.notification(&method, &frame.params);
            }
            return;
        }
        let Some(id) = frame.id.and_then(|id| id.as_u64()) else {
            self.finish_fork_discard(DiscardEnd::Exited);
            self.process.refuse(MALFORMED);
            self.push_exited();
            return;
        };
        if id == 0 && !self.protocol.initialized {
            if frame.error.is_some() || !frame.result.is_object() {
                self.protocol.events.push(Event::InitializeFailed {
                    failure: "Codex could not initialize. Check its version and settings.".into(),
                });
            } else {
                queue_non_archive(
                    &mut self.process,
                    &mut self.protocol,
                    &json!({"method":"initialized","params":{}}),
                );
                self.protocol.initialized = true;
                self.protocol.events.push(Event::Initialized);
            }
            return;
        }
        let Some(task) = self.protocol.pending.remove(&id) else {
            return;
        };
        if let Err(message) = self.reply(id, task, frame.result, frame.error) {
            if matches!(self.protocol.work, Some(Work::Probe(_) | Work::Effort(_))) {
                self.protocol.models.clear();
            }
            if let Some(sid) = self.protocol.fork_candidate.take() {
                self.request_fork_discard(sid, message, AfterDiscard::Fail);
            } else {
                self.protocol.fail(message);
            }
        }
        self.next_probe();
    }

    fn reply(&mut self, id: u64, task: Pending, result: Value, error: Option<Value>) -> Result<(), Failure> {
        if matches!(task, Pending::BackgroundDiscard) {
            if let Some(archive) = self.protocol.background_archives.remove(&id)
                && (error.is_some() || !result.is_object())
            {
                self.protocol.push_abandoned_fork_archive(archive.session_id);
            }
            return Ok(());
        }
        if let Some(discard) = self.protocol.discarding_fork.as_ref() {
            match &discard.phase {
                DiscardPhase::AwaitingForkReply { open_id } if *open_id == id => {
                    let fork = self.protocol.fork.take();
                    let sid = (error.is_none() && result.is_object())
                        .then(|| {
                            fork.as_ref()
                                .and_then(|fork| fork::discard_id(fork, &result))
                                .map(str::to_string)
                        })
                        .flatten();
                    if let Some(sid) = sid {
                        if let Some(discard) = self.protocol.discarding_fork.as_mut() {
                            discard.phase = DiscardPhase::AwaitingApproval {
                                session_id: sid.clone(),
                            };
                        }
                        self.protocol.events.push(Event::CheckForkDiscard {
                            thread_id: self.protocol.thread.clone(),
                            session_id: sid,
                        });
                    } else {
                        self.finish_fork_discard(DiscardEnd::NoCandidate);
                    }
                }
                DiscardPhase::Archiving { request_id, .. } if *request_id == id => {
                    self.finish_fork_discard(if error.is_some() || !result.is_object() {
                        DiscardEnd::Failed
                    } else {
                        DiscardEnd::Done
                    });
                }
                _ => {}
            }
            return Ok(());
        }
        match task {
            Pending::Suggestion(..) if error.as_ref().is_some_and(unsupported) => {
                self.protocol.lose(Ability::Suggestions);
                return Ok(());
            }
            Pending::Suggestion(turn, expected) => {
                if error.is_none()
                    && result["sourceTurnId"] == expected
                    && let Some(session_id) = self.protocol.session.clone()
                    && let Some(text) = result["text"].as_str()
                {
                    self.protocol.events.push(Event::PromptSuggestion {
                        session_id,
                        turn,
                        text: Some(text.into()),
                    });
                }
                return Ok(());
            }
            Pending::Steer(steer, expected) | Pending::SteerHelper(steer, expected) => {
                let event = match error {
                    None if result["turnId"].as_str() == Some(expected.as_str()) => {
                        Event::SteerAnswered { steer, taken: Ok(()) }
                    }
                    Some(err) if unsupported(&err) => {
                        self.protocol.lose(Ability::Steering);
                        Event::SteerAnswered {
                            steer,
                            taken: Err(Ability::Steering.missing()),
                        }
                    }
                    Some(err) if invalid_request(&result, &err) => Event::SteerAnswered {
                        steer,
                        taken: Err("Codex refused to steer this turn.".into()),
                    },
                    _ => Event::SteerUncertain { steer },
                };
                self.protocol.events.push(event);
                return Ok(());
            }
            Pending::Extra(method) => {
                if error.is_none() {
                    self.observe(method, &result);
                } else if error.as_ref().is_some_and(unsupported)
                    && let Some(ability) = Ability::of(method)
                {
                    self.protocol.lose(ability);
                }
                return Ok(());
            }
            Pending::Compaction => {
                let missing = match &error {
                    Some(error) => unsupported(error),
                    None => review::feature_missing(&result, "async_compaction"),
                };
                if missing {
                    self.protocol.lose(Ability::BackgroundCompaction);
                }
                return Ok(());
            }
            Pending::StopNotice => {
                if error.as_ref().is_some_and(unsupported) {
                    self.protocol.lose(Ability::Steering);
                }
                return Ok(());
            }
            Pending::StopHelper(sid, run) => {
                if error.is_some()
                    && let Some(helper) = self.protocol.child_turns.get_mut(&sid)
                    && helper.run == run
                {
                    helper.stopping = false;
                    helper.stop_refused = true;
                    helper.stop_notice = None;
                    self.protocol.helper_controls_changed(sid);
                }
                return Ok(());
            }
            Pending::Interrupt | Pending::Unsubscribe | Pending::DiscardFork => return Ok(()),
            Pending::Turn(n) | Pending::Compact(n) | Pending::Settings(n, _) if self.protocol.turn != Some(n) => {
                return Ok(());
            }
            _ => {}
        }
        if let Some(error) = error {
            let prompt_refused =
                matches!(task, Pending::Turn(_)) && self.protocol.turn_id.is_none() && invalid_request(&result, &error);
            let without_fork = matches!(task, Pending::ForkScope | Pending::ForkTurns)
                || matches!(task, Pending::Open)
                    && self.protocol.fork.is_some()
                    && (unsupported(&error) || matches!(error["code"].as_i64(), Some(-32602..=-32601)));
            if without_fork {
                if unsupported(&error) {
                    self.protocol.lose(Ability::Forks);
                }
                return self.open(None);
            }
            if matches!(task, Pending::ForkGoal(_))
                && unsupported(&error)
                && let Some(sid) = self.protocol.fork_candidate.take()
            {
                self.protocol.lose(Ability::Forks);
                self.request_fork_discard(sid, "Lever could not start this thread from the fork. Send the message again to continue with its history.".into(), AfterDiscard::Reopen);
                return Ok(());
            }
            if unsupported(&error) {
                let ability = match task {
                    Pending::Settings(_, extras::SettingsChange::Planning(_)) => Ability::Planning,
                    Pending::Settings(_, extras::SettingsChange::Fast(_)) => Ability::Fast,
                    Pending::Compact(_) => Ability::Compaction,
                    Pending::History | Pending::Scope => Ability::SavedSessions,
                    Pending::Features(_) | Pending::LimitedFeatures(_) | Pending::LimitedTools(_) => {
                        Ability::ReadOnlyChecks
                    }
                    Pending::Requirements(_) if self.protocol.limited.is_some() => Ability::ReadOnlyChecks,
                    _ => Ability::Requests,
                };
                self.protocol.lose(ability);
                return Err(Failure {
                    prompt_refused,
                    ..ability.missing().into()
                });
            }
            let msg = error["message"].as_str().unwrap_or_default();
            if matches!(task, Pending::Open) && msg.contains("already has an active writer") {
                return Err("Close this session in the other Codex client, then send again. If the Codex daemon still holds it, wait for it to release the session.".into());
            }
            if matches!(task, Pending::Open)
                && self.protocol.limited.is_none()
                && self.protocol.loading.is_some()
                && (msg.to_ascii_lowercase().contains("thread not found") || msg.contains("no rollout found"))
            {
                self.protocol.offer_recovery();
                return Ok(());
            }
            return Err(Failure {
                prompt_refused,
                .."Codex refused the operation. Check this instance’s sign-in, settings and version. No message was retried.".into()
            });
        }
        if !result.is_object() {
            return Err("Codex returned a malformed response.".into());
        }
        match task {
            Pending::Models => {
                self.observe("model/list", &result);
                let models =
                    Vec::<Model>::deserialize(&result["data"]).map_err(|_| "Codex returned an invalid Model list.")?;
                self.protocol.models.extend(models);
                if let Some(cursor) = result["nextCursor"].as_str() {
                    self.protocol.advance(cursor)?;
                    self.models(Some(cursor));
                } else if let Some(Work::Effort(target)) = &self.protocol.work {
                    let target = target.clone();
                    self.protocol.work = None;
                    self.protocol.report_efforts(target);
                } else {
                    if let Some(limited) = &self.protocol.limited {
                        limited.check_models(&self.protocol.models)?;
                    }
                    self.config();
                }
            }
            Pending::Account => {
                let p = &mut self.protocol;
                let status =
                    setup::AccountResponse::deserialize(&result).map_err(|_| "Invalid Codex account response.")?;
                if !status.authenticated() {
                    return Err(format!(
                        "Sign in to this instance with crowbar-agent login --harness {}.",
                        p.instance
                    )
                    .into());
                }
                let identity = status.continuation_key(&p.store);
                if p.account.as_ref().is_some_and(|old| *old != identity) || p.loading.is_some() && p.account.is_none()
                {
                    return Err("This session belongs to a different Codex account, workspace or store. Restore its original instance and sign-in.".into());
                }
                p.account = Some(identity);
                if matches!(p.work, Some(Work::History)) {
                    self.scope();
                    return Ok(());
                }
                let params = p
                    .copies
                    .holding(&p.cwd)
                    .map_or_else(|| json!({"cwd":p.cwd,"includeLayers":true}), |copy| copy.query());
                self.call("config/read", params, Pending::Config);
            }
            Pending::Config => {
                self.observe("config/read", &result);
                let p = &mut self.protocol;
                if let Some(limited) = &mut p.limited {
                    limited.configure(&result["config"])?;
                }
                p.configured_instructions = result["config"]["developer_instructions"].as_str().map(str::to_owned);
                let copy = p.copies.holding(&p.cwd).map(|copy| copy.follow(&result)).transpose()?;
                let runs_hooks = matches!(p.work, Some(Work::Open { .. })) && p.limited.is_none() && !self.unsaved;
                let hooks = copy.as_ref().filter(|_| runs_hooks).and_then(InCopy::hooks_query);
                let access = Box::new(Access::read(&result)?.in_copy(copy).for_cwd(&p.cwd));
                if p.limited.is_some() {
                    self.call(
                        "experimentalFeature/list",
                        json!({"limit":1000}),
                        Pending::Features(access),
                    );
                } else if let Some(params) = hooks {
                    self.call("hooks/list", params, Pending::Hooks(access));
                } else {
                    self.requirements(access);
                }
                if matches!(self.protocol.work, Some(Work::Probe(_) | Work::Open { .. })) {
                    self.extras();
                }
            }
            Pending::Features(access) => {
                if let Some(limited) = &mut self.protocol.limited {
                    limited.turn_off(&result)?;
                }
                self.requirements(access);
            }
            Pending::Hooks(mut access) => {
                if let Some(copy) = access.copy_mut() {
                    copy.take_hooks(&result)?;
                }
                self.requirements(access);
            }
            Pending::Requirements(access) => {
                self.checked_access(*access, &result)?;
            }
            Pending::ForkScope => {
                let Some(fork) = &self.protocol.fork else { return Ok(()) };
                if let Some(params) = fork::history_query(fork, &self.protocol.cwd, &result) {
                    self.call("thread/turns/list", params, Pending::ForkTurns);
                } else {
                    self.open(None)?;
                }
            }
            Pending::ForkTurns => {
                let Some(fork) = &self.protocol.fork else { return Ok(()) };
                let last = result["data"]
                    .as_array()
                    .and_then(|turns| fork::verified_boundary(fork, turns));
                self.open(last)?;
            }
            Pending::ForkGoal(opened) => {
                if result.get("goal") != Some(&Value::Null) {
                    return Err(
                        "Codex could not confirm an independent fork without a goal. No message was sent.".into(),
                    );
                }
                self.verify_opened(*opened)?;
            }
            Pending::Scope => {
                let p = &mut self.protocol;
                let rows = result["data"]
                    .as_array()
                    .ok_or("Codex returned an invalid session list.")?;
                let found = rows
                    .iter()
                    .any(|row| row["id"].as_str() == p.loading.as_deref() && row["parentThreadId"].is_null());
                if !found {
                    if p.limited.is_none() && matches!(p.work, Some(Work::Open { .. })) && rows.is_empty() {
                        p.offer_recovery();
                        return Ok(());
                    }
                    return Err(
                        "Codex cannot find the session for this account. Check the instance and sign-in.".into(),
                    );
                }
                if matches!(p.work, Some(Work::History)) {
                    self.history_page(None);
                } else {
                    self.open(None)?;
                }
            }
            Pending::History => {
                let p = &mut self.protocol;
                if let Some(cursor) = discovery::append_history(&mut p.history, &result)? {
                    p.advance(&cursor)?;
                    self.history_page(Some(cursor));
                } else {
                    p.work = None;
                    p.loading = None;
                    p.events.push(Event::HistoryLoaded {
                        thread_id: p.thread.clone(),
                        history: std::mem::take(&mut p.history),
                        catalog: None,
                    });
                }
            }
            Pending::Settings(_, change) => {
                let text = self.protocol.extras.applied(change);
                self.protocol.note_planning();
                if matches!(change, SettingsChange::Fast(_)) {
                    self.protocol.events.push(Event::SwitchesChanged {
                        thread_id: self.protocol.thread.clone(),
                        typed: true,
                        note: None,
                    });
                }
                self.finish_control(text);
            }
            Pending::Open => {
                if let Some(fork) = &self.protocol.fork {
                    self.protocol.fork_candidate = fork::discard_id(fork, &result).map(str::to_string);
                    let sid = fork::verify(fork, &self.protocol.cwd, &result)?;
                    self.call(
                        "thread/goal/get",
                        json!({"threadId":sid}),
                        Pending::ForkGoal(Box::new(result)),
                    );
                } else {
                    self.verify_opened(result)?;
                }
            }
            Pending::LimitedFeatures(opened) => {
                let limited = self.protocol.limited.as_ref().ok_or("The read-only session ended.")?;
                limited.check_features(&result)?;
                self.list_limited_tools(opened);
            }
            Pending::LimitedTools(opened) => {
                let limited = self.protocol.limited.as_ref().ok_or("The read-only session ended.")?;
                match limited.check_tools(&result)? {
                    review::Tools::Verified => self.ready(&opened)?,
                    review::Tools::Starting => {
                        if let Some(opened) = self.protocol.bridge_start.hold(opened, limited.tools_failure())? {
                            self.list_limited_tools(opened);
                        }
                    }
                }
            }
            Pending::Instructions(opened) => self.ready(&opened)?,
            Pending::InCopy(opened) => {
                if let Some(copy) = self.protocol.access.as_mut().and_then(Access::copy_mut) {
                    copy.check_hooks(&result)?;
                }
                self.ready(&opened)?;
            }
            Pending::Turn(_) => self.bind_turn(required(&result["turn"], "id")?),
            Pending::Compact(_)
            | Pending::Suggestion(..)
            | Pending::Extra(_)
            | Pending::Compaction
            | Pending::Steer(..)
            | Pending::SteerHelper(..)
            | Pending::StopHelper(..)
            | Pending::StopNotice
            | Pending::Interrupt
            | Pending::Unsubscribe
            | Pending::DiscardFork
            | Pending::BackgroundDiscard => {}
        }
        Ok(())
    }

    fn verify_opened(&mut self, result: Value) -> Result<(), Failure> {
        if let Some(limited) = &self.protocol.limited {
            limited.verify(&result)?;
            let sid = required(&result["thread"], "id")?;
            if self.protocol.loading.as_deref().is_some_and(|old| old != sid) {
                return Err("Codex resumed a different read-only session.".into());
            }
            let params = json!({"threadId":sid,"limit":1000});
            self.protocol.loading = Some(sid.into());
            self.call(
                "experimentalFeature/list",
                params,
                Pending::LimitedFeatures(Box::new(result)),
            );
            Ok(())
        } else {
            self.ready(&result)
        }
    }

    fn requirements(&mut self, access: Box<Access>) {
        self.call("configRequirements/read", json!({}), Pending::Requirements(access));
    }

    fn list_limited_tools(&mut self, opened: Box<Value>) {
        let params = json!({"threadId":self.protocol.loading});
        self.call("mcpServerStatus/list", params, Pending::LimitedTools(opened));
    }

    fn bind_turn(&mut self, id: &str) {
        let p = &mut self.protocol;
        if p.turn_id.is_none()
            && let Some(turn) = p.turn
        {
            p.turn_id = Some(id.into());
            if !self.unsaved {
                p.events.push(Event::TurnBound {
                    thread_id: p.thread.clone(),
                    turn,
                    reference: discovery::turn_reference(id),
                });
            }
            if p.stopping {
                self.interrupt();
            }
        }
    }

    pub(super) fn interrupt(&mut self) {
        let p = &self.protocol;
        if let (Some(thread), Some(turn)) = (&p.session, &p.turn_id) {
            self.call(
                "turn/interrupt",
                json!({"threadId":thread,"turnId":turn}),
                Pending::Interrupt,
            );
        }
    }

    pub(super) fn interrupt_helper(&mut self, sid: &str) {
        if let Some(helper) = self.protocol.child_turns.get(sid) {
            let params = json!({"threadId":sid,"turnId":helper.id});
            self.call("turn/interrupt", params, Pending::Interrupt);
        }
    }

    fn give_up(&mut self, helper: Option<&str>) {
        if let Some(sid) = helper {
            self.interrupt_helper(sid);
            return;
        }
        let p = &self.protocol;
        let helpers = p.child_turns.iter().filter(|(_, helper)| helper.parent_turn == p.turn);
        let helpers: Vec<String> = helpers.map(|(sid, _)| sid.clone()).collect();
        for sid in helpers {
            self.interrupt_helper(&sid);
        }
        self.interrupt();
    }

    fn notification(&mut self, method: &str, params: &Value) {
        let p = &mut self.protocol;
        if method == "account/rateLimits/updated" {
            self.observe(method, params);
            return;
        }
        if method == "serverRequest/resolved" {
            p.withdraw(Some(&params["requestId"]));
            return;
        }
        if p.discarding_fork
            .as_ref()
            .is_some_and(|discard| p.limited.is_none() || discard.after != AfterDiscard::Reopen)
        {
            return;
        }
        let checking_limited = p.limited.is_some() && matches!(p.work, Some(Work::Open { .. }));
        if method == "mcpServer/startupStatus/updated" {
            if checking_limited
                && params["name"] == mcp::MCP_SERVER_NAME
                && matches!(params["status"].as_str(), Some("ready" | "failed" | "cancelled"))
                && let Some(thread) = params["threadId"].as_str()
                && let Some(opened) = p.bridge_start.settle(thread)
            {
                self.list_limited_tools(opened);
            }
            return;
        }
        if method == "thread/started" {
            let t = &params["thread"];
            let spawn = &t["source"]["subAgent"]["thread_spawn"];
            let parent = t["parentThreadId"]
                .as_str()
                .or_else(|| spawn["parent_thread_id"].as_str());
            if p.limited.is_some() && (parent.is_some() || !t["source"]["subAgent"].is_null()) {
                self.stop_for_access("Codex started a helper during a read-only session.");
                return;
            }
            if let (Some(parent), Some(id)) = (parent, t["id"].as_str())
                && (p.session.as_deref() == Some(parent) || p.children.contains_key(parent))
            {
                let state = p.helper_state(id, None);
                p.child(id, parent, t["agentNickname"].as_str(), state, None, None);
            }
            return;
        }
        if checking_limited
            && method == "thread/settings/updated"
            && (p.loading.is_none() || p.loading.as_deref() != params["threadId"].as_str())
        {
            self.stop_for_access("Codex changed settings before identifying the read-only session.");
            return;
        }
        let Some(sid) = params["threadId"].as_str() else { return };
        let child = p.children.contains_key(sid);
        if method == "turn/started"
            && p.session.as_deref() != Some(sid)
            && let Some(id) = params["turn"]["id"].as_str()
        {
            if let Some(&previous) = p.ended_helpers.get(sid)
                && !p.children.contains_key(sid)
                && let Some(parent) = p.session.clone()
            {
                p.children.insert(
                    sid.into(),
                    HelperSession {
                        parent,
                        turn: previous,
                        input: None,
                        pending: None,
                        answer_end: AnswerEnd::default(),
                    },
                );
            }
            if let Some(PendingHelper::Direct(pending)) = p.children.get(sid).and_then(|helper| helper.pending)
                && p.ended_helpers.contains_key(sid)
            {
                p.assign_helpers(pending, None, None);
            }
            if let Some(helper) = p.children.get_mut(sid) {
                let ended = p.ended_helpers.contains_key(sid);
                let mut started = !ended;
                if !p.child_turns.contains_key(sid)
                    && let Some(input) = helper.input.as_mut().filter(|input| !input.consumed)
                {
                    helper.parent.clone_from(&input.sender);
                    helper.turn = Some(input.turn);
                    input.consumed = true;
                    helper.pending = input.pending.map(PendingHelper::Inherited);
                    started = true;
                } else if ended && (helper.turn.is_none() || p.turn.is_some() && helper.turn != p.turn) {
                    helper.pending = Some(PendingHelper::Direct(crate::harness::SubagentLaunch::next_id()));
                }
                let launch = (started || helper.pending.is_some()).then(|| helper.launch());
                p.child_turns.insert(sid.into(), HelperTurn::new(id, helper.turn));
                p.ended_helpers.remove(sid);
                p.events.push(Event::SubagentUpdated {
                    thread_id: p.thread.clone(),
                    harness_subagent_id: sid.into(),
                    title: None,
                    state: Some("working".into()),
                    error: None,
                    launch,
                });
            } else {
                p.unclaimed_turns.insert(sid.into(), HelperTurn::new(id, p.turn));
            }
            return;
        }
        if !child
            && method == "turn/completed"
            && let Some(helper) = p.unclaimed_turns.get_mut(sid)
            && params["turn"]["id"] == helper.id.as_str()
        {
            helper.ended = Some(super::helper_end(helper.offline.outcome(
                &params["turn"],
                helper.stopping,
                &p.extras.limits,
            )));
            return;
        }
        if !child && p.session.as_deref() != Some(sid) && !(checking_limited && method == "thread/settings/updated") {
            if let Some(helper) = p.unclaimed_turns.get_mut(sid)
                && helper.ended.is_none()
                && params["turnId"] == helper.id.as_str()
            {
                if method == "item/agentMessage/delta"
                    && let (Some(id), Some(text)) = (params["itemId"].as_str(), params["delta"].as_str())
                    && !text.is_empty()
                {
                    p.streamed.insert((sid.into(), id.into()));
                    helper.early_answer.push_str(text);
                } else if method == "item/completed"
                    && params["item"]["type"] == "agentMessage"
                    && let (Some(id), Some(text)) = (params["item"]["id"].as_str(), params["item"]["text"].as_str())
                    && !p.streamed.remove(&(sid.into(), id.into()))
                {
                    helper.early_answer.push_str(text);
                }
            }
            return;
        }
        if method == "thread/settings/updated" {
            if let Some(limited) = &p.limited {
                let settings = &params["threadSettings"];
                if !limited.matches(settings["model"].as_str(), settings["effort"].as_str()) {
                    self.stop_for_access("Codex changed the read-only session’s Model or effort.");
                    return;
                }
            }
            if let Some(access) = p.access.as_mut() {
                match access.settings(&params["threadSettings"], child) {
                    Err(message) => {
                        self.stop_for_access(message);
                        return;
                    }
                    Ok(true) if !self.unsaved => {
                        p.mode = access.id();
                        p.requested = format!("{}/{}", access.configured_id(), p.mode);
                        p.events.push(Event::AccessChanged {
                            source: None,
                            thread_id: p.thread.clone(),
                            session_id: p.session.clone(),
                            mode: p.mode.clone(),
                            configured: access.configured_id(),
                        });
                    }
                    Ok(_) => {}
                }
            } else {
                self.stop_for_access("Codex changed access before the settings were known.");
                return;
            }
        }
        if !child && method == "thread/settings/updated" {
            self.observe(method, params);
            return;
        }
        if method == "turn/started" {
            if let Some(id) = params["turn"]["id"].as_str() {
                if p.turn.is_some() {
                    self.bind_turn(id);
                } else {
                    self.call(
                        "turn/interrupt",
                        json!({"threadId":sid,"turnId":id}),
                        Pending::Interrupt,
                    );
                }
            }
            return;
        }
        let turn_id = params["turnId"].as_str().or_else(|| params["turn"]["id"].as_str());
        if !child && method == "thread/tokenUsage/updated" {
            let expected = if p.turn.is_some() {
                p.turn_id.as_deref()
            } else {
                p.extras.last_usage_turn.as_deref()
            };
            if expected.is_some() && expected == turn_id {
                if let Some(count) = params["tokenUsage"]["total"]["totalTokens"].as_u64() {
                    p.events.push(Event::Usage {
                        session_id: sid.into(),
                        usage: crowbar_protocol::lever::ActivityUsage {
                            tokens: Some(crowbar_protocol::lever::ReportedTokens::Session(count)),
                            ..Default::default()
                        },
                    });
                }
                self.observe(method, params);
            }
            return;
        }
        if method == "item/completed"
            && let Some(turn) = turn_id
            && let Some(event) = p.commands.finish(&p.thread, sid, turn, &params["item"])
        {
            p.events.push(event);
            return;
        }
        let (offline, stopping) = if child {
            match p.child_turns.get_mut(sid) {
                Some(helper) if turn_id == Some(helper.id.as_str()) => (&mut helper.offline, helper.stopping),
                _ => return,
            }
        } else if p.turn.is_some() && turn_id.is_some() && p.turn_id.as_deref() == turn_id {
            (&mut p.offline, p.stopping)
        } else {
            return;
        };
        offline.heard(method, params);
        match method {
            "error" if offline.gives_up_on(params) => self.give_up(child.then_some(sid)),
            "turn/completed" => {
                let outcome = offline.outcome(&params["turn"], stopping, &p.extras.limits);
                let terminate = turn_id.map_or_else(Vec::new, |turn| {
                    let command_outcome = if stopping { &TurnOutcome::Stopped } else { &outcome };
                    p.commands
                        .turn_ended(&p.thread, sid, turn, command_outcome, &mut p.events)
                });
                if child {
                    let (state, error) = super::helper_end(outcome);
                    let notice = p.child_turns.remove(sid).and_then(|helper| helper.stop_notice);
                    p.ended_helpers.insert(sid.into(), p.sender_turn(sid));
                    p.withdraw_child(sid);
                    p.child(sid, "", None, Some(state), error, None);
                    if params["turn"]["status"] == "interrupted"
                        && let Some((parent, expected)) = notice
                        && p.command_turn(&parent) == Some(&expected)
                        && !p.stopping
                    {
                        let text = format!("[From Lever] The person stopped subagent {sid}.");
                        let params =
                            json!({"threadId":parent,"expectedTurnId":expected,"input":[{"type":"text","text":text}]});
                        self.call("turn/steer", params, Pending::StopNotice);
                    }
                } else {
                    p.finish(outcome);
                }
                for params in terminate {
                    self.call("thread/backgroundTerminals/terminate", params, Pending::Interrupt);
                }
            }
            "turn/plan/updated" => {
                if let Some(plan) = extras::plan_update(&p.thread, sid, child, params) {
                    p.events.push(plan);
                }
            }
            "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/commandExecution/outputDelta"
            | "item/started"
            | "item/completed" => p.item_notification(sid, child, method, params),
            _ => {}
        }
    }
}

impl Protocol {
    pub(super) fn command_id(&self, sid: &str, item: &str) -> String {
        self.command_turn(sid)
            .map_or_else(|| item.into(), |turn| commands::call_id(sid, turn, item))
    }

    pub(super) fn stop_notice_target(&self, sid: &str) -> Option<(String, String)> {
        let helper = self.children.get(sid)?;
        if self.stopping
            || self.extras.lacks(Ability::Steering)
            || helper.turn != self.turn
            || helper.parent == sid
            || sid.len() > 128
            || !sid
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return None;
        }
        Some((helper.parent.clone(), self.command_turn(&helper.parent)?.into()))
    }

    fn command_turn(&self, sid: &str) -> Option<&str> {
        if self.session.as_deref() == Some(sid) {
            self.turn_id.as_deref()
        } else {
            self.child_turns.get(sid).map(|helper| helper.id.as_str())
        }
    }

    pub(super) fn item_notification(&mut self, sid: &str, child: bool, method: &str, params: &Value) {
        match method {
            "item/agentMessage/delta" | "item/plan/delta" => {
                if let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str()) {
                    let key = (sid.to_string(), id.to_string());
                    if !delta.is_empty() && !self.completed.contains(&key) {
                        self.streamed.insert(key);
                        self.text(sid, child, delta);
                    }
                }
            }
            "item/reasoning/summaryTextDelta" => {
                if !child && let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str()) {
                    let key = (sid.to_string(), id.to_string());
                    if !delta.is_empty() && !self.completed.contains(&key) {
                        self.streamed.insert(key);
                        self.streamed.insert((sid.to_string(), format!("{id}:summary")));
                        self.thought(&format!("{id}:summary"), delta);
                    }
                }
            }
            "item/reasoning/textDelta" => {
                if !child && let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str()) {
                    let key = (sid.to_string(), id.to_string());
                    if !delta.is_empty() && !self.completed.contains(&key) {
                        self.streamed.insert(key);
                        self.thought(&format!("{id}:raw"), delta);
                    }
                }
            }
            "item/reasoning/summaryPartAdded" => {
                if !child && let Some(id) = params["itemId"].as_str() {
                    let key = (sid.to_string(), id.to_string());
                    let summary_key = (sid.to_string(), format!("{id}:summary"));
                    if self.streamed.contains(&summary_key) && !self.completed.contains(&key) {
                        self.thought(&format!("{id}:summary"), "\n");
                    }
                }
            }
            "item/commandExecution/outputDelta" => {
                if !child && let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str()) {
                    let key = (sid.to_string(), id.to_string());
                    if !delta.is_empty() && !self.completed.contains(&key) {
                        self.events.push(Event::ActOutput {
                            thread_id: self.thread.clone(),
                            harness_call_id: self.command_id(sid, id),
                            text: delta.into(),
                        });
                    }
                }
            }
            "item/started" | "item/completed" => self.item(sid, child, &params["item"], method == "item/completed"),
            _ => {}
        }
    }
    fn advance(&mut self, cursor: &str) -> Result<(), Failure> {
        if cursor.is_empty() || self.cursors.len() >= 4096 || !self.cursors.insert(cursor.into()) {
            return Err("Codex returned invalid pagination.".into());
        }
        Ok(())
    }

    fn text(&mut self, sid: &str, child: bool, text: &str) {
        if text.is_empty() {
            return;
        }
        use crowbar_protocol::lever::ANSWER_BREAK;
        let end = self.answer_end(sid);
        let text = match end {
            AnswerEnd::Question if text == "\n" => {
                *end = AnswerEnd::QuestionLine;
                return;
            }
            AnswerEnd::Question if text.starts_with(ANSWER_BREAK) => text.to_owned(),
            AnswerEnd::Question | AnswerEnd::QuestionLine => {
                format!("{ANSWER_BREAK}{}", text.strip_prefix('\n').unwrap_or(text))
            }
            _ => text.to_owned(),
        };
        *end = if text.ends_with(ANSWER_BREAK) || (text == "\n" && !matches!(end, AnswerEnd::Text)) {
            AnswerEnd::Paragraph
        } else if text.ends_with('\n') {
            AnswerEnd::Line
        } else {
            AnswerEnd::Text
        };
        let thread_id = self.thread.clone();
        self.events.push(if child {
            Event::SubagentMessage {
                thread_id,
                harness_subagent_id: sid.into(),
                title: None,
                role: "answer".into(),
                text,
                begins: false,
            }
        } else {
            Event::TextChunk { thread_id, text }
        });
    }

    fn thought(&mut self, id: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        self.events.push(Event::ThoughtChunk {
            thread_id: self.thread.clone(),
            harness_thought_id: Some(id.into()),
            text: text.into(),
        });
    }

    fn sender_turn(&self, sid: &str) -> Option<u64> {
        if self.session.as_deref() == Some(sid) {
            self.turn
        } else {
            self.children.get(sid)?.turn
        }
    }

    fn helper_input(
        &mut self,
        sender: &str,
        receiver: &str,
        call: &str,
        item: &Value,
        claimed: bool,
    ) -> Option<crate::harness::SubagentLaunch> {
        if sender == receiver
            || item["senderThreadId"].as_str() != Some(sender)
            || !matches!(
                item["tool"].as_str(),
                Some("sendInput" | "resumeAgent" | "followupTask")
            )
        {
            return None;
        }
        let turn = self.sender_turn(sender)?;
        let pending = self.children.get(sender).and_then(|s| s.pending).map(PendingHelper::id);
        let helper = self.children.get_mut(receiver)?;
        let same = helper
            .input
            .as_ref()
            .is_some_and(|input| input.turn == turn && input.sender == sender && input.call == call);
        if matches!(item["status"].as_str(), Some("failed" | "interrupted")) {
            if same {
                helper.input = None;
            }
        } else if matches!(item["status"].as_str(), Some("inProgress" | "completed")) {
            let running = self.child_turns.contains_key(receiver);
            if !same {
                helper.input = Some(HelperInput {
                    sender: sender.into(),
                    turn,
                    pending,
                    call: call.into(),
                    consumed: claimed,
                });
            }
            if (claimed || running && item["status"] == "completed")
                && let Some(input) = helper.input.as_mut()
            {
                input.consumed = true;
            }
            if claimed {
                return Some(crate::harness::SubagentLaunch {
                    run: None,
                    turn: Some(turn),
                    unfollowed: false,
                    pending,
                });
            }
        }
        None
    }

    fn helper_state(&self, sid: &str, status: Option<&str>) -> Option<&'static str> {
        if self.ended_helpers.contains_key(sid) && !self.unclaimed_turns.contains_key(sid) {
            return None;
        }
        match status {
            Some("completed") => Some("done"),
            Some("errored" | "notFound") => Some("failed"),
            Some("interrupted" | "shutdown") => Some("stopped"),
            _ => self.unclaimed_turns.contains_key(sid).then_some("working"),
        }
    }

    fn child(
        &mut self,
        sid: &str,
        parent: &str,
        title: Option<&str>,
        state: Option<&str>,
        error: Option<String>,
        input: Option<(&str, &Value)>,
    ) {
        if sid.is_empty() || self.session.as_deref() == Some(sid) {
            return;
        }
        let (mut state, mut error) = (state, error);
        let was_ended = self.ended_helpers.contains_key(sid);
        let mut early_answer = String::new();
        let claimed = self
            .unclaimed_turns
            .get(sid)
            .is_some_and(|turn| turn.parent_turn == self.turn);
        if !self.children.contains_key(sid) {
            let restored = self.ended_helpers.get(sid).filter(|_| !claimed);
            self.children.insert(
                sid.into(),
                HelperSession {
                    parent: parent.to_owned(),
                    turn: restored.copied().unwrap_or_else(|| self.sender_turn(parent)),
                    input: None,
                    pending: self
                        .children
                        .get(parent)
                        .filter(|_| restored.is_none())
                        .and_then(|helper| helper.pending)
                        .map(|origin| PendingHelper::Inherited(origin.id())),
                    answer_end: AnswerEnd::default(),
                },
            );
            if let Some(mut turn) = self.unclaimed_turns.remove(sid) {
                early_answer = std::mem::take(&mut turn.early_answer);
                if let Some((end, reason)) = turn.ended.take() {
                    (state, error) = (Some(end), reason);
                    self.ended_helpers.insert(sid.into(), self.sender_turn(sid));
                } else {
                    self.ended_helpers.remove(sid);
                    self.child_turns.insert(sid.into(), turn);
                }
            }
        }
        let mut launch = None;
        if let Some((call, item)) = input {
            let pending = self.children.get(sid).and_then(|helper| helper.pending);
            let direct = matches!(pending, Some(PendingHelper::Direct(_)));
            launch = self.helper_input(parent, sid, call, item, claimed || direct);
            if let (Some(PendingHelper::Direct(token)), Some(origin)) = (pending, launch) {
                if let Some(helper) = self.children.get_mut(sid) {
                    helper.parent = parent.to_string();
                }
                self.assign_helpers(token, origin.turn, origin.pending);
                return;
            }
        }
        let launch = launch.or_else(|| {
            self.children
                .get(sid)
                .filter(|_| claimed || !was_ended)
                .map(HelperSession::launch)
        });
        if title.is_none() && state.is_none() && error.is_none() {
            return;
        }
        self.events.push(Event::SubagentUpdated {
            thread_id: self.thread.clone(),
            harness_subagent_id: sid.into(),
            title: title.map(str::to_owned),
            state: state.map(str::to_owned),
            error,
            launch,
        });
        self.text(sid, true, &early_answer);
    }

    fn item(&mut self, sid: &str, child: bool, item: &Value, done: bool) {
        let Some(id) = item["id"].as_str() else { return };
        let key = (sid.to_owned(), id.to_owned());
        if self.completed.contains(&key) {
            return;
        }
        if done {
            self.completed.insert(key.clone());
        }
        let ty = item["type"].as_str().unwrap_or_default();
        let (kind, title, detail) = match ty {
            "agentMessage" | "plan" => {
                if done
                    && !self.streamed.remove(&key)
                    && let Some(text) = item["text"].as_str()
                {
                    self.text(sid, child, text);
                }
                return;
            }
            "reasoning" => {
                if !child && done && !self.streamed.remove(&key) {
                    let summary = join_text_parts(&item["summary"]);
                    let text = if summary.is_empty() {
                        join_text_parts(&item["content"])
                    } else {
                        summary
                    };
                    if !text.is_empty() {
                        self.thought(id, &text);
                    }
                }
                return;
            }
            "commandExecution" => (
                "command",
                item["command"].as_str().unwrap_or("Command").to_string(),
                item["aggregatedOutput"]
                    .as_str()
                    .map(|s| s.chars().take(16384).collect()),
            ),
            "fileChange" => {
                let changes = &item["changes"];
                if done {
                    self.items.remove(&key);
                } else {
                    self.items.insert(key, changes.clone());
                }
                ("edit", "Change files".into(), Some(changes.to_string()))
            }
            "mcpToolCall" | "dynamicToolCall" => ("other", item["tool"].as_str().unwrap_or("Tool").to_string(), None),
            "collabAgentToolCall" => {
                for receiver in item["receiverThreadIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let state = self.helper_state(receiver, item["agentsStates"][receiver]["status"].as_str());
                    self.child(receiver, sid, None, state, None, Some((id, item)));
                }
                ("other", "Work with subagents".into(), None)
            }
            "webSearch" => (
                "search",
                "Search the web".into(),
                item["query"].as_str().map(str::to_string),
            ),
            "contextCompaction" => {
                if !child {
                    let failed =
                        matches!(item["status"].as_str(), Some("failed" | "declined")) || item["success"] == false;
                    let cancelled = matches!(item["status"].as_str(), Some("cancelled" | "interrupted"));
                    let status = if !done {
                        crate::harness::CompactionStatus::InProgress
                    } else if failed {
                        crate::harness::CompactionStatus::Failed
                    } else if cancelled {
                        crate::harness::CompactionStatus::Cancelled
                    } else {
                        crate::harness::CompactionStatus::Completed
                    };
                    if status == crate::harness::CompactionStatus::Completed {
                        self.extras.clear_context();
                    }
                    self.events.push(Event::Compaction {
                        status,
                        session_id: sid.into(),
                        id: Some(id.into()),
                    });
                    if status == crate::harness::CompactionStatus::Completed {
                        self.events.push(self.extras.commands(Some(&self.thread)));
                    }
                }
                return;
            }
            "imageView" => ("read", "View image".into(), item["path"].as_str().map(str::to_string)),
            _ => return,
        };
        let state = if !done {
            "working"
        } else if matches!(item["status"].as_str(), Some("failed" | "declined" | "cancelled"))
            || item["success"] == false
        {
            "failed"
        } else {
            "done"
        };
        let images = if state == "done" {
            viewed_images(item, &self.cwd)
        } else {
            Vec::new()
        };
        let thread_id = self.thread.clone();
        let harness_call_id = if ty == "commandExecution"
            && let Some(turn) = self.command_turn(sid).map(str::to_owned)
        {
            self.commands.observe(sid, &turn, child, item, done)
        } else {
            id.into()
        };
        self.events.push(if child {
            Event::SubagentAct {
                thread_id,
                harness_subagent_id: sid.into(),
                subagent_title: None,
                harness_call_id,
                kind: Some(kind.into()),
                title: Some(title),
                state: Some(state.into()),
                detail,
            }
        } else {
            Event::Act {
                thread_id,
                harness_call_id,
                is_new: !done,
                kind: Some(kind.into()),
                title: Some(title),
                state: Some(state.into()),
                detail,
            }
        });
        if !images.is_empty() {
            self.events.push(Event::ActImages {
                thread_id: self.thread.clone(),
                harness_subagent_id: child.then(|| sid.into()),
                harness_call_id: id.into(),
                images,
            });
        }
        if state == "done" && kind == "edit" {
            let paths: Vec<_> = edited_files(&item["changes"], &self.cwd).collect();
            if !paths.is_empty() {
                self.events.push(Event::FilesEdited {
                    thread_id: self.thread.clone(),
                    paths,
                });
            }
        }
    }
}

fn edited_files<'a>(changes: &'a Value, cwd: &'a str) -> impl Iterator<Item = std::path::PathBuf> + 'a {
    changes
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|change| [change["path"].as_str(), change["kind"]["move_path"].as_str()])
        .flatten()
        .filter(|path| !path.is_empty())
        .map(move |path| Path::new(cwd).join(path))
}

fn viewed_images(item: &Value, cwd: &str) -> Vec<ViewedImage> {
    if item["type"] == "imageView" {
        return item["path"]
            .as_str()
            .map(|path| Path::new(cwd).join(path))
            .filter(|path| path.is_absolute())
            .map(|path| ViewedImage {
                path: Some(path),
                data_base64: None,
            })
            .into_iter()
            .collect();
    }
    let returned: fn(&Value) -> Option<&str> = match item["type"].as_str() {
        Some("mcpToolCall")
            if item["server"]
                .as_str()
                .map(str::trim)
                .is_some_and(|name| !name.is_empty() && name != mcp::MCP_SERVER_NAME) =>
        {
            |block| block["data"].as_str().filter(|_| block["type"] == "image")
        }
        Some("dynamicToolCall") => |block| {
            let url = block["imageUrl"].as_str().filter(|_| block["type"] == "inputImage")?;
            Some(url.strip_prefix("data:")?.split_once(";base64,")?.1)
        },
        _ => return Vec::new(),
    };
    [&item["result"]["content"], &item["contentItems"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(returned)
        .filter(|data| !data.is_empty())
        .take(MAX_IMAGES_IN_ACT)
        .map(|data| ViewedImage {
            path: None,
            data_base64: Some(data.to_owned()),
        })
        .collect()
}

impl Codex {
    pub(super) fn queue_fork_archive(&mut self, sid: &str, pending: Option<Pending>) -> u64 {
        let id = self.protocol.next();
        if let Some(task) = pending {
            self.protocol.pending.insert(id, task);
        }
        self.process
            .queue_line(&json!({"id":id,"method":"thread/archive","params":{"threadId":sid}}));
        self.protocol.fork_archive_unflushed = true;
        self.protocol.push_unflushed_fork_archive(sid.to_string());
        id
    }

    pub(super) fn call(&mut self, method: &str, params: Value, pending: Pending) -> u64 {
        let id = self.protocol.next();
        self.protocol.pending.insert(id, pending);
        queue_non_archive(
            &mut self.process,
            &mut self.protocol,
            &json!({"id":id,"method":method,"params":params}),
        );
        id
    }

    pub(super) fn models(&mut self, cursor: Option<&str>) {
        if cursor.is_none() {
            self.protocol.models.clear();
            self.protocol.extras.reset_models();
        }
        self.call("model/list", json!({"cursor":cursor,"limit":100}), Pending::Models);
    }

    pub(super) fn config(&mut self) {
        self.call("account/read", json!({"refreshToken":false}), Pending::Account);
    }

    pub(super) fn scope(&mut self) {
        self.call(
            "thread/list",
            json!({"includedThreadIds":[self.protocol.loading],
            "sourceKinds":["cli","appServer","vscode"],"currentAccountOnly":true,"modelProviders":[]}),
            Pending::Scope,
        );
    }

    fn history_page(&mut self, cursor: Option<String>) {
        self.call(
            "thread/turns/list",
            json!({"threadId":self.protocol.loading,"sortDirection":"asc",
            "itemsView":"full","limit":32,"cursor":cursor}),
            Pending::History,
        );
    }

    fn observe(&mut self, method: &str, result: &Value) {
        let p = &mut self.protocol;
        if p.limited.is_some() {
            return;
        }
        let thread = (!p.thread.is_empty()).then_some(p.thread.as_str());
        p.events.extend(p.extras.observe(method, result, thread));
        p.note_planning();
    }

    fn extras(&mut self) {
        if self.unsaved || self.protocol.limited.is_some() {
            return;
        }
        let p = &mut self.protocol;
        p.events
            .push(p.extras.commands((!p.thread.is_empty()).then_some(p.thread.as_str())));
        for (method, params) in extras::probes(&self.protocol.cwd) {
            self.call(method, params, Pending::Extra(method));
        }
    }

    fn checked_access(&mut self, mut access: Access, result: &Value) -> Result<(), Failure> {
        let p = &mut self.protocol;
        if p.limited.is_some() && result.get("requirements").is_none() {
            return Err("Codex did not report its access requirements for this read-only session.".into());
        }
        access.limit(result)?;
        match p.work.as_ref() {
            Some(Work::Probe(_)) => {
                if let Some(Work::Probe(cwd)) = p.work.take() {
                    p.access = Some(access);
                    p.events.push(Event::ModelsProbed {
                        cwd,
                        result: Ok(p.catalog()),
                    });
                }
            }
            Some(Work::Open { .. } | Work::Send { .. } | Work::CheckPrompt(_)) => {
                let selected = if p.limited.is_some() {
                    access.for_limited(&p.cwd)?
                } else if self.unsaved {
                    access.for_title(&p.cwd)?
                } else {
                    let selected = access.select(&p.requested, &p.cwd);
                    if access.requests_auto(&p.requested)
                        && !selected
                            .as_ref()
                            .is_ok_and(|value| crowbar_protocol::lever::is_auto_mode(&value.id()))
                    {
                        let turn = match p.work.as_ref() {
                            Some(Work::Open { turn, .. } | Work::CheckPrompt(PromptCheck { turn })) => *turn,
                            Some(Work::Send { .. }) => p.turn.ok_or("The turn ended before its access was checked.")?,
                            _ => return Err("The turn ended before its access was checked.".into()),
                        };
                        p.access = Some(access);
                        p.work = None;
                        p.turn = None;
                        p.events.push(Event::AutoUnavailableBeforePrompt {
                            thread_id: p.thread.clone(),
                            turn,
                            catalog: p.catalog(),
                        });
                        self.process.refuse("Codex could not keep Auto for this turn");
                        self.push_exited();
                        return Ok(());
                    }
                    selected?
                };
                if let Some(launch) = &p.launch
                    && (launch.mode != selected.id()
                        || launch.configured_access && launch.mode != selected.configured_id())
                {
                    return Err("Codex access changed before launch. Check the folder and choose access again.".into());
                }
                if let Some(Work::CheckPrompt(check)) = p.work {
                    let session_id = p
                        .session
                        .clone()
                        .ok_or("The session ended before its access was checked.")?;
                    p.mode = selected.id();
                    p.events.push(Event::AccessChanged {
                        source: selected.selected_source(&p.requested),
                        thread_id: p.thread.clone(),
                        session_id: Some(session_id.clone()),
                        mode: selected.id(),
                        configured: selected.configured_id(),
                    });
                    p.checked_prompt = Some((session_id.clone(), check));
                    p.access = Some(selected);
                    p.work = None;
                    p.events.push(Event::PromptAccessReady {
                        thread_id: p.thread.clone(),
                        session_id,
                        turn: check.turn,
                    });
                    return Ok(());
                }
                p.mode = selected.id();
                p.access = Some(selected);
                if matches!(p.work, Some(Work::Send { .. })) {
                    self.submit().map_err(Failure::refused_prompt)?;
                } else if p.loading.is_some() {
                    self.scope();
                } else if let Some(fork) = &p.fork
                    && p.account.as_deref() == Some(fork.continuation_key.as_str())
                {
                    let source = fork.session.clone();
                    self.call(
                        "thread/list",
                        json!({"includedThreadIds":[source],
                        "sourceKinds":["cli","appServer","vscode"],"currentAccountOnly":true,"modelProviders":[]}),
                        Pending::ForkScope,
                    );
                } else {
                    self.open(None)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn open(&mut self, last_turn: Option<&str>) -> Result<(), Failure> {
        if !matches!(self.protocol.work, Some(Work::Open { .. })) {
            return Ok(());
        }
        let p = &mut self.protocol;
        p.fork_candidate = None;
        p.clear_discard();
        let Some(Work::Open { servers, .. }) = &p.work else {
            return Ok(());
        };
        if last_turn.is_none() {
            p.fork = None;
        }
        let mut params = json!({"cwd":p.cwd});
        let method = if let (Some(fork), Some(last)) = (&p.fork, last_turn) {
            params["threadId"] = json!(fork.session);
            params["lastTurnId"] = json!(last);
            params["attachToSource"] = json!(false);
            params["deferGoalContinuation"] = json!(true);
            params["ephemeral"] = json!(false);
            params["excludeTurns"] = json!(false);
            "thread/fork"
        } else if let Some(sid) = &p.loading {
            params["threadId"] = json!(sid);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["ephemeral"] = json!(self.unsaved);
            "thread/start"
        };
        let access = p.access.as_mut().ok_or("No access policy for this session.")?;
        access.apply_thread(&mut params);
        if let Some(limited) = &p.limited {
            limited.apply(&mut params, p.loading.is_none(), servers)?;
            p.bridge_start = review::BridgeStart::default();
        } else if self.unsaved {
            params["config"] = json!({"mcp_servers":{},"features.hooks":false});
        } else {
            if let Some(enabled) = p.background_compaction {
                params["config"]["features.async_compaction"] = json!(enabled);
            }
            for server in servers {
                params["config"][format!("mcp_servers.{}", server.name)] = server_config(server);
            }
        }
        if let Some(copy) = access.copy_mut() {
            copy.open(&mut params, method == "thread/start");
        }
        if let Some(text) = &p.instructions.text {
            let configured = p
                .configured_instructions
                .as_deref()
                .filter(|text| !text.trim().is_empty());
            params["developerInstructions"] = json!(
                configured
                    .into_iter()
                    .chain([text.as_str()])
                    .collect::<Vec<_>>()
                    .join("\n\n")
            );
        }
        p.instruction_change = (p.instructions.changed && method != "thread/start").then(|| {
            p.instructions.text.as_deref().map_or_else(
                || WITHDRAWN_INSTRUCTIONS.to_owned(),
                |text| format!("{CHANGED_INSTRUCTIONS}\n\n{text}"),
            )
        });
        self.call(method, params, Pending::Open);
        Ok(())
    }

    pub(super) fn push_exited(&mut self) {
        self.protocol.report_early_helpers();
        self.protocol.exited = true;
        if self.protocol.limited.is_some() && !self.protocol.initialized {
            self.protocol.initialized = true;
            self.protocol.events.push(Event::InitializeFailed {
                failure: Failure {
                    passing: self.process.fault().is_none().then_some(StartFailure::Exited),
                    ..crate::harness::task_failure::STOPPED.into()
                },
            });
        }
        if !matches!(self.protocol.events.last(), Some(Event::Exited)) {
            self.protocol.events.push(Event::Exited);
        }
    }

    fn request_fork_discard(&mut self, sid: String, message: Failure, after: AfterDiscard) {
        let p = &mut self.protocol;
        p.fork = None;
        p.forked = false;
        p.loading = None;
        p.fork_candidate = None;
        p.prune_open_pending();
        p.discarding_fork = Some(ForkDiscard {
            phase: DiscardPhase::AwaitingApproval {
                session_id: sid.clone(),
            },
            message,
            after,
            deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
        });
        p.events.push(Event::CheckForkDiscard {
            thread_id: p.thread.clone(),
            session_id: sid,
        });
    }

    fn await_fork_reply_for_discard(&mut self, open_id: u64, message: Failure) {
        let p = &mut self.protocol;
        p.forked = false;
        p.loading = None;
        p.fork_candidate = None;
        p.bridge_start = review::BridgeStart::default();
        p.pending.retain(|id, task| {
            *id == open_id
                || !matches!(
                    task,
                    Pending::Open
                        | Pending::ForkScope
                        | Pending::ForkTurns
                        | Pending::ForkGoal(_)
                        | Pending::LimitedFeatures(_)
                        | Pending::LimitedTools(_)
                )
        });
        p.discarding_fork = Some(ForkDiscard {
            phase: DiscardPhase::AwaitingForkReply { open_id },
            message,
            after: AfterDiscard::StopForAccess,
            deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
        });
    }

    pub(super) fn finish_fork_discard(&mut self, end: DiscardEnd) {
        let Some(discard) = self.protocol.take_discard() else {
            return;
        };
        self.protocol.fork = None;
        if end == DiscardEnd::TimedOut {
            match discard.phase {
                DiscardPhase::AwaitingApproval { session_id } => {
                    self.protocol.deferred_archive = Some(session_id);
                    if discard.after == AfterDiscard::StopForAccess {
                        self.stop_for_access(discard.message);
                    } else {
                        self.protocol.fail(discard.message);
                    }
                    return;
                }
                DiscardPhase::Archiving { session_id, request_id } if self.protocol.fork_archive_unflushed => {
                    if discard.after == AfterDiscard::StopForAccess {
                        self.protocol.deferred_archive = Some(session_id);
                        self.stop_for_access(discard.message);
                    } else {
                        self.protocol.pending.insert(request_id, Pending::BackgroundDiscard);
                        self.protocol.insert_background_archive(request_id, session_id);
                        self.protocol.fail(discard.message);
                    }
                    return;
                }
                DiscardPhase::Archiving { session_id, .. } => {
                    self.protocol.push_abandoned_fork_archive(session_id);
                }
                DiscardPhase::AwaitingForkReply { .. } => {}
            }
        } else if matches!(end, DiscardEnd::Exited | DiscardEnd::Failed)
            && let Some(session_id) = discard.session_id()
        {
            self.protocol.push_abandoned_fork_archive(session_id.to_string());
        }
        if !self.unsaved && !self.protocol.thread.is_empty() {
            let note = match end {
                DiscardEnd::Done | DiscardEnd::Refused | DiscardEnd::NoCandidate => None,
                DiscardEnd::Failed => Some("Codex did not archive the unused forked session."),
                DiscardEnd::TimedOut => Some("Codex did not finish archiving the unused forked session in time."),
                DiscardEnd::Exited => {
                    Some("Codex ended before confirming that the unused forked session was archived.")
                }
            };
            if let Some(text) = note {
                self.protocol.note(text);
            }
        }
        if discard.after == AfterDiscard::Reopen
            && matches!(
                end,
                DiscardEnd::Done | DiscardEnd::Refused | DiscardEnd::NoCandidate | DiscardEnd::Failed
            )
        {
            if let Err(message) = self.open(None) {
                self.protocol.fail(message);
            }
        } else if discard.after == AfterDiscard::StopForAccess {
            self.stop_for_access(discard.message);
        } else {
            self.protocol.fail(discard.message);
            if matches!(end, DiscardEnd::TimedOut) {
                self.process.refuse(NO_ANSWER);
                self.push_exited();
            }
        }
    }

    pub(super) fn stop_for_access(&mut self, message: impl Into<Failure>) {
        let message = message.into();
        if let Some(discard) = &mut self.protocol.discarding_fork
            && discard.after == AfterDiscard::Reopen
        {
            discard.after = AfterDiscard::StopForAccess;
            discard.message = message;
            return;
        }
        if let Some(sid) = self.protocol.fork_candidate.take() {
            self.request_fork_discard(sid, message, AfterDiscard::StopForAccess);
            return;
        }
        if self.protocol.fork.is_some()
            && self.protocol.discarding_fork.is_none()
            && let Some(open_id) = self
                .protocol
                .pending
                .iter()
                .find_map(|(id, task)| matches!(task, Pending::Open).then_some(*id))
        {
            self.await_fork_reply_for_discard(open_id, message);
            return;
        }
        let p = &mut self.protocol;
        if !self.unsaved && p.limited.is_none() {
            p.events.push(Event::AccessChanged {
                source: None,
                thread_id: p.thread.clone(),
                session_id: p.session.clone(),
                mode: crowbar_protocol::lever::CHOOSE_ACCESS.into(),
                configured: p.access.as_ref().map_or_default(Access::configured_id),
            });
        }
        p.fail(message);
        self.process.refuse("could not keep to the thread's access");
        self.push_exited();
    }

    fn ready(&mut self, result: &Value) -> Result<(), Failure> {
        let p = &mut self.protocol;
        let sid = required(&result["thread"], "id")?;
        if !result["thread"]["parentThreadId"].is_null() || !result["thread"]["source"]["subAgent"].is_null() {
            return Err("Codex returned a helper in place of the main session.".into());
        }
        if p.loading.as_deref().is_some_and(|old| old != sid) {
            return Err("Codex resumed a different session.".into());
        }
        let access = p.access.as_mut().ok_or("Codex did not report access.")?;
        if let Err(message) = access.verify_thread(result) {
            self.stop_for_access(message);
            return Ok(());
        }
        if let Some((method, params)) = access.after_opening(sid) {
            self.call(method, params, Pending::InCopy(Box::new(result.clone())));
            return Ok(());
        }
        if let Some(text) = p.instruction_change.take() {
            let params = json!({"threadId":sid,"items":[{
                "type":"message","role":"developer","content":[{"type":"input_text","text":text}]
            }]});
            self.call(
                "thread/inject_items",
                params,
                Pending::Instructions(Box::new(result.clone())),
            );
            return Ok(());
        }
        p.fork_candidate = None;
        p.forked = p.fork.take().is_some();
        let method = if p.forked {
            "thread/fork"
        } else if p.loading.is_some() {
            "thread/resume"
        } else {
            "thread/start"
        };
        if !self.unsaved {
            p.events.push(Event::AccessChanged {
                source: access.selected_source(&p.requested),
                thread_id: p.thread.clone(),
                session_id: Some(sid.into()),
                mode: access.id(),
                configured: access.configured_id(),
            });
        }
        p.requested = format!("{}/{}", access.configured_id(), access.id());
        p.select_model(
            result["model"].as_str().map(str::to_string),
            result["reasoningEffort"].as_str(),
        );
        p.session = Some(sid.into());
        p.loading = None;
        let afresh = matches!(p.work.take(), Some(Work::Open { recovered: true, .. }));
        let ready = Event::SessionReady {
            thread_id: p.thread.clone(),
            session_id: sid.into(),
            afresh,
            catalog: Some(p.catalog()),
            current_model: p.model.clone(),
        };
        self.observe(method, result);
        let compacts =
            self.protocol.background_compaction == Some(true) && !self.unsaved && self.protocol.limited.is_none();
        self.protocol.events.push(ready);
        if compacts {
            let params = json!({"threadId":self.protocol.session,"limit":1000});
            self.call("experimentalFeature/list", params, Pending::Compaction);
        }
        Ok(())
    }

    fn finish_control(&mut self, text: String) {
        let p = &mut self.protocol;
        p.events.push(Event::TextChunk {
            thread_id: p.thread.clone(),
            text,
        });
        p.events.push(p.extras.commands(Some(&p.thread)));
        p.finish(TurnOutcome::Done);
    }

    pub(super) fn submit(&mut self) -> Result<(), Failure> {
        let p = &mut self.protocol;
        let Some(Work::Send { message, input }) = p.work.take() else {
            return Ok(());
        };
        let Some(turn) = p.turn else { return Ok(()) };
        if p.stopping {
            p.finish(TurnOutcome::Stopped);
            return Ok(());
        }
        let mut params = json!({"threadId":p.session,"input":input,"model":p.model,
            "effort":p.effort.as_ref().map(|e|&e.current).filter(|s|!s.is_empty())});
        let access = p.access.as_ref().ok_or("No access policy for this turn.")?;
        if let Some(launch) = p.launch.take()
            && (p.model.as_ref() != Some(&launch.model)
                || launch.effort.as_ref().is_some_and(|effort| params["effort"] != *effort))
        {
            return Err("The launch Model or effort changed before sending.".into());
        }
        access.apply_turn(&mut params);
        if p.limited.is_some() || self.unsaved {
            params["serviceTier"] = Value::Null;
        }
        if let Some(limited) = &p.limited {
            if access.id() != crate::harness::LIMITED_ACCESS.id()
                || !limited.matches(p.model.as_deref(), params["effort"].as_str())
            {
                return Err("The read-only session changed before sending.".into());
            }
        } else if !self.unsaved {
            p.events.push(Event::AccessChanged {
                source: access.selected_source(&p.requested),
                thread_id: p.thread.clone(),
                session_id: p.session.clone(),
                mode: access.id(),
                configured: access.configured_id(),
            });
            p.requested = format!("{}/{}", access.configured_id(), access.id());
            match p.extras.prepare(&message, &mut params)? {
                Control::Answer(text) => {
                    self.finish_control(text);
                    return Ok(());
                }
                Control::Update(change, update) => {
                    self.call("thread/settings/update", update, Pending::Settings(turn, change));
                    return Ok(());
                }
                Control::Compact => {
                    let id = p.session.clone();
                    self.call("thread/compact/start", json!({"threadId":id}), Pending::Compact(turn));
                    return Ok(());
                }
                Control::Send => {}
            }
        }
        self.call("turn/start", params, Pending::Turn(turn));
        Ok(())
    }
}

/// Whether Codex refused a request because this version does not know it.
/// Codex answers an unknown method or parameter as an invalid request.
fn unsupported(error: &Value) -> bool {
    match error["code"].as_i64() {
        Some(-32601) => true,
        Some(-32600) => error["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("Invalid request: ")),
        _ => false,
    }
}

fn invalid_request(result: &Value, error: &Value) -> bool {
    result.is_null() && matches!(error["code"].as_i64(), Some(-32602..=-32600)) && error["message"].is_string()
}

fn join_text_parts(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().or_else(|| item.get("text").and_then(Value::as_str)))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
