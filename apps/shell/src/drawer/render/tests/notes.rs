// SPDX-License-Identifier: MIT
use super::projects::{control_bounds, deliver, has};
use super::{click_drawer_control, connected, review_drawer};
use crate::agent::transport::CommandSender;
use crate::agent::types::{AgentCommand, NotesCommand};
use crate::drawer::selection::{SelectionPoint, ThreadSelection};
use crate::drawer::{AgentSurface, ThreadAction};
use crowbar_protocol::lever::{FindNotes, ForkMessage, ForkPoint, KeepNote, NoteDraft, NoteKind, ProjectNote};
use gpui::{Entity, EntityInputHandler, Focusable, Role, TestAppContext, VisualTestContext, Window, point, px, size};
use serde_json::{Value, json};
use std::sync::mpsc::Receiver;

const REPLY: &str = "Use SQLite for the drafts.";
const SAME: &str = "Another note in this project already says this. Forget one of them or change this one.";

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
    commands: Receiver<AgentCommand>,
    kept: Vec<ProjectNote>,
    sent: Vec<NotesCommand>,
}

fn kept(id: &str, kind: NoteKind, text: &str, created: i64) -> ProjectNote {
    ProjectNote {
        id: id.into(),
        kind,
        text: text.into(),
        source: None,
        source_unavailable: false,
        from_agent: false,
        created,
        updated: created,
        revision: 1,
    }
}

fn three() -> Vec<ProjectNote> {
    vec![
        kept("n-3", NoteKind::Decision, "Print on A4.", 30),
        kept("n-2", NoteKind::Question, "Which paper?", 20),
        kept("n-1", NoteKind::Fact, "The printer is slow.", 10),
    ]
}

fn asked(mut reply: Value, command: &NotesCommand) -> Value {
    reply["request"] = match command {
        NotesCommand::Find(_) => Value::Null,
        NotesCommand::Keep(request) => json!(request.request),
        NotesCommand::Forget(request) => json!(request.request),
    };
    reply
}

impl<'a> Drawer<'a> {
    fn open(cx: &'a mut TestAppContext, kept: Vec<ProjectNote>, (width, height): (f32, f32), request: Value) -> Self {
        cx.update(crowbar_ui::bind_text_input_keys);
        cx.update(crate::composer::bind);
        cx.update(crate::ui::bind_keys);
        let model = review_drawer(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(
            &view,
            win,
            json!({"event":"projects","projects":[{"id":"book","name":"Book","primary":"/work/Book"}]}),
        );
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{"thread":"t-1","title":"Choose a format","project":"book","turns":1}]}),
        );
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open("t-1".into()), w, cx)));
        let working = !request.is_null();
        let requests = if working { json!([request]) } else { json!([]) };
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"t-1","working":working,"project":"book","turns":[
                {"turn":1,"state":if working { "working" } else { "done" },"message":"Which format?",
                 "answer":if working { "" } else { REPLY },"requests":requests}]}),
        );
        let mut drawer = Self {
            view,
            win,
            commands,
            kept,
            sent: Vec::new(),
        };
        drawer.frame();
        drawer
    }

    fn frame(&mut self) {
        self.win.run_until_parked();
        self.win.update(Window::simulate_next_frame);
        self.win.run_until_parked();
    }

    fn act(&mut self, action: crate::agent::controller::NoteAction) {
        let view = self.view.clone();
        self.win.update(|w, cx| {
            view.update(cx, |v, cx| v.action(ThreadAction::Note(action), w, cx));
        });
        self.settle();
    }

    fn notes(&mut self) {
        self.act(crate::agent::controller::NoteAction::Open("book".into()));
    }

    fn found(&self, query: &FindNotes) -> Value {
        let notes: Vec<_> = self
            .kept
            .iter()
            .filter(|note| query.kind.is_none_or(|kind| kind == note.kind))
            .filter(|note| {
                query
                    .search
                    .as_ref()
                    .is_none_or(|words| note.text.contains(words.as_str()))
            })
            .collect();
        json!({"reply":"project-notes","project":"book","name":"Book","search":query.search,"kind":query.kind,
            "notes":notes,"total":self.kept.len()})
    }

    fn keep(&mut self, request: &KeepNote) -> Value {
        let Some(id) = &request.note else {
            if let Some(same) = self.kept.iter().find(|note| note.draft() == request.draft) {
                return json!({"reply":"note-kept","project":"book","note":same,"existing":true});
            }
            let mut note = kept(
                &format!("n-new-{}", self.kept.len()),
                request.draft.kind,
                &request.draft.text,
                40,
            );
            note.source.clone_from(&request.draft.source);
            note.from_agent = request.from_agent;
            self.kept.insert(0, note.clone());
            return json!({"reply":"note-kept","project":"book","note":note});
        };
        let mut others = self.kept.iter().filter(|note| note.id != *id);
        let same = others.any(|note| note.draft() == request.draft);
        let note = self.kept.iter_mut().find(|note| note.id == *id);
        match note {
            Some(note) if Some(note.revision) == request.expected_revision => {
                if same {
                    return json!({"reply":"error","code":"refused","message":SAME});
                }
                note.kind = request.draft.kind;
                note.text.clone_from(&request.draft.text);
                note.source.clone_from(&request.draft.source);
                note.revision += 1;
                json!({"reply":"note-kept","project":"book","note":note})
            }
            now => json!({"reply":"note-changed","project":"book","note":id,"now":now}),
        }
    }

    fn settle(&mut self) {
        self.frame();
        while let Ok(command) = self.commands.try_recv() {
            let AgentCommand::Notes(command) = command else {
                continue;
            };
            let changed = !matches!(command, NotesCommand::Find(_));
            let reply = match &command {
                NotesCommand::Find(query) => self.found(query),
                NotesCommand::Keep(request) => asked(self.keep(request), &command),
                NotesCommand::Forget(request) => {
                    self.kept.retain(|note| note.id != request.note);
                    asked(
                        json!({"reply":"note-forgotten","project":"book","note":request.note}),
                        &command,
                    )
                }
            };
            self.sent.push(command);
            deliver(&self.view, self.win, reply);
            if changed {
                deliver(&self.view, self.win, json!({"event":"notes-changed","project":"book"}));
            }
            self.frame();
        }
    }

    fn answer(&mut self, reply: Value) {
        let notes = |command| match command {
            AgentCommand::Notes(command) => Some(command),
            _ => None,
        };
        let command = self
            .commands
            .try_iter()
            .filter_map(notes)
            .find(|command| !matches!(command, NotesCommand::Find(_)));
        deliver(&self.view, self.win, asked(reply, &command.unwrap()));
    }

    fn keys(&mut self, keys: &str) {
        self.win.simulate_keystrokes(keys);
        self.settle();
    }

    fn types(&mut self, text: &str) {
        self.win.simulate_input(text);
        self.settle();
    }

    fn click(&mut self, control: &str) {
        click_drawer_control(&self.view, self.win, control);
        self.settle();
    }

    fn rows(&mut self) -> Vec<String> {
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        let rows = tree.nodes.iter().filter(|(_, node)| node.role() == Role::ListItem);
        rows.map(|(_, node)| node.label().unwrap().split_once('\n').unwrap().1.to_owned())
            .collect()
    }

    fn focused(&mut self) -> String {
        self.frame();
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        node.label().unwrap_or_default().to_owned()
    }

    fn sees(&mut self, role: Role, name: &str) -> bool {
        has(self.win, role, name)
    }

    fn last_kept(&self) -> &NoteDraft {
        let mut kept = self.sent.iter().rev().filter_map(|command| match command {
            NotesCommand::Keep(request) => Some(&request.draft),
            _ => None,
        });
        kept.next().unwrap()
    }

    fn sending(&self) -> Option<String> {
        self.view.read_with(&*self.win, |v, cx| {
            v.model.read(cx).agent.state().turns()[0].requests[0].sending.clone()
        })
    }

    fn disconnect(&mut self) {
        let view = self.view.clone();
        self.win.update(|w, cx| {
            view.update(cx, |v, cx| {
                let effects = v
                    .model
                    .update(cx, |m, _| m.agent.handle_event(crate::agent::AgentEvent::Disconnected));
                v.apply_effects(effects, Some(w), cx);
            });
        });
        self.frame();
    }

    fn reconnect(&mut self) {
        let view = self.view.clone();
        self.win.update(|w, cx| {
            view.update(cx, |v, cx| {
                let effects = v.model.update(cx, |m, _| m.agent.handle_event(connected()));
                v.apply_effects(effects, Some(w), cx);
            });
        });
        let projects = json!({"event":"projects","projects":[{"id":"book","name":"Book","primary":"/work/Book"}]});
        deliver(&self.view, self.win, projects);
        self.settle();
    }

    fn texts(&self) -> Vec<&str> {
        self.kept.iter().map(|note| note.text.as_str()).collect()
    }

    fn panel_open(&self) -> bool {
        self.view
            .read_with(&*self.win, |v, cx| v.model.read(cx).agent.project_form_open())
    }
}

