use super::{
    ClientRequest, Connection, Ended, ErrorCode, Reply, Result, Selection, ThreadActivity, after_delivery,
    build_send_request, deliver, plain, project, refused,
};
use crowbar_protocol::lever::{CONTINUE_MESSAGE, RetryMove, SendRetry};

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

fn retry_move(
    lever: &mut Connection,
    record: &crowbar_protocol::lever::ResumedWire,
    instance: &str,
    model: Option<&str>,
) -> Result<Option<Destination>> {
    let Some(mode) = record.mode.as_deref() else {
        return Ok(None);
    };
    if record.instance.as_deref() == Some(instance) || record.current().is_some_and(|turn| turn.delegate.is_some()) {
        return Ok(None);
    }
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(None);
    };
    let Some(target) = snapshot
        .instances
        .iter()
        .find(|i| i.config.id == instance && i.retry_mode(mode).is_some())
    else {
        return Ok(None);
    };
    let reply = lever.request(&ClientRequest::Models {
        instance: Some(instance.to_owned()),
        cwd: Some(record.cwd.clone()),
        refresh: false,
        include_hidden: false,
    })?;
    let Reply::Models { offer, .. } = reply else {
        return Ok(None);
    };
    let found = target
        .retry_models(mode, &offer)
        .filter(|m| model.is_none_or(|id| m.id == id))
        .min_by_key(|m| Some(&m.id) != offer.default_model.as_ref());
    Ok(found.map(|chosen| Destination {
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
    }))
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
        let failure = record.current().and_then(|turn| turn.failure.as_ref());
        if record.parent.as_ref().is_some_and(|parent| !parent.independent)
            || record.side.as_ref().is_some_and(|side| !side.independent)
        {
            eprintln!("This assignment stays on its harness so the parent can track its work and access.");
            return Ok(Ended::Refused);
        }
        if record.pending_move.is_some()
            || !failure.is_some_and(|failure| {
                failure.cause == crowbar_protocol::lever::FailureCause::UsageLimit
                    && failure.instance == record.instance
            })
        {
            eprintln!("Choose an unanswered message at the current harness’s usage limit.");
            return Ok(Ended::Refused);
        }
        match choice {
            RetryChoice::AtReset => {
                let Some(at) = crate::render::future_reset(failure) else {
                    eprintln!("There is no upcoming reset time for this message. You can retry now.");
                    return Ok(Ended::Refused);
                };
                next.at = Some(at);
            }
            RetryChoice::Harness { instance, model } => {
                let Some(target) = retry_move(lever, &record, instance, model.as_deref())? else {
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
            eprintln!("{name} gets a shortened history and uses its own plan.");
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
