//! The steps of Lever's loop that are no peer's request and no harness's
//! message: what it does each time it wakes, how long it may sleep, what
//! Fulcrum's connection brings, and its stop. Each is above the parts of the
//! service it sets going.

use super::delegation::DelegateRequester;
use super::instances::{AssignmentCheck, ProjectResult, RequestKey};
use super::mcp_tools::stale_caller;
use super::{HarnessKey, Service, wire};
use crate::log::Log;

impl Service {
    fn report_folder_check(
        &self,
        report: &crate::store::ReportFolder,
        check_limits: bool,
        result: &ProjectResult,
    ) -> Option<crate::store::ReportCheck> {
        use crate::project::ProjectError;
        use crate::store::ReportCheck;
        if result.unanswered {
            return None;
        }
        let changed = || (!check_limits || result.copy_rules_current(self)).then_some(ReportCheck::FolderChanged);
        let folders = match result.destination.as_ref()? {
            Ok(folders) => folders,
            Err(ProjectError::Storage(_) | ProjectError::Cancelled) => return None,
            Err(_) => return changed(),
        };
        if folders.session.first()? != &report.folder || !self.session_matches_folders(&report.thread, &folders.session)
        {
            return changed();
        }
        let parent = self
            .checked_thread_folder(
                &report.thread,
                &report.folder.path,
                folders.projects(),
                result.checked_copy.as_ref(),
            )
            .ok()?;
        if check_limits && !self.checked_copy_access(result, &parent.harness_instance).ok()? {
            Some(ReportCheck::AccessDenied)
        } else {
            Some(ReportCheck::Ready)
        }
    }

    pub(super) fn probe_ready(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = self.collect_instance_probes(log);
        effects.extend(super::instances::collect_instance_access(self, log));
        effects.extend(self.capabilities().collect(log));
        effects.extend(self.collect_mcp());
        if !self.capabilities().provider_keys_busy() {
            self.finish_tool_lists(&mut effects.replies);
            for (peer_id, request) in self.take_deferred_capability_requests() {
                let outcome = self.handle_generate_image(peer_id, request, log);
                effects.push_outcome(Some(peer_id), outcome);
            }
        }
        let mut answered = wire::Effects::default();
        if !self.checking_instances() {
            for (client, request) in self.take_saved_queries() {
                let key = match &request {
                    crowbar_protocol::lever::ClientRequest::Send { draft_key, .. } => draft_key.clone(),
                    _ => None,
                };
                let mut outcome = self.route_in_directory(client, request, log);
                outcome.reply = outcome.reply.map(|reply| reply.for_draft(key));
                answered.push_outcome(Some(client.peer_id), outcome);
            }
        }
        effects.broadcasts.extend(self.take_deferred_broadcasts());
        effects.broadcasts.extend(self.capability_broadcast_if_changed());
        effects.extend(answered);
        effects
    }

    /// Drains queued `crowbar_agent_context_v1` and `crowbar_thread_socket_v1`
    /// events on Lever's persistent Fulcrum Wayland connection and resolves
    /// any in-turn waits woken by desktop window events.
    pub(super) fn fulcrum_wayland_readable(&mut self) -> wire::Effects {
        let desktop_unlocked = self.take_fulcrum_input();
        self.pump_tree_bridge();
        let effects = self.process_waits();
        if desktop_unlocked && self.keyring_may_be_locked() {
            self.request_keyring_probe();
        }
        self.settle(effects)
    }

    /// Takes what Fulcrum sent on Lever's own connection, both from the socket
    /// and what a call that waited on Fulcrum read past its answer, which
    /// `poll(2)` cannot see, and says whether the desktop was unlocked. It
    /// sends Fulcrum no tree output and waits on no answer from it.
    fn take_fulcrum_input(&mut self) -> bool {
        self.drain_fulcrum_events();
        self.forward_tree_events();
        let desktop_locked = self.desktop_locked();
        self.note_desktop_locked(desktop_locked)
    }

