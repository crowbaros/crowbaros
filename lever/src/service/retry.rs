//! Sending the message of a thread's newest turn again after the turn failed
//! or was interrupted, and what to ask the person first.

use super::Service;
use super::record::Recorded;
use super::wire::{Broadcast, RequestOutcome, error_outcome};
use crate::log::Log;
use crate::store::{ThreadRecord, TurnRecord};
use crowbar_protocol::lever::{
    ErrorCode, Event as WireEvent, FailureCause, RequestState, RetryMove, RetryOffer, SendRetry, TurnFailure,
    TurnOrigin, TurnState,
};

const NAMED_CHARS: usize = 60;
const STILL_CHECKING: &str =
    "Lever is still checking which files this turn changed, so some of its work may have run. Retry may repeat it.";

impl Service {
    pub(super) fn retry_destination(
        &self,
        thread: &str,
        turn: &TurnRecord,
        destination: &RetryMove,
    ) -> Result<String, RequestOutcome> {
        let storage = |error: String| error_outcome(ErrorCode::StorageError, &error);
        let refused = |message: &str| error_outcome(ErrorCode::Refused, message);
        let record = self.recorded();
        let meta = record
            .meta(thread)
            .map_err(storage)?
            .ok_or_else(|| refused("Open this thread again."))?;
        if !turn.failure.as_ref().is_some_and(|failure| {
            failure.cause == FailureCause::UsageLimit && failure.instance.as_ref() == Some(&meta.harness_instance)
        }) || meta.has_pending_move()
            || meta.harness_instance == destination.instance
            || meta.cwd != destination.cwd
            || meta.mode != destination.mode
        {
            return Err(refused(
                "The thread changed. Check the harness, folder and access before continuing.",
            ));
        }
        if turn.delegate.is_some()
            || record
                .task_parent(thread)
                .map_err(storage)?
                .is_some_and(|parent| !parent.independent)
            || record.held_link(thread).map_err(storage)?.is_some()
        {
            return Err(refused(
                "Keep this assignment on its harness so the parent can track its work and access.",
            ));
        }
        let instance = &destination.instance;
        let unavailable =
            || refused("Choose a signed-in harness that offers this Model and access in the thread’s folder.");
        let config = self.instance_config(instance).ok_or_else(unavailable)?;
        let mode = self
            .instance_status(config)
            .retry_mode(&meta.mode)
            .ok_or_else(unavailable)?;
        let catalog = self
            .model_catalog(instance, &self.models_dir(instance, Some(&meta.cwd)))
            .ok_or_else(unavailable)?;
        if !catalog.supported
            || !catalog.modes.iter().any(|id| id == mode)
            || catalog.forbidden.iter().any(|id| id == mode)
            || config.models.hidden.contains(&destination.model)
            || !catalog.models.iter().any(|model| model.id == destination.model)
            || crate::factory::is_auto(mode)
                && self
                    .auto_unavailable(instance, &meta.cwd, Some(&destination.model))
                    .is_some()
        {
            return Err(unavailable());
        }
        self.check_cached_model(instance, &meta.cwd, &destination.model)?;
        self.check_mode(Some(instance), Some(&meta.cwd), mode)?;
        Ok(mode.to_owned())
    }

    pub(super) fn note_failure(
        &mut self,
        thread: &str,
        turn: u64,
        cause: Option<FailureCause>,
        resets_at: Option<i64>,
        ours: bool,
        log: &mut Log,
    ) {
        if ours {
            self.record().error_is_ours(thread, turn, log);
        }
        let Some(cause) = cause else { return };
        let meta = self.recorded().meta(thread).ok().flatten();
        let instance = meta.as_ref().map(|meta| meta.harness_instance.clone());
        let offers_sign_in = cause == FailureCause::NotSignedIn
            && instance
                .as_deref()
                .and_then(|id| self.instance_config(id))
                .is_some_and(|instance| instance.kind.offers_signin());
        let now = super::wire::unix_now();
        let failure = TurnFailure {
            resets_at: resets_at.filter(|&at| {
                cause == FailureCause::UsageLimit && at > now && at - now <= super::later::MAX_AHEAD_SECS
            }),
            cause,
            offers_sign_in,
            harness: meta.map_or_else(
                || "The harness".into(),
                |meta| self.resolve_thread_harness_name(&meta.harness_instance, Some(&meta.harness_name)),
            ),
            instance,
        };
        self.record().turn_failure(thread, turn, &failure, log);
    }
}

