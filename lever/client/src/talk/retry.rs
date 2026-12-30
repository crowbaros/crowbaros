use super::{
    ClientRequest, Connection, Ended, ErrorCode, Reply, Result, Selection, ThreadActivity, after_delivery,
    build_send_request, deliver, plain, project, refused,
};
use crowbar_protocol::lever::{
    CONTINUE_MESSAGE, FailureCause, ResumedWire, RetryMove, RetryOffer, SendRetry, TurnFailure, WaitWire,
    retry_restriction,
};

#[derive(Debug, PartialEq)]
pub(crate) enum RetryChoice {
    Now,
    AtReset,
    Harness { instance: String, model: Option<String> },
}

pub(crate) fn retry_choice(args: &[&str]) -> Option<RetryChoice> {
    let valid = |id: &str| !id.trim().is_empty() && !id.starts_with('-');
    match args {
        [] => Some(RetryChoice::Now),
        ["--at-reset"] => Some(RetryChoice::AtReset),
        ["--harness", instance, rest @ ..] if valid(instance) => Some(RetryChoice::Harness {
            instance: (*instance).to_owned(),
            model: match rest {
                [] => None,
                ["--model", model] if valid(model) => Some((*model).to_owned()),
                _ => return None,
            },
        }),
        _ => None,
    }
}

pub(crate) fn retry(lever: &mut Connection, thread: &str, choice: &RetryChoice) -> Result<Ended> {
    retry_in(lever, thread, choice, &mut ThreadActivity::default(), None)
}

struct Destination {
    choice: Box<RetryMove>,
    name: String,
}

fn checked_limit(record: &ResumedWire) -> std::result::Result<&TurnFailure, &'static str> {
    let turn = record.current();
    if let Some(reason) = retry_restriction(
        record.parent.as_deref(),
        record.side.as_deref(),
        turn.and_then(|turn| turn.delegate.as_ref()),
    ) {
        return Err(reason);
    }
    turn.and_then(|turn| turn.failure.as_ref())
        .filter(|failure| {
            failure.cause == FailureCause::UsageLimit
                && record.instance.is_some()
                && failure.instance == record.instance
                && record.pending_move.is_none()
        })
        .ok_or("Choose an unanswered message at the current harness’s usage limit.")
}

fn retry_waits(lever: &mut Connection, thread: &str) -> Result<Option<Vec<WaitWire>>> {
    let reply = lever.request(&ClientRequest::Waits {
        thread: Some(thread.to_owned()),
        watch: false,
    })?;
    let Reply::Waits { waits } = reply else {
        refused(&reply);
        return Ok(None);
    };
    Ok(Some(waits))
}

fn may_move(waits: &[WaitWire], thread: &str) -> bool {
    if let Some(reason) = WaitWire::move_restriction(waits, thread) {
        eprintln!("{reason}");
        return false;
    }
    true
}

fn retry_destinations(
    lever: &mut Connection,
    record: &ResumedWire,
    selected: Option<&str>,
    model: Option<&str>,
) -> Result<Vec<Destination>> {
    let mut destinations = Vec::new();
    let Some(mode) = record.mode.as_deref().filter(|_| !record.cwd.is_empty()) else {
        return Ok(destinations);
    };
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(destinations);
    };
    for target in snapshot.instances.iter().filter(|candidate| {
        let id = candidate.config.id.as_str();
        record.instance.as_deref() != Some(id)
            && selected.is_none_or(|instance| instance == id)
            && candidate.retry_mode(mode).is_some()
    }) {
        let instance = target.config.id.as_str();
        let reply = lever.request(&ClientRequest::Models {
            instance: Some(instance.to_owned()),
            cwd: Some(record.cwd.clone()),
            refresh: false,
            include_hidden: false,
        })?;
        let Reply::Models { offer, .. } = reply else { continue };
        if offer.instance.as_deref() != Some(instance) {
            continue;
        }
        let Some(chosen) = target
            .retry_models(mode, &offer)
            .filter(|m| model.is_none_or(|id| m.id == id))
            .min_by_key(|m| Some(&m.id) != offer.default_model.as_ref())
        else {
            continue;
        };
        destinations.push(Destination {
            name: if target.config.name.trim().is_empty() || target.config.name == instance {
                instance.to_owned()
            } else {
                format!("{} ({instance})", target.config.name)
            },
            choice: Box::new(RetryMove {
                instance: instance.to_owned(),
                model: chosen.id.clone(),
                cwd: record.cwd.clone(),
                mode: mode.to_owned(),
            }),
        });
    }
    Ok(destinations)
}

