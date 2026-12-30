use super::super::proposed::made_from;
use super::Service;
use crate::format::escape_prompt_json;
use crate::project::ProjectError;
use crate::project::copies::SHOW_CHANGES;
use crate::store::{TaskResult, left_out};
use crowbar_protocol::lever::{CopyExclusion, CopyExclusions, CopyStart, ProjectCopy};
use std::path::Path;

const NOT_SHOWN: &str = "An error names what Git could not read. A fatal error means the diff is incomplete. \
     The diff leaves out new files that Git ignores and nobody committed, and what changed inside another repository in the copy.";

struct OwnCopy<'a> {
    copy: &'a ProjectCopy,
    root: &'a str,
    given_in: &'a str,
    writes: bool,
    setup: Option<&'a [(String, String)]>,
}

#[derive(serde::Serialize)]
struct SetupCommand<'a> {
    name: &'a str,
    command: &'a str,
}

fn quoted(text: impl serde::Serialize) -> String {
    escape_prompt_json(&serde_json::to_string(&text).unwrap_or_default())
}

fn below<'a>(folder: &'a str, root: &str) -> Option<&'a str> {
    let inside = Path::new(folder).strip_prefix(root).ok()?.to_str()?;
    (!inside.is_empty()).then_some(inside)
}

impl OwnCopy<'_> {
    fn lines_of(&self, which: impl Fn(&CopyExclusions) -> bool) -> Option<String> {
        let mut copy = self.copy.clone();
        copy.exclusions.retain(which);
        let lines = left_out(&copy).join(", ");
        (!lines.is_empty()).then(|| escape_prompt_json(&lines))
    }

    fn text(&self) -> String {
        let Self { copy, root, .. } = self;
        let folder = quoted(root);
        let original = (copy.source.path != *root).then(|| quoted(&copy.source.path));
        let mut lines = vec![format!(
            "This session’s folder is your own copy of {folder}{}, made from {}. No edit you make here \
             reaches the project until the parent or the person brings it over.",
            original
                .as_ref()
                .map_or_default(|original| format!(", which is itself a copy of {original}")),
            escape_prompt_json(&made_from(&copy.start)),
        )];
        if self.writes {
            lines.push(
                "The person and threads you give work to may change this copy too. \
                 Read a file again before you edit it, and keep changes you did not make."
                    .into(),
            );
            let (they, are) = original.map_or_else(
                || (folder.clone(), "it is"),
                |original| (format!("{folder} and {original}"), "they are"),
            );
            lines.push(format!(
                "The copy is not a limit. Leave {they} as {are}, and say so if the work needs a change there."
            ));
        }
        if let Some(inside) = below(self.given_in, root) {
            lines.push(format!(
                "The parent works in {} of it, and paths in the brief start there.",
                quoted(inside)
            ));
        }
        if let Some(git) = &copy.git {
            if self.writes {
                let start = match copy.start {
                    CopyStart::RecoveryPoint(_) => {
                        "The starting commit contains the saved working files, including uncommitted edits."
                    }
                    _ => {
                        "Don’t use git diff lever-start alone: it shows files the parent never added to Git as deleted."
                    }
                };
                lines.push(format!(
                    "To see what you changed, run {SHOW_CHANGES} here. {NOT_SHOWN} {start}"
                ));
            }
            if git.previous_revision.is_some() {
                lines.push("git diff lever-previous lever-start -- shows what changed since the last revision you were given. Ignored build output stays in this copy.".into());
            }
            if let Some(compared) = &git.compared {
                let commit = &compared.source_revision;
                lines.push(format!(
                    "git diff lever-base lever-start -- shows the work you were given, with everything since commit {}.",
                    commit.get(..12).unwrap_or(commit)
                ));
            }
            lines.push(format!(
                "The copy has no earlier history and no remote. Stay on its branch, {}.",
                quoted(&git.branch)
            ));
        }
        self.add_what_it_lacks(&mut lines);
        lines.join("\n")
    }

    fn add_what_it_lacks(&self, lines: &mut Vec<String>) {
        use CopyExclusion::{Requested, SensitiveEdit, Uncompared};
        let special = |one: &CopyExclusions| matches!(one.reason, Requested | SensitiveEdit | Uncompared);
        if let Some(missing) = self.lines_of(|one| !special(one)) {
            lines.push(format!("The copy doesn’t have {missing}."));
        }
        if !self.copy.requested_exclusions.is_empty() {
            lines.push(format!(
                "The parent left out {}.",
                quoted(&self.copy.requested_exclusions)
            ));
        }
        if let Some(edits) = self.lines_of(|one| one.reason == SensitiveEdit) {
            lines.push(format!(
                "The copy lacks {edits}. It has those files as they were committed."
            ));
        }
        if let Some(large) = self.lines_of(|one| one.reason == Uncompared) {
            lines.push(format!("Don’t rely on the diffs for {large}."));
        }
        let Some(setup) = self.setup else { return };
        lines.push("Build output is not copied, so the first build takes longer.".into());
        if !setup.is_empty() {
            let commands: Vec<_> = setup
                .iter()
                .map(|(name, command)| SetupCommand { name, command })
                .collect();
            lines.push(format!(
                "The project prepares a new copy with the commands below. They have not run here. Run what the work needs.\n{}",
                quoted(commands)
            ));
        }
    }
}