impl Recorded<'_> {
    pub(super) fn turn_unanswered(&self, thread: &str, turn: u64, failed: Option<&str>) -> Broadcast {
        let recorded = self.thread_turns(thread, turn, turn).ok().flatten();
        let retry = recorded
            .as_ref()
            .filter(|_| self.newest_turn(thread, turn))
            .and_then(|record| self.offered_retry(record, turn));
        let failure = recorded.and_then(|mut record| record.turns.pop()?.failure);
        let thread_id = thread.to_string();
        let thread = thread_id.clone();
        let event = match failed {
            Some(message) => WireEvent::Failed {
                thread,
                turn,
                message: message.to_string(),
                failure,
                retry,
            },
            None => WireEvent::Interrupted {
                thread,
                turn,
                failure,
                retry,
            },
        };
        Broadcast {
            thread_id,
            message: event.into(),
        }
    }

    pub(super) fn waits_for_retry(&self, thread: &str) -> bool {
        let newest = self.latest_turn(thread).ok().flatten().map(|(turn, ..)| turn);
        newest
            .and_then(|turn| self.thread_turns(thread, turn, turn).ok().flatten())
            .is_some_and(|record| {
                let stopped = |turn: &TurnRecord| {
                    turn.state == TurnState::Failed && turn.failure.as_ref().is_some_and(TurnFailure::stops_queue)
                };
                record
                    .turns
                    .first()
                    .is_some_and(|turn| stopped(turn) && self.offered_retry(&record, turn.turn).is_some())
            })
    }

    pub(super) fn queue_waits_for_person(&self, thread: &str) -> bool {
        matches!(self.latest_turn(thread), Ok(Some((_, TurnState::Interrupted, _)))) || self.waits_for_retry(thread)
    }

    pub(super) fn offered_retry(&self, thread: &ThreadRecord, number: u64) -> Option<RetryOffer> {
        let turn = thread.turns.iter().rev().find(|turn| turn.turn == number)?;
        let goal = self.goal_turn(&thread.id, turn.turn).ok()?;
        if turn.sender.is_some() {
            let source = self.sent_by(&thread.id, turn.turn).ok()??;
            if !self.message_notes_visible(&thread.id, source.input) {
                return None;
            }
        }
        if goal == crate::store::GoalTurn::Closed
            || turn.origin == Some(TurnOrigin::Wait)
                && (goal == crate::store::GoalTurn::Open || !self.goal_inputs_visible(&thread.id, turn.turn).ok()?)
        {
            return None;
        }
        retry_offer(thread, turn, self.comparing_turn(&thread.id, turn.turn))
    }

    fn newest_turn(&self, thread: &str, turn: u64) -> bool {
        matches!(self.latest_turn(thread), Ok(Some((latest, ..))) if latest == turn)
    }

    pub(super) fn retried_turn(&self, thread: Option<&str>, retry: &SendRetry) -> Result<TurnRecord, RequestOutcome> {
        let refused = |message: &str| Err(error_outcome(ErrorCode::Refused, message));
        let Some(thread) = thread else {
            return refused("Choose the thread whose message to send again.");
        };
        let mut record = match self.thread_turns(thread, retry.turn, retry.turn) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(error_outcome(
                    ErrorCode::NoThread,
                    &format!("There is no thread {thread}."),
                ));
            }
            Err(err) => return Err(error_outcome(ErrorCode::StorageError, &err)),
        };
        if !self.newest_turn(thread, retry.turn) {
            return refused("The thread has gone on since this message. Retry is for its newest message.");
        }
        let Some((offer, turn)) = self.offered_retry(&record, retry.turn).zip(record.turns.pop()) else {
            return refused("The thread's newest message cannot be sent again.");
        };
        let checking = self.comparing_turn(thread, retry.turn).then(|| STILL_CHECKING.into());
        match offer.ask.or(checking) {
            Some(ask) if !retry.repeat => Err(error_outcome(ErrorCode::MayRepeat, &ask)),
            _ => Ok(turn),
        }
    }
}