    /// Takes Fulcrum's input as `take_fulcrum_input` does, and probes the
    /// keyrings when that input unlocked the desktop.
    fn take_fulcrum_input_on_wake(&mut self) {
        if self.take_fulcrum_input() && self.keyring_may_be_locked() {
            self.request_keyring_probe();
        }
    }

    /// Descriptors that wake Lever for waits, actions and project folder checks.
    pub fn wait_poll_fds(&self) -> Vec<std::os::fd::RawFd> {
        let mut fds = self.wait_source_fds();
        fds.extend(self.peers.peer_fds());
        fds.extend(self.image_gen_wake_fd());
        fds.extend(self.project_check_fds());
        fds.extend(self.copy_fds());
        fds.extend(self.integration_fds());
        fds.extend(self.removal_fds());
        fds.extend(self.thread_search_fds());
        if !self.checking_instances() {
            fds.extend(self.catalog_search_fds());
            fds.extend(self.catalog_key_fds());
        }
        fds.extend(self.change_fds());
        fds.extend(self.process_fds());
        fds
    }

    /// Timeout in milliseconds for `poll(2)`, or `-1` when Lever waits for
    /// nothing but its peers and its harnesses.
    pub fn poll_timeout_ms(&self) -> libc::c_int {
        if self.harness_events_pending() {
            return 0;
        }
        let prompt = self.next_authorized_prompt();
        if prompt == Some(std::time::Duration::ZERO) {
            return 0;
        }
        let idle = self.next_idle_wait();
        let own = self.own_next_wait();
        let machine_timeout = self.machine_next_timeout();
        let later_timeout = self.later_next_timeout(|thread| self.checking_automatic_start(thread));
        let queue_drain = self.queue_drain_next_timeout();
        let capture_expiry = self.next_capture_expiry();
        let departure = self.next_departure_wait();
        match [
            idle,
            own,
            machine_timeout,
            later_timeout,
            queue_drain,
            capture_expiry,
            departure,
            self.recorded().text_wait(),
            self.next_held_start_wait(),
            self.next_mcp_refresh(),
            self.next_project_check(),
            self.next_copy_deadline(),
            self.next_copy_retention(),
            self.pending_actions.next_copy_retry(),
            self.next_preparing(),
            self.next_thread_action(),
            self.next_discussion_wait(),
            prompt,
            self.next_start_again(),
            self.next_task_start(),
            self.next_steer_check(),
            self.next_catalog_search(),
            self.next_command_wait(),
            self.next_model_reads(),
            self.next_change_wait(),
            self.next_launch_check(),
            self.next_compaction_wait(),
            self.next_harness_timeout(),
            self.next_handoff_wait(),
            self.next_process_check(),
            self.next_orphan_archive_wait(),
            self.next_secret_expiry(),
            self.next_confirmation_expiry(),
            self.next_idle_windows_wait(),
            self.closings().next_wait(std::time::Instant::now()),
        ]
        .into_iter()
        .flatten()
        .min()
        {
            None => -1,
            // Round sub-millisecond waits up so poll does not busy-spin.
            Some(wait) => wait.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as libc::c_int,
        }
    }

