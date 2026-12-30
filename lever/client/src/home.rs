use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    AgentHomeReply, AgentHomeRequest as Request, ClientRequest, DefinitionChange, MAX_DEFINITION_BYTES, Reply,
};
use std::io::{self, IsTerminal, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const USAGE: &str = "\
usage: crowbar-agent home list
       crowbar-agent home projects
       crowbar-agent home resolve [--machine ID] [--harness ID] [--project ID]
       crowbar-agent home read PATH [--at REV]
       crowbar-agent home edit PATH [--expect REV] < FILE
       crowbar-agent home remove PATH --expect REV
       crowbar-agent home history PATH [--before REV]
       crowbar-agent home recover PATH REV [--expect CURRENT]

Use SCOPE/instructions/NAME.md, SCOPE/skills/NAME/SKILL.md or project/ID/project.json.
SCOPE is global, machine/ID, harness/ID or project/ID. Use a portable machine
label, an instance ID from crowbar-agent harnesses or a project ID from home projects.
Read a saved file first. Use --expect with its full revision to replace it.
Edits read definitions from standard input. Keep secrets out of Git history.
For SKILL.md start with ---, name: NAME, description: TEXT and --- on separate lines.
Use fleet share-home and fleet sync-home for reviewed definitions on paired machines.
Append --json for structured results from any definition command.";

pub(crate) fn input(request: &mut Request) -> Result<(), &'static str> {
    if let Request::Edit { text, .. } = request {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            eprintln!("Enter the definition, then press Ctrl+D on an empty line. Keep secrets out of Git history.");
        }
        stdin
            .lock()
            .take(MAX_DEFINITION_BYTES as u64 + 1)
            .read_to_string(text)
            .map_err(|_| "Use UTF-8 text of up to 64 KiB.")?;
        if text.len() > MAX_DEFINITION_BYTES {
            return Err("Keep the definition within 64 KiB.");
        }
    }
    Ok(())
}

pub(crate) fn projects(lever: &mut Connection) -> io::Result<Ended> {
    let reply = lever.request(&ClientRequest::Projects { watch: false })?;
    let Reply::Projects { projects, .. } = reply else {
        if refused(&reply).is_none() {
            eprintln!("crowbar-agent: Lever could not return the projects. Check your Lever version.");
        }
        return Ok(Ended::Failed);
    };
    if projects.is_empty() {
        println!("No open projects. You can still use global, machine and harness definitions.");
    }
    for project in projects {
        println!("{}  {}", plain(&project.id), plain(&project.name));
    }
    Ok(Ended::Done)
}

pub(crate) fn execute(lever: &mut Connection, request: &Request, json: bool) -> io::Result<Ended> {
    let reply = lever.request(&ClientRequest::AgentHome(request.clone()))?;
    let Reply::AgentHome(answer) = reply else {
        if refused(&reply).is_none() {
            eprintln!("crowbar-agent: Lever could not return the definition. Check your Lever version.");
        }
        return Ok(Ended::Failed);
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
        return Ok(Ended::Done);
    }
    match answer {
        AgentHomeReply::List { paths, revision } => {
            if paths.is_empty() {
                println!("No saved definitions. Use crowbar-agent home edit to create one.");
            } else if let Some(id) = revision {
                println!("Saved definitions at {}", plain(&id));
            }
            for path in paths {
                println!("{path}");
            }
        }
        AgentHomeReply::Resolved { definitions, revision } => {
            if definitions.is_empty() {
                println!("No personal definitions match. Use crowbar-agent home list to check the scopes.");
            } else if let Some(id) = revision {
                println!("Personal definitions at {}", plain(&id));
                println!("For the same kind and name, project takes priority, then harness, machine and global.");
            }
            for definition in definitions {
                println!("Selected  {}", definition.selected);
                for source in definition.shadowed {
                    let reason = if source.conflict {
                        "Conflicting text"
                    } else {
                        "Same text"
                    };
                    println!("  {reason} in {}", source.path);
                }
            }
        }
        AgentHomeReply::Read { revision, text, .. } => {
            eprintln!("Revision {}", plain(&revision));
            if io::stdout().is_terminal() {
                print!("{}", plain(&text));
                if !text.ends_with('\n') {
                    println!();
                }
            } else {
                io::stdout().write_all(text.as_bytes())?;
            }
        }
        AgentHomeReply::Saved { path, revision } => {
            let action = match request {
                Request::Remove { .. } => "Removed",
                Request::Recover { .. } => "Recovered",
                _ => "Saved",
            };
            println!("{action} {path} at {}", plain(&revision));
        }
        AgentHomeReply::History { versions, before } => {
            if versions.is_empty() && before.is_none() {
                if matches!(request, Request::History { before: Some(_), .. }) {
                    println!("No older versions for this path.");
                } else {
                    println!("No saved versions for this path.");
                }
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |now| now.as_secs());
            for version in versions {
                let change = match version.change {
                    DefinitionChange::Created => "Created",
                    DefinitionChange::Edited => "Edited",
                    DefinitionChange::Removed => "Removed",
                };
                let age = version_age(now, version.time);
                println!("{}  {change} {age}", plain(&version.revision));
            }
            if let Some(id) = before {
                println!("For older versions, repeat with --before {}", plain(&id));
            }
        }
    }
    Ok(Ended::Done)
}

fn version_age(now: u64, time: i64) -> String {
    crate::commands::ago(now.saturating_sub_signed(time))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_age_handles_dates_before_the_epoch_and_in_the_future() {
        assert_eq!(version_age(60, -60), "2 minutes ago");
        assert_eq!(version_age(60, 0), "1 minute ago");
        assert_eq!(version_age(60, 61), "just now");
        assert_eq!(version_age(u64::MAX, i64::MIN), crate::commands::ago(u64::MAX));
    }
}
