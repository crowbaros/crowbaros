use crate::agent_home;
use crate::harness::GuidanceFiles;
use crate::skills::SkillsSync;
use crowbar_protocol::lever::{
    DefinitionContext, Guidance, GuidanceTarget, HarnessGuidance, HarnessInstanceConfig, RepositoryGuidance,
    SessionInstructions, StartedInstructions, ThreadCapabilities,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const FILES: &[&str] = &[
    "AGENTS.override.md",
    "AGENTS.md",
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
];

pub(crate) fn no_channel(name: &str) -> String {
    format!("{name} has no way to take instructions from Lever.")
}

pub(crate) fn digest(text: Option<&str>) -> String {
    text.map_or_else(String::new, |text| format!("{:x}", Sha256::digest(text)))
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
        .take_while(|folder| folder.starts_with(top))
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
                .map(|name| RepositoryGuidance {
                    path: folder.join(name).display().to_string(),
                    read_by_harness: read.contains(&name),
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

pub(crate) struct Started {
    pub(crate) given: SessionInstructions,
    pub(crate) digest: String,
}

pub(crate) struct Inspection {
    pub(crate) target: GuidanceTarget,
    pub(crate) harnesses: Vec<Harness>,
    pub(crate) cwd: PathBuf,
    pub(crate) top: PathBuf,
    pub(crate) started: Option<Started>,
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
                        let text = read.text.filter(|_| harness.withheld.is_none());
                        next = Some(digest(text.as_deref()));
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
            changed: next.is_some_and(|next| next != started.digest),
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
        ];
        let [working, middle, top] = ["book/part/one", "book/part", "book"];
        for (repository_at, folders) in [
            (None, &[working][..]),
            (Some(working), &[working]),
            (Some(middle), &[working, middle]),
            (Some(top), &[working, middle, top]),
            (Some(""), &[working, middle, top]),
        ] {
            let root = root.join(repository_at.unwrap_or("none").replace('/', "-"));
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
                let found: Vec<_> = repository(&work, &root.join(top), spec.guidance_files)
                    .into_iter()
                    .map(|file| {
                        let path = Path::new(&file.path).strip_prefix(&root).unwrap();
                        (path.to_str().unwrap().to_owned(), file.read_by_harness)
                    })
                    .collect();
                let reads = |path: &str| {
                    let overridden = kind == HarnessKind::Codex && path == "book/part/AGENTS.md";
                    let within = |folder: &&str| {
                        let name = path.strip_prefix(*folder).and_then(|rest| rest.strip_prefix('/'));
                        name.is_some_and(|name| known.contains(&name))
                    };
                    let folders = if everywhere { &[working, middle, top] } else { folders };
                    !overridden && folders.iter().any(within)
                };
                assert_eq!(
                    found,
                    expected.map(|path| (path.to_owned(), reads(path))),
                    "{kind:?} with a repository at {repository_at:?}"
                );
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
