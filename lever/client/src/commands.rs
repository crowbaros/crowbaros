//! One-shot administrative subcommands for `crowbar-agent`: listing threads,
//! status, models, efforts, commands, modes, projects, answers, unqueue, stop,
//! and thread lifecycle (archive/delete).

use crate::connection::{Connection, plain};
use crate::render::{mode_name, refused};
use crate::talk::Ended;
use crowbar_ipc::protocol::{ClientRequest, Reply};
use std::io::Result;
use std::time::{SystemTime, UNIX_EPOCH};

/// `crowbar-agent --resume ID --model M`: set a thread's Model.
pub fn set_model(lever: &mut Connection, thread: &str, model: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetModel {
        thread: thread.to_string(),
        model: model.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::ModelSet { thread, model } = reply else {
        return Ok(Ended::Failed);
    };
    eprintln!("Model for {} set to {}.", plain(&thread), plain(&model));
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --mode M`: set a thread's mode.
pub fn set_mode(lever: &mut Connection, thread: &str, mode: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetMode {
        thread: thread.to_string(),
        mode: mode.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::ModeSet { thread, mode } = reply else {
        return Ok(Ended::Failed);
    };
    eprintln!("{} is now in {}.", plain(&thread), mode_name(&mode));
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --answer REQUEST ANSWER`: answer a request.
pub fn answer(lever: &mut Connection, thread: &str, request: &str, answer: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Answer {
        thread: thread.to_string(),
        request: request.to_string(),
        answer: answer.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Answered {answer}.");
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --unqueue Q`: take back a message that waits.
pub fn unqueue(lever: &mut Connection, thread: &str, queued: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Unqueue {
        thread: thread.to_string(),
        queued: queued.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Taken back.");
    Ok(Ended::Done)
}

/// How long until `at`, as the person reads it.
fn from_now(at: i64, now: i64) -> String {
    let secs = (at - now).max(0);
    match secs {
        0..60 => "in under a minute".to_string(),
        60..3600 => format!("in {} min", secs / 60),
        3600..86_400 => format!("in {} h {} min", secs / 3600, (secs % 3600) / 60),
        _ => format!("in {} days", secs / 86_400),
    }
}

/// `crowbar-agent waits`: every wait that outlasts its turn, with its thread,
/// what it waits on, and how it stands.
pub fn waits(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Waits {
        thread: None,
        watch: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Waits { waits } = reply else {
        return Ok(Ended::Failed);
    };
    if waits.is_empty() {
        eprintln!("No thread waits on anything.");
        return Ok(Ended::Done);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    for wait in &waits {
        let mut how = Vec::new();
        match wait.held.as_deref() {
            Some("too-often") => how.push("held: it came too often".to_string()),
            Some("passed") => how.push("passed while it was held: it will not come".to_string()),
            Some(_) => how.push("held until your next message to the thread".to_string()),
            None => {}
        }
        if wait.came {
            how.push("came: its turn starts when the thread is free".to_string());
        }
        if let (Some(next), None) = (wait.next, wait.held.as_ref()) {
            how.push(format!("next {}", from_now(next, now)));
        }
        if !wait.repeat && wait.on != "time" {
            how.push("once".to_string());
        }
        let how = if how.is_empty() {
            String::new()
        } else {
            format!("  ({})", how.join(", "))
        };
        println!(
            "{}  {}  {}{how}",
            plain(&wait.wait),
            plain(&wait.thread),
            plain(&wait.what)
        );
    }
    Ok(Ended::Done)
}

/// `crowbar-agent end-wait W`: end a wait.
pub fn end_wait(lever: &mut Connection, wait: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::EndWait { wait: wait.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    eprintln!("Ended.");
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --project NAME [--place DIR | --path DIR]`:
/// make a thread a project tied to a folder.
pub fn make_project(
    lever: &mut Connection,
    thread: &str,
    name: Option<&str>,
    place: Option<&str>,
    path: Option<&str>,
) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::MakeProject {
        thread: thread.to_string(),
        name: name.map(str::to_string),
        place: place.map(str::to_string),
        path: path.map(str::to_string),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::ProjectMade { thread, cwd, created } = reply else {
        return Ok(Ended::Failed);
    };
    let thread = plain(&thread);
    let cwd = plain(&cwd);
    if created {
        eprintln!("{thread} is now a project at {cwd} (created).");
    } else {
        eprintln!("{thread} is now a project at {cwd}.");
    }
    Ok(Ended::Done)
}

/// `crowbar-agent default-mode [ask-first|full-access]`: show or set the mode
/// new threads start in.
pub fn default_mode(lever: &mut Connection, mode: Option<&str>) -> Result<Ended> {
    let Some(mode) = mode else {
        let reply = lever.request(&ClientRequest::Status)?;
        if refused(&reply).is_some() {
            return Ok(Ended::Failed);
        }
        let Reply::Status(status) = reply else {
            return Ok(Ended::Failed);
        };
        let default = status.default_mode.unwrap_or_default();
        println!("New threads start in {}.", mode_name(&default));
        return Ok(Ended::Done);
    };
    let reply = lever.request(&ClientRequest::SetDefaultMode { mode: mode.to_string() })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::DefaultMode { mode } = reply else {
        return Ok(Ended::Failed);
    };
    eprintln!("New threads start in {}.", mode_name(&mode));
    Ok(Ended::Done)
}

/// `crowbar-agent models`: list the Models the harness offers.
pub fn models(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Models { refresh: false })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Models(offer) = reply else {
        return Ok(Ended::Failed);
    };
    if !offer.supported {
        eprintln!("The harness does not list Models.");
        return Ok(Ended::Done);
    }
    if offer.models.is_empty() {
        eprintln!("No Models are available. Run `crowbar-agent free-models on` or `crowbar-agent login`.");
        return Ok(Ended::Done);
    }
    let default = offer.default_model.as_deref();
    for entry in &offer.models {
        let id = plain(&entry.id);
        let name = plain(&entry.name);
        let mark = if default == Some(entry.id.as_str()) {
            "  (default)"
        } else {
            ""
        };
        if name.is_empty() || name == id {
            println!("{id}{mark}");
        } else {
            println!("{id}  {name}{mark}");
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent efforts M`: list the effort levels of a Model.
pub fn efforts(lever: &mut Connection, model: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Efforts {
        model: model.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Efforts { efforts: levels, .. } = reply else {
        return Ok(Ended::Failed);
    };
    if levels.is_empty() {
        eprintln!("{model} has no effort levels.");
        return Ok(Ended::Done);
    }
    for level in &levels {
        let id = plain(&level.id);
        let name = plain(&level.name);
        if name.is_empty() || name == id {
            println!("{id}");
        } else {
            println!("{id}  {name}");
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent --resume ID --effort E`: set a thread's effort.
pub fn set_effort(lever: &mut Connection, thread: &str, effort: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::SetEffort {
        thread: thread.to_string(),
        effort: Some(effort.to_string()),
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::EffortSet { effort, .. } = reply else {
        return Ok(Ended::Failed);
    };
    let applied = effort.unwrap_or_default();
    eprintln!("{thread} is now at effort {}.", plain(&applied));
    Ok(Ended::Done)
}

/// `crowbar-agent commands`: list the commands the harness offers. Lever
/// has the harness say when it has not yet, so this asks again for a while.
pub fn commands(lever: &mut Connection) -> Result<Ended> {
    let mut reply = lever.request(&ClientRequest::Commands { thread: None })?;
    for _ in 0..50 {
        if refused(&reply).is_some() {
            return Ok(Ended::Failed);
        }
        if matches!(reply, Reply::Commands { known: true, .. }) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        reply = lever.request(&ClientRequest::Commands { thread: None })?;
    }
    let Reply::Commands { commands: list, .. } = reply else {
        return Ok(Ended::Failed);
    };
    if list.is_empty() {
        eprintln!("The harness offers no commands.");
        return Ok(Ended::Done);
    }
    for entry in &list {
        let name = plain(&entry.name);
        let description = plain(&entry.description);
        if description.is_empty() {
            println!("/{name}");
        } else {
            println!("/{name}  {description}");
        }
    }
    Ok(Ended::Done)
}

/// `crowbar-agent free-models [on|off]`: show or switch OpenCode's free hosted Models.
pub fn free_models(lever: &mut Connection, enabled: Option<bool>) -> Result<Ended> {
    match enabled {
        None => {
            let reply = lever.request(&ClientRequest::Status)?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::Status(status) = reply else {
                return Ok(Ended::Failed);
            };
            println!(
                "Free hosted Models: {}.",
                if status.free_hosted_models { "on" } else { "off" }
            );
            Ok(Ended::Done)
        }
        Some(enable) => {
            let reply = lever.request(&ClientRequest::SetFreeModels { enabled: enable })?;
            if refused(&reply).is_some() {
                return Ok(Ended::Failed);
            }
            let Reply::FreeModels { enabled, .. } = reply else {
                return Ok(Ended::Failed);
            };
            eprintln!("Free hosted Models turned {}.", if enabled { "on" } else { "off" });
            Ok(Ended::Done)
        }
    }
}

/// `crowbar-agent --stop ID`: stop a working turn in a thread.
pub fn stop(lever: &mut Connection, thread: &str) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Stop {
        thread: thread.to_string(),
        turn: None,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    if !matches!(reply, Reply::Ok) {
        return Ok(Ended::Failed);
    }
    // Lever has taken the request. The turn's own end, which `--resume` and
    // `--list` show, says whether it stopped.
    eprintln!("Asked the Agent to stop.");
    Ok(Ended::Done)
}

/// `crowbar-agent status`: Lever's version and configured harnesses.
pub fn status(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Status)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::Status(info) = reply else {
        return Ok(Ended::Failed);
    };
    let version = plain(&info.lever_version);
    if info.harnesses.is_empty() {
        println!("Lever {version} is running with no harness available.");
        return Ok(Ended::Failed);
    }
    let names: Vec<String> = info
        .harnesses
        .iter()
        .map(|h| plain(&h.name).into_owned())
        .filter(|n| !n.is_empty())
        .collect();
    let running = if info.harness_started { "running" } else { "idle" };
    println!("Lever {version}: {} ({running}).", names.join(", "));
    println!(
        "New threads start in {}.",
        mode_name(info.default_mode.as_deref().unwrap_or_default())
    );
    let activity = lever.request(&ClientRequest::Watch)?;
    if refused(&activity).is_some() {
        return Ok(Ended::Failed);
    }
    if let Reply::Activity { working, waiting } = activity {
        let working: Vec<String> = working.iter().map(|id| plain(id).into_owned()).collect();
        let waiting: Vec<String> = waiting.iter().map(|id| plain(id).into_owned()).collect();
        if !working.is_empty() {
            println!("Working: {}.", working.join(", "));
        }
        if !waiting.is_empty() {
            println!("Waiting for you: {}.", waiting.join(", "));
        }
    }
    Ok(Ended::Done)
}

/// How long ago a time was, in words.
fn ago(seconds: u64) -> String {
    let count = |count: u64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match seconds {
        0..60 => "just now".to_string(),
        60..3600 => count(seconds / 60, "minute"),
        3600..86400 => count(seconds / 3600, "hour"),
        _ => count(seconds / 86400, "day"),
    }
}

/// `crowbar-agent --list`: each thread on a line, the newest first.
pub fn list(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::List {
        watch: false,
        archived: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    let Reply::List { threads } = reply else {
        return Ok(Ended::Failed);
    };
    if threads.is_empty() {
        eprintln!("No threads yet.");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_secs())
        .unwrap_or(0);
    for thread in &threads {
        let updated = u64::try_from(if thread.updated > 0 {
            thread.updated
        } else {
            thread.started
        })
        .unwrap_or(now);
        let sub_note = match thread.subagents {
            0 => String::new(),
            1 => "  (1 subagent)".to_string(),
            n => format!("  ({n} subagents)"),
        };
        let badge = match thread.state.as_str() {
            _ if thread.waiting => "  (waiting for you)",
            _ if thread.working => "  (working)",
            "working" => "  (working)",
            "failed" => "  (failed)",
            "stopped" => "  (stopped)",
            "interrupted" => "  (interrupted)",
            _ => "",
        };
        println!(
            "{}  {:<14}  {} turn{}  {}{sub_note}{badge}",
            plain(&thread.thread),
            ago(now.saturating_sub(updated)),
            thread.turns,
            if thread.turns == 1 { " " } else { "s" },
            plain(&thread.title),
        );
    }
    Ok(Ended::Done)
}

/// Archive preserves the record; delete asks the harness to remove its session too.
pub fn lifecycle(lever: &mut Connection, op: &str, thread: &str) -> Result<Ended> {
    let req = if op == "archive" {
        ClientRequest::Archive {
            thread: thread.to_string(),
            archived: None,
        }
    } else {
        ClientRequest::Delete {
            thread: thread.to_string(),
        }
    };
    let reply = lever.request(&req)?;
    if refused(&reply).is_some() {
        return Ok(Ended::Failed);
    }
    match (op, reply) {
        ("archive", Reply::Archived { .. }) => {}
        ("delete", Reply::Deleted { warning, .. }) => {
            if let Some(warning) = warning {
                eprintln!("{}", plain(&warning));
            }
        }
        _ => return Ok(Ended::Failed),
    }
    eprintln!("Thread {}.", if op == "archive" { "archived" } else { "deleted" });
    Ok(Ended::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_said_in_the_largest_unit_that_fits() {
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(7199), "1 hour ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(3 * 86400 + 5), "3 days ago");
    }
}