fn retry_offer(thread: &ThreadRecord, turn: &TurnRecord, comparing: bool) -> Option<RetryOffer> {
    let ended = matches!(turn.state, TurnState::Failed | TurnState::Interrupted);
    let retryable = matches!(turn.origin, None | Some(TurnOrigin::Launch | TurnOrigin::Wait));
    let sent = !turn.message.trim().is_empty() || !turn.images.is_empty() || !turn.documents.is_empty();
    let assigned = turn.turn == 1 && thread.parent.is_some();
    let inherited = thread
        .fork
        .as_ref()
        .is_some_and(|fork| turn.turn <= fork.inherited_turns());
    (ended && retryable && sent && !assigned && !inherited).then(|| RetryOffer {
        ask: ask_first(turn, comparing),
        leaves_out_shares: !turn.shares.is_empty(),
    })
}

fn ask_first(turn: &TurnRecord, comparing: bool) -> Option<String> {
    let TurnRecord {
        acts,
        subagents,
        tasks,
        requests,
        changes,
        answer,
        steered,
        incomplete,
        state,
        turn: _,
        message: _,
        shares: _,
        images: _,
        documents: _,
        delegate: _,
        videos: _,
        error: _,
        failure: _,
        mode: _,
        origin: _,
        sender: _,
        started: _,
        ended: _,
        thoughts: _,
        compactions: _,
        share_requests: _,
        notes: _,
        queued: _,
    } = turn;
    let mut ran = acts
        .iter()
        .map(|act| act.title.as_str())
        .chain(subagents.iter().map(|subagent| subagent.title.as_str()))
        .chain(tasks.iter().map(|task| task.purpose.as_deref().unwrap_or("Task")));
    let answered = requests
        .iter()
        .find(|request| !matches!(request.state, RequestState::Waiting | RequestState::Withdrawn));
    let compared = changes.as_ref().filter(|_| !comparing);
    let incomplete = *incomplete || compared.is_some_and(|changes| changes.incomplete);
    let mut question = if let Some(first) = ran.next() {
        let more = match ran.count() {
            0 => String::new(),
            1 => " and 1 more act".into(),
            n => format!(" and {n} more acts"),
        };
        let missing = if incomplete {
            ", and maybe others missing from its record"
        } else {
            ""
        };
        format!(
            "This turn ran “{}”{more}{missing}. Retry may repeat that work.",
            named(first)
        )
    } else if let Some(request) = answered {
        format!(
            "You answered “{}” in this turn, so some of its work may have run. Retry may repeat it.",
            named(&request.title)
        )
    } else if compared.is_some_and(|changes| changes.files > 0) {
        "Files changed during this turn, so some of its work may have run. Retry may repeat it.".into()
    } else if incomplete {
        "The record of this turn may be incomplete, so some of its work may have run. Retry may repeat it.".into()
    } else if !answer.trim().is_empty() {
        "This turn had begun its reply. Retry starts it over.".into()
    } else if *state == TurnState::Interrupted {
        "This turn was cut off, so some of its work may have run. Retry may repeat it.".into()
    } else if steered.iter().any(|steer| steer.sender.is_some()) {
        "This turn had taken later messages.".into()
    } else if !steered.is_empty() {
        "This turn had taken your later messages.".into()
    } else {
        return None;
    };
    if !steered.is_empty() {
        question.push_str(" Only its first message is sent again.");
    }
    Some(question)
}

fn named(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return "an act".into();
    }
    if line.chars().count() <= NAMED_CHARS {
        return line;
    }
    let mut short: String = line.chars().take(NAMED_CHARS - 1).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests;
