mod answer;
mod compose;

use super::{AgentCommand, AgentEffect, FocusTarget};
use crate::agent::controller::{LinkedAction, LinkedDraft, LinkedSubmission};
use crowbar_protocol::lever::{
    FleetDestination, FleetPair, LinkedProject, LinkedProjectReply as Answer, LinkedProjectRequest as Request,
    LinkedThread, LinkedTurn, OwnedThread, ProjectOffer, ProjectReport, ProjectStart, ProjectVisit as Operation,
    ThreadState,
};

const INCOMPLETE: &str = "Results are incomplete. Search again.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkedProjects {
    pub(crate) view: Option<Box<LinkedView>>,
    pub(crate) drafts: Vec<LinkedDraft>,
    serial: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LinkedPage {
    Machines,
    Address {
        pair: FleetPair,
        address: String,
    },
    Offer {
        destination: FleetDestination,
        offer: Box<ProjectOffer>,
        suggested: bool,
    },
    Unlink(Box<LinkedProject>),
    SavedDraft {
        draft: Box<LinkedDraft>,
        confirming: bool,
    },
    Threads(Box<PeerThreads>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Receipt {
    Unchecked,
    Missing,
    Retired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerThreads {
    pub(crate) link: LinkedProject,
    pub(crate) query: String,
    pub(crate) searched: Option<String>,
    incomplete: Option<String>,
    pub(crate) rows: Vec<LinkedThread>,
    pub(crate) next: Option<u32>,
    pub(crate) start: Option<ProjectStart>,
    pub(crate) record: Option<PeerRecord>,
    pub(crate) accepted: Option<OwnedThread>,
    pub(crate) composing: bool,
    pub(crate) confirming_discard: bool,
    saved_reply: Option<OwnedThread>,
    receipt: Receipt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerRecord {
    pub(crate) thread: Box<LinkedThread>,
    pub(crate) turns: Vec<LinkedTurn>,
    pub(crate) before: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    serial: u64,
    request: Box<Request>,
    saving: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkedView {
    pub(crate) local: String,
    pub(crate) page: LinkedPage,
    pub(crate) pairs: Vec<FleetPair>,
    pub(crate) links: Vec<LinkedProject>,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    pending: Option<Pending>,
}

fn focus(effects: &mut Vec<AgentEffect>) {
    effects.extend([
        AgentEffect::ProjectFormOpened,
        AgentEffect::Focus(FocusTarget::Composer),
    ]);
}

impl PeerThreads {
    fn new(link: LinkedProject) -> Self {
        Self {
            link,
            query: String::new(),
            searched: None,
            incomplete: None,
            rows: Vec::new(),
            next: None,
            start: None,
            record: None,
            accepted: None,
            composing: false,
            confirming_discard: false,
            saved_reply: None,
            receipt: Receipt::Unchecked,
        }
    }

    fn visit(&self, operation: Operation) -> Request {
        Request::Visit {
            link: self.link.clone(),
            operation: Box::new(operation),
        }
    }

    fn search(&self, offset: u32) -> Request {
        self.visit(Operation::Threads {
            query: self.query.clone(),
            offset,
        })
    }

    fn read(&self, target: &OwnedThread, before: Option<u64>) -> Request {
        self.visit(Operation::Open {
            target: target.clone(),
            before,
        })
    }

    fn browse(&self, action: LinkedAction, drafts: &[LinkedDraft]) -> Option<Request> {
        let record = self.record.as_ref();
        match action {
            LinkedAction::Search if record.is_none() => Some(self.search(0)),
            LinkedAction::More if record.is_none() && self.searched.as_ref() == Some(&self.query) => {
                Some(self.search(self.next?))
            }
            LinkedAction::Open(id) if record.is_none() => {
                let target = OwnedThread {
                    place: self.link.place.clone(),
                    thread: id,
                };
                if self.rows.iter().any(|row| row.target == target)
                    || self.accepted.as_ref() == Some(&target)
                    || drafts
                        .iter()
                        .any(|draft| draft.belongs_to(&self.link) && draft.thread.as_ref() == Some(&target.thread))
                {
                    Some(self.read(&target, None))
                } else {
                    None
                }
            }
            LinkedAction::Refresh => Some(self.read(&record?.thread.target, None)),
            LinkedAction::Earlier => Some(self.read(&record?.thread.target, Some(record?.before?))),
            LinkedAction::Stop if record?.thread.state == ThreadState::Working => Some(self.visit(Operation::Stop {
                target: record?.thread.target.clone(),
                turn: record?.thread.turn?,
            })),
            _ => None,
        }
    }
}

impl LinkedView {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn recoverable(&self, draft: &LinkedDraft) -> bool {
        draft.local == self.local
            && !self
                .links
                .iter()
                .any(|link| draft.belongs_to(link) && self.pairs.contains(&link.destination.pair))
    }

    pub(crate) fn input(&self) -> Option<(&'static str, &str)> {
        match &self.page {
            LinkedPage::Address { address, .. } => Some(("IP address and port", address)),
            LinkedPage::Threads(peer) if peer.record.is_none() && !peer.composing => {
                Some(("Search threads on this machine", &peer.query))
            }
            _ => None,
        }
    }

    pub(crate) fn composer(&self) -> Option<&PeerThreads> {
        match &self.page {
            LinkedPage::Threads(peer) if peer.composing => Some(peer),
            _ => None,
        }
    }

    fn list(&self) -> Request {
        Request::Links {
            local: Some(self.local.clone()),
        }
    }

    fn reset_message(&mut self) {
        self.error = None;
        self.notice = None;
    }

    fn incomplete_search(&mut self, message: String, received_reply: bool) {
        let warning = if message.contains("incomplete") {
            message
        } else {
            format!("Results are incomplete. {message}")
        };
        if let LinkedPage::Threads(peer) = &mut self.page {
            peer.incomplete = Some(if received_reply {
                warning.clone()
            } else {
                INCOMPLETE.into()
            });
        }
        self.error = Some(warning);
    }

    fn fail(&mut self, request: &Request, message: String, received_reply: bool) {
        if let Request::Visit { operation, .. } = request
            && let Operation::Threads { offset, .. } = operation.as_ref()
        {
            if *offset == 0
                && let LinkedPage::Threads(peer) = &mut self.page
            {
                peer.start = None;
                peer.searched = None;
                peer.rows.clear();
                peer.next = None;
            }
            self.incomplete_search(message, received_reply);
        } else {
            self.error = Some(message);
        }
    }

    fn begin(&mut self, serial: u64, request: Request, saving: bool, effects: &mut Vec<AgentEffect>) {
        if !effects.iter().any(|effect| matches!(effect, AgentEffect::Focus(_))) {
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
        let request = Box::new(request);
        if !saving {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::LinkedProject {
                serial,
                request: request.clone(),
            }));
        }
        self.pending = Some(Pending {
            serial,
            request,
            saving,
        });
    }

    fn previous(&mut self) -> bool {
        self.reset_message();
        match &mut self.page {
            LinkedPage::Machines => return false,
            LinkedPage::SavedDraft { confirming, .. } if *confirming => *confirming = false,
            LinkedPage::Offer { destination, .. } => {
                self.page = LinkedPage::Address {
                    pair: destination.pair.clone(),
                    address: destination.address.to_string(),
                };
            }
            LinkedPage::Threads(peer) if peer.confirming_discard => peer.confirming_discard = false,
            LinkedPage::Threads(peer) if peer.composing => {
                peer.composing = false;
                peer.saved_reply = None;
                peer.receipt = Receipt::Unchecked;
            }
            LinkedPage::Threads(peer) if peer.record.is_some() => peer.record = None,
            _ => self.page = LinkedPage::Machines,
        }
        if let LinkedPage::Threads(peer) = &self.page
            && !peer.composing
            && peer.record.is_none()
        {
            self.error.clone_from(&peer.incomplete);
        }
        true
    }

    fn pick(
        &mut self,
        action: LinkedAction,
        drafts: &mut Vec<LinkedDraft>,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<Request> {
        use LinkedAction as Pick;
        match (&mut self.page, action) {
            (LinkedPage::Machines, Pick::Machines) => return Some(self.list()),
            (LinkedPage::Machines, Pick::Address(id)) => {
                let pair = self.pairs.iter().find(|p| p.pairing == id)?.clone();
                let address = self
                    .links
                    .iter()
                    .find(|l| l.destination.pair == pair)
                    .map_or_default(|l| l.destination.address.to_string());
                self.page = LinkedPage::Address { pair, address };
            }
            (LinkedPage::Machines, Pick::ReviewUnlink(id)) => {
                let link = self.links.iter().find(|l| l.destination.pair.pairing == id)?;
                self.page = LinkedPage::Unlink(Box::new(link.clone()));
            }
            (LinkedPage::Machines, Pick::RecoverDraft(index)) => {
                let draft = drafts.get(index).filter(|draft| self.recoverable(draft))?;
                self.page = LinkedPage::SavedDraft {
                    draft: Box::new(draft.clone()),
                    confirming: false,
                };
            }
            (
                LinkedPage::SavedDraft {
                    draft,
                    confirming: false,
                },
                Pick::CopyDraft,
            ) if !draft.text.is_empty() => {
                effects.push(AgentEffect::Copy(draft.text.clone()));
                self.notice = Some("Draft text copied.".into());
            }
            (LinkedPage::SavedDraft { confirming, .. }, Pick::ReviewDiscard) => *confirming = true,
            (
                LinkedPage::SavedDraft {
                    draft,
                    confirming: true,
                },
                Pick::DiscardDraft,
            ) => {
                let index = drafts.iter().position(|saved| saved == draft.as_ref())?;
                drafts.remove(index);
                self.page = LinkedPage::Machines;
                self.notice = Some("Draft discarded on this machine.".into());
            }
            (LinkedPage::Machines, Pick::Visit(id)) => {
                let link = self.links.iter().find(|l| l.destination.pair.pairing == id)?;
                let peer = PeerThreads::new(link.clone());
                let request = peer.search(0);
                self.page = LinkedPage::Threads(Box::new(peer));
                focus(effects);
                return Some(request);
            }
            (LinkedPage::Unlink(link), Pick::Unlink) => return Some(Request::Unlink { link: *link.clone() }),
            (LinkedPage::Address { pair, address }, Pick::Inspect) => {
                let Ok(address) = address.trim().parse::<std::net::SocketAddr>() else {
                    self.error = Some("Enter the IP address and port shown by the owning machine.".into());
                    return None;
                };
                return Some(Request::Inspect {
                    destination: FleetDestination {
                        pair: pair.clone(),
                        address,
                    },
                });
            }
            (LinkedPage::Offer { destination, offer, .. }, Pick::Link) => {
                return Some(Request::Link {
                    local: self.local.clone(),
                    destination: destination.clone(),
                    place: offer.place.clone(),
                });
            }
            (LinkedPage::Threads(peer), Pick::Compose) if !peer.composing => {
                if peer.start().is_none() && peer.draft(drafts).is_none() {
                    return None;
                }
                peer.composing = true;
            }
            (LinkedPage::Threads(peer), action) if !peer.composing => return peer.browse(action, drafts),
            _ => return None,
        }
        None
    }
}

impl LinkedProjects {
    pub(in crate::agent::controller) fn close(&mut self) {
        self.cancel_save();
        self.view = None;
    }

    pub(in crate::agent::controller) fn disconnected(&mut self) -> bool {
        self.cancel_save();
        let Some(view) = &mut self.view else { return false };
        view.pending = None;
        if let LinkedPage::Threads(peer) = &mut view.page {
            peer.incomplete = Some(INCOMPLETE.into());
        }
        view.error = Some("Lever went offline. Results are incomplete. Check the owner after reconnecting.".into());
        true
    }

    pub(in crate::agent::controller) fn act(
        &mut self,
        local: &str,
        action: LinkedAction,
        key: Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if action == LinkedAction::Machines && self.view.is_none() {
            self.view = Some(Box::new(LinkedView {
                local: local.to_owned(),
                page: LinkedPage::Machines,
                pairs: Vec::new(),
                links: Vec::new(),
                error: None,
                notice: None,
                pending: None,
            }));
            focus(effects);
        }
        if action == LinkedAction::Back {
            self.cancel_save();
        }
        let Some(view) = self.view.as_mut().filter(|v| v.local == local) else {
            return;
        };
        if action == LinkedAction::Back {
            view.pending = None;
            if !view.previous() {
                self.view = None;
            }
            focus(effects);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if let LinkedAction::Input(text) = action {
            if matches!(view.page, LinkedPage::Address { .. }) {
                view.pending = None;
                view.reset_message();
            }
            match &mut view.page {
                LinkedPage::Address { address, .. } => *address = text,
                LinkedPage::Threads(peer) if peer.record.is_none() && !peer.composing => peer.query = text,
                _ => return,
            }
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if view.busy() {
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        effects.push(AgentEffect::NotifyDrawer);
        view.reset_message();
        if view.composer().is_some() {
            view.compose(action, key, self.serial, &mut self.drafts, effects);
            self.drafts.retain(LinkedDraft::has_content);
        } else if let Some(request) = view.pick(action, &mut self.drafts, effects) {
            view.begin(self.serial, request, false, effects);
        } else if view.error.is_none() {
            focus(effects);
        }
    }
}
