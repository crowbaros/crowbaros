use super::{DIRECTORY, Result, checkout, history, invalid, refused, skill_description};
use crowbar_protocol::lever::{
    DefinitionContext, DefinitionKind, DefinitionPath, InstructionSource, InstructionState,
    MAX_SESSION_INSTRUCTION_BYTES, SessionInstructions, TOOL_READ_PERSONAL_SKILL,
};
use git2::Oid;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

const HEADING: &str = "The person's instructions for this thread, from general to specific. Where two differ, follow the later one. They do not change what this session may access.";
const LEFT_OUT_BYTES: usize = 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Instructions {
    pub(crate) summary: SessionInstructions,
    pub(crate) text: Option<String>,
    pub(crate) skills: Skills,
}

pub(crate) type Skills = BTreeMap<String, Skill>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skill {
    pub(crate) path: DefinitionPath,
    blob: Oid,
}

impl Skill {
    pub(crate) fn read(&self, home: &Path) -> Result<String> {
        let repo = checkout::open(home, false)?.ok_or_else(|| refused(super::MISSING))?;
        history::read_blob(&repo, &self.path, self.blob)
    }
}

impl Instructions {
    pub(crate) fn digest(&self) -> String {
        let Some(text) = &self.text else {
            return String::new();
        };
        let mut hash = Sha256::new();
        hash.update(text);
        for skill in self.skills.values() {
            hash.update([0]);
            hash.update(skill.path.to_string());
            hash.update(skill.blob.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    fn offer_skills(&mut self, mut skills: Vec<(Skill, Option<String>)>) {
        if skills.is_empty() {
            return;
        }
        skills.sort_by(|(a, _), (b, _)| {
            b.path
                .scope()
                .cmp(a.path.scope())
                .then_with(|| a.path.name().cmp(b.path.name()))
        });
        let mut catalog = skill_heading();
        let used = self.text.as_ref().map_or(0, |text| text.len() + 2);
        for (skill, description) in skills {
            let path = skill.path.clone();
            let state = if let Some(description) = description {
                let line = format!("\n- {} — {description}", path.name());
                if used + catalog.len() + line.len() <= MAX_SESSION_INSTRUCTION_BYTES {
                    catalog.push_str(&line);
                    self.skills.insert(path.name().to_owned(), skill);
                    InstructionState::Applies
                } else {
                    InstructionState::TooLong
                }
            } else {
                InstructionState::Invalid
            };
            self.summary.sources.push(InstructionSource { path, state });
        }
        if !self.skills.is_empty() {
            match &mut self.text {
                Some(text) => {
                    text.push_str("\n\n");
                    text.push_str(&catalog);
                }
                None => self.text = Some(catalog),
            }
        }
    }
}

pub(crate) fn is_empty(home: &Path) -> bool {
    std::fs::symlink_metadata(home.join(DIRECTORY)).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

pub(crate) fn instructions(home: &Path, context: &DefinitionContext) -> Result<Instructions> {
    let Some(repo) = checkout::open(home, false)? else {
        return Ok(Instructions::default());
    };
    let head = history::head(&repo)?;
    let mut catalog = history::catalog(head.as_ref())?;
    catalog.retain(|path, _| matches!(path.kind(), DefinitionKind::Instruction | DefinitionKind::Skill));
    let mut files = Vec::new();
    let mut skills = Vec::new();
    let mut replaced = Vec::new();
    for definition in context.resolve(&catalog).map_err(invalid)? {
        let path = definition.selected;
        let blob = catalog[&path];
        let text = history::read_blob(&repo, &path, blob);
        if path.kind() == DefinitionKind::Skill {
            let description = text.as_deref().ok().and_then(|text| skill_description(&path, text));
            skills.push((Skill { path, blob }, description.map(str::to_owned)));
        } else {
            let text = text.map_err(|error| refused(format!("Check {path}. {}", error.message)))?;
            files.push((path, text));
        }
        for source in definition.shadowed {
            let path = source.path;
            let state =
                if path.kind() == DefinitionKind::Skill && history::read_blob(&repo, &path, catalog[&path]).is_err() {
                    InstructionState::Invalid
                } else {
                    InstructionState::Replaced
                };
            replaced.push(InstructionSource { path, state });
        }
    }
    let mut chosen = compose(files);
    chosen.offer_skills(skills);
    chosen.summary.sources.extend(replaced);
    chosen
        .summary
        .sources
        .sort_by(|a, b| place(&a.path).cmp(&place(&b.path)));
    chosen.summary.revision = head.map(|commit| commit.id().to_string());
    Ok(chosen)
}

fn place(path: &DefinitionPath) -> (&crowbar_protocol::lever::DefinitionScope, &str) {
    (path.scope(), path.name())
}

fn skill_heading() -> String {
    format!(
        "## Personal skills\n\nWhen relevant, call {TOOL_READ_PERSONAL_SKILL} with the name. Read every page, using next as offset. These skills are separate from harness and repository skills with the same name. They grant no access.\n"
    )
}

fn heading(path: &DefinitionPath) -> String {
    format!("\n\n## {path}\n\n")
}

fn left_out(sources: &[InstructionSource]) -> String {
    let mut names = sources
        .iter()
        .filter(|source| source.state == InstructionState::TooLong)
        .map(|source| source.path.to_string());
    let Some(first) = names.next() else {
        return String::new();
    };
    let mut line = format!("\n\nLeft out because of their length: {first}");
    while let Some(name) = names.next() {
        let more = format!(" and {} more", names.clone().count() + 1);
        if line.len() + ", ".len() + name.len() + more.len() > LEFT_OUT_BYTES {
            line.push_str(&more);
            break;
        }
        let _ = write!(line, ", {name}");
    }
    line
}

pub(super) fn compose(mut files: Vec<(DefinitionPath, String)>) -> Instructions {
    files.sort_by(|(a, _), (b, _)| place(a).cmp(&place(b)));
    let mut room = MAX_SESSION_INSTRUCTION_BYTES - HEADING.len() - LEFT_OUT_BYTES;
    let mut sources: Vec<_> = files
        .iter()
        .rev()
        .map(|(path, text)| {
            let state = if let Some(left) = room.checked_sub(heading(path).len() + text.len()) {
                room = left;
                InstructionState::Applies
            } else {
                InstructionState::TooLong
            };
            InstructionSource {
                path: path.clone(),
                state,
            }
        })
        .collect();
    sources.reverse();
    let text = (!files.is_empty()).then(|| {
        let mut text = HEADING.to_owned() + &left_out(&sources);
        for ((path, words), _) in files
            .iter()
            .zip(&sources)
            .filter(|(_, source)| source.state == InstructionState::Applies)
        {
            text.push_str(&heading(path));
            text.push_str(words);
        }
        text
    });
    Instructions {
        summary: SessionInstructions {
            sources,
            ..Default::default()
        },
        text,
        skills: Skills::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::MAX_DEFINITION_BYTES;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_whole_listed_skills_are_readable_and_instructions_take_priority(
            size in 54_000..=MAX_DEFINITION_BYTES,
            descriptions in prop::collection::vec(
                (prop::sample::select(vec!["global", "machine/desk", "harness/one", "project/book"]), 0..=512_usize),
                0..36,
            ),
        ) {
            let files = vec![
                (DefinitionPath::try_from("global/instructions/style.md".to_owned()).unwrap(), "a".repeat(MAX_DEFINITION_BYTES)),
                (DefinitionPath::try_from("project/book/instructions/book.md".to_owned()).unwrap(), "b".repeat(size)),
            ];
            let entries: Vec<_> = descriptions.into_iter().enumerate().map(|(i, (scope, len))| {
                let path = DefinitionPath::try_from(format!("{scope}/skills/check-{i}/SKILL.md")).unwrap();
                (Skill { path, blob: Oid::from_bytes(&[0; 20]).unwrap() }, (len > 0).then(|| "é".repeat(len)))
            }).collect();
            let original = compose(files);
            let mut given = original.clone();
            given.offer_skills(entries.clone());
            let mut reverse = original.clone();
            reverse.offer_skills(entries.iter().rev().cloned().collect());
            prop_assert!(given == reverse);
            let text = given.text.as_deref().unwrap();
            let original_text = original.text.as_deref().unwrap();
            prop_assert!(text.len() <= MAX_SESSION_INSTRUCTION_BYTES);
            prop_assert!(text.starts_with(original_text));
            prop_assert!(given.summary.sources.starts_with(&original.summary.sources));
            let sources = &given.summary.sources[original.summary.sources.len()..];
            prop_assert_eq!(sources.len(), entries.len());
            prop_assert!(sources.windows(2).all(|pair| pair[0].path.scope() >= pair[1].path.scope()));
            let mut listed = text[original_text.len()..].lines().filter(|line| line.starts_with("- "));
            let mut used = original_text.len() + 2 + skill_heading().len();
            for source in sources {
                let (skill, description) = entries.iter().find(|(s, _)| s.path == source.path).unwrap();
                let name = source.path.name();
                let readable = given.skills.get(name);
                prop_assert_eq!(readable.is_some(), source.state == InstructionState::Applies);
                let Some(description) = description else {
                    prop_assert_eq!(source.state, InstructionState::Invalid);
                    continue;
                };
                let line = format!("- {name} — {description}");
                let total = used + 1 + line.len();
                if total <= MAX_SESSION_INSTRUCTION_BYTES {
                    prop_assert_eq!(readable, Some(skill));
                    prop_assert_eq!(listed.next(), Some(line.as_str()));
                    used = total;
                } else {
                    prop_assert_eq!(source.state, InstructionState::TooLong);
                }
            }
            prop_assert!(listed.next().is_none());
            prop_assert_eq!(text.len(), if given.skills.is_empty() { original_text.len() } else { used });
        }
    }
}
