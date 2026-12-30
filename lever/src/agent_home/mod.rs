mod checkout;
mod history;
mod instructions;
mod roster;
pub(crate) mod sharing;

pub(crate) use roster::{RoleRead, Roster};

#[cfg(test)]
mod tests;

use crowbar_protocol::lever::{
    AgentHomeReply as Answer, AgentHomeRequest as Request, DefinitionKind, DefinitionPath, ErrorCode,
    MAX_DEFINITION_BYTES,
};
use git2::{Commit, Oid, Repository};
use std::path::Path;

pub(crate) use instructions::{Instructions, Skill, Skills, instructions, is_empty};

const DIRECTORY: &str = ".crowbar-agent";
const MAX_DEFINITIONS: usize = 4096;
const MISSING: &str = "No definition at that path. Check the scope and name with crowbar-agent home list.";
const CHANGED: &str = "The saved definition changed. Read it again and use its revision with --expect.";
const INVALID_HOME: &str = "Check the private Git repository in ~/.crowbar-agent and its main branch.";

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub(crate) struct Error {
    pub(crate) code: ErrorCode,
    pub(crate) message: String,
}

fn invalid(message: &'static str) -> Error {
    Error {
        code: ErrorCode::InvalidRequest,
        message: message.to_owned(),
    }
}

fn refused(message: impl Into<String>) -> Error {
    Error {
        code: ErrorCode::Refused,
        message: message.into(),
    }
}

impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self {
            code: ErrorCode::StorageError,
            message: "Could not access the Agent's home. Check folder permissions and free space.".into(),
        }
    }
}

impl From<git2::Error> for Error {
    fn from(_: git2::Error) -> Self {
        Self {
            code: ErrorCode::StorageError,
            message: INVALID_HOME.into(),
        }
    }
}

pub(crate) fn private_role_or_team(path: &DefinitionPath, text: &str, private: impl Fn(&str) -> bool) -> bool {
    if !matches!(path.kind(), DefinitionKind::Role | DefinitionKind::Team) {
        return false;
    }
    if private(&path.to_string()) || private(text) {
        return true;
    }
    if path.kind() == DefinitionKind::Team
        && text.len() <= MAX_DEFINITION_BYTES
        && text.contains('\\')
        && let Ok(team) = crowbar_protocol::lever::TeamDefinition::read(text)
    {
        return team.members.iter().any(|member| {
            private(&member.role)
                || member.target.as_ref().is_some_and(|target| {
                    private(&target.instance) || private(&target.model) || private(&target.effort)
                })
        });
    }
    false
}

fn validate(path: &DefinitionPath, text: &str) -> Result<()> {
    if text.len() > MAX_DEFINITION_BYTES
        || text.trim().is_empty()
        || text.lines().any(|line| line.contains('\r'))
        || text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid(
            "Use a nonempty definition of up to 64 KiB without control characters.",
        ));
    }
    let credentials = |value: &str| {
        let lower = value.to_ascii_lowercase();
        crate::credentials::credential_marker(&lower) || crate::credentials::credential_in_prose(value)
    };
    let private = if path.kind() == DefinitionKind::Role {
        credentials(&path.to_string()) || crate::credentials::credential_in_prose(text)
    } else {
        private_role_or_team(path, text, credentials)
    };
    if private {
        return Err(invalid("Keep credentials out of roles and teams."));
    }
    if path.kind() == DefinitionKind::Role {
        crowbar_protocol::lever::RoleRequirement::read(text).map_err(invalid)?;
    }
    if path.kind() == DefinitionKind::Team {
        crowbar_protocol::lever::TeamDefinition::read(text).map_err(invalid)?;
    }
    if path.kind() == DefinitionKind::Project {
        crowbar_protocol::lever::ProjectPreferences::read(text).map_err(invalid)?;
    }
    if path.kind() == DefinitionKind::Skill && skill_description(path, text).is_none() {
        return Err(invalid(
            "Start SKILL.md with ---, a matching name: line, a short description: line and ---, then write the skill.",
        ));
    }
    Ok(())
}

