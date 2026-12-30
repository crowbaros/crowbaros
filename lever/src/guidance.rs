use crate::agent_home;
use crate::harness::{GuidanceFiles, HarnessKindSpec, InstructionPrefix};
use crate::skills::SkillsSync;
use crowbar_protocol::lever::{
    DefinitionContext, DefinitionKind, Guidance, GuidanceTarget, HarnessGuidance, HarnessInstanceConfig,
    InstructionState, RepositoryGuidance, SessionInstructions, StartedInstructions, ThreadCapabilities,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const FILES: &[&str] = &[
    "AGENTS.override.md",
    "AGENTS.md",
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
];

pub(crate) fn project_inputs(kinds: &[&HarnessKindSpec]) -> BTreeSet<&'static str> {
    let mut paths = BTreeSet::from_iter(FILES.iter().copied());
    for kind in kinds {
        for names in kind.guidance_files.names {
            paths.extend(names.iter().copied());
        }
        let settings = kind.settings_files;
        for names in [settings.names, settings.loads, settings.code, kind.also_reads_skills] {
            paths.extend(names.iter().copied());
        }
        paths.extend(settings.adds.iter().map(|(path, _)| *path));
    }
    paths
}

pub(crate) fn no_channel(name: &str) -> String {
    format!("{name} has no way to take instructions or personal skills from Lever.")
}