pub(super) fn live_limit_choices(
    lever: &mut Connection,
    activity: &ThreadActivity,
    thread: &str,
    turn: u64,
    failure: Option<&TurnFailure>,
    retry: Option<&RetryOffer>,
) -> Result<()> {
    if retry.is_some()
        && failure.is_some_and(|failure| failure.cause == FailureCause::UsageLimit)
        && let Reply::Resumed(record) = lever.request(&ClientRequest::Resume {
            thread: thread.to_owned(),
            conversation: None,
        })?
        && record.current().is_some_and(|current| current.turn == turn)
    {
        limit_choices(lever, activity, &record)?;
    }
    Ok(())
}

pub(super) fn limit_choices(lever: &mut Connection, activity: &ThreadActivity, record: &ResumedWire) -> Result<()> {
    let Some(turn) = record.current().filter(|turn| {
        turn.retry.is_some()
            && turn
                .failure
                .as_ref()
                .is_some_and(|failure| failure.cause == FailureCause::UsageLimit)
    }) else {
        return Ok(());
    };
    let failure = match checked_limit(record) {
        Ok(failure) => failure,
        Err(why) => {
            eprintln!("{why}");
            return Ok(());
        }
    };
    let thread = &record.thread;
    let Some(waits) = retry_waits(lever, thread)? else {
        return Ok(());
    };
    if failure.resets_at.is_some() {
        if let Some(wait) = waits
            .iter()
            .find(|wait| wait.thread == *thread && wait.retry_turn == Some(turn.turn))
        {
            let status = match wait.held.as_deref() {
                Some("stop") => WaitWire::STOPPED_RETRY,
                Some(_) => "This retry is on hold.",
                None if wait.came => "The reset time passed. Waiting to retry.",
                None => "Retry scheduled.",
            };
            eprintln!(
                "{status} Cancel it with `crowbar-agent end-wait {}`.",
                plain(&wait.wait)
            );
        } else if let Some(hold) = turn.retry.as_ref().and_then(|offer| offer.reset_hold) {
            eprintln!("{}", hold.reason());
        } else if let Some(at) = crate::render::future_reset(Some(failure)) {
            let when = crate::sys::local_stamp(at);
            let command = activity.retry_command(thread, " --at-reset");
            eprintln!("Continue once at {when} with {command}.");
        }
    }
    if !may_move(&waits, thread) {
        return Ok(());
    }
    for target in retry_destinations(lever, record, None, None)? {
        let command = activity.retry_command(thread, &format!(" --harness {}", plain(&target.choice.instance)));
        eprintln!("Continue in {} with {command}.", plain(&target.name));
    }
    Ok(())
}

