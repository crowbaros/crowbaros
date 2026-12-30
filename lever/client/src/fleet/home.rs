use super::preferences::{home, read};
use super::{Connection, Ended, Happening, Typing, confirm, contact, identity, io, projects, refused, request};
use crowbar_protocol::lever::{
    AgentHomeReply, AgentHomeRequest, ClientRequest, DefinitionChange, DefinitionKind, DefinitionPath, DefinitionScope,
    FleetCall, FleetDestination, FleetHomeCall, FleetHomeReport, FleetPair, FleetReply, FleetReport, FleetRequest,
    HomeFile, HomeOffer, HomeReview, HomeSelection, LinkedProject, LinkedProjectReply, LinkedProjectRequest,
    MAX_SHARED_DEFINITIONS, Reply, ReviewHome, SharedDefinition, definition_preview, is_definition_revision,
};
use std::io::IsTerminal;
use std::net::SocketAddr;

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Share(SocketAddr, Vec<(DefinitionPath, bool)>),
    Inspect(SocketAddr),
    Sync(SocketAddr, Option<String>, Vec<DefinitionPath>),
}

pub(super) fn share(listen: SocketAddr, mut words: &[&str]) -> Result<Command, String> {
    let mut files = Vec::new();
    while !words.is_empty() {
        let (raw, removed, rest) = match words {
            ["--removed", file, rest @ ..] => (*file, true, rest),
            [file, rest @ ..] => (*file, false, rest),
            [] => break,
        };
        let path = DefinitionPath::try_from(raw.to_owned())?;
        if files.len() == MAX_SHARED_DEFINITIONS || files.iter().any(|(other, _)| other == &path) {
            return Err("Choose up to 16 different paths. Use --removed PATH for each removal.".into());
        }
        files.push((path, removed));
        words = rest;
    }
    if files.is_empty() {
        return Err("Choose the paths to share from crowbar-agent home list.".into());
    }
    Ok(Command::Share(listen, files))
}

pub(super) fn sync(address: SocketAddr, words: &[&str]) -> Result<Command, String> {
    let (local, paths) = match words {
        ["--project", local, paths @ ..] => {
            DefinitionPath::project(local)?;
            (Some((*local).to_owned()), paths)
        }
        _ => (None, words),
    };
    let mut selected = Vec::new();
    for raw in paths {
        let path = DefinitionPath::try_from((*raw).to_owned())?;
        if selected.len() == MAX_SHARED_DEFINITIONS || selected.contains(&path) {
            return Err("Choose up to 16 different paths from fleet inspect-home.".into());
        }
        selected.push(path);
    }
    Ok(Command::Sync(address, local, selected))
}

pub(super) fn execute(lever: &mut Connection, pair: FleetPair, command: &Command) -> io::Result<Ended> {
    if !matches!(command, Command::Inspect(_))
        && !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal())
    {
        eprintln!("Run this command in a terminal to review the definitions and both machine IDs.");
        return Ok(Ended::Refused);
    }
    let address = match command {
        Command::Share(listen, files) => return offer(lever, pair, *listen, files),
        Command::Inspect(at) | Command::Sync(at, ..) => *at,
    };
    let destination = FleetDestination { pair, address };
    let Some(offer) = inspect(lever, &destination)? else {
        return Ok(Ended::Refused);
    };
    println!("Shared by {}", identity(&destination.pair.peer));
    println!("Saved revision  {}", offer.selection.revision);
    for entry in &offer.selection.definitions {
        if let Some(at) = &entry.removed_at {
            println!("Removed  {} at {at}", entry.path);
        } else {
            println!("Saved    {}", entry.path);
        }
    }
    let Command::Sync(_, local, selected) = command else {
        return Ok(Ended::Done);
    };
    receive(lever, destination, offer, local.as_deref(), selected)
}

