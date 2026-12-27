use super::{Service, unavailable, wire};
use crate::fleet::ProjectContact;
use crate::log::Log;
use crate::project::{Folder, FolderFingerprint};
use crate::service::catalog::LaunchChoice;
use crate::service::decode::SendRequest;
use crate::service::instances::{FolderRules, ProjectCheck, ProjectResult};
use crate::service::{SendCaller, SendClient};
use crate::store::{LaunchProject, LinkedMessage};
use crowbar_protocol::lever::{
    CONFIGURED_ACCESS, CapabilityAvailability, ErrorCode, FleetProjectCall, FleetProjectReport, FleetReport, LastPick,
    LaunchThread, LaunchWorkspace, LinkedThread, NewThreadStart, OwnedThread, ProjectCapabilityQuery, ProjectOffer,
    ProjectPlace, ProjectReport, ProjectStart, ProjectVisit, Reply, StartDefaults,
};
use std::sync::mpsc;

const CHANGED: &str = "The folder, harness or permissions changed. Check the destination on its machine.";
const PRIVATE: &str = "This item is private or too large. Open it on the owning machine.";
const GONE: &str = "This thread is no longer available in the shared folder.";
const IMAGES: &str = "Image generation is unavailable in this folder. Check capabilities on the owning machine.";
const STOPPED: &str = "The owning machine stopped this message before it was sent.";
const WAITING: &str = "Answer the open request on the owning machine before replying.";

pub(super) struct Pending {
    message: LinkedMessage,
    reply: mpsc::Sender<FleetReport>,
    stage: Stage,
}

enum Stage {
    Images {
        text: String,
        review: LaunchReview,
    },
    Launch(LaunchReview),
    Reply {
        target: OwnedThread,
        text: String,
        expected: ProjectStart,
    },
}

struct LaunchReview {
    expected: ProjectStart,
    require_images: bool,
    implicit: Option<String>,
    settings: NewThreadStart,
    last: LastPick,
}

impl LaunchReview {
    fn new(owner: &Service, expected: ProjectStart, require_images: bool) -> Self {
        Self {
            expected,
            require_images,
            implicit: owner.default_instance_id(),
            settings: owner.new_thread_start().clone(),
            last: owner.last_pick().clone(),
        }
    }

    fn matches(&self, owner: &Service, choice: &LaunchChoice) -> bool {
        let expected = &self.expected;
        let instance = choice.instance.as_str();
        let mode = if choice.configured_access {
            CONFIGURED_ACCESS
        } else {
            &choice.mode
        };
        if expected.instance.as_deref() != Some(instance)
            || expected.mode.as_deref() != Some(mode)
            || expected.model.as_ref().is_some_and(|id| *id != choice.model)
            || (expected.effort.is_some() && expected.effort != choice.effort)
        {
            return false;
        }
        let before = StartDefaults {
            project: expected,
            settings: &self.settings,
            last: &self.last,
            default_instance: self.implicit.as_deref(),
        };
        let implicit = owner.default_instance_id();
        let current = StartDefaults {
            project: expected,
            settings: owner.new_thread_start(),
            last: owner.last_pick(),
            default_instance: implicit.as_deref(),
        };
        let model = Some(choice.model.as_str());
        before.model(instance) == current.model(instance)
            && before.effort(instance, model) == current.effort(instance, model)
            && before.switches(instance, model) == current.switches(instance, model)
    }
}

fn refusal(reason: &str) -> wire::RequestOutcome {
    wire::error_outcome(ErrorCode::Refused, reason)
}

fn unsupported_message(text: &str) -> Option<&'static str> {
    if !crate::mcp::safe_launch_message(text) {
        Some("Remove control and text direction characters from the message before sending.")
    } else if crate::excerpts::is_harness_slash_command(text) {
        Some("Use slash commands on the owning machine. Send a plain message here.")
    } else {
        None
    }
}

fn reason(frame: &wire::ReplyFrame) -> &'static str {
    match frame.refusal_code() {
        Some(
            ErrorCode::NoHarness
            | ErrorCode::NoInstance
            | ErrorCode::InstanceOff
            | ErrorCode::InstanceRemoved
            | ErrorCode::HarnessError
            | ErrorCode::NotInstalled
            | ErrorCode::KeyringError
            | ErrorCode::Locked,
        ) => "The harness is unavailable. Check its installation and sign-in on the owning machine.",
        Some(ErrorCode::InvalidModel | ErrorCode::NoModel | ErrorCode::InvalidEffort | ErrorCode::InvalidSwitch) => {
            "The Model or starting choices are unavailable. Check them on the owning machine."
        }
        Some(ErrorCode::ProjectError | ErrorCode::ProjectChanged) => {
            "The project folder is unavailable. Check it on the owning machine."
        }
        Some(ErrorCode::StorageError) => {
            "The owning machine could not confirm this message. Check its receipt before retrying."
        }
        Some(ErrorCode::NoThread) => GONE,
        Some(ErrorCode::Working) => "The owning machine is still working. Wait for it to finish, then try again.",
        _ => CHANGED,
    }
}

