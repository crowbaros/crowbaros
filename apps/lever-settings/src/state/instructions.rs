use crate::backend::{BackendError, LeverBackend};
use crowbar_protocol::lever::{
    AgentHomeReply, AgentHomeRequest as Request, DefinitionKind, DefinitionPath, DefinitionScope, DefinitionVersion,
    Guidance, GuidanceTarget, InstructionState,
};
use std::collections::BTreeMap;

pub(crate) const CHANGED_ELSEWHERE: &str = "This file changed elsewhere. Your text is still here. Save again to replace the saved version, or discard to load it.";
pub(crate) const NEWER_SHOWN: &str = "This file changed elsewhere. The newer version is shown and nothing was changed.";
const UNEXPECTED: &str = "Lever did not confirm the file. Check your Lever version.";

pub(crate) fn project_file(project: &str) -> Option<DefinitionPath> {
    DefinitionPath::try_from(format!("project/{project}/instructions/project.md")).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    pub(crate) revision: String,
    pub(crate) text: String,
}

#[derive(Clone, Debug)]
pub(crate) enum Act {
    Load,
    Save(String),
    Remove,
    Recover(String),
    Older(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Ask {
    pub(crate) project: String,
    pub(crate) path: DefinitionPath,
    pub(crate) expected: Option<String>,
    pub(crate) act: Act,
}

#[derive(Default)]
pub(crate) struct Versions {
    pub(crate) list: Vec<DefinitionVersion>,
    pub(crate) before: Option<String>,
}

pub(crate) struct Loaded {
    pub(crate) saved: Option<Saved>,
    pub(crate) guidance: Option<Guidance>,
    pub(crate) versions: Versions,
}

pub(crate) enum Answer {
    Loaded(Box<Loaded>),
    Conflict(Box<Loaded>),
    Older(Versions),
}

fn versions(
    backend: &dyn LeverBackend,
    path: &DefinitionPath,
    mut before: Option<String>,
) -> Result<Versions, BackendError> {
    loop {
        let request = Request::History {
            path: path.clone(),
            before,
        };
        let AgentHomeReply::History { versions, before: next } = backend.agent_home(request)? else {
            return Err(BackendError::Transport(UNEXPECTED.into()));
        };
        if !versions.is_empty() || next.is_none() {
            return Ok(Versions {
                list: versions,
                before: next,
            });
        }
        before = next;
    }
}

impl Ask {
    fn load(&self, backend: &dyn LeverBackend) -> Result<Loaded, BackendError> {
        let AgentHomeReply::List { paths, .. } = backend.agent_home(Request::List {})? else {
            return Err(BackendError::Transport(UNEXPECTED.into()));
        };
        let saved = if paths.contains(&self.path) {
            let request = Request::Read {
                path: self.path.clone(),
                at: None,
            };
            let AgentHomeReply::Read { revision, text, .. } = backend.agent_home(request)? else {
                return Err(BackendError::Transport(UNEXPECTED.into()));
            };
            Some(Saved { revision, text })
        } else {
            None
        };
        Ok(Loaded {
            saved,
            guidance: matches!(self.path.kind(), DefinitionKind::Instruction | DefinitionKind::Skill)
                .then(|| backend.project_guidance(&self.project))
                .transpose()?,
            versions: versions(backend, &self.path, None)?,
        })
    }

    pub(crate) fn run(&self, backend: &dyn LeverBackend) -> Result<Answer, BackendError> {
        let (path, expected) = (self.path.clone(), self.expected.clone());
        let change = match &self.act {
            Act::Load => return Ok(Answer::Loaded(self.load(backend)?.into())),
            Act::Older(before) => return Ok(Answer::Older(versions(backend, &path, Some(before.clone()))?)),
            Act::Save(text) => Request::Edit {
                path,
                expected,
                text: text.clone(),
            },
            Act::Remove => Request::Remove {
                path,
                expected: expected.unwrap_or_default(),
            },
            Act::Recover(revision) => Request::Recover {
                path,
                revision: revision.clone(),
                expected,
            },
        };
        match backend.agent_home(change) {
            Ok(_) => Ok(Answer::Loaded(self.load(backend)?.into())),
            Err(error) => {
                let now = self.load(backend)?;
                let unchanged = match (&now.saved, &self.expected) {
                    (Some(saved), Some(expected)) => {
                        let request = Request::Read {
                            path: self.path.clone(),
                            at: Some(expected.clone()),
                        };
                        matches!(
                            backend.agent_home(request),
                            Ok(AgentHomeReply::Read { text, .. }) if text == saved.text
                        )
                    }
                    (None, None) => true,
                    _ => false,
                };
                if unchanged {
                    Err(error)
                } else {
                    Ok(Answer::Conflict(now.into()))
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) opens: Option<Opens>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opens {
    Definition(DefinitionPath),
    Draft(DefinitionPath),
    File(String),
}

pub(crate) fn joined(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(crate) fn scope_label(path: &DefinitionPath, guidance: Option<&Guidance>) -> String {
    match path.scope() {
        DefinitionScope::Global => "Every project".into(),
        DefinitionScope::Machine(_) => "This machine".into(),
        DefinitionScope::Project(_) => "This project".into(),
        DefinitionScope::Harness(id) => guidance
            .and_then(|guidance| guidance.harnesses.iter().find(|harness| &harness.instance == id))
            .map_or_else(|| format!("Only {id}"), |harness| format!("Only {}", harness.name)),
    }
}

pub(crate) fn sources<'a>(
    guidance: &'a Guidance,
    folder: &str,
    open: &DefinitionPath,
    drafts: impl IntoIterator<Item = &'a DefinitionPath>,
) -> Vec<Source> {
    #[derive(Default)]
    struct Uses<'a> {
        harnesses: Vec<(&'a str, InstructionState)>,
        draft: bool,
    }
    let mut definitions: BTreeMap<_, Uses<'_>> = BTreeMap::new();
    let mut files: Vec<(&str, Vec<&str>)> = Vec::new();
    for harness in &guidance.harnesses {
        for source in &harness.instructions.sources {
            let key = (source.path.scope(), source.path.name(), &source.path);
            definitions
                .entry(key)
                .or_default()
                .harnesses
                .push((&harness.name, source.state));
        }
        for file in &harness.repository {
            let readers = match files.iter_mut().find(|(path, _)| *path == file.path) {
                Some((_, readers)) => readers,
                None => {
                    files.push((&file.path, Vec::new()));
                    let Some((_, readers)) = files.last_mut() else { continue };
                    readers
                }
            };
            if file.read_by_harness {
                readers.push(&harness.name);
            }
        }
    }
    for path in drafts {
        if let DefinitionScope::Project(id) = path.scope()
            && !matches!(&guidance.target, GuidanceTarget::Project(project) if id == project)
        {
            continue;
        }
        definitions.entry((path.scope(), path.name(), path)).or_default().draft = true;
    }
    let definitions = definitions
        .into_iter()
        .filter(|((_, _, path), _)| *path != open)
        .map(|((_, _, path), Uses { harnesses, draft })| {
            let of = |state| {
                let names: Vec<_> = harnesses
                    .iter()
                    .filter(|(_, s)| *s == state)
                    .map(|(name, _)| *name)
                    .collect();
                (names.len() == harnesses.len(), names)
            };
            let mut detail = vec![path.to_string()];
            for (state, reason) in [
                (
                    InstructionState::Replaced,
                    "A more specific file with this name replaces it",
                ),
                (
                    InstructionState::TooLong,
                    "Left out because the files together exceed the limit",
                ),
                (InstructionState::Invalid, "Lever couldn’t read this skill"),
            ] {
                match of(state) {
                    (_, names) if names.is_empty() => {}
                    (true, _) => detail.push(reason.into()),
                    (false, names) => detail.push(format!("{reason} for {}", joined(&names))),
                }
            }
            let invalid = harnesses.iter().any(|(_, state)| *state == InstructionState::Invalid);
            if draft && (invalid || harnesses.is_empty()) {
                detail.push("Unsaved draft".into());
            }
            if invalid {
                detail.push("Use crowbar-agent home history with this path, then recover a valid version with --expect and the current revision.".into());
            }
            let scope = scope_label(path, Some(guidance));
            Source {
                title: if path.kind() == DefinitionKind::Skill {
                    format!("Skill · {scope}")
                } else {
                    scope
                },
                detail: detail.join(" · "),
                opens: match (invalid, draft) {
                    (false, _) => Some(Opens::Definition(path.clone())),
                    (true, true) => Some(Opens::Draft(path.clone())),
                    (true, false) => None,
                },
            }
        });
    let files = files.into_iter().map(|(path, readers)| {
        let within = path.strip_prefix(folder);
        let place = if within.is_some() {
            "Found in the folder"
        } else {
            "Found in a folder above"
        };
        Source {
            title: within.map_or(path, |rest| rest.trim_start_matches('/')).to_owned(),
            detail: match readers.as_slice() {
                [] => place.into(),
                [one] => format!("{place} · {one} reads it itself"),
                names => format!("{place} · {} read it themselves", joined(names)),
            },
            opens: Some(Opens::File(path.to_owned())),
        }
    });
    definitions.chain(files).collect()
}

pub(crate) fn withheld(guidance: &Guidance) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    for reason in guidance
        .harnesses
        .iter()
        .filter_map(|harness| harness.instructions.withheld.as_ref())
    {
        if !reasons.contains(reason) {
            reasons.push(reason.clone());
        }
    }
    reasons
}

pub(crate) fn when(now: i64, time: i64) -> String {
    let count = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match now.saturating_sub(time) {
        ..60 => "just now".into(),
        seconds @ 60..3600 => count(seconds / 60, "minute"),
        seconds @ 3600..86_400 => count(seconds / 3600, "hour"),
        seconds => count(seconds / 86_400, "day"),
    }
}
