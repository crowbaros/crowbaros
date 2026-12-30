mod answer;

use super::{AgentCommand, AgentEffect, FocusTarget};
use crate::agent::controller::{PairedAction as Pick, ThreadAction};
use crate::agent::types::{PairedAnswer, PairedJob};
use crowbar_protocol::lever::{
    FleetDestination, FleetMachine, PairedOwner, PairedThreadRead, PairedThreadsReply as Reply,
    PairedThreadsRequest as Request, ReviewThreadMove, ThreadListing,
};
use std::net::SocketAddr;
use std::sync::Arc;

const CHANGED: &str = "The owner or thread changed. Refresh Paired threads and check the owner.";
const UNCONFIRMED: &str = "Move not confirmed. Refresh Paired threads and check the original owner.";
const BLOCKED: &str = "This thread has an unsent draft. Open it here and finish or clear the draft first.";
pub(crate) const SHOW: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnerList {
    pub(crate) owner: Option<PairedOwner>,
    pub(crate) list: Option<Arc<ThreadListing>>,
    pub(crate) error: Option<String>,
    pub(crate) visible: usize,
    loading: Option<u64>,
}

impl OwnerList {
    fn new(owner: Option<PairedOwner>) -> Self {
        Self {
            owner,
            list: None,
            error: None,
            visible: SHOW,
            loading: None,
        }
    }

    pub(crate) fn pairing(&self) -> Option<&str> {
        self.owner.as_ref().map(|owner| owner.pair.pairing.as_str())
    }