const WIDE: (f32, f32) = (420., 960.);

#[gpui::test]
fn the_keyboard_finds_edits_forgets_and_restores_a_note(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    assert_eq!(drawer.rows(), ["Print on A4.", "Which paper?", "The printer is slow."]);
    assert_eq!(drawer.focused(), "Search notes");
    drawer.types("paper");
    assert_eq!(drawer.rows(), ["Which paper?"]);
    drawer.keys("enter");
    assert_eq!(drawer.focused(), "Note");
    assert!(drawer.sees(Role::Dialog, "Edit note"));
    drawer.keys("ctrl-a");
    drawer.types("Which paper is thick?");
    drawer.keys("enter enter");
    drawer.types("Ask the shop.");
    assert!(
        drawer
            .sent
            .iter()
            .all(|command| matches!(command, NotesCommand::Find(_)))
    );
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.last_kept().text, "Which paper is thick?\n\nAsk the shop.");
    assert_eq!(drawer.rows(), ["Which paper is thick?\n\nAsk the shop."]);
    assert_eq!(drawer.focused(), "Search notes");

    drawer.keys("ctrl-a backspace");
    drawer.keys("down down");
    for label in ["All", "Decisions", "Facts", "Questions", "References", "Edit", "Forget"] {
        drawer.keys("tab");
        assert_eq!(drawer.focused(), label);
    }
    drawer.keys("enter");
    assert_eq!(drawer.rows().len(), 2);
    assert!(drawer.kept.iter().all(|note| note.id != "n-1"));
    assert_eq!(drawer.focused(), "Search notes");
    assert!(drawer.sees(Role::Status, "Note forgotten."));
    drawer.keys("escape");
    drawer.notes();
    drawer.keys("ctrl-z");
    let all = [
        "The printer is slow.",
        "Print on A4.",
        "Which paper is thick?\n\nAsk the shop.",
    ];
    assert_eq!(drawer.texts(), all);
    assert_eq!(drawer.rows(), all);
    drawer.click("note-filter:decision");
    assert_eq!(drawer.rows(), ["Print on A4."]);
    drawer.keys("escape");
    assert!(!drawer.panel_open());
}