fn inspect(lever: &mut Connection, destination: &FleetDestination) -> io::Result<Option<HomeOffer>> {
    let query = FleetCall::Home(FleetHomeCall::Inspect {});
    if let Some(FleetReport::Home(report)) = contact(lever, destination, query)?
        && let FleetHomeReport::Offered(offer) = *report
        && offer.comes_from(&destination.pair)
    {
        return Ok(Some(offer));
    }
    eprintln!("Could not read the offer. Check the other machine’s fleet share-home address.");
    Ok(None)
}

fn removal(lever: &mut Connection, path: &DefinitionPath) -> io::Result<Option<String>> {
    let mut before = None;
    loop {
        let query = AgentHomeRequest::History {
            path: path.clone(),
            before,
        };
        let Some(AgentHomeReply::History { versions, before: next }) = home(lever, query)? else {
            return Ok(None);
        };
        if let Some(last) = versions.first() {
            return Ok(
                (last.change == DefinitionChange::Removed && is_definition_revision(&last.revision))
                    .then(|| last.revision.clone()),
            );
        }
        let Some(next) = next else { return Ok(None) };
        before = Some(next);
    }
}

fn show_text(label: &str, text: &str) {
    eprintln!("{label}  ({} bytes)", text.len());
    for line in definition_preview(text).split_terminator('\n') {
        eprintln!("    | {line}");
    }
    if !text.ends_with('\n') {
        eprintln!("    No final line break");
    }
}

fn offer(
    lever: &mut Connection,
    pair: FleetPair,
    listen: SocketAddr,
    files: &[(DefinitionPath, bool)],
) -> io::Result<Ended> {
    let Some(AgentHomeReply::List {
        revision: Some(revision),
        paths,
    }) = home(lever, AgentHomeRequest::List {})?
    else {
        eprintln!("No saved revision to share. Use crowbar-agent home list to check this machine.");
        return Ok(Ended::Refused);
    };
    eprintln!("Review the saved definitions at {revision}.");
    let mut definitions = Vec::new();
    for (path, removed) in files {
        if *removed == paths.contains(path) {
            eprintln!("Check {path} with crowbar-agent home list. Use --removed only for a saved removal.");
            return Ok(Ended::Refused);
        }
        let removed_at = if *removed {
            let Some(at) = removal(lever, path)? else {
                eprintln!("No recorded removal for {path}. Check crowbar-agent home history {path}.");
                return Ok(Ended::Refused);
            };
            eprintln!("\nRemoved  {path} at {at}");
            Some(at)
        } else {
            let Some(text) = read(lever, path, &revision)? else {
                return Ok(Ended::Refused);
            };
            eprintln!("\n{path}");
            show_text("Share this text", &text);
            None
        };
        definitions.push(SharedDefinition {
            path: path.clone(),
            removed_at,
        });
    }
    eprintln!("\nCheck the text for private information. Only these paths will be shared.");
    eprintln!("Receiving machine  {}", identity(&pair.peer));
    lever.start_terminal_choice()?;
    if let Some(ended) = confirm(lever, "Share these definitions until you close this route?", None)? {
        return Ok(ended);
    }
    let selection = HomeSelection { revision, definitions };
    let action = FleetRequest::ShareHome {
        pair: pair.clone(),
        listen,
        selection: selection.clone(),
    };
    let Some(FleetReply::SharingHome { offer, address }) = request(lever, action)? else {
        return Ok(Ended::Refused);
    };
    if offer.owner != pair || offer.selection != selection || !offer.comes_from(&pair.reversed()) {
        eprintln!("The pairing or selection changed. Sharing cancelled.");
        return Ok(Ended::Refused);
    }
    eprintln!("Sharing definitions at {address}. Ctrl+C closes this route.");
    show_commands(&offer, address);
    request(lever, FleetRequest::Wait {})?;
    Ok(Ended::Failed)
}

