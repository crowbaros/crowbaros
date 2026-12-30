use super::{
    Channel, Failure, FleetCall, FleetPair, FleetReply, FleetReport, FleetRequest, News, Result, Role, Route, Worker,
    accept, listen, transport,
};
use crowbar_protocol::lever::{FleetThreadCall as Call, FleetThreadReport as Report, MovedHistory, ThreadTransfer};
use std::net::SocketAddr;
use std::sync::mpsc;
use std::time::Duration;
use zeroize::Zeroizing;

const TRANSFER_LIMIT: Duration = Duration::from_secs(120);

pub(crate) enum Transfer {
    Release {
        pair: FleetPair,
        transfer: ThreadTransfer,
        reply: mpsc::Sender<Vec<u8>>,
    },
    Arrive {
        pair: FleetPair,
        transfer: ThreadTransfer,
        history: MovedHistory,
        reply: mpsc::Sender<FleetReport>,
    },
}

pub(super) fn after_offer(
    worker: &Worker,
    channel: &mut Channel<'_>,
    pair: &FleetPair,
    operation: &FleetCall,
    response: FleetReport,
) -> Result<FleetReport> {
    let (FleetCall::Threads(call), FleetReport::Threads(report)) = (operation, &response) else {
        return Ok(response);
    };
    let Report::Ready { transfer } = report.as_ref() else {
        return Ok(response);
    };
    if !matches!(call.as_ref(),Call::Take{transfer:requested} if transfer==requested && transfer.goes_to(pair)) {
        return Err(Failure::Verification);
    }
    let deadline = transport::now().saturating_add(TRANSFER_LIMIT);
    let (reply, result) = mpsc::channel();
    worker.notify(News::Transfer(Box::new(Transfer::Release {
        pair: pair.clone(),
        transfer: transfer.clone(),
        reply,
    })))?;
    let history = Zeroizing::new(
        result
            .recv_timeout(transport::remaining(deadline)?)
            .map_err(|_| Failure::Cancelled)?,
    );
    worker.trust.key_for(pair)?;
    channel.transfer_step(deadline);
    channel.send(&history.len())?;
    let mut sent = 0;
    for part in history.chunks(transport::MAX_BODY) {
        channel.transfer_step(deadline);
        channel.send_bytes(part)?;
        sent += part.len();
        channel.transfer_step(deadline);
        if sent < history.len() && channel.receive::<usize>()? != sent {
            return Err(Failure::Verification);
        }
    }
    channel.receive()
}

fn arrival(
    worker: &Worker,
    channel: &mut Channel<'_>,
    pair: &FleetPair,
    transfer: &ThreadTransfer,
) -> Result<FleetReport> {
    let deadline = transport::now().saturating_add(TRANSFER_LIMIT);
    channel.transfer_step(deadline);
    let length: usize = channel.receive()?;
    if !(1..=MovedHistory::MAX_BYTES).contains(&length) {
        return Err(Failure::Size);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while bytes.len() < length {
        channel.transfer_step(deadline);
        let part = channel.receive_bytes()?;
        if part.len() != (length - bytes.len()).min(transport::MAX_BODY) {
            return Err(Failure::Size);
        }
        bytes.extend_from_slice(&part);
        if bytes.len() < length {
            channel.transfer_step(deadline);
            channel.send(&bytes.len())?;
        }
    }
    let history: MovedHistory = serde_json::from_slice(&bytes).map_err(|_| Failure::Verification)?;
    if !history.valid() {
        return Err(Failure::Verification);
    }
    worker.trust.key_for(pair)?;
    let (reply, result) = mpsc::channel();
    worker.notify(News::Transfer(Box::new(Transfer::Arrive {
        pair: pair.clone(),
        transfer: transfer.clone(),
        history,
        reply,
    })))?;
    let receipt = result
        .recv_timeout(transport::remaining(deadline)?)
        .map_err(|_| Failure::Cancelled)?;
    channel.transfer_step(deadline);
    Ok(receipt)
}

pub(super) fn serve(worker: &Worker, pair: FleetPair, address: SocketAddr, accept_moves: bool) -> Result<FleetReply> {
    let key = worker.trust.key_for(&pair)?;
    let listener = listen(address)?;
    let reply = FleetReply::SharingThreads {
        pair: pair.clone(),
        address: listener.local_addr()?,
        accept_moves,
    };
    match worker.next(reply, None)? {
        FleetRequest::Wait {} => (),
        FleetRequest::Cancel {} => return Ok(FleetReply::Cancelled {}),
        _ => return Err(Failure::Step),
    }
    let route = Route {
        pair,
        thread: String::new(),
        id: transport::encode(&*transport::random()?),
    };
    let pair = &route.pair;
    loop {
        let stream = accept(&listener, &worker.stop, None)?;
        let Ok(mut channel) = Channel::paired(stream, &worker.stop, Role::Responder, &key, pair) else {
            continue;
        };
        let Ok(call) = channel.receive::<FleetCall>() else {
            continue;
        };
        worker.trust.key_for(pair)?;
        let response = match call {
            FleetCall::Verify {} => FleetReport::Verified {},
            FleetCall::Pending {} | FleetCall::Project(_) | FleetCall::Home(_) => FleetReport::VerificationOnly {},
            FleetCall::Answer { .. } => FleetReport::Stale {},
            FleetCall::Task(_) => FleetReport::Invalid {},
            FleetCall::Threads(call) if !call.valid_for(&pair.reversed()) => FleetReport::Invalid {},
            FleetCall::Threads(call)
                if !accept_moves && matches!(call.as_ref(), Call::Offer {} | Call::Take { .. }) =>
            {
                FleetReport::Threads(Box::new(Report::Refused {
                    reason: "This route only shares threads. Allow moves on the destination first.".into(),
                }))
            }
            FleetCall::Threads(call) => worker.forward(&route, FleetCall::Threads(call))?,
        };
        worker.trust.key_for(pair)?;
        if channel.send(&response).is_ok()
            && let FleetReport::Threads(report) = response
            && let Report::Ready { transfer } = report.as_ref()
            && let Ok(receipt) = arrival(worker, &mut channel, pair, transfer)
        {
            worker.trust.key_for(pair)?;
            let _ = channel.send(&receipt);
        }
    }
}