#[gpui::test]
fn a_first_note_is_written_with_its_kind_and_source_and_a_wrong_source_waits(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, Vec::new(), (360., 480.), Value::Null);
    drawer.notes();
    assert!(drawer.rows().is_empty());
    drawer.keys("escape");
    assert!(!drawer.panel_open());
    drawer.notes();
    drawer.keys("tab");
    assert_eq!(drawer.focused(), "New note");
    assert!(control_bounds(&drawer.view, drawer.win, "notes-search").is_none());
    drawer.click("note-new");
    assert_eq!(drawer.focused(), "Note");
    drawer.keys("ctrl-enter");
    assert!(
        drawer
            .sent
            .iter()
            .all(|command| matches!(command, NotesCommand::Find(_)))
    );
    drawer.types("House style");
    drawer.keys("shift-tab enter");
    assert!(drawer.kept.is_empty());
    drawer.keys("tab tab");
    assert_eq!(drawer.focused(), "Source");
    drawer.types("../style.md");
    drawer.keys("ctrl-enter");
    assert!(drawer.kept.is_empty());
    for (source, says) in [
        ("/etc/hosts", "This file is not in the project"),
        ("/work/Bookkeeping/plan.md", "This file is not in the project"),
        ("/work/Book", "This is the project folder. Choose a file in it."),
        ("/work/Book/plan.md", "File in the project"),
        ("plan.md", "File in the project"),
    ] {
        drawer.keys("ctrl-a");
        drawer.types(source);
        assert!(drawer.sees(Role::Status, says), "{source}");
    }
    let view = drawer.view.clone();
    drawer.win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let field = v.note_form().source.clone();
            field.update(cx, |f, cx| f.replace_and_mark_text_in_range(None, "かん", None, w, cx));
        });
    });
    for keys in ["ctrl-enter", "enter"] {
        drawer.keys(keys);
        assert!(drawer.kept.is_empty(), "{keys}");
    }
    drawer.win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let field = v.note_form().source.clone();
            field.update(cx, |f, cx| f.unmark_text(w, cx));
        });
    });
    drawer.keys("ctrl-a");
    drawer.types("https://example.org/style");
    assert!(drawer.sees(Role::Status, "Web address"));
    drawer.keys("enter");
    assert_eq!(drawer.kept[0].kind, NoteKind::Reference);
    assert_eq!(drawer.kept[0].source.as_deref(), Some("https://example.org/style"));
    assert_eq!(drawer.rows(), ["House style"]);
}

#[gpui::test]
fn notes_that_cannot_be_read_and_a_file_that_cannot_be_opened_say_so(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.kept[0].source = Some("plans/missing.md".into());
    let view = drawer.view.clone();
    drawer.win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.action(
                ThreadAction::Note(crate::agent::controller::NoteAction::Open("book".into())),
                w,
                cx,
            );
        });
    });
    drawer.commands.try_iter().for_each(drop);
    let failed = json!({"reply":"error","code":"storage-error","message":"Could not read the notes."});
    deliver(&drawer.view, drawer.win, failed);
    drawer.frame();
    assert!(drawer.sees(Role::Alert, "Could not read the notes."));
    assert!(drawer.sees(Role::Status, "The notes could not be read."));
    drawer.put_away();
    drawer.notes();
    drawer.win.executor().allow_parking();
    drawer.click("note-source:n-3");
    for _ in 0..200 {
        drawer.frame();
        if drawer.label("Could not open").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let unopened = "Could not open plans/missing.md. Check that it is still in the project folder.";
    assert!(drawer.sees(Role::Alert, unopened));
    assert_eq!(drawer.rows().len(), 3);
}

#[gpui::test]
fn a_late_answer_about_one_note_never_lets_an_edit_replace_another(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    click_drawer_control(&drawer.view, drawer.win, "note-forget:n-3");
    assert!(!drawer.sees(Role::Status, "Note forgotten."));
    drawer.win.simulate_keystrokes("ctrl-z");
    drawer.kept[0].revision = 2;
    drawer.answer(json!({"reply":"note-changed","project":"book","note":"n-3","now":drawer.kept[0]}));
    drawer.frame();
    assert!(!drawer.sees(Role::Button, "Replace it"));
    let changed = "That note changed somewhere else, so it was left as it is.";
    assert!(drawer.sees(Role::Alert, changed));
    drawer.settle();
    drawer.keys("down enter ctrl-a");
    drawer.types("Thick paper.");
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.rows(), ["Print on A4.", "Thick paper.", "The printer is slow."]);
    assert!(!drawer.sees(Role::Status, "Note forgotten."));
}

#[gpui::test]
fn a_correction_that_repeats_another_note_stays_with_its_own_note(cx: &mut TestAppContext) {
    for typed_on in [false, true] {
        let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
        drawer.notes();
        drawer.keys("enter");
        drawer.click("note-kind:question");
        drawer.click("note-text");
        drawer.keys("ctrl-a");
        drawer.types("Which paper?");
        drawer.win.simulate_keystrokes("ctrl-enter");
        if typed_on {
            drawer.win.simulate_input(" The thick one.");
        }
        drawer.settle();
        assert!(matches!(drawer.sent.last(), Some(NotesCommand::Find(_))));
        assert!(drawer.sees(Role::Alert, SAME), "{typed_on}");
        assert!(drawer.sees(Role::Button, "Save changes"));
        assert_eq!(drawer.texts(), ["Print on A4.", "Which paper?", "The printer is slow."]);
        if !typed_on {
            drawer.types(" The thick one.");
        }
        assert_eq!(drawer.typed().text, "Which paper? The thick one.");
        drawer.keys("ctrl-enter");
        let now = ["Which paper? The thick one.", "Which paper?", "The printer is slow."];
        assert_eq!(drawer.texts(), now);
        assert_eq!(drawer.rows(), now);
    }

    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    drawer.keys("enter");
    drawer.click("note-kind:question");
    drawer.click("note-text");
    drawer.keys("ctrl-a");
    drawer.types("Which paper?");
    drawer.kept.remove(0);
    drawer.win.simulate_keystrokes("ctrl-enter");
    drawer.win.simulate_input(" The thick one.");
    drawer.settle();
    assert_eq!(drawer.typed().text, "Which paper? The thick one.");
    drawer.click("note-save");
    let now = ["Which paper? The thick one.", "Which paper?", "The printer is slow."];
    assert_eq!(drawer.texts(), now);
}

