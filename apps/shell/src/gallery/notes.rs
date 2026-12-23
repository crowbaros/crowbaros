// SPDX-License-Identifier: MIT
use super::fixtures::*;
use super::{Scene, Then};
use crate::agent::controller::NoteAction;
use crate::agent::types::{NotesEvent, Request, RequestState, ResumedThread, TurnState, unix_now};
use crate::agent::{AgentEvent, AgentIntent, ThreadAction};
use crowbar_protocol::lever::{FoundNotes, NoteDraft, NoteKind, ProjectNote};

const SCENES: [&str; 10] = [
    "notes",
    "notes-empty",
    "notes-search",
    "notes-forgotten",
    "note-edit",
    "note-changed",
    "notes-unsaved",
    "note-keep",
    "request-note",
    "request-note-long",
];

const PROJECT: &str = "book";
const SOURCE: &str = "crowbar-thread://t-notes#turn-1-reply";

fn note(id: &str, kind: NoteKind, text: &str, source: Option<&str>, age: i64) -> ProjectNote {
    let at = unix_now() - age;
    ProjectNote {
        id: id.into(),
        kind,
        text: text.into(),
        source: source.map(str::to_owned),
        source_unavailable: false,
        from_agent: false,
        created: at,
        updated: at,
        revision: 1,
    }
}

fn kept() -> Vec<ProjectNote> {
    let mut captions = note(
        "n-captions",
        NoteKind::Decision,
        "Keep captions to one sentence. The printer cuts anything past two lines on the narrow pages.",
        Some(SOURCE),
        2 * 3600,
    );
    captions.from_agent = true;
    let mut outline = note(
        "n-outline",
        NoteKind::Fact,
        "Chapter six was split in two:\n\n- **6** ends at the ferry\n- **7** opens in the harbour office",
        Some("crowbar-thread://t-gone#turn-4"),
        3 * 86_400,
    );
    outline.source_unavailable = true;
    outline.updated += 86_400;
    vec![
        captions,
        note(
            "n-map",
            NoteKind::Question,
            "Does the map need the old street names, or only the ones the narrator uses?",
            None,
            86_400,
        ),
        outline,
        note(
            "n-style",
            NoteKind::Reference,
            "House style for dates, numbers and place names.",
            Some("https://example.org/style/dates-and-numbers"),
            9 * 86_400,
        ),
        note(
            "n-plan",
            NoteKind::Reference,
            "The running order for the illustrations.",
            Some("plans/illustrations.md"),
            12 * 86_400,
        ),
    ]
}

const CHECKLIST: &str = "Before a chapter goes to the printer:

- Read the captions aloud
- Check each date against the timeline
- Look for two spaces after a full stop
- Match the street names to the map
- Count the lines under each picture
- Put the ferry times in the margin
- Ask Marta about the harbour photographs
- Turn off the grey boxes
- Save the pages with fonts inside
- Print one copy on the slow printer
- Leave it overnight and read it again";

fn thread(waiting: Option<&str>) -> ResumedThread {
    let mut first = turn(
        1,
        "How long can a caption be?",
        if waiting.is_some() {
            ""
        } else {
            "One sentence. The printer cuts anything past two lines on the narrow pages, and most two-sentence captions run to three."
        },
        if waiting.is_some() {
            TurnState::Working
        } else {
            TurnState::Done
        },
        (90, 30),
    );
    if let Some(text) = waiting {
        first.requests = vec![Request {
            secret: None,
            choice: None,
            note: Some(Box::new(NoteDraft {
                kind: NoteKind::Decision,
                text: text.into(),
                source: Some("crowbar-thread://t-notes#turn-1".into()),
            })),
            id: "r1".into(),
            act: None,
            subagent: None,
            kind: crowbar_protocol::lever::TOOL_KEEP_NOTE.into(),
            title: "Keep this note?".into(),
            detail: String::new(),
            path: None,
            answers: Vec::new(),
            questions: Vec::new(),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        }];
    }
    resumed("t-notes", "Fix the captions in the first chapter", HOME, vec![first])
}

pub(super) fn scene(name: &str) -> Option<Scene> {
    if !SCENES.contains(&name) {
        return None;
    }
    let act = |action| Then::Intent(AgentIntent::Action(ThreadAction::Note(action)));
    let event = |event| Then::Event(Box::new(AgentEvent::Notes(event)));
    let found = |search: Option<&str>, notes: Vec<ProjectNote>| {
        event(NotesEvent::Found(FoundNotes {
            project: PROJECT.into(),
            name: "Manuscript".into(),
            search: search.map(str::to_owned),
            kind: None,
            total: if name == "notes-empty" { 0 } else { kept().len() },
            notes,
        }))
    };
    let mut events = project_list(false);
    let asked = match name {
        "request-note" => {
            Some("Keep captions to one sentence. The printer cuts anything past two lines on the narrow pages.")
        }
        "request-note-long" => Some(CHECKLIST),
        _ => None,
    };
    events[0] = connected(Some(thread(asked)));
    if let Some(AgentEvent::Threads { threads, .. }) = events
        .iter_mut()
        .find(|event| matches!(event, AgentEvent::Threads { .. }))
        && let Some(row) = threads.iter_mut().find(|row| row.thread == "t-notes")
    {
        row.pending.clear();
        row.waiting = false;
    }
    let open = || act(NoteAction::Open(PROJECT.into()));
    let edit = || act(NoteAction::Edit("n-captions".into()));
    let then = match name {
        "notes-empty" => vec![open(), found(None, Vec::new())],
        "notes-search" => vec![
            open(),
            found(None, kept()),
            act(NoteAction::Search("printer page".into())),
            found(Some("printer page"), kept().into_iter().take(1).collect()),
            edit(),
            act(NoteAction::Cancel),
        ],
        "notes-forgotten" => vec![open(), found(None, kept()), act(NoteAction::Forget("n-map".into()))],
        "note-edit" => vec![open(), found(None, kept()), edit()],
        "note-changed" => {
            let mut now = kept().remove(0);
            now.kind = NoteKind::Fact;
            now.text = CHECKLIST.into();
            now.revision = 2;
            vec![
                open(),
                found(None, kept()),
                edit(),
                act(NoteAction::Save),
                event(NotesEvent::Changed {
                    project: PROJECT.into(),
                    note: Some(now),
                }),
            ]
        }
        "notes-unsaved" => {
            let mut then = Vec::new();
            for text in ["Bind it in blue.", "Ask for thicker paper."] {
                then.extend([
                    act(NoteAction::KeepText {
                        text: text.into(),
                        source: None,
                    }),
                    act(NoteAction::Typed(NoteDraft {
                        kind: NoteKind::Fact,
                        text: text.into(),
                        source: None,
                    })),
                    Then::Intent(AgentIntent::Action(ThreadAction::CancelMakeProject)),
                ]);
            }
            then.extend([open(), found(None, kept()), act(NoteAction::Cancel)]);
            then
        }
        "note-keep" => vec![act(NoteAction::KeepMessage {
            thread: "t-notes".into(),
            point: crowbar_protocol::lever::ForkPoint {
                turn: 1,
                message: crowbar_protocol::lever::ForkMessage::Reply,
            },
        })],
        "request-note" | "request-note-long" => Vec::new(),
        _ => vec![open(), found(None, kept())],
    };
    Some(Scene { events, then })
}