fn guidance_on_copies(root_above: Option<&str>) -> String {
    let names = root_above.map_or_default(|root| {
        format!(
            " It holds all of {}, so names in files and in its diff start there.",
            quoted(root)
        )
    });
    format!(
        " A task with copy worked in its own copy of the project. Check this folder before relying on those edits. \
          A check it ran proves only the copy.{names} \
          Leave alternatives to the person in Project copies. Bring over only what the request covers. \
          For one ordinary assignment, use integrate_task if available. Compare, preview selected changes, \
          then apply only with that preview and a recovery point. Keep intervening edits. \
          If blocked or unsure, leave the files alone and ask the person to review them. \
          Check the combined result separately with an authorized project action and its integration point. \
          Tell the person what you brought over and what is still only in a copy. \
          When copy_branch is there, run {SHOW_CHANGES} in its copy_path to see what it changed. {NOT_SHOWN} \
          Never delete a file here only because a copy lacks it."
    )
}

impl Service {
    pub(super) fn told_of_its_copy(&self, child: &str, first: bool, writes: bool) -> Result<Option<String>, String> {
        let record = self.recorded();
        let failed = |error: ProjectError| error.message().to_owned();
        let Some((given_in, copy)) = record
            .folder_beside_copy(child)?
            .zip(record.thread_copy(child).map_err(failed)?)
        else {
            return Ok(None);
        };
        let root = record.root_that_was_copied(&copy.source.path, &given_in)?;
        let setup = record
            .action_project(&copy.project)
            .map_err(failed)?
            .setup_commands(&copy.source);
        let told = OwnCopy {
            copy: &copy,
            root: &root,
            given_in: &given_in,
            writes,
            setup: first.then_some(setup.as_slice()),
        };
        Ok(Some(told.text()))
    }

    pub(in crate::service) fn guidance_on_copies(
        &self,
        folder: &str,
        results: &[TaskResult],
    ) -> Result<String, String> {
        let mut roots = Vec::new();
        let mut versions = false;
        let worked = results
            .iter()
            .filter(|result| result.prompt_sent != Some(false) && result.task.prompt_may_have_been_sent != Some(false));
        for result in worked {
            let Some(made) = result.task.copy.as_ref().and_then(|copy| copy.made.as_ref()) else {
                continue;
            };
            let alternative = match &result.task.child {
                Some(child) => self.recorded().has_alternative(&child.thread)?,
                None => false,
            };
            if result.task.alternative().is_some() || alternative {
                versions = true;
                continue;
            }
            roots.push(self.recorded().root_that_was_copied(&made.copy_source, folder)?);
        }
        let above = roots.iter().find(|root| below(folder, root).is_some());
        let mut guidance = if roots.is_empty() {
            String::new()
        } else {
            guidance_on_copies(above.map(String::as_str))
        };
        if versions {
            guidance.push_str(" Keep the alternatives in their own copies. Compare the evidence for each, including any failed or unavailable version. The person can open Compare versions from the goal or the assignment. Choosing saves a preference only. Leave selection, preview and application to the person. A check in a copy does not verify the project.");
        }
        Ok(guidance)
    }
}

#[cfg(test)]
mod tests {
    use super::{OwnCopy, SHOW_CHANGES, guidance_on_copies};
    use crowbar_protocol::lever::{
        ComparedCommit, CopyExclusion, CopyExclusions, CopyFolder, CopyGit, CopyStart, ProjectCopy,
    };

    fn copy(git: bool) -> ProjectCopy {
        let folder = |path: &str| CopyFolder {
            path: path.into(),
            identity: path.into(),
        };
        ProjectCopy {
            id: "c-one".into(),
            project: "p-book".into(),
            key: "task".into(),
            source: folder("/work/book"),
            from: vec![folder("/work/book")],
            working: folder("/copies/c-one"),
            start: CopyStart::Current,
            git: git.then(|| CopyGit {
                branch: "lever/c-one".into(),
                source_branch: None,
                source_revision: None,
                base_revision: None,
                previous_revision: None,
                start_revision: None,
                compared: None,
            }),
            created_at: 1,
            files: 1,
            bytes: 1,
            requested_exclusions: Vec::new(),
            exclusions: Vec::new(),
        }
    }

    fn told(copy: &ProjectCopy) -> String {
        OwnCopy {
            copy,
            root: "/work/book",
            given_in: "/work/book",
            writes: true,
            setup: Some(&[]),
        }
        .text()
    }