#[gpui::test]
fn what_the_person_typed_survives_escape_a_press_outside_and_a_change_elsewhere(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    drawer.keys("enter ctrl-a");
    drawer.types("Print on A5.");
    drawer.keys("escape");
    assert!(drawer.sees(Role::Status, "Changes discarded."));
    assert_eq!(drawer.rows()[0], "Print on A4.");
    drawer.click("note-undo");
    assert_eq!(drawer.focused(), "Note");
    drawer
        .win
        .simulate_click(point(px(6.), px(950.)), gpui::Modifiers::default());
    drawer.settle();
    assert!(drawer.panel_open());

    drawer.kept[0].text = "Print on letter.".into();
    drawer.kept[0].revision = 2;
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.kept[0].text, "Print on letter.");
    assert!(drawer.sees(Role::Button, "Replace it"));
    let warning = "This note changed somewhere else. Yours is not saved yet. It now says:\nDecision · No source\nPrint on letter.";
    assert!(drawer.sees(Role::Alert, warning));

    let view = drawer.view.clone();
    drawer.win.update(|w, cx| {
        view.update(cx, |v, cx| v.action(ThreadAction::CancelMakeProject, w, cx));
    });
    assert!(!drawer.panel_open());
    drawer.notes();
    assert_eq!(drawer.focused(), "Note");
    drawer.click("note-save");
    assert_eq!(
        (drawer.kept[0].text.as_str(), drawer.kept[0].revision),
        ("Print on A5.", 3)
    );

    drawer.keys("enter ctrl-a");
    drawer.types("Print on A6.");
    drawer.kept.remove(0);
    drawer.keys("ctrl-enter");
    drawer.click("note-save");
    assert_eq!(
        (drawer.kept[0].id.as_str(), drawer.kept[0].text.as_str()),
        ("n-new-2", "Print on A6.")
    );
}

#[gpui::test]
fn a_refused_or_lost_change_keeps_the_words_and_the_note(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    drawer.keys("enter ctrl-a");
    drawer.types("Print on A5.");
    let refusal = json!({"reply":"error","code":"storage-error","message":"Could not save the note."});
    drawer.win.simulate_keystrokes("ctrl-enter");
    drawer.frame();
    assert!(drawer.sees(Role::Button, "Saving…"));
    drawer.answer(refusal.clone());
    drawer.frame();
    assert!(drawer.sees(Role::Alert, "Could not save the note."));
    assert!(drawer.sees(Role::Button, "Save changes"));
    drawer.win.simulate_keystrokes("ctrl-enter");
    drawer.commands.try_iter().for_each(drop);
    drawer.disconnect();
    let view = drawer.view.clone();
    let lost = "Lever disconnected before it confirmed the note. Check the notes, then try again.";
    assert!(drawer.sees(Role::Alert, lost));
    let typed = view.read_with(&*drawer.win, |v, cx| v.note_form().draft(cx).text);
    assert_eq!(typed, "Print on A5.");

    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    click_drawer_control(&drawer.view, drawer.win, "note-forget:n-3");
    assert_eq!(drawer.rows().len(), 2);
    drawer.answer(refusal);
    drawer.settle();
    assert_eq!(drawer.rows().len(), 3);
    assert!(drawer.sees(Role::Alert, "Could not save the note."));
    assert!(!drawer.sees(Role::Status, "Note forgotten."));
}

fn open_reply_menu(drawer: &mut Drawer<'_>) {
    let view = drawer.view.clone();
    drawer.win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let reply = ForkPoint {
                turn: 1,
                message: ForkMessage::Reply,
            };
            v.open_message_menu("t-1".into(), reply, point(px(40.), px(200.)), w, cx);
        });
    });
    drawer.frame();
}

fn select_reply(drawer: &mut Drawer<'_>) {
    let segment = drawer.view.read_with(&*drawer.win, |v, _| {
        v.quotes.last_frame.borrow().scope_segments("md-1")[0].clone()
    });
    let at = SelectionPoint {
        segment: segment.segment_ix,
        offset: 0,
    };
    let view = drawer.view.clone();
    drawer.win.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.quotes.selection = Some(ThreadSelection {
                scope: "md-1".into(),
                anchor: at,
                head: SelectionPoint { offset: 10, ..at },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            cx.notify();
        });
    });
    drawer.frame();
}

