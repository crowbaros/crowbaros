use super::{Failure, Service, TaskContact, refused, reply, request, wire};
use crate::store::{DelegateGroup, FleetGroup, OutgoingTask};
use crowbar_protocol::lever::{
    DelegateCapacity, ErrorCode, FleetAssignment, FleetDestination, FleetMachine, FleetPair, FleetReply, FleetReport,
    FleetRequest, FleetTarget, FleetTaskCall, FleetTaskId, FleetTaskReceipt, FleetTaskReport, FleetTaskState,
    FleetTaskView, FleetWork, Reply,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const CHECK_AFTER: Duration = Duration::from_secs(2);
const CLOSED: &str = "This offer is no longer open. Check delegate_targets before handing off work.";
const CHANGED: &str = "The destination or its limits changed. Check the offered thread and its read-only targets.";

#[derive(Default)]
pub(in crate::service::dispatch) struct Handoffs {
    routes: BTreeMap<u64, Route>,
}

struct Route {
    parent: String,
    destination: FleetDestination,
    offer: Offer,
    active: bool,
    reachable: bool,
    following: BTreeMap<String, Follow>,
}

struct Follow {
    next: Instant,
    awaiting_sync: Option<i64>,
}

impl Follow {
    fn at(next: Instant) -> Self {
        Self {
            next,
            awaiting_sync: None,
        }
    }
}

#[derive(Serialize)]
pub(in crate::service) struct Offer {
    #[serde(rename = "offer")]
    id: String,
    machine: FleetMachine,
    thread: String,
    capacity: Option<DelegateCapacity>,
    targets: Vec<FleetTarget>,
}

impl Route {
    fn follows(&self, id: &FleetTaskId) -> bool {
        self.following.contains_key(&id.task)
            && id.parent == self.parent
            && id.thread == self.offer.thread
            && id.goes_to(&self.destination.pair)
    }
}

impl Handoffs {
    pub(super) fn contact_offer(&self, id: &FleetTaskId, destination: &FleetDestination) -> Option<String> {
        self.routes
            .values()
            .find(|route| route.destination == *destination && route.follows(id))
            .map(|route| route.offer.id.clone())
    }

    fn unreachable(&mut self, peer: u64) {
        if let Some(route) = self.routes.get_mut(&peer) {
            route.reachable = false;
        }
    }

    pub(super) fn received(&mut self, destination: &FleetDestination, receipt: &FleetTaskReceipt) {
        for route in self.routes.values_mut().filter(|route| route.follows(&receipt.id)) {
            if route.destination == *destination {
                route.reachable = true;
            }
            route.offer.capacity = receipt.limits.capacity;
            if receipt.state.ended() {
                route.following.remove(&receipt.id.task);
            }
        }
    }

    fn offered(&self, parent: &str, id: &str) -> Option<&Route> {
        self.routes
            .values()
            .find(|route| route.active && route.parent == parent && route.offer.id == id)
    }

    fn open(&mut self, peer: u64, parent: String, expected: &str, result: &FleetReply) -> bool {
        let FleetReply::Received {
            destination,
            response: FleetReport::Task(report),
        } = result
        else {
            return false;
        };
        let FleetTaskReport::Targets {
            linked: None,
            thread,
            capacity,
            targets,
        } = report.as_ref()
        else {
            return false;
        };
        if thread != expected
            || self.routes.len() >= crate::fleet::MAX_CONNECTIONS
            || self.routes.values().any(|route| {
                route.parent == parent && route.destination.pair == destination.pair && route.offer.thread == *thread
            })
        {
            return false;
        }
        let offer = Offer {
            id: crate::sys::random_hex(12),
            machine: destination.pair.peer.clone(),
            thread: thread.clone(),
            capacity: *capacity,
            targets: targets.clone(),
        };
        self.routes.insert(
            peer,
            Route {
                parent,
                destination: destination.clone(),
                offer,
                active: false,
                reachable: true,
                following: BTreeMap::new(),
            },
        );
        true
    }
}

impl Service {
    pub(in crate::service::dispatch::fleet) fn handle_handoff_route(
        &mut self,
        peer: u64,
        action: &FleetRequest,
    ) -> Option<wire::RequestOutcome> {
        let route = self.peers.handoffs.routes.get(&peer)?;
        if !route.active && matches!(action, FleetRequest::Wait {}) {
            let Ok(tasks) = self
                .recorded()
                .open_handoffs(&route.parent, &route.destination.pair, &route.offer.thread)
            else {
                self.peers.handoffs.routes.remove(&peer);
                return Some(refused("Lever could not check the assignments. Open the route again."));
            };
            if let Some(route) = self.peers.handoffs.routes.get_mut(&peer) {
                route.active = true;
                route.following = tasks
                    .into_iter()
                    .map(|task| (task, Follow::at(Instant::now())))
                    .collect();
            }
            return Some(wire::RequestOutcome::default());
        }
        if !route.active && matches!(action, FleetRequest::Cancel {}) {
            self.peers.handoffs.routes.remove(&peer);
            return Some(wire::RequestOutcome {
                reply: Some(Reply::Fleet(Box::new(FleetReply::Cancelled {})).into()),
                ..Default::default()
            });
        }
        Some(refused("Use this connection only for the open handoff route."))
    }

    pub(in crate::service::dispatch::fleet) fn revoke_handoffs(&mut self, pair: &FleetPair) {
        let ends: Vec<_> = self
            .peers
            .handoffs
            .routes
            .iter()
            .filter(|(_, route)| route.destination.pair == *pair)
            .map(|(&peer, route)| (peer, route.active))
            .collect();
        for (peer, active) in ends {
            self.close_handoff_route(peer);
            if active {
                self.peers.keep_reply(reply(peer, Err(Failure::Unpaired)));
            }
        }
    }

    pub(super) fn offer_handoffs(
        &mut self,
        peer: u64,
        parent: String,
        destination: FleetDestination,
        thread: String,
    ) -> wire::RequestOutcome {
        if !self.can_route(&parent)
            || !self.may_have_delegates(&parent)
            || !matches!(self.recorded().read_only_thread(&parent), Ok(None))
        {
            return refused("Choose an available parent thread on this machine.");
        }
        let outcome = self.submit_fleet(peer, request(destination, FleetTaskCall::Targets {}));
        if outcome.reply.is_none() {
            self.peers
                .task_contacts
                .insert(peer, TaskContact::Offer { parent, thread });
        }
        outcome
    }

    pub(super) fn offered_handoffs(&mut self, peer: u64, parent: String, thread: &str, result: &FleetReply) -> bool {
        self.can_route(&parent)
            && self.can_send_to_peer(result)
            && self.peers.handoffs.open(peer, parent, thread, result)
    }

    pub(in crate::service) fn paired_targets(&self, parent: &str) -> Vec<&Offer> {
        if self.peers.handoffs.routes.is_empty()
            || !self.offers_main_tools(parent)
            || !self.allows_paired_work(parent)
            || self.delegation_settings().is_none()
        {
            return Vec::new();
        }
        self.peers
            .handoffs
            .routes
            .values()
            .filter(|route| {
                route.active
                    && route.reachable
                    && route.parent == parent
                    && route.offer.capacity.is_some_and(DelegateCapacity::can_start_now)
                    && !route.offer.targets.is_empty()
            })
            .map(|route| &route.offer)
            .collect()
    }

    pub(in crate::service) fn handoff_open(&self, offer: &str) -> bool {
        self.peers
            .handoffs
            .routes
            .values()
            .any(|route| route.active && route.offer.id == offer)
    }

    pub(in crate::service) fn handoff_assignment(
        &mut self,
        parent: &str,
        key: &str,
        offer: String,
        work: FleetWork,
    ) -> Result<FleetGroup, wire::RequestOutcome> {
        if !self.offers_main_tools(parent) || !self.allows_paired_work(parent) {
            return Err(refused(
                "Only the active main session of the offered parent can hand off work.",
            ));
        }
        if !self.can_send_to_peer(&work) {
            return Err(refused("Keep private or oversized assignments on this machine."));
        }
        let (pair, thread) = if let Some(route) = self.peers.handoffs.offered(parent, &offer) {
            (route.destination.pair.clone(), route.offer.thread.clone())
        } else {
            let (_, task) = self
                .turns
                .working_turn(parent)
                .and_then(|turn| turn.handoff_receipts.get(key))
                .filter(|(original, _)| original == &offer)
                .ok_or_else(|| refused(CLOSED))?;
            let saved = self.saved_member(parent, task)?;
            (saved.pair, saved.id.thread)
        };
        Ok(FleetGroup::Handoff {
            offer,
            assignment: Box::new(FleetAssignment {
                pair,
                thread,
                work,
                goal: None,
            }),
        })
    }

    pub(in crate::service) fn check_handoff(&self, group: &DelegateGroup) -> Result<(), wire::RequestOutcome> {
        let Some(FleetGroup::Handoff { offer, assignment }) = &group.fleet else {
            return Err(refused(CLOSED));
        };
        let route = self
            .peers
            .handoffs
            .offered(&group.thread, offer)
            .ok_or_else(|| refused(CLOSED))?;
        if !route.reachable {
            return Err(refused(
                "Lever can’t reach that machine. Nothing was sent. Propose the handoff again when the route reconnects.",
            ));
        }
        if !self.offers_main_tools(&group.thread)
            || route.destination.pair != assignment.pair
            || route.offer.thread != assignment.thread
            || !route.offer.targets.iter().any(|target| target.offers(&assignment.work))
        {
            return Err(refused(CHANGED));
        }
        let capacity = route.offer.capacity.ok_or_else(|| refused(CHANGED))?;
        if !capacity.can_start_now() {
            return Err(refused(
                "The destination has no free places. Nothing was sent. Check delegate_targets again when a place opens.",
            ));
        }
        Ok(())
    }
}

impl Service {
    pub(in crate::service) fn send_handoff(&mut self, peer: u64, offer: &str, outcome: &mut wire::RequestOutcome) {
        let Some(Reply::Delegated(receipt)) = outcome.reply.as_ref().and_then(wire::ReplyFrame::as_reply) else {
            return;
        };
        let [member] = receipt.tasks.as_slice() else { return };
        let (task, thread) = (&member.task, &receipt.thread);
        let Some(turn) = self
            .turns
            .working_turn_mut(thread)
            .filter(|turn| turn.turn == receipt.turn)
        else {
            return;
        };
        turn.handoff_receipts
            .insert(receipt.key.clone(), (offer.to_string(), task.clone()));
        let Ok(saved) = self.saved_member(thread, task) else {
            return;
        };
        let Some(route) = self.peers.handoffs.routes.values_mut().find(|route| {
            route.active
                && route.offer.id == offer
                && route.parent == *thread
                && route.destination.pair == saved.pair
                && route.offer.thread == saved.id.thread
        }) else {
            return;
        };
        if saved.contact != 0 || saved.ended || saved.stopped {
            return;
        }
        let address = route.destination.address;
        route
            .following
            .insert(task.clone(), Follow::at(Instant::now() + CHECK_AFTER));
        let call = FleetTaskCall::Start {
            id: saved.id.clone(),
            work: saved.work.clone(),
        };
        let started = self.contact_member(peer, saved, address, call);
        outcome.broadcasts.extend(started.broadcasts);
        if started.reply.is_none()
            && let Some(TaskContact::Member { agent, .. }) = self.peers.task_contacts.get_mut(&peer)
        {
            *agent = outcome.reply.take();
        }
    }

    pub(in crate::service::dispatch::fleet) fn handoff_receipt(
        &mut self,
        peer: u64,
        saved: wire::ReplyFrame,
    ) -> wire::RequestOutcome {
        self.receipt_reply(
            peer,
            wire::RequestOutcome {
                reply: Some(saved),
                ..Default::default()
            },
        )
    }

    pub(in crate::service::dispatch) fn close_handoff_route(&mut self, peer: u64) {
        let Some(route) = self.peers.handoffs.routes.remove(&peer) else {
            return;
        };
        for task in route.following.keys() {
            if let Ok(saved) = self.saved_member(&route.parent, task) {
                let _ = self.unconfirm_handoff(&saved);
            }
        }
    }

    fn unconfirm_handoff(&mut self, saved: &OutgoingTask) -> Result<i64, String> {
        if !saved.ended
            && saved.contact > 0
            && matches!(
                saved.summary,
                FleetTaskView::Outgoing {
                    handoff: true,
                    unconfirmed: false,
                    ..
                }
            )
        {
            let (contact, event) = self.record().fleet_contact(saved, false)?;
            self.peers.keep_broadcasts(event);
            return Ok(contact);
        }
        Ok(saved.contact)
    }

    fn missed_handoff(&mut self, peer: u64, saved: &OutgoingTask, unknown: bool, effects: &mut wire::Effects) {
        let Ok(contact) = self.unconfirm_handoff(saved) else {
            self.close_handoff_route(peer);
            effects.push_outcome(
                Some(peer),
                wire::error_outcome(
                    ErrorCode::StorageError,
                    "Lever could not save the handoff’s status. Check the assignment with fleet sync.",
                ),
            );
            return;
        };
        if let Some(follow) = self
            .peers
            .handoffs
            .routes
            .get_mut(&peer)
            .and_then(|route| route.following.get_mut(&saved.id.task))
        {
            follow.next = Instant::now() + CHECK_AFTER;
            follow.awaiting_sync = unknown.then_some(contact);
        }
    }

    pub(in crate::service) fn next_handoff_wait(&self) -> Option<Duration> {
        self.peers
            .handoffs
            .routes
            .iter()
            .filter(|(peer, _)| !self.peers.task_contacts.contains_key(peer))
            .flat_map(|(_, route)| route.following.values())
            .map(|follow| follow.next)
            .min()
            .map(|when| when.saturating_duration_since(Instant::now()))
    }

    pub(in crate::service::dispatch::fleet) fn follow_handoffs(&mut self, effects: &mut wire::Effects) {
        let now = Instant::now();
        let due: Vec<_> = self
            .peers
            .handoffs
            .routes
            .iter_mut()
            .filter(|(peer, _)| !self.peers.task_contacts.contains_key(peer))
            .filter_map(|(&peer, route)| {
                let (task, follow) = route.following.iter_mut().min_by_key(|(_, follow)| follow.next)?;
                if follow.next > now {
                    return None;
                }
                follow.next = now + CHECK_AFTER;
                Some((peer, task.clone(), route.parent.clone(), route.destination.clone()))
            })
            .collect();
        for (peer, task, parent, destination) in due {
            if self
                .peers
                .task_contacts
                .values()
                .any(|pending| matches!(pending, TaskContact::Member { task: active, .. } if active == &task))
            {
                continue;
            }
            let Some(route) = self.peers.handoffs.routes.get(&peer) else {
                continue;
            };
            let Ok(saved) = self.saved_member(&parent, &task) else {
                self.close_handoff_route(peer);
                effects.push_outcome(
                    Some(peer),
                    refused("Lever could not read this handoff. Check the parent thread."),
                );
                continue;
            };
            if saved.ended
                || saved.contact == 0
                || saved.pair != destination.pair
                || saved.id.thread != route.offer.thread
                || !matches!(saved.summary, FleetTaskView::Outgoing { handoff: true, .. })
            {
                if let Some(route) = self.peers.handoffs.routes.get_mut(&peer) {
                    route.following.remove(&task);
                }
                continue;
            }
            if !saved.stopped
                && route.following.get(&task).and_then(|follow| follow.awaiting_sync) == Some(saved.contact)
            {
                continue;
            }
            let call = if saved.stopped && !matches!(saved.summary, FleetTaskView::Outgoing { independent: true, .. }) {
                FleetTaskCall::Stop { id: saved.id.clone() }
            } else {
                FleetTaskCall::Status { id: saved.id.clone() }
            };
            let outcome = self.submit_fleet(peer, request(destination, call));
            if outcome.reply.as_ref().and_then(wire::ReplyFrame::refusal_code) == Some(&ErrorCode::Working) {
                self.missed_handoff(peer, &saved, false, effects);
            } else if outcome.reply.is_some() {
                self.close_handoff_route(peer);
                effects.push_outcome(Some(peer), outcome);
            } else {
                self.peers.task_contacts.insert(
                    peer,
                    TaskContact::Observe {
                        task,
                        contact: saved.contact,
                    },
                );
            }
        }
    }

    pub(super) fn failed_handoff_contact(
        &mut self,
        offer: &str,
        task: &str,
        contact: i64,
        reason: Failure,
        effects: &mut wire::Effects,
    ) {
        let Some((&peer, route)) = self
            .peers
            .handoffs
            .routes
            .iter()
            .find(|(_, route)| route.offer.id == offer)
        else {
            return;
        };
        if !self
            .saved_member(&route.parent, task)
            .is_ok_and(|saved| saved.contact == contact && !saved.ended)
        {
            return;
        }
        match reason {
            Failure::Unavailable => self.peers.handoffs.unreachable(peer),
            Failure::AssignmentRoute | Failure::Verification | Failure::Unpaired | Failure::Storage => {
                self.close_handoff_route(peer);
                effects.replies.push(reply(peer, Err(reason)));
            }
            _ => (),
        }
    }

    pub(super) fn observed_handoff(
        &mut self,
        peer: u64,
        task: &str,
        contact: i64,
        result: Result<FleetReply, Failure>,
        effects: &mut wire::Effects,
    ) {
        let Some(route) = self.peers.handoffs.routes.get(&peer) else {
            return;
        };
        let Ok(saved) = self.saved_member(&route.parent, task) else {
            return;
        };
        if saved.contact != contact || saved.ended {
            return;
        }
        if matches!(result, Err(Failure::Unavailable | Failure::Busy)) {
            if matches!(result, Err(Failure::Unavailable)) {
                self.peers.handoffs.unreachable(peer);
            }
            self.missed_handoff(peer, &saved, false, effects);
            return;
        }
        let Ok(FleetReply::Received {
            destination,
            response: FleetReport::Task(report),
        }) = &result
        else {
            self.close_handoff_route(peer);
            effects
                .replies
                .push(reply(peer, Err(result.err().unwrap_or(Failure::Verification))));
            return;
        };
        let receipt = match report.as_ref() {
            FleetTaskReport::Receipt(receipt)
                if *destination == route.destination && receipt.matches(&saved.id, &saved.pair) =>
            {
                receipt
            }
            _ => {
                self.close_handoff_route(peer);
                effects.replies.push(reply(peer, Err(Failure::Verification)));
                return;
            }
        };
        if receipt.state == FleetTaskState::Unconfirmed {
            self.peers.handoffs.received(destination, receipt);
            self.missed_handoff(peer, &saved, true, effects);
            return;
        }
        match self.record().observe_handoff(contact, receipt) {
            Ok(event) => {
                effects.broadcasts.extend(event);
                self.peers.handoffs.received(destination, receipt);
            }
            Err(_) => {
                self.close_handoff_route(peer);
                effects.push_outcome(
                    Some(peer),
                    wire::error_outcome(
                        ErrorCode::StorageError,
                        "Lever could not match the handoff receipt. Check the assignment with fleet sync.",
                    ),
                );
            }
        }
    }
}
