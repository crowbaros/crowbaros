use crate::backend::{BackendError, LeverBackend};
use crowbar_protocol::lever::{
    AgentHomeReply, AgentHomeRequest as Request, DefinitionPath, DefinitionScope, DefinitionVersion, Guidance,
    InstructionState,
};
use std::collections::BTreeMap;

pub(crate) const CHANGED_ELSEWHERE: &str = "These instructions changed elsewhere. Your text is still here. Save again to replace the saved version, or discard to load it.";
const UNEXPECTED: &str = "Lever did not confirm the instructions. Check your Lever version.";

/// Where a project's own instructions are kept.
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

/// One request for the file that is open.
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
    pub(crate) guidance: Guidance,
    pub(crate) versions: Versions,
}

pub(crate) enum Answer {
    Loaded(Box<Loaded>),
    /// The saved file is not the one the person started from.
    Conflict(Box<Loaded>),
    Older(Versions),
}

fn versions(
    backend: &dyn LeverBackend,
    path: &DefinitionPath,
    before: Option<String>,
) -> Result<Versions, BackendError> {
    let request = Request::History {
        path: path.clone(),
        before,
    };
    match backend.agent_home(request)? {
        AgentHomeReply::History { versions, before } => Ok(Versions { list: versions, before }),
        _ => Err(BackendError::Transport(UNEXPECTED.into())),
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
            guidance: backend.project_guidance(&self.project)?,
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

/// One file or folder that also applies, in the words the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) opens: Opens,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opens {
    Definition(DefinitionPath),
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

/// Everything in `guidance` besides `open`, once each, with what each
/// harness does with it.
pub(crate) fn sources(guidance: &Guidance, folder: &str, open: &DefinitionPath) -> Vec<Source> {
    let mut definitions: BTreeMap<_, Vec<(&str, InstructionState)>> = BTreeMap::new();
    let mut files: Vec<(&str, Vec<&str>)> = Vec::new();
    for harness in &guidance.harnesses {
        for source in &harness.instructions.sources {
            let key = (source.path.scope(), source.path.name(), &source.path);
            definitions.entry(key).or_default().push((&harness.name, source.state));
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
    let definitions = definitions
        .into_iter()
        .filter(|((_, _, path), _)| *path != open)
        .map(|((_, _, path), uses)| {
            let of = |state| {
                let names: Vec<_> = uses
                    .iter()
                    .filter(|(_, s)| *s == state)
                    .map(|(name, _)| *name)
                    .collect();
                (names.len() == uses.len(), names)
            };
            let mut detail = vec![path.to_string()];
            for (state, reason) in [
                (
                    InstructionState::Replaced,
                    "A more specific file with this name replaces it",
                ),
                (
                    InstructionState::TooLong,
                    "Left out because the more specific files fill the limit",
                ),
            ] {
                match of(state) {
                    (_, names) if names.is_empty() => {}
                    (true, _) => detail.push(reason.into()),
                    (false, names) => detail.push(format!("{reason} for {}", joined(&names))),
                }
            }
            Source {
                title: scope_label(path, Some(guidance)),
                detail: detail.join(" · "),
                opens: Opens::Definition(path.clone()),
            }
        });
    let files = files.into_iter().map(|(path, readers)| Source {
        title: path
            .strip_prefix(folder)
            .map_or(path, |rest| rest.trim_start_matches('/'))
            .to_owned(),
        detail: match readers.as_slice() {
            [] => "Found in the folder".into(),
            [one] => format!("Found in the folder · {one} reads it itself"),
            names => format!("Found in the folder · {} read it themselves", joined(names)),
        },
        opens: Opens::File(path.to_owned()),
    });
    definitions.chain(files).collect()
}

/// Why no instructions reach a harness, once for each reason.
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