#[gpui::test]
fn a_reply_and_a_selection_fill_in_the_note_and_its_source(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, Vec::new(), WIDE, Value::Null);
    let source = Some("crowbar-thread://t-1#turn-1-reply");
    open_reply_menu(&mut drawer);
    drawer.keys("down down enter");
    assert_eq!(drawer.focused(), "Note");
    drawer.keys("escape");
    assert!(!drawer.panel_open());

    select_reply(&mut drawer);
    drawer.click("keep-as-note");
    assert_eq!(drawer.focused(), "Note");
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.last_kept().text, &REPLY[..10]);
    assert_eq!(drawer.last_kept().source.as_deref(), source);
    drawer.keys("escape");
    open_reply_menu(&mut drawer);
    drawer.keys("down down enter");
    drawer.keys("ctrl-enter");
    assert_eq!(
        (drawer.last_kept().text.as_str(), drawer.last_kept().source.as_deref()),
        (REPLY, source)
    );
    drawer.click("note-source:n-new-1");
    assert!(!drawer.panel_open());

    let open = json!({"event":"threads","threads":[{"thread":"t-1","title":"Choose a format","turns":1}]});
    deliver(&drawer.view, drawer.win, open);
    select_reply(&mut drawer);
    assert!(control_bounds(&drawer.view, drawer.win, "selection-copy").is_some());
    assert!(control_bounds(&drawer.view, drawer.win, "keep-as-note").is_none());
    open_reply_menu(&mut drawer);
    drawer.keys("down down enter");
    assert!(!drawer.panel_open());

    let side = json!({"thread":"t-0","turn":1,"independent":false,"context":"native"});
    let row = json!({"thread":"t-1","title":"Aside","project":"book","turns":1,"side":side});
    deliver(&drawer.view, drawer.win, json!({"event":"threads","threads":[row]}));
    select_reply(&mut drawer);
    assert!(control_bounds(&drawer.view, drawer.win, "selection-copy").is_some());
    assert!(control_bounds(&drawer.view, drawer.win, "keep-as-note").is_none());
    open_reply_menu(&mut drawer);
    assert!(drawer.sees(Role::MenuItem, "Copy link"));
    assert!(!drawer.sees(Role::MenuItem, "Keep as note…"));
}

impl Drawer<'_> {
    fn put_away(&mut self) {
        let view = self.view.clone();
        self.win.update(|w, cx| {
            view.update(cx, |v, cx| v.action(ThreadAction::CancelMakeProject, w, cx));
        });
        assert!(!self.panel_open());
    }

    fn typed(&self) -> NoteDraft {
        self.view.read_with(&*self.win, |v, cx| v.note_form().draft(cx))
    }

    fn suggested(&self) -> NoteDraft {
        self.view.read_with(&*self.win, |v, cx| {
            v.decision_focus().unwrap().note.as_ref().unwrap().draft(cx)
        })
    }

    fn rewrite_suggestion(&mut self, text: &str) {
        click_drawer_control(&self.view, self.win, "note-ask-text");
        self.win.simulate_keystrokes("ctrl-a");
        self.win.simulate_input(text);
        self.frame();
    }

    fn label(&mut self, starts: &str) -> Option<String> {
        self.frame();
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        let mut labels = tree.nodes.iter().filter_map(|(_, node)| node.label());
        labels.find(|label| label.starts_with(starts)).map(str::to_owned)
    }
}

#[gpui::test]
fn every_note_left_unfinished_waits_for_its_own_project_and_note(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    drawer.click("note-new");
    drawer.types("Bind it in blue.");
    drawer.put_away();
    open_reply_menu(&mut drawer);
    drawer.keys("down down enter");
    drawer.types(" Always.");
    drawer.put_away();
    drawer.notes();
    let second = format!("{REPLY} Always.");
    assert_eq!(drawer.typed().text, second);
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.last_kept().text, second);

    drawer.click("note:n-2");
    drawer.click("note-edit:n-2");
    drawer.keys("ctrl-a");
    drawer.types("Which thick paper?");
    drawer.put_away();
    drawer.notes();
    assert_eq!(drawer.typed().text, "Which thick paper?");
    drawer.keys("escape");
    drawer.click("note-undo");
    drawer.put_away();
    drawer.notes();
    drawer.keys("escape");
    drawer.click("note-resume");
    assert_eq!(drawer.typed().text, "Bind it in blue.");
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.last_kept().text, "Bind it in blue.");
    assert!(control_bounds(&drawer.view, drawer.win, "note-resume").is_none());
}

#[gpui::test]
fn a_note_changed_elsewhere_is_shown_whole(cx: &mut TestAppContext) {
    for at in [WIDE, (360., 480.)] {
        let mut drawer = Drawer::open(cx, three(), at, Value::Null);
        drawer.notes();
        drawer.keys("enter ctrl-a");
        drawer.types("Print on A5.");
        let long: String = (1..=20).map(|n| format!("Line {n}\n")).collect();
        drawer.kept[0].kind = NoteKind::Fact;
        drawer.kept[0].text.clone_from(&long);
        drawer.kept[0].source = Some("crowbar-thread://t-9#turn-1".into());
        drawer.kept[0].source_unavailable = true;
        drawer.kept[0].revision = 2;
        drawer.keys("ctrl-enter");
        let warning = format!(
            "This note changed somewhere else. Yours is not saved yet. It now says:\nFact · Source is no longer available in this project\n{long}"
        );
        assert!(drawer.sees(Role::Alert, &warning));
        let scroll = drawer.view.read_with(&*drawer.win, |v, _| v.note_form().now.clone());
        assert!(scroll.max_offset().y > px(200.));
        for control in ["note-save", "note-text"] {
            let shown = control_bounds(&drawer.view, drawer.win, control).unwrap();
            assert!(
                shown.top() < px(at.1) && shown.right() <= px(at.0),
                "{control} {shown:?}"
            );
        }
    }
}

