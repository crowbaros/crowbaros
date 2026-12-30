use super::{
    FleetDestination, FleetPair, PairedOwner, PairedThread, PairedThreadsReply as Reply,
    PairedThreadsRequest as Request, ThreadDeparture,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadListing {
    pub owner: Option<PairedOwner>,
    pub online: bool,
    pub threads: Vec<PairedThread>,
    pub departures: Vec<ThreadDeparture>,
}

impl ThreadListing {
    pub fn load(
        owner: Option<PairedOwner>,
        mut request: impl FnMut(Request) -> Result<Reply, String>,
    ) -> Result<Self, String> {
        if let Some(destination) = owner.as_ref().and_then(PairedOwner::destination)
            && let Ok(list) = Self::refresh(destination, &mut request)
        {
            return Ok(list);
        }
        let pair = owner.as_ref().map(|p| p.pair.clone());
        let mut list = Self {
            online: owner.is_none(),
            owner,
            threads: Vec::new(),
            departures: Vec::new(),
        };
        list.pages(pair.as_ref(), None, request)?;
        Ok(list)
    }

    pub fn refresh(
        destination: FleetDestination,
        request: impl FnMut(Request) -> Result<Reply, String>,
    ) -> Result<Self, String> {
        let mut list = Self {
            owner: Some(PairedOwner {
                pair: destination.pair.clone(),
                address: Some(destination.address),
            }),
            online: true,
            threads: Vec::new(),
            departures: Vec::new(),
        };
        list.pages(Some(&destination.pair), Some(&destination), request)?;
        Ok(list)
    }

    fn pages(
        &mut self,
        pair: Option<&FleetPair>,
        destination: Option<&FleetDestination>,
        mut request: impl FnMut(Request) -> Result<Reply, String>,
    ) -> Result<(), String> {
        let mut after = None;
        loop {
            let action = match destination {
                Some(peer) => Request::Refresh {
                    destination: peer.clone(),
                    after: after.clone(),
                },
                None => Request::List {
                    owner: pair.cloned(),
                    after: after.clone(),
                },
            };
            let page = match request(action)? {
                Reply::Listed {
                    owner,
                    page,
                    departures,
                } if destination.is_none()
                    && owner.as_ref() == pair
                    && departures.iter().all(|item| {
                        pair.is_none()
                            && page
                                .threads
                                .iter()
                                .any(|row| row.archived && row.thread == item.review.transfer.thread)
                    }) =>
                {
                    self.departures.extend(departures);
                    page
                }
                Reply::Refreshed {
                    destination: from,
                    page,
                } if Some(&from) == destination => page,
                _ => return Err("The owner changed. Check the paired machine and refresh.".into()),
            };
            if !page.follows(after.as_deref()) {
                return Err("The owner returned an incomplete thread list. Refresh and try again.".into());
            }
            self.threads.extend(page.threads);
            after = page.next;
            if after.is_none() {
                self.threads.sort_by_key(|thread| std::cmp::Reverse(thread.updated));
                return Ok(());
            }
        }
    }

    pub fn departure(&self, thread: &str) -> Option<&ThreadDeparture> {
        self.departures.iter().find(|d| d.review.transfer.thread == thread)
    }
}
