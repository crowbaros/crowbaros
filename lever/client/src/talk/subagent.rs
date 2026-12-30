use super::{
    Answer, ClientRequest, Connection, Ended, Event, Happening, Reply, Result, SubagentState, ThreadActivity, Typing,
    event_thread, plain, read_thread, refused, show_request,
};
use crowbar_protocol::lever::SubagentControls;

pub(crate) fn control(lever: &mut Connection, thread: &str, id: &str, run: u64, text: Option<&str>) -> Result<Ended> {
    let request = match text {
        Some(text) => ClientRequest::SteerSubagent {
            thread: thread.into(),
            subagent: id.into(),
            run,
            text: text.into(),
        },
        None => ClientRequest::StopSubagent {
            thread: thread.into(),
            subagent: id.into(),
            run,
        },
    };
    let reply = lever.request(&request)?;
    if refused(&reply).is_some() || !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    if text.is_some() {
        eprintln!("The subagent took the message.");
    } else {
        eprintln!("Asked the subagent to stop.");
    }
    Ok(Ended::Done)
}

fn hint(controls: Option<&SubagentControls>) {
    if controls.is_some_and(|c| c.steer) {
        eprintln!("Type a message and press Enter to send it to this subagent.");
    }
    if controls.is_some_and(|c| c.stop) {
        eprintln!("Type /stop to stop this subagent.");
    }
    eprintln!("Ctrl-D closes this view.");
}

pub(crate) fn open(lever: &mut Connection, thread: &str, id: &str) -> Result<Ended> {
    let Some(resumed) = read_thread(lever, thread, None)? else {
        return Ok(Ended::Failed);
    };
    let Some((turn, sub)) = resumed
        .turns
        .iter()
        .find_map(|turn| turn.subagents.iter().find(|s| s.id == id).map(|s| (turn, s)))
    else {
        eprintln!("This thread has no such subagent.");
        return Ok(Ended::Failed);
    };
    let mut activity = ThreadActivity::focused();
    for helper in &turn.subagents {
        activity
            .titles
            .insert(helper.id.clone(), plain(&helper.title).into_owned());
    }
    let mut answer = Answer::new();
    activity.resume_subagent(&mut answer, thread, sub)?;
    for request in turn.requests.iter().filter(|r| r.subagent.as_deref() == Some(id)) {
        show_request(&mut answer, request, thread, false, Some(&sub.title))?;
    }
    if sub.state != SubagentState::Working {
        return Ok(Ended::Done);
    }
    activity.working.insert(id.into(), thread.into());
    let mut controls = sub.controls.clone();
    hint(controls.as_ref());
    let mut ended = Ended::Done;
    let mut seen = controls.as_ref().map(|c| c.run);
    loop {
        match lever.next(Typing::Wanted)? {
            Happening::EndOfInput | Happening::Interrupt => break,
            Happening::Line(line) => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                answer.end_subagent_line();
                let stop = text == "/stop";
                let Some(current) = controls.as_ref().filter(|c| if stop { c.stop } else { c.steer }) else {
                    eprintln!("This subagent can’t take that action.");
                    ended = Ended::Failed;
                    continue;
                };
                ended = control(lever, thread, id, current.run, (!stop).then_some(&line))?;
            }
            Happening::Server(message) => {
                let Some(event) = message.as_event().filter(|e| event_thread(e) == Some(thread)) else {
                    continue;
                };
                match event {
                    Event::Subagent { subagent, .. } if subagent.id == id => {
                        if let Some(current) = &subagent.controls
                            && *seen.get_or_insert(current.run) != current.run
                        {
                            answer.end_subagent_line();
                            eprintln!("This subagent started another run. Open it again to follow that run.");
                            break;
                        }
                        activity.handle_shared_event(&mut answer, event)?;
                        if subagent.state != SubagentState::Working {
                            break;
                        }
                        if controls != subagent.controls {
                            controls.clone_from(&subagent.controls);
                            hint(controls.as_ref());
                        }
                    }
                    Event::SubagentText { subagent, .. } | Event::SubagentAct { subagent, .. } if subagent == id => {
                        activity.handle_shared_event(&mut answer, event)?;
                    }
                    Event::Request { request, .. } if request.subagent.as_deref() == Some(id) => {
                        show_request(&mut answer, request, thread, false, Some(&sub.title))?;
                    }
                    _ => {}
                }
            }
        }
    }
    activity.leave(&mut answer)?;
    Ok(ended)
}