#[gpui::test]
fn a_forgotten_note_can_come_back_until_it_has(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, three(), WIDE, Value::Null);
    drawer.notes();
    drawer.click("note-forget:n-3");
    assert!(drawer.sees(Role::Status, "Note forgotten."));
    drawer.win.simulate_keystrokes("ctrl-z");
    drawer.commands.try_iter().for_each(drop);
    drawer.disconnect();
    assert!(!drawer.sees(Role::Status, "Note forgotten."));
    drawer.reconnect();
    assert!(drawer.sees(Role::Status, "Note forgotten."));
    drawer.keys("ctrl-z");
    assert_eq!(drawer.texts(), ["Print on A4.", "Which paper?", "The printer is slow."]);
    assert!(!drawer.sees(Role::Status, "Note forgotten."));

    drawer.kept[0].source = Some("crowbar-thread://t-9#turn-1".into());
    drawer.kept[0].from_agent = true;
    drawer.keys("escape");
    drawer.notes();
    drawer.click("note-forget:n-new-2");
    drawer.win.simulate_keystrokes("ctrl-z");
    let gone = "That source is not a message in this project. Choose another or remove it.";
    drawer.answer(json!({"reply":"error","code":"refused","message":gone}));
    drawer.settle();
    assert!(drawer.sees(Role::Alert, gone));
    assert!(!drawer.sees(Role::Status, "Note forgotten."));
    drawer.click("note-resume");
    let mine = drawer.typed();
    assert_eq!(
        (mine.text.as_str(), mine.source.as_deref()),
        ("Print on A4.", Some("crowbar-thread://t-9#turn-1"))
    );
    drawer.keys("escape");
    drawer.click("note-undo");
    drawer.keys("ctrl-enter");
    assert!(drawer.kept[0].from_agent);

    drawer.kept[0].source_unavailable = true;
    drawer.keys("escape");
    drawer.notes();
    drawer.click("note-forget:n-new-2");
    drawer.keys("ctrl-z");
    assert_eq!(
        (drawer.kept[0].source.as_deref(), drawer.kept[0].from_agent),
        (None, true)
    );
    let without = "The note is back without its source, which can’t be used any more.";
    assert!(drawer.sees(Role::Alert, without));
}

fn suggestion(text: &str) -> Value {
    json!({"request":"ask","kind":"keep_note","title":"Keep this note?","state":"waiting",
        "note":{"kind":"fact","text":text,"source":"crowbar-thread://t-1#turn-1"}})
}

fn ended(state: &str, answer: &str) -> Value {
    json!({"event":"request","thread":"t-1","turn":1,"request":"ask","kind":"keep_note",
        "title":"Keep this note?","state":state,"answer":answer})
}

fn answer(drawer: &Drawer<'_>) -> AgentCommand {
    let answers = |command: &AgentCommand| {
        matches!(
            command,
            AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. }
        )
    };
    drawer.commands.try_iter().find(answers).unwrap()
}

#[gpui::test]
fn the_agents_note_is_changed_in_its_card_and_kept_once(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, Vec::new(), WIDE, suggestion("The printer needs A4."));
    drawer
        .win
        .update(|w, cx| assert!(drawer.view.read(cx).input.focus_handle(cx).is_focused(w)));
    drawer.win.simulate_keystrokes("alt-1 enter");
    assert_eq!(drawer.sending(), None);
    drawer.win.simulate_input("Keep this draft");
    click_drawer_control(&drawer.view, drawer.win, "note-ask-kind:decision");
    click_drawer_control(&drawer.view, drawer.win, "note-ask-text");
    assert_eq!(drawer.focused(), "Note");
    drawer.win.simulate_keystrokes("ctrl-a backspace");
    drawer.frame();
    assert!(!drawer.sees(Role::Status, "Waiting for Lever to confirm your answer."));
    drawer.win.simulate_keystrokes("ctrl-enter");
    assert_eq!(drawer.sending(), None);
    drawer.win.simulate_input("Print on A4");
    drawer.win.simulate_keystrokes("enter");
    drawer.win.simulate_input("always.");
    assert_eq!(drawer.sending(), None);
    drawer.commands.try_iter().for_each(drop);
    drawer.win.simulate_keystrokes("ctrl-enter ctrl-enter");
    assert_eq!(drawer.sending().as_deref(), Some("once"));
    let kept = NoteDraft {
        kind: NoteKind::Decision,
        text: "Print on A4\nalways.".into(),
        source: Some("crowbar-thread://t-1#turn-1".into()),
    };
    let sent = AgentCommand::AnswerQuestion {
        thread: "t-1".into(),
        request: "ask".into(),
        responses: kept.fields(),
    };
    assert_eq!(answer(&drawer), sent);
    let refused = json!({"reply":"error","code":"invalid-answer","message":"Choose another source.","request":"ask"});
    deliver(&drawer.view, drawer.win, refused);
    drawer.frame();
    assert_eq!(drawer.sending(), None);
    click_drawer_control(&drawer.view, drawer.win, "note-keep:ask");
    assert_eq!(answer(&drawer), sent);
    deliver(&drawer.view, drawer.win, ended("answered", "once"));
    let mut mine = self::kept("n-1", NoteKind::Decision, "Print on A4\nalways.", 40);
    mine.source = Some("crowbar-thread://t-1#turn-1".into());
    let saved = json!({"reply":"note-kept","project":"book","note":mine,"request":"ask"});
    deliver(&drawer.view, drawer.win, saved);
    drawer.frame();
    assert!(drawer.sees(Role::Group, "Keep this note? · Kept"));
    let draft = drawer.view.read_with(&*drawer.win, |v, cx| v.input.read(cx).text());
    assert_eq!(draft, "Keep this draft");
}

#[gpui::test]
fn a_note_a_child_suggests_is_reached_and_kept_from_its_parent(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, Vec::new(), WIDE, Value::Null);
    let link = json!({"thread":"t-2","turn":1,"request":"ask"});
    let threads = json!({"event":"threads","threads":[
        {"thread":"t-1","title":"Choose a format","project":"book","turns":1},
        {"thread":"t-2","title":"Fix the count","project":"book","turns":1,"working":true,"waiting":true,
         "pending":[{"link":link,"title":"Keep this note?"}],
         "parent":{"thread":"t-1","turn":1,"group":"group-a","task":"task-a","access":"parent"}}]});
    deliver(&drawer.view, drawer.win, threads);
    drawer.frame();
    assert!(drawer.sees(Role::Button, "Waiting for you · Fix the count"));
    click_drawer_control(&drawer.view, drawer.win, "review-waiting:task-a");
    let opened = json!({"reply":"resumed","thread":"t-2","working":true,"project":"book",
        "parent":{"thread":"t-1","turn":1,"group":"group-a","task":"task-a","access":"parent"},
        "turns":[{"turn":1,"state":"working","message":"Fix the count.","answer":"","requests":[suggestion("Print on A4.")]}]});
    deliver(&drawer.view, drawer.win, opened);
    drawer.frame();
    drawer.rewrite_suggestion("Print on A5.");
    drawer.commands.try_iter().for_each(drop);
    drawer.win.simulate_keystrokes("ctrl-enter");
    let sent = answer(&drawer);
    let AgentCommand::AnswerQuestion { thread, responses, .. } = &sent else {
        panic!("{sent:?}");
    };
    assert_eq!((thread.as_str(), responses["text"].as_str()), ("t-2", "Print on A5."));
}