pub(super) fn retry_in(
    lever: &mut Connection,
    thread: &str,
    choice: &RetryChoice,
    activity: &mut ThreadActivity,
    mut project: Option<&mut project::Destination>,
) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Resume {
        thread: thread.to_string(),
        conversation: project.as_ref().map(|p| p.id().to_owned()),
    })?;
    let Reply::Resumed(record) = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    let Some((turn, offer)) = record.current().and_then(|turn| Some((turn.turn, turn.retry.clone()?))) else {
        return Ok(nothing_to_retry());
    };
    if let Some(destination) = project.as_mut()
        && !destination.check_retry(record.mode.as_deref())
    {
        return Ok(Ended::Refused);
    }
    if let Some(says) = offer.leaves_out() {
        eprintln!("{says}");
    }
    let mut next = SendRetry {
        turn,
        ..Default::default()
    };
    let mut destination = None;
    if *choice != RetryChoice::Now {
        let failure = match checked_limit(&record) {
            Ok(failure) => failure,
            Err(why) => {
                eprintln!("{why}");
                return Ok(Ended::Refused);
            }
        };
        match choice {
            RetryChoice::AtReset => {
                let Some(at) = crate::render::future_reset(Some(failure)) else {
                    eprintln!("There is no upcoming reset time for this message. You can retry now.");
                    return Ok(Ended::Refused);
                };
                if let Some(hold) = offer.reset_hold {
                    eprintln!("{}", hold.reason());
                    return Ok(Ended::Refused);
                }
                next.at = Some(at);
            }
            RetryChoice::Harness { instance, model } => {
                let Some(waits) = retry_waits(lever, thread)? else {
                    return Ok(Ended::Refused);
                };
                if !may_move(&waits, thread) {
                    return Ok(Ended::Refused);
                }
                let Some(target) = retry_destinations(lever, &record, Some(instance), model.as_deref())?.pop() else {
                    eprintln!("Choose another signed-in harness with a Model that supports this folder and access.");
                    return Ok(Ended::Refused);
                };
                destination = Some(target);
            }
            RetryChoice::Now => {}
        }
    }
    let mut ask = offer.ask;
    loop {
        let repeat = ask.is_some();
        if let Some(ask) = ask.take() {
            eprintln!("{}", plain(&ask));
            eprintln!("To go on instead, send a message such as: {CONTINUE_MESSAGE}");
            if let Some(ended) = crate::commands::confirm(lever, "Send the message again?", None)? {
                return Ok(ended);
            }
        }
        if let Some(target) = &destination {
            let name = plain(&target.name);
            eprintln!("{}", crowbar_protocol::lever::retry_move_notice(&name));
            let question = format!("Move to {name} and retry with {}?", plain(&target.choice.model));
            if let Some(ended) = crate::commands::confirm(lever, &question, None)? {
                return Ok(ended);
            }
            next.move_to = Some(target.choice.clone());
        }
        let mut request = build_send_request(Some(thread), None, &Selection::default(), None, "");
        if let ClientRequest::Send {
            retry,
            conversation,
            expected_mode,
            workspace,
            ..
        } = &mut request
        {
            if let Some(destination) = project.as_ref() {
                *conversation = Some(destination.id().to_owned());
                expected_mode.clone_from(&record.mode);
                *workspace = destination.expected_workspace();
            }
            next.repeat = repeat;
            *retry = Some(next.clone());
        }
        match deliver(lever, &request)? {
            Reply::Ok if let Some(at) = next.at => {
                eprintln!(
                    "Retry scheduled for {}. Find it with `crowbar-agent waits` and cancel with `crowbar-agent end-wait ID`.",
                    crate::sys::local_stamp(at)
                );
                return Ok(Ended::Done);
            }
            Reply::Error {
                code: ErrorCode::MayRepeat,
                message,
                ..
            } if !repeat => ask = Some(message),
            reply => {
                if matches!(reply, Reply::Sent { .. } | Reply::Queued { .. })
                    && let Some(parent) = record.parent.as_deref()
                    && !activity.follows_assignment()
                {
                    super::follow_during_turn(lever, thread, parent, activity)?;
                }
                return after_delivery(lever, &mut Some(thread.to_string()), reply, activity)
                    .map(|outcome| outcome.ended);
            }
        }
    }
}

pub(super) fn nothing_to_retry() -> Ended {
    eprintln!("There is no unanswered message to send again in this thread.");
    Ended::Refused
}