fn show_commands(offer: &HomeOffer, address: SocketAddr) {
    let mut groups = std::collections::BTreeMap::new();
    for entry in &offer.selection.definitions {
        let scope = match entry.path.scope() {
            DefinitionScope::Project(project) => Some(project),
            _ => None,
        };
        groups
            .entry(scope)
            .or_insert_with(Vec::new)
            .push(entry.path.to_string());
    }
    let command = format!("crowbar-agent fleet sync-home {} {address}", offer.owner.local.id.0);
    let projects = groups.keys().flatten().count();
    if projects == 0 {
        eprintln!("On the other machine, run {command}");
        return;
    }
    eprintln!("On the other machine, replace LOCAL with the linked project ID from crowbar-agent fleet links.");
    if projects == 1 {
        eprintln!("{command} --project LOCAL");
    } else {
        for (project, paths) in groups {
            let selector = if project.is_some() { " --project LOCAL" } else { "" };
            eprintln!("{command}{selector} {}", paths.join(" "));
        }
    }
}

fn project_link(lever: &mut Connection, pair: &FleetPair, local: &str) -> io::Result<Option<LinkedProject>> {
    let query = LinkedProjectRequest::Links {
        local: Some(local.into()),
    };
    if let Some(LinkedProjectReply::Links { links, pairs }) = projects::request(lever, query)?
        && pairs.contains(pair)
    {
        return Ok(links
            .into_iter()
            .find(|link| link.local == local && link.destination.pair == *pair));
    }
    Ok(None)
}

fn receive(
    lever: &mut Connection,
    destination: FleetDestination,
    offer: HomeOffer,
    local: Option<&str>,
    selected: &[DefinitionPath],
) -> io::Result<Ended> {
    let link = if let Some(local) = local {
        let Some(link) = project_link(lever, &destination.pair, local)? else {
            eprintln!("No matching project link. Check crowbar-agent fleet links {local}.");
            return Ok(Ended::Refused);
        };
        let available = lever.request(&ClientRequest::Projects { watch: false })?;
        if !matches!(available, Reply::Projects { projects, .. } if projects.iter().any(|project| project.id == local && project.archive.is_none()))
        {
            eprintln!("Choose an available project on this machine. Check crowbar-agent home projects.");
            return Ok(Ended::Refused);
        }
        Some(link)
    } else {
        None
    };
    if selected
        .iter()
        .any(|path| !offer.selection.definitions.iter().any(|entry| entry.path == *path))
    {
        eprintln!("A selected path is missing from this offer. Check fleet inspect-home before trying again.");
        return Ok(Ended::Refused);
    }
    let mut requests = Vec::new();
    for entry in &offer.selection.definitions {
        if !selected.is_empty() && !selected.contains(&entry.path) {
            continue;
        }
        let project = matches!(entry.path.scope(), DefinitionScope::Project(_));
        let review = ReviewHome {
            destination: destination.clone(),
            file: HomeFile {
                offer: offer.clone(),
                path: entry.path.clone(),
            },
            link: if project { link.clone() } else { None },
        };
        let Some(target) = review.target() else {
            eprintln!(
                "Choose the linked project for {} with --project LOCAL, or select other paths.",
                entry.path
            );
            return Ok(Ended::Refused);
        };
        requests.push((review, target));
    }
    eprintln!("Review each change separately. Earlier saves stay in history if you stop.");
    let mut preferences = None;
    for (query, path) in requests {
        let action = FleetRequest::ReviewHome(Box::new(query.clone()));
        let Some(FleetReply::HomeReview(review)) = request(lever, action)? else {
            return Ok(Ended::Refused);
        };
        if !review.answers(&query) {
            eprintln!("The source or definition changed. Start a fresh review.");
            return Ok(Ended::Failed);
        }
        let result = decide(lever, &path, *review, &mut preferences)?;
        if result != Ended::Done {
            return Ok(result);
        }
    }
    if let (Some(link), Some((path, text))) = (link, preferences) {
        let Some(AgentHomeReply::List {
            revision: Some(revision),
            ..
        }) = home(lever, AgentHomeRequest::List {})?
        else {
            return Ok(Ended::Refused);
        };
        if read(lever, &path, &revision)?.as_ref() != Some(&text) {
            eprintln!("The project choices changed. Review {path} again before applying them.");
            return Ok(Ended::Refused);
        }
        eprintln!(
            "To apply these choices after review, use crowbar-agent fleet use-project {} {} {revision} --from-local",
            link.local, link.destination.pair.peer.id.0
        );
    }
    Ok(Ended::Done)
}