impl Service {
    fn project_start_here(&self, mut start: ProjectStart) -> ProjectStart {
        if start.instance.is_none() {
            start.instance = self.default_instance_id();
        }
        if start.mode.is_none() {
            start.mode = start.instance.as_deref().map(|id| self.start_access(id));
        }
        start
    }

    fn finish_visit(&mut self, reply: mpsc::Sender<FleetReport>, place: ProjectPlace, response: ProjectReport) {
        let mut report = FleetProjectReport::Visited {
            place,
            response: Box::new(response),
        };
        if !self.can_send_to_peer(&report)
            && let FleetProjectReport::Visited { response, .. } = &mut report
        {
            **response = unavailable(PRIVATE);
        }
        let _ = reply.send(FleetReport::Project(Box::new(report)));
    }

    fn visible_thread(&mut self, target: &OwnedThread, folders: &[Folder]) -> Option<LinkedThread> {
        let mut thread = self.recorded().linked_thread(target, folders)?;
        thread.waiting |= self.has_root_ask(&target.thread);
        self.can_send_to_peer(&thread).then_some(thread)
    }

    pub(in crate::service::dispatch::fleet) fn project_contact(
        &mut self,
        peer: u64,
        contact: ProjectContact,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) {
        let ProjectContact {
            pair,
            place,
            folders,
            repository,
            call,
            matches,
            reply,
        } = contact;
        let Ok(project) = self.recorded().launch_project(Some(&place.project), None) else {
            let _ = reply.send(FleetReport::Stale {});
            return;
        };
        if pair.local.id != place.owner
            || project.id != place.project
            || folders.first() != Some(&project.folder)
            || project.folder.path != place.folder
            || LinkedMessage::identity(&folders) != place.identity
            || !self.can_send_to_peer(&call)
            || self.peers.linked.pending.contains_key(&peer)
        {
            let _ = reply.send(FleetReport::Stale {});
            return;
        }
        let start = self.project_start_here(project.defaults);
        let FleetProjectCall::Visit {
            place: selected,
            operation,
        } = call
        else {
            let offer = FleetProjectReport::Offered(ProjectOffer {
                place,
                name: project.name,
                repository,
                start,
            });
            let report = if self.can_send_to_peer(&offer) {
                FleetReport::Project(Box::new(offer))
            } else {
                FleetReport::Stale {}
            };
            let _ = reply.send(report);
            return;
        };
        if selected != place || !operation.valid_at(&place) {
            let _ = reply.send(FleetReport::Stale {});
            return;
        }
        let response = match operation.as_ref() {
            ProjectVisit::Threads { .. } => match matches {
                Some(results) => {
                    let threads = results
                        .hits
                        .into_iter()
                        .filter_map(|(thread, matched)| {
                            if matched.as_ref().is_some_and(|turn| !self.can_send_to_peer(turn)) {
                                return None;
                            }
                            self.visible_thread(
                                &OwnedThread {
                                    place: place.clone(),
                                    thread,
                                },
                                &folders,
                            )
                        })
                        .collect();
                    ProjectReport::Threads {
                        start,
                        threads,
                        next: results.next,
                    }
                }
                None => unavailable("Results are incomplete. Try searching the owning machine again."),
            },
            ProjectVisit::Open { target, before } => {
                match self
                    .visible_thread(target, &folders)
                    .and_then(|thread| self.recorded().linked_turns(target, *before).map(|page| (thread, page)))
                {
                    Some((thread, (mut turns, before))) => {
                        turns.retain(|turn| self.can_send_to_peer(turn));
                        ProjectReport::Opened {
                            thread: Box::new(thread),
                            turns,
                            before,
                        }
                    }
                    None => unavailable(GONE),
                }
            }
            ProjectVisit::Stop { target, turn } => {
                if self.visible_thread(target, &folders).is_some()
                    && self.recorded().working_turn_number(&target.thread) == Some(*turn)
                {
                    let outcome = self.handle_stop(&target.thread, Some(*turn), log);
                    effects.broadcasts.extend(outcome.broadcasts);
                    if matches!(
                        outcome.reply.as_ref().and_then(wire::ReplyFrame::as_reply),
                        Some(Reply::Ok)
                    ) {
                        ProjectReport::Stopping {
                            target: target.clone(),
                            turn: *turn,
                        }
                    } else {
                        unavailable("Could not confirm Stop. Check this turn on its machine.")
                    }
                } else {
                    unavailable("That turn is no longer working in this folder.")
                }
            }
            _ => {
                let Some(message) = LinkedMessage::new(&pair, &place, &operation, self.project_revision()) else {
                    let _ = reply.send(FleetReport::Stale {});
                    return;
                };
                match self.recorded().linked_receipt(&message) {
                    Ok(Some(receipt)) => receipt,
                    Err(_) => unavailable("Could not match the key to this message. Check the original receipt."),
                    Ok(None) => {
                        if let ProjectVisit::Launch { text, .. } | ProjectVisit::Reply { text, .. } = operation.as_ref()
                            && let Some(reason) = unsupported_message(text)
                        {
                            self.finish_visit(reply, place, unavailable(reason));
                            return;
                        }
                        let stage = match *operation {
                            ProjectVisit::Resolve { key } => {
                                self.finish_visit(reply, place, ProjectReport::Unknown { key });
                                return;
                            }
                            ProjectVisit::Launch {
                                text,
                                expected,
                                require_images,
                                ..
                            } if expected == start => {
                                let review = LaunchReview::new(self, expected, require_images);
                                if require_images {
                                    Stage::Images { text, review }
                                } else {
                                    let outcome = self.linked_launch(peer, &message, text, &review.expected);
                                    self.peers.linked.pending.insert(
                                        peer,
                                        Pending {
                                            message,
                                            reply,
                                            stage: Stage::Launch(review),
                                        },
                                    );
                                    effects.push_outcome(Some(peer), outcome);
                                    return;
                                }
                            }
                            ProjectVisit::Reply {
                                target, text, expected, ..
                            } => Stage::Reply { target, text, expected },
                            _ => {
                                self.finish_visit(reply, place, unavailable(CHANGED));
                                return;
                            }
                        };
                        let outcome = match &stage {
                            Stage::Images { .. } => {
                                let query = ProjectCapabilityQuery::folder(place.folder);
                                match self.project_capability_folders(query) {
                                    Ok(check) => {
                                        self.check_project_folders(peer, ProjectCheck::Capability(Box::new(check)))
                                    }
                                    Err(outcome) => outcome,
                                }
                            }
                            _ => self.check_project_folders(
                                peer,
                                ProjectCheck::Launch {
                                    source: None,
                                    copy: None,
                                    folders: self.folder_rules(place.folder),
                                },
                            ),
                        };
                        self.peers
                            .linked
                            .pending
                            .insert(peer, Pending { message, reply, stage });
                        effects.push_outcome(Some(peer), outcome);
                        return;
                    }
                }
            }
        };
        self.finish_visit(reply, place, response);
    }