    /// What Lever does each time it wakes: tears down any exited harness, sees
    /// a stopped harness on towards its end and starts what its thread held
    /// for the next one once it has, reaps ended orphans, takes what
    /// Fulcrum sent that Lever has read but not yet applied (again last, after
    /// what may have read more of it, before Lever sleeps), saves the ends of
    /// turns the database did not take before, carries out a Stop a harness
    /// did not, stops harnesses whose environment changed once idle, and stops
    /// any harness that has been idle for its timeout.
    pub(super) fn wake(&mut self, log: &mut Log) -> wire::Effects {
        if self
            .reminder_restore_due()
            .is_some_and(|due| due <= std::time::Instant::now())
        {
            self.restore_unsent_turns();
        }
        self.record().save_due_text(log);
        let mut effects = wire::Effects {
            broadcasts: self.peers.take_broadcasts(),
            replies: self.drain_peer_replies(),
        };
        self.peers.collect_activity(&mut effects);
        self.take_fulcrum_input_on_wake();
        for peer in self.disconnected_tools() {
            effects
                .broadcasts
                .extend(self.withdraw_requests(|w| w.target == super::turns::RequestTarget::Bridge(peer), log));
        }
        effects.extend(self.reap_harnesses(log));
        self.advance_departures(log);
        effects.extend(self.release_held(log));
        effects.extend(self.apply_pending_harness_events(log));
        effects.extend(self.finish_command_waits(log));
        effects.extend(self.fleet_updates(log));
        self.collect_abandoned_fork_archives(log);
        self.recheck_deferred_fork_discards();
        effects.extend(self.release_held(log));
        effects.broadcasts.extend(self.process_titles(log));
        effects.replies.extend(self.process_image_gen_runs(log));
        self.harvest_reaped_orphans();
        self.maybe_reconnect_fulcrum(false);
        self.take_fulcrum_input_on_wake();
        self.give_up_unanswered_live_list(log);
        self.trigger_due_discovery(log);
        self.refresh_mcp_tools();
        effects.broadcasts.extend(self.retry_stops(log));
        effects.broadcasts.extend(self.record().retry_withdrawals(log));
        self.record().save_endings();
        effects.broadcasts.extend(self.apply_settled_steers(log));
        let pending_recoveries = self.record().take_recorded_recoveries();
        for thread_id in pending_recoveries {
            effects.broadcasts.extend(self.recover_recorded_thread(&thread_id, log));
        }
        self.sweep_expired_captures();
        self.forget_stopped_secrets();
        self.secret_files().expire(super::secrets::boottime());
        effects.broadcasts.extend(self.expire_confirmations(log));
        effects.broadcasts.extend(self.check_private_recipients(None, log));
        let expired_shares = self.expire_waiting_shares();
        let expired_terminal = self.expire_terminal_reads();
        let wait_effects = self.process_waits();
        let root_effects = self.process_root_asks(log);
        effects.extend(root_effects);
        let recording_effects = self.process_recordings(log);
        effects.extend(recording_effects);
        self.pending_actions
            .cancel_stale_copies(|child, turn| self.copy_assignment(child, turn).is_some());
        let super::action_worker::FinishedActions {
            mut replies,
            copies,
            offers,
            prepared,
            sessions,
            skills,
        } = self.pending_actions.finished();
        for read in sessions {
            effects.extend(self.instructions_read(read, log));
        }
        for copy in copies {
            let peer = copy.step.peer();
            let outcome = self.advance_system_copy(copy, log);
            effects.push_outcome(peer, outcome);
        }
        replies.extend(skills.into_iter().map(|read| self.finish_personal_skill(read)));
        for ready in prepared {
            let outcome = self.begin_root_ask(ready.peer, &ready.thread, ready.turn, vec![ready.act], ready.since, log);
            effects.push_outcome(Some(ready.peer), outcome);
        }
        for offer in offers {
            let detail = serde_json::to_string(&offer.presentation).unwrap_or_default();
            let recorded = self.record().own_act(
                &offer.thread,
                offer.turn,
                None,
                super::own_act::OwnAct {
                    call_id: &format!("viewer-{}", crate::sys::random_hex(12)),
                    kind: crowbar_protocol::viewer::INSPECT,
                    title: "Inspect in Viewer",
                    state: &crowbar_protocol::lever::ActState::Done,
                    detail: Some(&detail),
                },
            );
            if recorded.is_empty()
                && let Some(reply) = replies.iter_mut().find(|reply| reply.peer_id == offer.peer)
            {
                reply.message = wire::mcp_result(false, "Could not save the Viewer card. Nothing opened.".into(), None);
            }
            effects.broadcasts.extend(recorded);
        }
        effects.replies.extend(replies);
        effects.replies.extend(self.pending_actions.drain_capability_replies());
        for (peer, run, printed) in self.advance_project_scripts(&mut effects) {
            let outcome = self.launch_setup_update(peer, run, &printed);
            effects.push_outcome(Some(peer), outcome);
        }
        for completion in self.advance_copies(log) {
            use super::instances::CopyCompletion;
            match completion {
                CopyCompletion::Project(reply) => effects.replies.push(reply),
                CopyCompletion::Launch(peer, result) => {
                    let outcome = self.launch_copy_ready(peer, result);
                    effects.push_outcome(Some(peer), outcome);
                }
                CopyCompletion::RetryLaunch(peer) => {
                    let outcome = self.retry_launch_after_copy(peer);
                    effects.push_outcome(Some(peer), outcome);
                }
                CopyCompletion::Task(key, result) => self.task_copy_ended(&key, result, log),
            }
        }
        for (peer, outcome) in self.advance_integrations() {
            effects.push_outcome(Some(peer), outcome);
        }
        for (peer, outcome) in self.advance_removals(log) {
            effects.push_outcome(peer, outcome);
        }
        if self.settings_reload_pending() {
            effects.extend(self.settings_changed(log));
        }
        effects.broadcasts.extend(self.advance_changes(log));
        let mut starts = Vec::new();
        let mut delegate_drains = Vec::new();
        let mut role_reads = Vec::new();
        for (peer_id, check, result) in self.checked_projects() {
            let resolved = result.matches();
            use super::instances::ProjectCheck;
            let outcome = match check {
                ProjectCheck::SendDelegate {
                    client,
                    request,
                    folders,
                    models_read,
                } => {
                    let draft = match request.as_ref() {
                        crowbar_protocol::lever::ClientRequest::Send { draft_key, .. } => draft_key.clone(),
                        _ => None,
                    };
                    let mut outcome = self.checked_send_delegate(client, *request, &folders, models_read, &result, log);
                    outcome.reply = outcome.reply.map(|reply| reply.for_draft(draft));
                    outcome
                }
                ProjectCheck::DrainDelegate {
                    thread,
                    queued_id,
                    person_retry,
                    folders,
                    ..
                } => {
                    delegate_drains.push((thread, queued_id, person_retry, folders, result));
                    continue;
                }
                ProjectCheck::Destination {
                    client, request, cwd, ..
                } => {
                    let key = request.draft_key();
                    let mut outcome = self.checked_destination(client, *request, &cwd, result, log);
                    outcome.reply = outcome.reply.map(|reply| reply.for_draft(key));
                    outcome
                }
                ProjectCheck::ReportFolder {
                    report, check_limits, ..
                } => {
                    if let Some(check) = self.report_folder_check(&report, check_limits, &result)
                        && let Err(error) = self.record().update_report_hold(
                            &report.thread,
                            &report.group,
                            report.revision,
                            &report.folder,
                            check,
                        )
                    {
                        wire::store_failed(log, &error);
                    }
                    if let Some(owner) = &report.owner {
                        self.check_held_report_folder(Some(owner), &report.group, log);
                    }
                    continue;
                }
                ProjectCheck::Automatic { start, .. } => {
                    starts.push(super::ops::CheckedStart { start, result });
                    continue;
                }
                ProjectCheck::Capture { id, cwd, .. } => {
                    self.checked_capture(id, &cwd, result, &mut effects, log);
                    continue;
                }
                ProjectCheck::Catalog { .. } => {
                    if let Some(peer) = peer_id {
                        self.checked_catalog_folder(peer, result.into_checked_folders());
                    }
                    continue;
                }
                ProjectCheck::Probe { instance, check, .. } => {
                    let answer = self.finish_probe_check(&instance, check, result.into_checked_folders());
                    effects.extend(self.apply_probe_answer(&HarnessKey::Probe(instance), answer, log));
                    continue;
                }
                ProjectCheck::Actions(_) => {
                    let Some(peer) = peer_id else { continue };
                    self.checked_project_action(peer, result.actions, log)
                }
                ProjectCheck::Folders(job) => self.checked_folders(&job, result.folders, log),
                ProjectCheck::Make(pending) => self.checked_make_project(&pending, result.prepared, log),
                ProjectCheck::Launch { folders, .. } => {
                    let Some(peer) = peer_id else { continue };
                    self.checked_linked_reply(peer, &folders, &result, log)
                        .unwrap_or_else(|| self.checked_launch(peer, &folders, &result, log))
                }
                ProjectCheck::LaunchPrompt {
                    thread,
                    turn,
                    session,
                    folders,
                } => {
                    effects
                        .broadcasts
                        .extend(self.checked_launch_prompt(&thread, turn, session, &folders, &result, log));
                    continue;
                }
                ProjectCheck::Scope { checked, .. } => {
                    let _ = checked.set(result.scope);
                    continue;
                }
                ProjectCheck::Side { request, folders } => {
                    let mut outcome = self.launch_side(&request, &folders, &result, log);
                    outcome.reply = outcome.reply.map(|reply| reply.for_draft(Some(request.draft_key)));
                    outcome
                }
                ProjectCheck::Recover(check) => {
                    let group = check.request.group.clone();
                    let mut outcome = self.launch_recovery(check, &result, log);
                    outcome.reply = outcome.reply.map(|reply| reply.for_request(group));
                    outcome
                }
                ProjectCheck::Handoff {
                    folders,
                    caller,
                    request,
                } => {
                    let Some(peer) = peer_id else { continue };
                    let checked = if caller.valid(self, &request.thread) {
                        self.admit_group(&request, false).and_then(|parent| {
                            self.check_handoff(&request)?;
                            self.plan_outgoing(&request, &parent, &folders, &result).map(|_| ())
                        })
                    } else {
                        Err(stale_caller())
                    };
                    self.checked_handoff_review(peer, &request.thread, checked, log)
                }
                ProjectCheck::Fleet { folders, check, .. } => {
                    let Some(peer) = peer_id else { continue };
                    match *check {
                        crate::fleet::TaskCheck::Inspect(incoming) => {
                            self.checked_fleet_inspect(peer, incoming, &folders, &result, log, &mut effects);
                            continue;
                        }
                        crate::fleet::TaskCheck::Send { contact, call, address } => {
                            self.checked_fleet_send(peer, contact, *call, address, &folders, &result)
                        }
                    }
                }
                ProjectCheck::ReadRoles { request, bridge, .. } => {
                    let Some(peer) = peer_id else { continue };
                    role_reads.push((peer, request, bridge, result));
                    continue;
                }
                ProjectCheck::Assign(check) => {
                    let Some(peer) = peer_id else { continue };
                    let Some(outcome) = self.checked_assignment(peer, check, &result, log) else {
                        continue;
                    };
                    outcome
                }
                ProjectCheck::StartTask(check) => {
                    effects.broadcasts.extend(self.checked_task_start(check, &result, log));
                    continue;
                }
                ProjectCheck::Steer {
                    client,
                    turn,
                    request,
                    folders,
                } => self.checked_task_steer(client, turn, &request, &folders, &result, log),
                ProjectCheck::Evidence { child, task, cwd } => {
                    self.checked_task_evidence(child, &task, &cwd, result.observation.as_ref())
                }
                ProjectCheck::Result {
                    caller, thread, page, ..
                } => {
                    if peer_id.is_none() {
                        continue;
                    }
                    self.checked_task_result(&caller, &thread, &page, result.folder(), log)
                }
                ProjectCheck::Discussion { call, folders } => {
                    let Some(peer) = peer_id else { continue };
                    self.checked_discussion(peer, call, &folders, &result)
                }
                ProjectCheck::Parent {
                    thread,
                    turn,
                    session,
                    continuation,
                    ..
                } => {
                    effects.broadcasts.extend(if continuation {
                        self.checked_goal_prompt(&thread, turn, session, &result, log)
                    } else {
                        self.checked_parent_prompt(&thread, turn, session, result.folder(), log)
                    });
                    continue;
                }
                ProjectCheck::DesktopQuestion(check) => {
                    self.resume_root_asks(Some((check, result)), log);
                    continue;
                }
                ProjectCheck::ReleaseGroup(resume) => {
                    if peer_id.is_none() {
                        continue;
                    }
                    self.release_group(*resume, result.resume_valid)
                }
                ProjectCheck::ResumeGroup { resume, folders, .. } => {
                    let Some(peer) = peer_id else { continue };
                    self.checked_group_resume(peer, *resume, folders, result)
                }
                ProjectCheck::Prompt {
                    child,
                    turn,
                    folders,
                    reminder,
                    ..
                } => {
                    effects.broadcasts.extend(match reminder {
                        Some(check) => self.checked_reminder(&child, turn, check, &folders, &result, log),
                        None => self.checked_task_prompt(&child, turn, &folders, &result, log),
                    });
                    continue;
                }
                ProjectCheck::Targets {
                    thread,
                    project,
                    parent_instance,
                    parent_mode,
                    instance,
                    cwd,
                    rules,
                    caller,
                } => {
                    let check = || {
                        self.checked_targets(
                            &super::delegation::TargetsQuery {
                                thread: thread.as_deref(),
                                project: project.as_deref(),
                                cwd: Some(&cwd),
                                parent_instance: parent_instance.as_deref(),
                                parent_mode: parent_mode.as_deref(),
                                instance: instance.as_deref(),
                            },
                            &cwd,
                            &rules,
                            &result,
                        )
                    };
                    if let Some((caller, thread)) = caller.zip(thread.as_deref()) {
                        let outcome = if caller.valid(self, thread) {
                            check()
                        } else {
                            stale_caller()
                        };
                        let paired = instance.is_none()
                            && self.project_delegation() == rules
                            && result
                                .matches()
                                .is_some_and(|matches| matches.len() == rules.len() && !matches.contains(&true));
                        self.targets_reply(thread, paired, outcome)
                    } else {
                        check()
                    }
                }
                ProjectCheck::Capability(check) => match self.checked_project_capability(*check, &result) {
                    Ok(status) => wire::RequestOutcome {
                        reply: Some(crowbar_protocol::lever::Reply::ProjectCapabilityStatus(status).into()),
                        ..Default::default()
                    },
                    Err(outcome) => outcome,
                },
                ProjectCheck::ThreadImage { folders, turn } => self.checked_thread_image_offer(&folders, turn, &result),
                ProjectCheck::Image(check) => {
                    let Some(peer) = peer_id else { continue };
                    let scope = self.checked_image_scope(*check, result);
                    self.finish_image_check(peer, scope, log)
                }
                ProjectCheck::ImagePrompt { run, folders, matched } => {
                    let current = self
                        .checked_capability_limit(&folders, &result)
                        .is_ok_and(|(now, _)| now == matched);
                    effects
                        .replies
                        .extend(self.finish_image_prompt_check(run, current, log));
                    continue;
                }
                ProjectCheck::SaveCapabilities {
                    revision,
                    expected,
                    projects,
                } => {
                    let Some(peer) = peer_id else { continue };
                    self.save_project_capabilities(peer, revision, expected, projects, resolved.is_some(), log)
                }
                ProjectCheck::Save {
                    revision,
                    expected,
                    projects,
                } => self.save_project_delegation(revision, expected, projects, resolved.is_some(), log),
            };
            effects.push_outcome(peer_id, outcome);
        }
        for (peer, request, bridge, result) in role_reads {
            let outcome = self.checked_roles(peer, *request, bridge, &result, log);
            effects.push_outcome(Some(peer), outcome);
        }
        self.advance_thread_searches(&mut effects);
        self.advance_catalog_searches(log, &mut effects.replies);
        self.advance_model_reads(log, &mut effects.replies);
        self.advance_launches(log, &mut effects.replies);
        effects.extend(self.advance_steers(std::time::Instant::now(), log));
        effects.broadcasts.extend(self.resume_authorized_prompts(log));
        self.advance_thread_actions(&mut effects, log);
        self.match_known_projects(log);
        effects.broadcasts.extend(self.take_deferred_broadcasts());
        effects.replies.extend(self.drain_peer_replies());
        effects.broadcasts.extend(expired_shares);
        effects.broadcasts.extend(expired_terminal);
        effects.extend(wait_effects);
        effects.broadcasts.extend(self.send_held_prompts(log));
        effects
            .broadcasts
            .extend(self.start_again(std::time::Instant::now(), log));
        effects.broadcasts.extend(self.check_prompt_folders(log));
        for (thread_id, turn) in self.harness_turns_stopped_and_quiet() {
            effects
                .broadcasts
                .extend(self.end_turn_as_stopped(&thread_id, turn, log));
        }
        for (thread_id, turn) in self.turns_overdue_to_stop() {
            effects.extend(self.force_stop(&thread_id, turn, log));
        }
        for (thread_id, turn) in self.harness_turns_gone_quiet() {
            effects.broadcasts.extend(self.end_harness_turn(&thread_id, turn, log));
        }
        self.collect_abandoned_fork_archives(log);
        self.drain_pending_orphan_archives();
        effects.extend(self.record_process_changes(log));
        self.refresh_idle_timers();
        for tid in self.threads_overdue_to_stop_a_subagent() {
            effects.extend(self.kill_harness_slot(
                &HarnessKey::Thread(tid),
                "it did not stop a subagent when asked",
                log,
            ));
        }
        for (thread, call) in self.commands_overdue_to_stop() {
            if let Some(call) = call {
                effects
                    .broadcasts
                    .extend(self.escalate_command_stop(&thread, &call, log));
            } else {
                effects.extend(self.kill_harness_slot(
                    &HarnessKey::Thread(thread),
                    "it did not stop a command when asked",
                    log,
                ));
            }
        }
        for key in self.harnesses_overdue_to_stop_their_own_turn() {
            effects.extend(self.kill_harness_slot(&key, "it did not stop a turn it began when asked", log));
        }
        effects.extend(self.kill_harnesses_overdue_to_change(log));
        effects.broadcasts.extend(self.reap_stale_and_idle_harnesses(log));
        effects.broadcasts.extend(self.keep_sides_within_parents(log));
        let (wait_events, due) = self.look_at_later_waits(log);
        effects.broadcasts.extend(wait_events);
        let (finished, deferred) = self.finish_tasks(&self.assignments_with_ready_waits(), log);
        effects.broadcasts.extend(finished);
        self.start_background_readers(log);
        self.advance_preparing(log);
        effects
            .broadcasts
            .extend(self.advance_waiting_tasks(std::time::Instant::now(), log));
        let had_delegate_drains = !delegate_drains.is_empty();
        for (thread_id, queued_id, person_retry, folders, result) in delegate_drains {
            self.drain_queue(
                &thread_id,
                super::ops::Drain::Delegate {
                    queued_id: &queued_id,
                    person_retry,
                    folders: &folders,
                    result: &result,
                },
                &mut effects.broadcasts,
                log,
            );
        }
        effects
            .broadcasts
            .extend(self.drain_queues_after(&starts, had_delegate_drains, log));
        effects.broadcasts.extend(self.run_machine_turns(&starts, due, log));
        if !deferred.is_empty() {
            let ready = self.assignments_with_ready_waits();
            if deferred
                .iter()
                .any(|thread| !self.recorded().starting_follow_up(thread) && !ready.contains(thread))
            {
                effects.broadcasts.extend(self.finish_tasks(&ready, log).0);
            }
        }
        effects.broadcasts.extend(self.private_receipts(log));
        effects.broadcasts.extend(self.record().changed_returns(log));
        let previous = effects.broadcasts.len();
        let mut changes = self.recorded().recovery_changes(log);
        changes.extend(self.recorded().mode_changes(log));
        changes.extend(self.recorded().wait_changes(log));
        for change in changes {
            if !effects.broadcasts[..previous]
                .iter()
                .any(|event| event.message == change.message)
            {
                effects.broadcasts.push(change);
            }
        }
        effects
            .broadcasts
            .extend(self.compact_idle_threads(std::time::Instant::now(), log));
        self.finish_tool_lists(&mut effects.replies);
        effects.broadcasts.extend(self.show_videos_of_the_ended());
        effects.broadcasts.extend(self.take_video_broadcasts());
        self.take_fulcrum_input_on_wake();
        effects.extend(self.advance_closings(log));
        effects.extend(self.process_waits());
        self.finish_thread_waits(&mut effects.replies);
        self.finish_discussions(&mut effects);
        effects.broadcasts.extend(self.take_deferred_broadcasts());
        self.tell_threads_above(&mut effects.broadcasts, log);
        effects.broadcasts.extend(self.activity_changed(log));
        effects.replies.extend(self.drain_peer_replies());
        self.finish_linked_project_calls(&mut effects);
        self.close_idle_windows(log);
        self.gather_departing();
        effects
    }