fn repository(cwd: &Path, top: &Path, reads: GuidanceFiles) -> Vec<RepositoryGuidance> {
    let top = if cwd.starts_with(top) { top } else { cwd };
    let highest_read = if reads.within_repository {
        cwd.ancestors()
            .find(|folder| folder.join(".git").exists())
            .unwrap_or(cwd)
    } else {
        Path::new("/")
    };
    cwd.ancestors()
        .flat_map(|folder| {
            let found: Vec<_> = FILES.iter().filter(|name| folder.join(name).is_file()).collect();
            let read: Vec<_> = reads
                .names
                .iter()
                .filter(|_| folder.starts_with(highest_read))
                .filter_map(|group| group.iter().find(|name| found.contains(name)))
                .collect();
            found
                .into_iter()
                .map(|name| (name, read.contains(&name)))
                .filter(|(_, read)| *read || folder.starts_with(top))
                .map(|(name, read_by_harness)| RepositoryGuidance {
                    path: folder.join(name).display().to_string(),
                    read_by_harness,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(crate) struct Harness {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) context: DefinitionContext,
    pub(crate) withheld: Option<String>,
    pub(crate) reads: GuidanceFiles,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) given: SessionInstructions,
    pub(crate) digest: String,
}

impl Held {
    pub(crate) fn lists_skills(&self) -> bool {
        self.given
            .sources
            .iter()
            .any(|source| source.path.kind() == DefinitionKind::Skill && source.state == InstructionState::Applies)
    }
}

pub(crate) type InstructionsRead = Result<SessionPrompt, String>;

#[derive(Default)]
pub(crate) struct SessionPrompt {
    pub(crate) text: Option<String>,
    pub(crate) held: Held,
    pub(crate) skills: agent_home::Skills,
}

impl SessionPrompt {
    pub(crate) fn prepare(read: agent_home::Instructions, prefix: Option<InstructionPrefix>) -> InstructionsRead {
        let digest = read.digest();
        let text = match (prefix, read.text) {
            (Some(load), Some(text)) => Some(format!("{}\n\n{text}", load()?)),
            (_, text) => text,
        };
        Ok(Self {
            text,
            held: Held {
                given: read.summary,
                digest,
            },
            skills: read.skills,
        })
    }
}

pub(crate) struct Inspection {
    pub(crate) target: GuidanceTarget,
    pub(crate) harnesses: Vec<Harness>,
    pub(crate) cwd: PathBuf,
    pub(crate) top: PathBuf,
    pub(crate) started: Option<Held>,
    pub(crate) capabilities: Option<ThreadCapabilities>,
    pub(crate) skills: Option<(SkillsSync, HarnessInstanceConfig)>,
}

impl Inspection {
    pub(crate) fn run(self, home: Option<&Path>) -> Guidance {
        let mut next = None;
        let harnesses = self
            .harnesses
            .into_iter()
            .map(|harness| {
                let read = home.map_or_else(
                    || Ok(agent_home::Instructions::default()),
                    |home| agent_home::instructions(home, &harness.context),
                );
                let instructions = match read {
                    Ok(read) => {
                        next = Some(if harness.withheld.is_none() {
                            read.digest()
                        } else {
                            String::new()
                        });
                        SessionInstructions {
                            withheld: harness.withheld,
                            ..read.summary
                        }
                    }
                    Err(error) => SessionInstructions {
                        withheld: Some(error.message),
                        ..Default::default()
                    },
                };
                HarnessGuidance {
                    instance: harness.id,
                    name: harness.name,
                    instructions,
                    repository: repository(&self.cwd, &self.top, harness.reads),
                }
            })
            .collect();
        let started = self.started.map(|started| StartedInstructions {
            changed: next.is_some_and(|next| {
                next != started.digest || started.given.withheld.is_some() && started.lists_skills()
            }),
            given: started.given,
        });
        let mut capabilities = self.capabilities;
        if let (Some(offered), Some((skills, instance))) = (&mut capabilities, self.skills) {
            match skills.status(&instance) {
                Ok(status) => offered.skills = status,
                Err(reason) => offered.unavailable.push(reason),
            }
        }
        Guidance {
            target: self.target,
            harnesses,
            started,
            capabilities,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::HarnessKind;
    use std::fs;

    #[test]
    fn files_are_called_read_only_where_that_harness_looks_for_them() {
        let root = std::env::temp_dir().join(format!("lever-guidance-{}", crate::sys::random_hex(8)));
        let files = [
            "AGENTS.md",
            "book/AGENTS.md",
            "book/CLAUDE.md",
            "book/part/AGENTS.override.md",
            "book/part/AGENTS.md",
            "book/part/one/.claude/CLAUDE.md",
            "book/part/one/AGENTS.md",
            "book/part/one/GEMINI.md",
        ];
        let expected = [
            "book/part/one/AGENTS.md",
            "book/part/one/.claude/CLAUDE.md",
            "book/part/one/GEMINI.md",
            "book/part/AGENTS.override.md",
            "book/part/AGENTS.md",
            "book/AGENTS.md",
            "book/CLAUDE.md",
            "AGENTS.md",
        ];
        let [working, middle, top] = ["book/part/one", "book/part", "book"];
        for (repository_at, folders) in [
            (None, &[working][..]),
            (Some(working), &[working]),
            (Some(middle), &[working, middle]),
            (Some(top), &[working, middle, top]),
            (Some(""), &[working, middle, top, ""]),
        ] {
            let root = root.join(
                repository_at
                    .map_or("none", |at| if at.is_empty() { "above" } else { at })
                    .replace('/', "-"),
            );
            let work = root.join(working);
            fs::create_dir_all(work.join(".claude")).unwrap();
            for file in files {
                fs::write(root.join(file), "Rules.").unwrap();
            }
            fs::create_dir(work.join("CLAUDE.md")).unwrap();
            if let Some(folder) = repository_at {
                fs::write(root.join(folder).join(".git"), "gitdir: elsewhere").unwrap();
            }
            for (kind, known, everywhere) in [
                (HarnessKind::Codex, &["AGENTS.md", "AGENTS.override.md"][..], false),
                (HarnessKind::OpenCode, &["AGENTS.md"], false),
                (HarnessKind::ClaudeCode, &[".claude/CLAUDE.md", "CLAUDE.md"], true),
                (HarnessKind::Antigravity, &[], false),
                (HarnessKind::Acp, &[], false),
            ] {
                let spec = crate::factory::describe(kind);
                let reads = |path: &str| {
                    let overridden = kind == HarnessKind::Codex && path == "book/part/AGENTS.md";
                    let within = |folder: &&str| {
                        let name = Path::new(path).strip_prefix(folder).ok().and_then(Path::to_str);
                        name.is_some_and(|name| known.contains(&name))
                    };
                    let folders = if everywhere {
                        &[working, middle, top, ""]
                    } else {
                        folders
                    };
                    !overridden && folders.iter().any(within)
                };
                for project in [top, middle, working] {
                    let found: Vec<_> = repository(&work, &root.join(project), spec.guidance_files)
                        .into_iter()
                        .filter_map(|file| {
                            let path = Path::new(&file.path).strip_prefix(&root).ok()?;
                            Some((path.to_str().unwrap().to_owned(), file.read_by_harness))
                        })
                        .collect();
                    let listed: Vec<_> = expected
                        .into_iter()
                        .map(|path| (path.to_owned(), reads(path)))
                        .filter(|(path, read)| *read || Path::new(path).starts_with(project))
                        .collect();
                    assert_eq!(
                        found, listed,
                        "{kind:?} in {project} with a repository at {repository_at:?}"
                    );
                }
            }
        }
        let spec = crate::factory::describe(HarnessKind::Codex);
        let book = root.join("none/book");
        let found = repository(&book, &root.join("elsewhere"), spec.guidance_files);
        assert_eq!(
            found.iter().map(|file| file.read_by_harness).collect::<Vec<_>>(),
            [true, false]
        );
        assert!(repository(&root.join("missing"), &root.join("missing"), spec.guidance_files).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
