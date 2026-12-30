use super::{Connection, Ended, io, refused};
use crowbar_protocol::lever::{
    AgentHomeReply, AgentHomeRequest, ClientRequest, DefinitionKind, DefinitionPath, DefinitionScope, LinkedProject,
    ListProjects, ProjectInfo, ProjectPreferences, Reply, is_definition_revision,
};

#[derive(Debug, PartialEq)]
pub(crate) struct Save {
    project: String,
    expected: Option<String>,
    actions: Vec<String>,
}

pub(super) fn parse(project: &str, mut options: &[&str]) -> Result<Save, String> {
    DefinitionPath::project(project)?;
    let mut save = Save {
        project: project.to_string(),
        expected: None,
        actions: Vec::new(),
    };
    while !options.is_empty() {
        options = match options {
            ["--expect", revision, rest @ ..] if save.expected.is_none() && is_definition_revision(revision) => {
                save.expected = Some((*revision).into());
                rest
            }
            ["--action", id, rest @ ..] if !id.trim().is_empty() && !save.actions.iter().any(|a| a == id) => {
                save.actions.push((*id).into());
                rest
            }
            _ => {
                return Err(
                    "Choose distinct action IDs with --action and give the full revision with --expect.".into(),
                );
            }
        };
    }
    Ok(save)
}

fn project(lever: &mut Connection, id: &str) -> io::Result<Option<ProjectInfo>> {
    let query = ListProjects {
        search: Some(id.to_owned()),
        ..Default::default()
    };
    let reply = lever.request(&ClientRequest::ListProjects(query))?;
    if let Reply::ProjectList(page) = reply {
        if let Some(found) = page.projects.into_iter().find(|p| p.id == id && p.exists_on_disk) {
            return Ok(Some(found));
        }
        eprintln!("Choose a project in an available folder on this machine.");
    } else if refused(&reply).is_none() {
        eprintln!("Could not read the local project.");
    }
    Ok(None)
}

pub(super) fn home(lever: &mut Connection, request: AgentHomeRequest) -> io::Result<Option<AgentHomeReply>> {
    let reply = lever.request(&ClientRequest::AgentHome(request))?;
    if let Reply::AgentHome(answer) = reply {
        return Ok(Some(answer));
    }
    if refused(&reply).is_none() {
        eprintln!("Could not open the Agent’s home.");
    }
    Ok(None)
}

pub(super) fn save(lever: &mut Connection, save: &Save) -> io::Result<Ended> {
    let Some(local) = project(lever, &save.project)? else {
        return Ok(Ended::Refused);
    };
    let reply = lever.request(&ClientRequest::Projects { watch: false })?;
    let Reply::Projects { projects, .. } = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    let Some(summary) = projects
        .into_iter()
        .find(|p| p.id == local.id && p.name == local.name && p.start == local.defaults && p.archive.is_none())
    else {
        eprintln!("Open the current local project and check its choices before saving.");
        return Ok(Ended::Refused);
    };
    let preferences = match ProjectPreferences::save(&local, summary.icon, &save.actions) {
        Ok(value) => value,
        Err(reason) => {
            eprintln!("{reason}");
            return Ok(Ended::Refused);
        }
    };
    let Ok(path) = DefinitionPath::project(&local.id) else {
        return Ok(Ended::Refused);
    };
    let request = AgentHomeRequest::Edit {
        path: path.clone(),
        expected: save.expected.clone(),
        text: serde_json::to_string_pretty(&preferences)?,
    };
    let Some(AgentHomeReply::Saved { path: saved, revision }) = home(lever, request)? else {
        return Ok(Ended::Refused);
    };
    if path != saved {
        return Ok(Ended::Failed);
    }
    println!("Saved {path} at {} in the Agent’s home.", revision.escape_debug());
    println!("Review the definitions at this revision before using them on another machine.");
    Ok(Ended::Done)
}

pub(super) fn read(lever: &mut Connection, path: &DefinitionPath, revision: &str) -> io::Result<Option<String>> {
    let request = AgentHomeRequest::Read {
        path: path.clone(),
        at: Some(revision.to_owned()),
    };
    Ok(match home(lever, request)? {
        Some(AgentHomeReply::Read {
            path: found,
            revision: at,
            text,
        }) if &found == path && at == revision => Some(text),
        _ => None,
    })
}

fn definitions(
    lever: &mut Connection,
    link: &LinkedProject,
    revision: &str,
    from_local: bool,
) -> io::Result<Option<Vec<(DefinitionPath, String)>>> {
    let Some(AgentHomeReply::List {
        revision: current,
        paths,
    }) = home(lever, AgentHomeRequest::List {})?
    else {
        return Ok(None);
    };
    if current.as_deref() != Some(revision) {
        eprintln!(
            "Check the current revision with crowbar-agent home list. Review its project definitions before applying them."
        );
        return Ok(None);
    }
    if from_local {
        return Ok(Some(Vec::new()));
    }
    let source = DefinitionScope::Project(link.place.project.clone());
    let mut edits = Vec::new();
    for path in paths
        .iter()
        .filter(|path| *path.scope() == source && path.kind() != DefinitionKind::Project)
    {
        let Ok(local) = path.in_project(&link.local) else {
            return Ok(None);
        };
        if path == &local {
            continue;
        }
        let Some(text) = read(lever, path, revision)? else {
            return Ok(None);
        };
        if paths.contains(&local) {
            if read(lever, &local, revision)?.as_ref() != Some(&text) {
                eprintln!("Review the different definitions at {path} and {local}. Both are unchanged.");
                return Ok(None);
            }
        } else {
            edits.push((local, text));
        }
    }
    Ok(Some(edits))
}

pub(super) fn apply(
    lever: &mut Connection,
    link: &LinkedProject,
    revision: &str,
    from_local: bool,
) -> io::Result<Ended> {
    let source = if from_local { &link.local } else { &link.place.project };
    let Ok(path) = DefinitionPath::project(source) else {
        return Ok(Ended::Refused);
    };
    let Some(text) = read(lever, &path, revision)? else {
        return Ok(Ended::Refused);
    };
    let Some(local) = project(lever, &link.local)? else {
        return Ok(Ended::Refused);
    };
    let change = match ProjectPreferences::read(&text).and_then(|p| p.apply(&local)) {
        Ok(change) => change,
        Err(reason) => {
            eprintln!("{reason}");
            return Ok(Ended::Refused);
        }
    };
    let Some(edits) = definitions(lever, link, revision, from_local)? else {
        return Ok(Ended::Refused);
    };
    let reply = lever.request(&ClientRequest::UpdateProject(change))?;
    if !matches!(&reply, Reply::ProjectUpdated {project,..} if project==&local.id) {
        refused(&reply);
        return Ok(Ended::Refused);
    }
    println!("Applied the project preferences here. Access and setup trust stay on this machine.");
    for (path, text) in edits {
        let request = AgentHomeRequest::Edit {
            path: path.clone(),
            expected: None,
            text,
        };
        if !matches!(home(lever,request)?,Some(AgentHomeReply::Saved {path:saved,..}) if saved==path) {
            eprintln!(
                "Could not finish saving the definitions. Check {path} and the current revision with crowbar-agent home list."
            );
            return Ok(Ended::Failed);
        }
        println!("Saved {path}");
    }
    Ok(Ended::Done)
}
