//! What the person's guidance and a project's own files offer a session,
//! read without changing either.

use crate::agent_home;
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

/// Says which text a session was given, without keeping the text.
pub(crate) fn digest(text: Option<&str>) -> String {
    text.map_or_else(String::new, |text| format!("{:x}", Sha256::digest(text)))
}

/// Guidance files in `cwd` and the folders above it up to `top`, nearest
/// first. `reads` holds the files a harness reads by itself, where it reads
/// the first of each group in a folder.
fn repository(cwd: &Path, top: &Path, reads: &[&[&str]]) -> Vec<RepositoryGuidance> {
    let top = if cwd.starts_with(top) { top } else { cwd };
    cwd.ancestors()
        .take_while(|folder| folder.starts_with(top))
        .flat_map(|folder| {
            let found: Vec<_> = FILES.iter().filter(|name| folder.join(name).is_file()).collect();
            let read: Vec<_> = reads
                .iter()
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
    pub(crate) reads: &'static [&'static [&'static str]],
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
    use std::fs;

    #[test]
    fn files_are_found_up_to_the_projects_folder_and_only_known_ones_are_called_read() {
        let root = std::env::temp_dir().join(format!("lever-guidance-{}", crate::sys::random_hex(8)));
        let project = root.join("book");
        let work = project.join("part/one");
        fs::create_dir_all(work.join(".claude")).unwrap();
        for file in [
            "AGENTS.md",
            "book/AGENTS.md",
            "book/CLAUDE.md",
            "book/part/AGENTS.override.md",
            "book/part/AGENTS.md",
            "book/part/one/.claude/CLAUDE.md",
            "book/part/one/GEMINI.md",
        ] {
            fs::write(root.join(file), "Rules.").unwrap();
        }
        fs::create_dir(work.join("CLAUDE.md")).unwrap();
        let read = |spec: &crate::harness::HarnessKindSpec, cwd: &Path, top: &Path| {
            repository(cwd, top, spec.guidance_files)
                .into_iter()
                .map(|file| {
                    let path = Path::new(&file.path).strip_prefix(&root).unwrap();
                    (path.to_str().unwrap().to_owned(), file.read_by_harness)
                })
                .collect::<Vec<_>>()
        };
        let expected = |known: &[&str]| {
            [
                "book/part/one/.claude/CLAUDE.md",
                "book/part/one/GEMINI.md",
                "book/part/AGENTS.override.md",
                "book/part/AGENTS.md",
                "book/AGENTS.md",
                "book/CLAUDE.md",
            ]
            .map(|path| (path.to_owned(), known.contains(&path)))
            .to_vec()
        };
        for (kind, known) in [
            (
                crowbar_protocol::lever::HarnessKind::Codex,
                &["book/part/AGENTS.override.md", "book/AGENTS.md"][..],
            ),
            (
                crowbar_protocol::lever::HarnessKind::ClaudeCode,
                &["book/part/one/.claude/CLAUDE.md", "book/CLAUDE.md"],
            ),
            (
                crowbar_protocol::lever::HarnessKind::OpenCode,
                &["book/part/AGENTS.md", "book/AGENTS.md"],
            ),
            (crowbar_protocol::lever::HarnessKind::Antigravity, &[]),
            (crowbar_protocol::lever::HarnessKind::Acp, &[]),
        ] {
            let spec = crate::factory::describe(kind);
            assert_eq!(read(spec, &work, &project), expected(known), "{kind:?}");
        }
        let spec = crate::factory::describe(crowbar_protocol::lever::HarnessKind::Codex);
        assert_eq!(
            read(spec, &project, &root.join("elsewhere")),
            [
                ("book/AGENTS.md".to_owned(), true),
                ("book/CLAUDE.md".to_owned(), false)
            ]
        );
        assert!(read(spec, &root.join("missing"), &root.join("missing")).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