fn skill_description<'a>(path: &DefinitionPath, text: &'a str) -> Option<&'a str> {
    let mut lines = text.lines();
    if lines.next()? != "---" || lines.next()?.strip_prefix("name: ")? != path.name() {
        return None;
    }
    let description = lines.next()?.strip_prefix("description: ")?;
    (!description.trim().is_empty()
        && description.len() <= 1024
        && lines.next()? == "---"
        && lines.any(|line| !line.trim().is_empty()))
    .then_some(description)
}

pub(crate) fn run(home: &Path, request: Request) -> Result<Answer> {
    if let Request::Edit { path, text, .. } = &request {
        validate(path, text)?;
    }
    let create = matches!(&request, Request::Edit { expected: None, .. });
    let repository = checkout::open(home, create)?;
    let repo = repository.as_ref();
    let head = repo.map(history::head).transpose()?.flatten();
    let revision = head.as_ref().map(|commit| commit.id().to_string());
    match request {
        Request::List {} => Ok(Answer::List {
            revision,
            paths: history::catalog(head.as_ref())?.into_keys().collect(),
        }),
        Request::Resolve { context } => {
            let catalog = history::catalog(head.as_ref())?;
            let definitions = context.resolve(&catalog).map_err(invalid)?;
            if let Some(repo) = repo {
                for definition in &definitions {
                    let others = definition.shadowed.iter().map(|source| &source.path);
                    for path in std::iter::once(&definition.selected).chain(others) {
                        let id = catalog.get(path).ok_or_else(|| refused(MISSING))?;
                        history::read_blob(repo, path, *id)
                            .map_err(|error| refused(format!("Check {path}. {}", error.message)))?;
                    }
                }
            }
            Ok(Answer::Resolved { revision, definitions })
        }
        Request::History { path, before } => history::versions(repo, head, &path, before.as_deref()),
        Request::Read { path, at } => {
            let repo = repo.ok_or_else(|| refused(MISSING))?;
            let commit = history::revision(repo, head.as_ref(), at.as_deref())?;
            let text = history::read(repo, &commit, &path)?;
            Ok(Answer::Read {
                path,
                revision: commit.id().to_string(),
                text,
            })
        }
        Request::Edit { path, text, expected } => save(repo, head.as_ref(), path, expected.as_deref(), Some(&text)),
        Request::Remove { path, expected } => save(repo, head.as_ref(), path, Some(&expected), None),
        Request::Recover {
            path,
            revision,
            expected,
        } => {
            let repo = repo.ok_or_else(|| refused(MISSING))?;
            let prior = history::revision(repo, head.as_ref(), Some(&revision))?;
            let text = history::read(repo, &prior, &path)?;
            save(Some(repo), head.as_ref(), path, expected.as_deref(), Some(&text))
        }
    }
}

fn save(
    repo: Option<&Repository>,
    head: Option<&Commit<'_>>,
    path: DefinitionPath,
    expected: Option<&str>,
    text: Option<&str>,
) -> Result<Answer> {
    let repo = repo.ok_or_else(|| refused(MISSING))?;
    let catalog = history::catalog(head)?;
    let current = catalog.get(&path).copied();
    if expected.is_none() && current.is_some() {
        return Err(refused(
            "A definition already exists here. Read it first and use its revision with --expect.",
        ));
    }
    let expected = expected
        .map(|id| {
            let reviewed = history::revision(repo, head, Some(id))?;
            history::entry(&reviewed, &path)?.ok_or_else(|| refused(CHANGED))
        })
        .transpose()?;
    if expected != current {
        return Err(refused(CHANGED));
    }
    if current.is_none() && catalog.len() >= MAX_DEFINITIONS {
        return Err(refused(
            "The Agent's home holds 4,096 definitions. Remove one before saving another.",
        ));
    }
    let revision = checkout::save(repo, head, &path, current, text)?;
    Ok(Answer::Saved {
        path,
        revision: revision.to_string(),
    })
}