    fn linked_launch(
        &mut self,
        peer: u64,
        message: &LinkedMessage,
        text: String,
        expected: &ProjectStart,
    ) -> wire::RequestOutcome {
        let place = &message.place;
        let Ok(LaunchProject {
            id, folder, defaults, ..
        }) = self.recorded().launch_project(Some(&place.project), None)
        else {
            return refusal(CHANGED);
        };
        if id != place.project
            || folder.path != place.folder
            || self.project_start_here(defaults) != *expected
            || !self.project_settings_current(message.revision)
            || self.refuse_if_settings_error(false).is_some()
        {
            return refusal(CHANGED);
        }
        self.begin_launch_request(
            peer,
            LaunchThread {
                project: Some(id),
                workspace: Some(LaunchWorkspace::Root {
                    folder: Some(folder.path),
                }),
                message: Some(text),
                switches: Some(Default::default()),
                ..Default::default()
            },
            None,
            Some(Box::new(message.clone())),
        )
    }

    pub(in crate::service) fn check_linked_launch(
        &mut self,
        peer: u64,
        choice: &LaunchChoice,
    ) -> Result<(), wire::RequestOutcome> {
        let Some(Pending {
            stage: Stage::Launch(review),
            ..
        }) = self.peers.linked.pending.get(&peer)
        else {
            return Err(refusal(CHANGED));
        };
        if !review.matches(self, choice) {
            return Err(refusal(CHANGED));
        }
        if review.require_images && !crate::service::thread_access::writable_mode(&choice.mode) {
            self.refuse_linked_call(
                peer,
                "Image generation needs writable access. Check the permissions on the owning machine.",
            );
            return Err(wire::RequestOutcome::default());
        }
        Ok(())
    }