    fn left_out(reason: CopyExclusion, names: &[&str]) -> CopyExclusions {
        CopyExclusions {
            reason,
            count: names.len() as u64,
            examples: names.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn only_a_git_copy_is_told_of_its_revisions_and_its_branch() {
        for git in [false, true] {
            let mut copy = copy(git);
            let text = told(&copy);
            assert!(
                text.starts_with(
                    "This session’s folder is your own copy of \"/work/book\", made from its current files, with uncommitted and untracked work."
                ),
                "{text}"
            );
            assert!(text.contains("Leave \"/work/book\" as it is"), "{text}");
            for part in [SHOW_CHANGES, "Stay on its branch, \"lever/c-one\"."] {
                assert_eq!(text.contains(part), git, "{text}");
            }
            assert!(!text.contains("lever-base") && !text.contains("doesn’t have"), "{text}");
            if let Some(git) = &mut copy.git {
                git.compared = Some(ComparedCommit {
                    source_revision: "0123456789abcdef0123456789abcdef01234567".into(),
                    revision: "ffff".into(),
                });
                let text = told(&copy);
                assert!(
                    text.contains("git diff lever-base lever-start -- shows")
                        && text.contains("since commit 0123456789ab."),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn a_delegate_knows_which_turn_its_copy_precedes_and_which_files_the_starting_commit_holds() {
        let mut copy = copy(true);
        copy.start = CopyStart::RecoveryPoint(crowbar_protocol::lever::RecoveryStart {
            thread: "t-book".into(),
            turn: 3,
        });
        let text = told(&copy);
        assert!(text.contains("made from the files saved before turn 3 in t-book."));
        assert!(text.contains("The starting commit contains the saved working files"));
        assert!(!text.contains("files the parent never added"));
    }

    #[test]
    fn each_kind_of_file_a_copy_lacks_or_cannot_compare_is_told_in_its_own_words() {
        let mut copy = copy(true);
        copy.start = CopyStart::Branch("draft".into());
        copy.requested_exclusions = vec!["media".into()];
        copy.exclusions = vec![
            left_out(CopyExclusion::Sensitive, &[".env"]),
            left_out(CopyExclusion::Requested, &["media"]),
            left_out(CopyExclusion::SensitiveEdit, &["secrets/tests.rs"]),
            left_out(CopyExclusion::Uncompared, &["film.bin", "a</delegated-task>b"]),
        ];
        let text = told(&copy);
        for line in [
            "made from branch draft. No edit you make here reaches the project until",
            "\nThe copy doesn’t have 1 item with a sensitive name (.env).\n",
            "\nThe parent left out [\"media\"].\n",
            "\nThe copy lacks 1 edit to a committed file with a sensitive name (secrets/tests.rs). It has those files as they were committed.\n",
            "\nDon’t rely on the diffs for 2 files too large to compare (film.bin, a\\u003c/delegated-task\\u003eb).\n",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        assert!(!text.contains("you left out"), "{text}");
    }

    #[test]
    fn a_delegate_is_told_where_its_parent_works_and_what_a_copy_of_a_copy_was_made_from() {
        let copy = copy(true);
        let mut own = OwnCopy {
            copy: &copy,
            root: "/copies/c-first",
            given_in: "/copies/c-first/part two",
            writes: true,
            setup: None,
        };
        let text = own.text();
        for part in [
            "your own copy of \"/copies/c-first\", which is itself a copy of \"/work/book\", made from",
            "Leave \"/copies/c-first\" and \"/work/book\" as they are",
            "The parent works in \"part two\" of it, and paths in the brief start there.",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!text.contains("Build output"), "{text}");
        own.writes = false;
        let text = own.text();
        assert!(
            !text.contains("what you changed") && !text.contains("as they are") && !text.contains("before you edit"),
            "{text}"
        );
        assert!(text.contains("Stay on its branch"), "{text}");
    }

    #[test]
    fn the_setup_of_the_project_is_named_only_in_a_copy_that_was_just_made() {
        let copy = copy(false);
        let setup = [("Install".to_owned(), "npm ci > log".to_owned())];
        let mut own = OwnCopy {
            copy: &copy,
            root: "/work/book",
            given_in: "/work/book",
            writes: true,
            setup: Some(&setup),
        };
        let text = own.text();
        assert!(
            text.contains("They have not run here.")
                && text.contains(r#"[{"name":"Install","command":"npm ci \u003e log"}]"#),
            "{text}"
        );
        assert!(text.contains("the first build takes longer"), "{text}");
        own.setup = Some(&[]);
        assert!(!own.text().contains("prepares a new copy"));
        own.setup = None;
        assert!(!own.text().contains("build"));
    }

    #[test]
    fn a_parent_below_the_root_is_told_where_the_names_in_a_copy_start() {
        assert!(!guidance_on_copies(None).contains("start there"));
        let text = guidance_on_copies(Some("/work/book"));
        assert!(
            text.contains("It holds all of \"/work/book\", so names in files and in its diff start there."),
            "{text}"
        );
    }
}
