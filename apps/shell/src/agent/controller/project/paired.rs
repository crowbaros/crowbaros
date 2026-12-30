mod answer;

use super::{AgentCommand, AgentEffect, FocusTarget, ProjectFormState, ProjectPanel};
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

    fn refresh(&mut self, sequence: &mut u64, effects: &mut Vec<AgentEffect>) {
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
            && (item.received.is_some() || item.review.destination.pair != peer.pair)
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
                    && !here.departure(&id).is_some_and(|d| d.received.is_none())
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
}

impl ProjectFormState {
    pub(crate) fn paired(&self) -> Option<&PairedView> {
        if let ProjectPanel::Paired(view) = &self.panel {
            Some(view)
        } else {
            None
        }
    }

    pub(in crate::agent::controller) fn start_paired(&mut self, effects: &mut Vec<AgentEffect>) -> ProjectPanel {
        let mut view = Box::<PairedView>::default();
        view.refresh(&mut self.paired_sequence, effects);
        ProjectPanel::Paired(view)
    }

    pub(super) fn disconnect_paired(&mut self) -> bool {
        let ProjectPanel::Paired(view) = &mut self.panel else {
            return false;
        };
        let message = if view.moving() {
            UNCONFIRMED
        } else {
            "Lever is offline. Refresh Paired threads when it reconnects."
        };
        view.pending = None;
        view.owners.clear();
        view.page = PairedPage::Index;
        view.error = Some(message.into());
        true
    }

    pub(in crate::agent::controller) fn act_paired(
        &mut self,
        action: Pick,
        blocked: impl Fn(&str) -> bool,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<ThreadAction> {
        let ProjectPanel::Paired(view) = &mut self.panel else {
            return None;
        };
        let sequence = &mut self.paired_sequence;
        effects.push(AgentEffect::NotifyDrawer);
        if let Pick::Input(text) = action {
            match &mut view.page {
                PairedPage::Index => {
                    view.query = text;
                    for row in &mut view.owners {
                        row.visible = SHOW;
                    }
                }
                PairedPage::Address { text: address, .. } => {
                    *address = text;
                    view.pending = None;
                    view.error = None;
                }
                _ => (),
            }
            return None;
        }
        if action == Pick::Back {
            if view.moving() || matches!(view.page, PairedPage::Index) {
                return Some(ThreadAction::CancelMakeProject);
            }
            view.pending = None;
            view.error = None;
            if matches!(view.page, PairedPage::Moved { .. }) {
                view.refresh(sequence, effects);
            } else {
                view.page = PairedPage::Index;
            }
            focus(effects);
            return None;
        }
        if view.busy() {
            return None;
        }
        view.error = None;
        if let Pick::More(pairing) = &action
            && matches!(view.page, PairedPage::Index)
        {
            let owner = view.owners.iter_mut().find(|row| row.pairing() == pairing.as_deref())?;
            owner.visible = owner.visible.saturating_add(SHOW);
            return None;
        }
        if matches!(view.page, PairedPage::Index)
            && let Pick::Local(id) = action
        {
            let here = view.here()?;
            let row = here.threads.iter().find(|row| row.thread == id)?;
            let action = if row.archived {
                ThreadAction::ArchivedThread(id)
            } else {
                ThreadAction::Open(id)
            };
            self.close();
            return Some(action);
        }
        if action == Pick::Refresh {
            view.refresh(sequence, effects);
        } else if let Some(job) = view.action(action, blocked) {
            view.begin(sequence, job, effects);
        }
        focus(effects);
        None
    }
}