#[gpui::test]
fn a_kind_picked_for_the_persons_note_leaves_the_agents_alone(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, Vec::new(), WIDE, suggestion("The printer needs A4."));
    drawer.notes();
    drawer.click("note-new");
    drawer.click("note-kind:question");
    assert_eq!(drawer.typed().kind, NoteKind::Question);
    assert_eq!(drawer.suggested().kind, NoteKind::Fact);
    drawer.click("note-text");
    drawer.types("Which paper?");
    drawer.keys("ctrl-enter");
    assert_eq!(drawer.last_kept().kind, NoteKind::Question);
    drawer.keys("escape");
    click_drawer_control(&drawer.view, drawer.win, "note-ask-kind:decision");
    drawer.frame();
    assert_eq!(drawer.suggested().kind, NoteKind::Decision);
}

#[gpui::test]
fn words_typed_into_the_agents_note_outlast_the_card(cx: &mut TestAppContext) {
    for (state, how, receipt) in [
        ("withdrawn", "timed_out", "Timed out. Your version is in Notes."),
        ("answered", "no", "Not kept. Your version is in Notes."),
        ("answered", "once", "Kept. Your version is in Notes."),
    ] {
        let mut drawer = Drawer::open(cx, Vec::new(), WIDE, suggestion("The printer needs A4."));
        drawer.rewrite_suggestion("Print on A5.");
        click_drawer_control(&drawer.view, drawer.win, "note-ask-kind:decision");
        let view = drawer.view.clone();
        for open in [true, false] {
            drawer.win.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.picker_open = open;
                    cx.notify();
                });
            });
            drawer.frame();
            let shown = view.read_with(&*drawer.win, |v, _| v.decision_focus().is_some());
            assert_eq!(shown, !open);
        }
        let mine = NoteDraft {
            kind: NoteKind::Decision,
            text: "Print on A5.".into(),
            source: Some("crowbar-thread://t-1#turn-1".into()),
        };
        assert_eq!(drawer.suggested(), mine);
        drawer.notes();
        assert!(!drawer.view.read_with(&*drawer.win, AgentSurface::editing_note));
        drawer.put_away();
        deliver(&drawer.view, drawer.win, ended(state, how));
        let receipt = format!("Keep this note? · {receipt}");
        assert_eq!(drawer.label("Keep this note?"), Some(receipt));
        drawer.notes();
        assert_eq!(drawer.typed(), mine);
    }

    let mut drawer = Drawer::open(cx, Vec::new(), WIDE, suggestion("The printer needs A4."));
    drawer.rewrite_suggestion("Print on A5.");
    click_drawer_control(&drawer.view, drawer.win, "note-refuse:ask");
    deliver(&drawer.view, drawer.win, ended("answered", "no"));
    assert_eq!(
        drawer.label("Keep this note?").as_deref(),
        Some("Keep this note? · Not kept")
    );
    drawer.notes();
    assert!(!drawer.view.read_with(&*drawer.win, AgentSurface::editing_note));
    drawer.click("note-undo");
    assert_eq!(drawer.typed().text, "Print on A5.");
}

#[gpui::test]
fn a_suggestion_nobody_read_is_kept_from_notes_only_once_all_of_it_has_been_in_view(cx: &mut TestAppContext) {
    let lines: String = (1..=60).map(|n| format!("Line {n}\n")).collect();
    for (state, how) in [("withdrawn", "timed_out"), ("answered", "no")] {
        for keyboard in [true, false] {
            let mut drawer = Drawer::open(cx, Vec::new(), (360., 480.), suggestion(&lines));
            click_drawer_control(&drawer.view, drawer.win, "note-ask-kind:decision");
            if how == "no" {
                click_drawer_control(&drawer.view, drawer.win, "note-refuse:ask");
            }
            deliver(&drawer.view, drawer.win, ended(state, how));
            drawer.notes();
            if how == "no" {
                drawer.click("note-undo");
            }
            let view = |drawer: &Drawer<'_>| {
                drawer.view.read_with(&*drawer.win, |v, _| {
                    let scroll = &v.note_form().scroll;
                    let height = scroll.bounds().size.height;
                    (
                        -scroll.offset().y,
                        height - scroll.offset().y,
                        height + scroll.max_offset().y,
                    )
                })
            };
            let mut read = px(0.);
            for presses in 0.. {
                assert!(presses < 60);
                drawer.frame();
                drawer.frame();
                let (top, bottom, end) = view(&drawer);
                assert!(top <= read, "a part was passed over");
                read = read.max(bottom);
                click_drawer_control(&drawer.view, drawer.win, "note-save");
                drawer.settle();
                if !drawer.kept.is_empty() {
                    assert!(presses > 3 && read + px(1.) >= end);
                    break;
                }
                if keyboard {
                    drawer.keys("ctrl-enter");
                } else {
                    drawer.click("note-more");
                }
            }
            let kept = &drawer.kept[0];
            assert_eq!(
                (kept.kind, kept.text.as_str(), kept.from_agent),
                (NoteKind::Decision, lines.trim_end(), true)
            );
        }
    }
}

