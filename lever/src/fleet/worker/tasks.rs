use super::{Channel, Failure, Result, Role, Route, Worker, accept, encode, listen, transport};
use crowbar_protocol::lever::{
    FleetCall, FleetPair, FleetReply, FleetReport, FleetRequest, FleetTaskCall, FleetTaskReport,
};
use std::collections::HashMap;
use std::net::SocketAddr;

pub(super) fn serve(worker: &Worker, pair: FleetPair, thread: String, address: SocketAddr) -> Result<FleetReply> {
    let key = worker.trust.key_for(&pair)?;
    let listener = listen(address)?;
    let route = Route {
        pair,
        thread,
        id: encode(&*transport::random()?),
    };
    let reply = FleetReply::AcceptingTasks {
        pair: route.pair.clone(),
        thread: route.thread.clone(),
        address: listener.local_addr()?,
    };
    match worker.next(reply, None)? {
        FleetRequest::Wait {} => (),
        FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
        _ => return Err(Failure::Step),
    }
    let mut offered = HashMap::new();
    loop {
        let stream = accept(&listener, &worker.stop, None)?;
        let Ok(mut channel) = Channel::paired(stream, &worker.stop, Role::Responder, &key, &route.pair) else {
            continue;
        };
        let Ok(call) = channel.receive::<FleetCall>() else {
            continue;
        };
        worker.trust.key_for(&route.pair)?;
        let response = match call {
            FleetCall::Verify {} => FleetReport::Verified {},
            FleetCall::Pending {} | FleetCall::Home(_) => FleetReport::VerificationOnly {},
            FleetCall::Answer { .. } => FleetReport::Stale {},
            FleetCall::Threads(_) | FleetCall::Project(_) => FleetReport::VerificationOnly {},
            FleetCall::Task(work) => {
                if work
                    .id()
                    .is_some_and(|id| id.thread != route.thread || !id.goes_to(&route.pair.reversed()))
                {
                    FleetReport::Invalid {}
                } else if let FleetTaskCall::Answer { id, ticket, limits, .. } = work.as_ref()
                    && offered.remove(&id.task).as_ref() != Some(&(ticket.clone(), *limits))
                {
                    FleetReport::Stale {}
                } else {
                    worker.forward(&route, FleetCall::Task(work))?
                }
            }
        };
        if let FleetReport::Task(report) = &response
            && let FleetTaskReport::Receipt(receipt) = report.as_ref()
        {
            offered.remove(&receipt.id.task);
            if let Some(decision) = &receipt.decision {
                offered.insert(receipt.id.task.clone(), (decision.ticket.clone(), receipt.limits));
            }
        }
        worker.trust.key_for(&route.pair)?;
        let _ = channel.send(&response);
    }
}