    pub(super) fn checked_assignment(
        &mut self,
        peer: u64,
        check: AssignmentCheck,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Option<wire::RequestOutcome> {
        let incoming = check.incoming.clone();
        if let Some(task) = &incoming
            && !self.fleet_serving(peer, task)
        {
            let _ = task.reply.send(crowbar_protocol::lever::FleetReport::Stale {});
            return None;
        }
        let prepared = check.prepared.then(|| RequestKey::of(&check.request));
        let thread = &check.request.thread;
        let valid = check.caller.as_ref().is_none_or(|caller| caller.valid(self, thread));
        if prepared.is_some() && !(valid && self.is_preparing(&check.request)) {
            return None;
        }
        let agent_call = check.caller.is_some();
        let mut outcome = match &check.caller {
            Some(_) => {
                if valid {
                    let agent = self.agent_of(thread);
                    self.launch_group(peer, check, agent, result, log)
                } else {
                    stale_caller()
                }
            }
            None => self.launch_group(peer, check, DelegateRequester::Person, result, log),
        };
        if let Some(task) = incoming {
            self.finish_fleet_assignment(peer, *task, &mut outcome);
        }
        if let Some(request) = prepared.filter(|_| outcome.reply.is_some()) {
            self.end_prepared(&request);
        }
        Some(if agent_call {
            self.receipt_reply(peer, outcome)
        } else {
            outcome
        })
    }

    pub fn shutdown(mut self, log: &mut Log) -> Result<(), String> {
        let cleanup = crate::sys::cleanup_pass();
        self.stop_integrations();
        self.stop_review_updates();
        self.secret_files().stop(None);
        self.pending_actions.shutdown_capabilities();
        self.take_deferred_broadcasts();
        self.pending_actions.shutdown_scripts();
        self.pending_actions.videos().shutdown();
        self.retry_stops(log);
        self.stop_capture_worker();
        self.close_fulcrum();
        self.stop_harness_slots("on Lever stop", log);
        self.finish_departures(log);
        self.stop_title_runs();
        self.close_changes(log);
        drop(cleanup);
        self.finish_fallback_kills();
        crate::factory::finish_harness_cleanup();
        self.close_record(log)
    }
}