    pub(in crate::service) fn checked_linked_reply(
        &mut self,
        peer: u64,
        rules: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Option<wire::RequestOutcome> {
        let pending = self.peers.linked.pending.get(&peer)?;
        let Stage::Reply { target, text, expected } = &pending.stage else {
            return None;
        };
        let message = &pending.message;
        let Some(checked) = result.launch_folders() else {
            return Some(refusal(CHANGED));
        };
        let Some(matches) = result.matches() else {
            return Some(refusal(CHANGED));
        };
        if rules.revision != message.revision
            || !self.project_settings_current(message.revision)
            || !result.launch_settings_current
            || self.refuse_if_settings_error(false).is_some()
            || rules.rules != self.project_delegation()
            || matches.len() != rules.rules.len()
            || !message.matches(checked)
            || message.place != target.place
            || rules
                .launch_instances(matches)
                .is_some_and(|ids| expected.instance.as_ref().is_none_or(|id| !ids.contains(id)))
            || self
                .checked_thread_folder(&target.thread, &target.place.folder, checked, None)
                .is_err()
            || !self.session_matches_folders(&target.thread, checked)
        {
            return Some(refusal(CHANGED));
        }
        let Some(thread) = self
            .recorded()
            .linked_thread(target, checked)
            .filter(|thread| thread.start == *expected)
        else {
            return Some(refusal(CHANGED));
        };
        if thread.waiting || self.has_root_ask(&target.thread) {
            self.refuse_linked_call(peer, WAITING);
            return Some(wire::RequestOutcome::default());
        }
        let mut request = match SendRequest::to_thread(&target.thread, text) {
            Ok(request) => request,
            Err(outcome) => return Some(outcome),
        };
        request.linked = Some(Box::new(message.clone()));
        request.catalog_folder = Some(FolderFingerprint::checked(checked));
        request.retry_folders = Some(checked.to_vec());
        request.expected_mode.clone_from(&expected.mode);
        let client = SendClient {
            peer_id: peer,
            caller: SendCaller::Person,
            from_surface: false,
        };
        Some(self.send_from_client(client, &request, None, None, log))
    }

    fn refuse_linked_call(&mut self, peer: u64, reason: &str) {
        if let Some(pending) = self.peers.linked.pending.remove(&peer) {
            self.finish_visit(pending.reply, pending.message.place, unavailable(reason));
        }
    }

    pub(in crate::service) fn stop_linked_call(&mut self, peer: u64) {
        self.forget_project_check(peer);
        self.refuse_linked_call(peer, STOPPED);
    }

    pub(in crate::service) fn cancel_linked_checks(&mut self, thread: Option<&str>) {
        let stopped: Vec<_> = self
            .peers
            .linked
            .pending
            .iter()
            .filter_map(|(&peer, pending)| {
                let applies = match &pending.stage {
                    Stage::Reply { target, .. } => thread.is_none_or(|id| id == target.thread),
                    Stage::Images { .. } => thread.is_none(),
                    Stage::Launch(_) => false,
                };
                applies.then_some(peer)
            })
            .collect();
        for peer in stopped {
            self.stop_linked_call(peer);
        }
    }

    pub(in crate::service) fn finish_linked_project_calls(&mut self, effects: &mut wire::Effects) {
        if self.peers.linked.pending.is_empty() {
            return;
        }
        for item in std::mem::take(&mut effects.replies) {
            let peer = item.peer_id;
            let Some(Pending { message, reply, stage }) = self.peers.linked.pending.remove(&peer) else {
                effects.replies.push(item);
                continue;
            };
            let mut frame = item.message;
            if let Stage::Images { text, review } = stage {
                if !matches!(frame.as_reply(),Some(Reply::ProjectCapabilityStatus(status)) if status.state==CapabilityAvailability::Ready)
                {
                    self.finish_visit(reply, message.place, unavailable(IMAGES));
                    continue;
                }
                let outcome = self.linked_launch(peer, &message, text, &review.expected);
                effects.broadcasts.extend(outcome.broadcasts);
                let Some(result) = outcome.reply else {
                    self.peers.linked.pending.insert(
                        peer,
                        Pending {
                            message,
                            reply,
                            stage: Stage::Launch(review),
                        },
                    );
                    continue;
                };
                frame = result;
            }
            let receipt = self
                .recorded()
                .linked_receipt(&message)
                .ok()
                .flatten()
                .unwrap_or_else(|| unavailable(reason(&frame)));
            self.finish_visit(reply, message.place, receipt);
        }
    }
}