fn decide(
    lever: &mut Connection,
    path: &DefinitionPath,
    review: HomeReview,
    preferences: &mut Option<(DefinitionPath, String)>,
) -> io::Result<Ended> {
    let source = &review.request.file;
    eprintln!("\nFrom  {}  {}", identity(&source.offer.owner.local), source.path);
    eprintln!("Here  {path}");
    if let Some(revision) = &review.local_revision {
        eprintln!("Local revision  {revision}");
    }
    if review.local_text == review.incoming {
        eprintln!("Already the same. Nothing to save.");
        return cancel(lever);
    }
    if let Some(text) = &review.local_text {
        show_text("Saved here", text);
    }
    let action = if let Some(text) = &review.incoming {
        show_text("From the other machine", text);
        if path.kind() == DefinitionKind::Project {
            eprintln!("This saves a definition only. Applying project choices is a separate step.");
        } else if path.kind() == DefinitionKind::Skill {
            eprintln!(
                "A supported harness can read this skill after its next start if it applies. Saving it grants no new access."
            );
        }
        if review.local_text.is_some() {
            eprintln!("Conflict. These versions differ. Skip to keep the local version.");
            "Replace"
        } else {
            "Create"
        }
    } else {
        eprintln!("The other machine removed this definition. Your earlier version stays in local history.");
        if path.kind() == DefinitionKind::Skill {
            eprintln!("A running harness keeps the skill version it started with.");
        }
        "Remove"
    };
    eprintln!("Source revision  {}", source.offer.selection.revision);
    lever.start_terminal_choice()?;
    eprint!("{action} {path} here? Type yes, skip or cancel: ");
    loop {
        match lever.next(Typing::Wanted)? {
            Happening::Server(_) => continue,
            Happening::Line(line) if line.trim() == "yes" => break,
            Happening::Line(line) if line.trim() == "skip" => return cancel(lever),
            Happening::Interrupt => return Ok(Ended::Stopped),
            Happening::Line(_) | Happening::EndOfInput => {
                eprintln!("Review cancelled. This definition was left alone.");
                return Ok(Ended::Refused);
            }
        }
    }
    let apply = FleetRequest::ApplyHome {
        confirmation: review.confirmation,
    };
    let reply = lever.request(&ClientRequest::Fleet(Box::new(apply))).inspect_err(|_| {
        eprintln!("Save unconfirmed. Check crowbar-agent home history {path} before trying again.");
    })?;
    if let Reply::AgentHome(AgentHomeReply::Saved { path: saved, revision }) = &reply
        && saved == path
        && is_definition_revision(revision)
    {
        let done = if review.incoming.is_some() { "Saved" } else { "Removed" };
        eprintln!("{done} {path} at {revision}.");
        if path.kind() == DefinitionKind::Project {
            *preferences = review.incoming.map(|text| (path.clone(), text));
        }
        return Ok(Ended::Done);
    }
    if refused(&reply).is_none() {
        eprintln!("Check crowbar-agent home history {path} before trying again.");
    }
    Ok(Ended::Refused)
}

fn cancel(lever: &mut Connection) -> io::Result<Ended> {
    Ok(
        if matches!(request(lever, FleetRequest::Cancel {})?, Some(FleetReply::Cancelled {})) {
            Ended::Done
        } else {
            Ended::Failed
        },
    )
}