#[gpui::test]
fn a_long_note_opens_at_its_first_line_and_follows_the_caret(cx: &mut TestAppContext) {
    let long: String = (1..=60).map(|n| format!("Line {n}\n")).collect();
    let mut note = three().remove(0);
    note.text = long.trim_end().into();
    let mut drawer = Drawer::open(cx, vec![note], (360., 480.), Value::Null);
    drawer.notes();
    drawer.keys("enter");
    let scrolled = |drawer: &Drawer<'_>| {
        drawer.view.read_with(&*drawer.win, |v, _| {
            let scroll = &v.note_form().scroll;
            (-scroll.offset().y, scroll.max_offset().y)
        })
    };
    assert_eq!(scrolled(&drawer).0, px(0.));
    drawer.types("!");
    drawer.frame();
    let (typing, most) = scrolled(&drawer);
    assert!(typing > px(600.) && typing <= most, "{typing:?} of {most:?}");
    drawer.keys("ctrl-a left");
    drawer.frame();
    assert!(scrolled(&drawer).0 < px(120.));
    drawer.keys("tab");
    drawer.frame();
    let shown = control_bounds(&drawer.view, drawer.win, "note-source").unwrap();
    let save = control_bounds(&drawer.view, drawer.win, "note-save").unwrap();
    assert!(shown.bottom() <= save.top(), "{shown:?} {save:?}");
}

#[gpui::test]
fn a_suggestion_is_kept_only_once_all_of_it_has_been_in_view(cx: &mut TestAppContext) {
    let link = format!("https://example.org/{}", "a".repeat(280));
    let lines: String = (1..=60).map(|n| format!("Line {n}\n")).collect();
    let words = "The printer needs A4 and a dry room. ".repeat(110);
    let mut waited = 0;
    for text in ["Short", lines.as_str(), words.as_str()] {
        for source in ["crowbar-thread://t-1#turn-1", link.as_str()] {
            for at in [(320., 320.), (360., 400.), (360., 640.), WIDE] {
                let mut request = suggestion(text);
                request["note"]["source"] = json!(source);
                let mut drawer = Drawer::open(cx, Vec::new(), at, request);
                for control in ["note-keep:ask", "note-refuse:ask"] {
                    let button = control_bounds(&drawer.view, drawer.win, control).unwrap();
                    assert!(
                        button.top() >= px(0.) && button.bottom() <= px(at.1) && button.right() <= px(at.0),
                        "{control} {button:?} at {at:?}"
                    );
                }
                let view = |drawer: &Drawer<'_>| {
                    drawer.view.read_with(&*drawer.win, |v, _| {
                        let scroll = &v.decision_focus().unwrap().note.as_ref().unwrap().scroll;
                        let top = -scroll.offset().y;
                        let height = scroll.bounds().size.height;
                        (top, top + height, height + scroll.max_offset().y)
                    })
                };
                let mut read = px(0.);
                for presses in 0.. {
                    assert!(presses < 400, "{at:?}");
                    drawer.frame();
                    let (top, bottom, end) = view(&drawer);
                    assert!(top <= read, "a part was passed over at {at:?}");
                    read = read.max(bottom);
                    let unread = read + px(1.) < end;
                    if unread {
                        waited += 1;
                        click_drawer_control(&drawer.view, drawer.win, "note-keep:ask");
                        assert_eq!(drawer.sending(), None, "{at:?}");
                    }
                    if presses == 0 {
                        click_drawer_control(&drawer.view, drawer.win, "note-ask-kind:decision");
                    }
                    drawer.win.simulate_keystrokes("ctrl-enter");
                    if drawer.sending().is_some() {
                        assert!(!unread, "{at:?}");
                        break;
                    }
                    assert!(unread || presses == 0, "{at:?}");
                }
            }
        }
    }
    assert!(waited > 50);

    let drawer = Drawer::open(cx, Vec::new(), (360., 400.), suggestion(&lines));
    let form = |drawer: &Drawer<'_>| {
        drawer.view.read_with(&*drawer.win, |v, _| {
            let form = v.decision_focus().unwrap().note.as_ref().unwrap();
            (form.scroll.clone(), form.seen.get().all())
        })
    };
    let mut drawer = drawer;
    form(&drawer).0.scroll_to_bottom();
    drawer.view.update(drawer.win, |_, cx| cx.notify());
    drawer.frame();
    drawer.frame();
    assert!(!form(&drawer).1, "a jump to the end passed over the middle");
    let mut presses = 0;
    while !form(&drawer).1 {
        click_drawer_control(&drawer.view, drawer.win, "note-ask-more");
        drawer.frame();
        drawer.frame();
        presses += 1;
        assert!(presses < 60);
    }
    assert!(control_bounds(&drawer.view, drawer.win, "note-ask-more").is_none());
    drawer.win.simulate_resize(size(px(360.), px(420.)));
    drawer.frame();
    assert!(!form(&drawer).1);
    while !form(&drawer).1 {
        drawer.win.simulate_keystrokes("ctrl-enter");
        assert_eq!(drawer.sending(), None);
        drawer.frame();
        drawer.frame();
    }
    drawer.win.simulate_keystrokes("ctrl-enter");
    assert_eq!(drawer.sending().as_deref(), Some("once"));
    for field in ["note-ask-source", "note-ask-text"] {
        let mut drawer = Drawer::open(cx, Vec::new(), WIDE, suggestion("Short"));
        click_drawer_control(&drawer.view, drawer.win, field);
        drawer.win.simulate_keystrokes("escape");
        drawer.frame();
        assert_eq!(drawer.sending().as_deref(), Some("no"), "{field}");
    }
}
