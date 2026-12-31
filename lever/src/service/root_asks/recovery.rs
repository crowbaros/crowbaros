use super::{
    Exchange, FramedStream, HANDSHAKE_TIMEOUT, Instant, Log, MAX_REPLY_FRAME, RESUME_RETRY, RootAct,
    RootAskCoordinator, RootReply, RootRequest, Service, UnixStream, WorkerNews,
};
use crate::service::wire::Broadcast;
use crowbar_ipc::root_helper::AppliedRecords;
use std::io::Write;
use std::path::Path;

fn read_records(socket: &Path, owner: &str) -> Option<AppliedRecords> {
    let request = RootRequest::Act {
        act: RootAct::system_copy_applied(),
        thread_id: Some(owner.into()),
    };
    let stream = UnixStream::connect(socket).ok()?;
    let framed = FramedStream::from_stream(stream, MAX_REPLY_FRAME);
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut exchange = Exchange::begin(framed, &request, deadline).ok()?;
    let RootReply::Ok { result } = exchange.next_reply_before(deadline).ok()? else {
        return None;
    };
    serde_json::from_value(result).ok()
}

impl RootAskCoordinator {
    fn try_again(&mut self, answered: u8) {
        if answered < 4 && self.records_after.is_none() {
            self.records_after = Some((Instant::now() + RESUME_RETRY, answered));
        }
    }

    fn read_records(&mut self, owner: String, attempt: u8) {
        let socket = self.socket.clone();
        let tx = self.tx.clone();
        let mut wake = self.wake_tx.as_ref().and_then(|w| w.try_clone().ok());
        self.reading_records = std::thread::Builder::new()
            .name("lever-system-records".into())
            .spawn(move || {
                let records = read_records(&socket, &owner);
                let _ = tx.send((owner, WorkerNews::Records(attempt, records)));
                if let Some(wake) = &mut wake {
                    let _ = wake.write(&[1]);
                }
            })
            .is_ok();
        if !self.reading_records {
            self.try_again(attempt);
        }
    }
}

impl Service {
    pub(super) fn schedule_system_check(&mut self) {
        self.root_asks.records_after = Some((Instant::now(), 0));
    }

    pub(super) fn check_system_records(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let Some((at, attempt)) = self.root_asks.records_after else {
            return Vec::new();
        };
        if self.root_asks.reading_records || at > Instant::now() {
            return Vec::new();
        }
        self.root_asks.records_after = None;
        let recovery = self.recover_system_applications(None, log);
        if let Some(owner) = recovery.pending {
            self.root_asks.read_records(owner, attempt);
        }
        recovery.events
    }

    pub(super) fn receive_system_records(
        &mut self,
        attempt: u8,
        records: Option<&AppliedRecords>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.root_asks.reading_records = false;
        let recovery = self.recover_system_applications(records, log);
        if recovery.pending.is_some() {
            let missing = records.is_some() && !recovery.writing;
            self.root_asks.try_again(attempt + u8::from(missing));
        }
        recovery.events
    }
}
