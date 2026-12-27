use super::{Recorded, Recorder, task_event};
use crate::service::wire::{Broadcast, unix_now};
use crate::store::{IncomingAssignment, OutgoingTask};
use crowbar_protocol::lever::{FleetPair, FleetTaskId, FleetTaskReceipt, FleetWork};

impl Recorded<'_> {
    pub(in crate::service) fn outgoing_task(&self, parent: &str, task: &str) -> Result<Option<OutgoingTask>, String> {
        self.store.fleet_outgoing(parent, task)
    }

    pub(in crate::service) fn incoming_task(
        &self,
        id: &FleetTaskId,
        work: Option<&FleetWork>,
    ) -> Result<IncomingAssignment, String> {
        self.store.incoming_assignment(id, work)
    }

    pub(in crate::service) fn fleet_result(&self, task: &str) -> Result<Option<String>, String> {
        self.store.fleet_result(task)
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn close_incoming(
        &self,
        id: &FleetTaskId,
        refused: Option<&FleetWork>,
    ) -> Result<(), String> {
        self.store.close_incoming(id, refused)
    }

    pub(in crate::service) fn fleet_revoked(&mut self, pair: &FleetPair) -> Result<Vec<Broadcast>, String> {
        Ok(self
            .store
            .fleet_revoked(pair)?
            .into_iter()
            .map(|(thread, task)| task_event(thread, task))
            .collect())
    }

    pub(in crate::service) fn fleet_contact(
        &mut self,
        outgoing: &OutgoingTask,
        stop: bool,
    ) -> Result<(i64, Option<Broadcast>), String> {
        let (contact, task) = self.store.fleet_contact(outgoing, stop)?;
        Ok((
            contact,
            (!outgoing.ended).then(|| task_event(outgoing.id.parent.clone(), task)),
        ))
    }

    pub(in crate::service) fn reconcile_fleet(
        &mut self,
        contact: i64,
        receipt: &FleetTaskReceipt,
    ) -> Result<Option<Broadcast>, String> {
        let Some(finished) = self.store.reconcile_fleet(contact, receipt, unix_now())? else {
            return Ok(None);
        };
        if finished.assignment.1.ended.is_some() {
            Ok(Some(self.task_ended(finished)))
        } else {
            Ok(Some(task_event(finished.assignment.0, finished.assignment.1)))
        }
    }
}