    fn online(&self) -> Option<FleetDestination> {
        self.list
            .as_ref()
            .filter(|list| list.online)?
            .owner
            .as_ref()?
            .destination()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum PairedPage {
    #[default]
    Index,
    Address {
        pairing: String,
        text: String,
    },
    Remote {
        destination: Box<FleetDestination>,
        record: Arc<PairedThreadRead>,
    },
    Choose(String),
    Review {
        serial: u64,
        review: Box<ReviewThreadMove>,
        retry: bool,
    },
    Moved {
        destination: Box<FleetDestination>,
        thread: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PairedView {
    pub(crate) local: Option<FleetMachine>,
    pub(crate) owners: Vec<OwnerList>,
    pub(crate) page: PairedPage,
    pub(crate) query: String,
    pub(crate) error: Option<String>,
    pending: Option<(u64, Box<PairedJob>)>,
}

fn issue(sequence: &mut u64, job: Box<PairedJob>, effects: &mut Vec<AgentEffect>) -> u64 {
    *sequence = sequence.wrapping_add(1);
    effects.push(AgentEffect::SendLeverCommand(AgentCommand::PairedThreads {
        serial: *sequence,
        job,
    }));
    *sequence
}

fn focus(effects: &mut Vec<AgentEffect>) {
    effects.extend([
        AgentEffect::ProjectFormOpened,
        AgentEffect::Focus(FocusTarget::Composer),
    ]);
}

impl PairedView {
    pub(crate) fn input(&self) -> Option<(&'static str, &str)> {
        match &self.page {
            PairedPage::Index => Some(("Find a thread, project or machine", &self.query)),
            PairedPage::Address { text, .. } => Some(("IP address and port", text)),
            _ => None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn moving(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(_, job)| matches!(job.as_ref(), PairedJob::Call(Request::Move { .. })))
    }

    pub(crate) fn owner(&self, pairing: Option<&str>) -> Option<&OwnerList> {
        self.owners.iter().find(|section| section.pairing() == pairing)
    }

    pub(crate) fn owner_label(&self, machine: &FleetMachine) -> String {
        let peers = self
            .owners
            .iter()
            .filter_map(|row| row.owner.as_ref().map(|owner| &owner.pair.peer));
        if self
            .local
            .iter()
            .chain(peers)
            .any(|other| other.id != machine.id && other.name == machine.name)
        {
            format!("{} · {}", machine.name, machine.id.0)
        } else {
            machine.name.clone()
        }
    }

    pub(crate) fn here(&self) -> Option<&ThreadListing> {
        self.owner(None)?.list.as_deref()
    }

    fn begin(&mut self, sequence: &mut u64, job: PairedJob, effects: &mut Vec<AgentEffect>) {
        let job = Box::new(job);
        self.pending = Some((issue(sequence, job.clone(), effects), job));
        self.error = None;
    }

    pub(super) fn refresh(&mut self, sequence: &mut u64, effects: &mut Vec<AgentEffect>) {
        self.page = PairedPage::Index;
        self.owners.clear();
        self.begin(sequence, PairedJob::Call(Request::Owners {}), effects);
    }

    fn next_owners(&mut self, sequence: &mut u64, effects: &mut Vec<AgentEffect>) {
        let running = self.owners.iter().filter(|row| row.loading.is_some()).count();
        for row in self
            .owners
            .iter_mut()
            .filter(|row| row.loading.is_none() && row.list.is_none() && row.error.is_none())
            .take(4usize.saturating_sub(running))
        {
            row.loading = Some(issue(sequence, Box::new(PairedJob::List(row.owner.clone())), effects));
        }
    }

    fn choose_destination(&self, pairing: &str, id: &str) -> Option<FleetDestination> {
        let peer = self.owner(Some(pairing))?.online()?;
        if let Some(item) = self.here()?.departure(id)
            && (!item.pending() || item.review.destination.pair != peer.pair)
        {
            return None;
        }
        Some(peer)
    }

    fn action(&mut self, pick: Pick, blocked: impl Fn(&str) -> bool) -> Option<PairedJob> {
        let request = match (&mut self.page, pick) {
            (PairedPage::Index, Pick::Address(pairing)) => {
                let owner = self.owner(Some(&pairing))?.owner.as_ref()?;
                self.page = PairedPage::Address {
                    pairing,
                    text: owner.address.map_or_default(|addr| addr.to_string()),
                };
                return None;
            }
            (PairedPage::Address { pairing, text }, Pick::Connect) => {
                let Ok(address) = text.trim().parse::<SocketAddr>() else {
                    self.error = Some("Enter the IP address and port shown by fleet share-threads.".into());
                    return None;
                };
                let binding = pairing.clone();
                let pair = self.owner(Some(&binding))?.owner.as_ref()?.pair.clone();
                return Some(PairedJob::Connect(FleetDestination { pair, address }));
            }
            (PairedPage::Index, Pick::Read { pairing, thread }) => {
                let owner = self.owner(Some(&pairing))?;
                if !owner.list.as_ref()?.threads.iter().any(|row| row.thread == thread) {
                    return None;
                }
                Request::Open {
                    destination: owner.online()?,
                    thread,
                    before: None,
                }
            }
            (PairedPage::Remote { destination, record }, read @ (Pick::Earlier | Pick::Latest)) => {
                let before = if read == Pick::Earlier {
                    Some(record.before?)
                } else {
                    None
                };
                Request::Open {
                    destination: *destination.clone(),
                    thread: record.row.thread.clone(),
                    before,
                }
            }
            (PairedPage::Index, Pick::Choose(id)) => {
                let here = self.here()?;
                if !here.threads.iter().any(|row| row.thread == id && !row.archived)
                    && !here
                        .departure(&id)
                        .is_some_and(|d| d.pending() && self.owner(Some(&d.review.transfer.pairing)).is_some())
                {
                    return None;
                }
                if blocked(&id) && here.departure(&id).is_none() {
                    self.error = Some(BLOCKED.into());
                } else {
                    self.page = PairedPage::Choose(id);
                }
                return None;
            }
            (PairedPage::Choose(id), Pick::Review(pairing)) => {
                let thread = id.clone();
                let destination = self.choose_destination(&pairing, &thread)?;
                Request::Review { destination, thread }
            }
            (PairedPage::Review { serial, review, retry }, Pick::Confirm(key)) if key == *serial => {
                if !*retry && blocked(&review.transfer.thread) {
                    self.error = Some(BLOCKED.into());
                    return None;
                }
                Request::Move { review: review.clone() }
            }
            _ => return None,
        };
        Some(PairedJob::Call(request))
    }

    pub(super) fn disconnect(&mut self) {
        let message = if self.moving() {
            UNCONFIRMED
        } else {
            "Lever is offline. Refresh Paired threads when it reconnects."
        };
        self.pending = None;
        self.owners.clear();
        self.page = PairedPage::Index;
        self.error = Some(message.into());
    }

    pub(super) fn act(
        &mut self,
        sequence: &mut u64,
        action: Pick,
        blocked: impl Fn(&str) -> bool,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<ThreadAction> {
        effects.push(AgentEffect::NotifyDrawer);
        if let Pick::Input(text) = action {
            match &mut self.page {
                PairedPage::Index => {
                    self.query = text;
                    for row in &mut self.owners {
                        row.visible = SHOW;
                    }
                }
                PairedPage::Address { text: address, .. } => {
                    *address = text;
                    self.pending = None;
                    self.error = None;
                }
                _ => (),
            }
            return None;
        }
        if action == Pick::Back {
            if self.moving() || matches!(self.page, PairedPage::Index) {
                return Some(ThreadAction::CancelMakeProject);
            }
            self.pending = None;
            self.error = None;
            if matches!(self.page, PairedPage::Moved { .. }) {
                self.refresh(sequence, effects);
            } else {
                self.page = PairedPage::Index;
            }
            focus(effects);
            return None;
        }
        if self.busy() {
            return None;
        }
        self.error = None;
        if let Pick::More(pairing) = &action
            && matches!(self.page, PairedPage::Index)
        {
            let owner = self.owners.iter_mut().find(|row| row.pairing() == pairing.as_deref())?;
            owner.visible = owner.visible.saturating_add(SHOW);
            return None;
        }
        if matches!(self.page, PairedPage::Index)
            && let Pick::DeleteArchive(id) = &action
            && self.here()?.departure(id)?.abandoned
        {
            return Some(ThreadAction::AskDeleteThread(id.clone()));
        }
        if matches!(self.page, PairedPage::Index)
            && let Pick::Local(id) = action
        {
            let here = self.here()?;
            let row = here.threads.iter().find(|row| row.thread == id)?;
            let action = if row.archived {
                ThreadAction::ArchivedThread(id)
            } else {
                ThreadAction::Open(id)
            };
            return Some(action);
        }
        if action == Pick::Refresh {
            self.refresh(sequence, effects);
        } else if let Some(job) = self.action(action, blocked) {
            self.begin(sequence, job, effects);
        }
        focus(effects);
        None
    }
}
