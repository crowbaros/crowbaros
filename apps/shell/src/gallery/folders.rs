// SPDX-License-Identifier: MIT
use super::fixtures::project_list;
use super::{Scene, Then};
use crate::agent::controller::FolderAction;
use crate::agent::types::unix_now;
use crate::agent::{AgentEvent, AgentIntent, ThreadAction};
use crowbar_protocol::lever::{
    CheckWorkFolder, CopyExclusion, CopyExclusions, CopyFolder, CopyGit, CopyStart, CopyUser, FolderWriter, GitStarts,
    ProjectCopy, ProjectCopyStatus, RecoveryChoice, RecoveryStart, WorkFolder,
};

const SCENES: [&str; 9] = [
    "draft-folder",
    "draft-writers",
    "draft-unchecked",
    "draft-copying",
    "draft-copy-failed",
    "draft-copy",
    "draft-recovery",
    "folder-picker",
    "folder-picker-plain",
];

const PROJECT: &str = "book";
const FOLDER: &str = "/home/crowbar/Writing/Manuscript";

pub(super) const FIRST_KEY: u128 = 1;

fn copy(id: &str, start: CopyStart, git: bool, exclusions: Vec<CopyExclusions>) -> ProjectCopy {
    ProjectCopy {
        id: id.into(),
        project: PROJECT.into(),
        key: format!("{FIRST_KEY:032x}"),
        source: CopyFolder {
            path: FOLDER.into(),
            identity: "source".into(),
        },
        from: Vec::new(),
        working: CopyFolder {
            path: format!("/home/crowbar/.local/state/crowbar-lever/copies/{id}"),
            identity: id.into(),
        },
        start,
        git: git.then(|| CopyGit {
            branch: format!("lever/{id}"),
            source_branch: Some("main".into()),
            source_revision: None,
            base_revision: None,
            previous_revision: None,
            start_revision: None,
            compared: None,
        }),
        created_at: unix_now() - 1800,
        files: 214,
        bytes: 18_400_000,
        requested_exclusions: Vec::new(),
        exclusions,
    }
}

fn left_out() -> Vec<CopyExclusions> {
    [
        (CopyExclusion::Sensitive, 1, vec![".env"]),
        (CopyExclusion::Generated, 2, vec!["build", "node_modules"]),
    ]
    .map(|(reason, count, examples)| CopyExclusions {
        reason,
        count,
        examples: examples.into_iter().map(str::to_owned).collect(),
    })
    .into()
}

fn look(found: Result<Box<WorkFolder>, String>) -> AgentEvent {
    AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: PROJECT.into(),
            folder: Some(FOLDER.into()),
            request_id: None,
        },
        found,
    }
}

fn point(turn: u64) -> RecoveryStart {
    RecoveryStart {
        thread: "t-ending".into(),
        turn,
    }
}

fn folder(git: bool, busy: bool) -> AgentEvent {
    look(Ok(Box::new(WorkFolder {
        project: PROJECT.into(),
        folder: FOLDER.into(),
        copy_by_default: false,
        earlier: None,
        recovery_points: (1..=5)
            .rev()
            .map(|turn| RecoveryChoice {
                point: point(turn),
                title: "Rewrite the ending".into(),
            })
            .collect(),
        git: git.then(|| GitStarts {
            branch: Some("main".into()),
            committed: true,
            branches: ["captions", "edition/second", "illustrations", "main"]
                .map(str::to_owned)
                .into(),
            remote_default: Some("origin/main".into()),
        }),
        setup: Vec::new(),
        writers: if busy {
            vec![FolderWriter {
                thread: "t-footnotes".into(),
                title: "Check the footnotes and references in the last three chapters".into(),
                files: vec!["chapters/eleven.md".into(), "chapters/twelve.md".into()],
                count: 2,
                around: false,
            }]
        } else {
            Vec::new()
        },
    })))
}

pub(super) fn scene(name: &str) -> Option<Scene> {
    if !SCENES.contains(&name) {
        return None;
    }
    let act = |action| Then::Intent(AgentIntent::Action(ThreadAction::WorkFolder(action)));
    let event = |event| Then::Event(Box::new(event));
    let git = name != "folder-picker-plain";
    let mut events = project_list(false);
    if name == "draft-folder"
        && let Some(AgentEvent::Threads { threads, .. }) = events
            .iter_mut()
            .find(|event| matches!(event, AgentEvent::Threads { .. }))
    {
        threads.retain(|row| row.project.as_deref() != Some(PROJECT) || !row.working && !row.waiting);
    }
    let mut then = vec![
        Then::Intent(AgentIntent::Action(ThreadAction::NewInProject(PROJECT.into()))),
        Then::Draft("Rewrite the ending of chapter twelve so the ferry leaves at dusk."),
        event(folder(git, matches!(name, "draft-writers" | "folder-picker"))),
    ];
    let made = |made| {
        event(AgentEvent::CopyFinished {
            key: format!("{FIRST_KEY:032x}"),
            made,
        })
    };
    match name {
        "draft-unchecked" => then.push(event(look(Err(format!(
            "The folder is missing or was replaced. Check {FOLDER}."
        ))))),
        "draft-copying" => then.push(act(FolderAction::Create(CopyStart::Current))),
        "draft-copy-failed" => then.extend([
            act(FolderAction::Create(CopyStart::Current)),
            made(Err("There is not enough free space for this copy. Free some space and try again, or choose another place to work.".into())),
        ]),
        "draft-copy" => then.extend([
            act(FolderAction::Create(CopyStart::Current)),
            made(Ok(Box::new(copy("c-41f0", CopyStart::Current, git, left_out())))),
        ]),
        "draft-recovery" => {
            let start = CopyStart::RecoveryPoint(point(3));
            let mut omitted = left_out();
            for reason in &mut omitted {
                reason.examples.clear();
            }
            then.extend([
                act(FolderAction::Create(start.clone())),
                made(Ok(Box::new(copy("c-41f0", start, git, omitted)))),
            ]);
        }
        "folder-picker" | "folder-picker-plain" => {
            let mut copies = vec![ProjectCopyStatus {
                copy: copy("c-41f0", CopyStart::Current, git, left_out()),
                source_available: true,
                working_available: true,
                used_by: None,
                held: false,
            }];
            if git {
                copies.push(ProjectCopyStatus {
                    copy: copy("c-9b27", CopyStart::Branch("illustrations".into()), git, Vec::new()),
                    source_available: true,
                    working_available: true,
                    used_by: Some(CopyUser {
                        thread: "t-export".into(),
                        title: "Place the drawings in chapter six".into(),
                    }),
                    held: false,
                });
            }
            then.extend([
                act(FolderAction::Show),
                event(AgentEvent::ProjectCopies { copies, before: None }),
                event(folder(git, git)),
            ]);
        }
        _ => {}
    }
    Some(Scene { events, then })
}
