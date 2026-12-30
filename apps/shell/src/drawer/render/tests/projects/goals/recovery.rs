mod capacity;
mod interrupted;
mod paired;
mod status;

use super::*;
use crate::agent::controller::{GoalTarget, GoalWords};
use crowbar_protocol::lever::{ChangeGoal, MAX_GOAL_BYTES};
use std::sync::mpsc::Receiver;
use std::time::Duration;

fn save(effects: Vec<AgentEffect>) -> Box<ChangeGoal> {
    let mut commands = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(change)) => Some(change),
        _ => None,
    });
    let change = commands.next().expect("one save");
    assert!(commands.next().is_none());
    change
}

fn loaded() -> AgentController {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    agent
}

fn check_became_idle(event: AgentEvent) {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let mut busy = page(&query, 1);
    busy["idle"] = json!(false);
    agent.handle_event(parse_agent_event(&busy).unwrap());
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    assert!(act(&mut agent, GoalAction::Finish(target.clone())).is_empty());
    let update = read(agent.handle_event(event));
    agent.handle_event(parse_agent_event(&page(&update, 1)).unwrap());
    assert!(agent.project().goals().unwrap().idle);
    let sent = save(act(&mut agent, GoalAction::Finish(target)));
    assert!(matches!(
        sent.change,
        GoalChange::Finish {
            expected_revision: 1,
            ..
        }
    ));
}

#[test]
fn activity_alone_can_release_finish_after_background_work_ends() {
    check_became_idle(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
}

#[test]
fn an_ended_wait_alone_can_release_finish() {
    let event = json!({"event":"wait","state":"ended","why":"came","wait":{
        "wait":"w-1","thread":"t-1","on":"time","what":"Every day","repeat":true,"next":100,"set":1,"turns":2}});
    check_became_idle(parse_agent_event(&event).unwrap());
}

#[test]
fn a_save_during_a_refresh_uses_the_displayed_revision_and_ignores_the_late_read() {
    let mut agent = loaded();
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    act(&mut agent, GoalAction::Edit(target));
    let refresh = read(act(&mut agent, GoalAction::Reload));
    let words = GoalWords {
        text: "Compare labels".into(),
        ..Default::default()
    };
    let request = save(act(&mut agent, GoalAction::Save(words)));
    assert!(
        matches!(&request.change, GoalChange::Edit {goal,expected_revision:1,text,..}
        if goal == "g-map" && text == "Compare labels")
    );
    let mut stale = page(&refresh, 1);
    stale["goals"] = json!([]);
    agent.handle_event(parse_agent_event(&stale).unwrap());
    assert!(agent.project().goals().unwrap().saving());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
}

#[test]
fn an_unconfirmed_save_survives_close_and_only_its_exact_owner_can_retry_it() {
    let mut agent = loaded();
    act(&mut agent, GoalAction::Add(2));
    let words = GoalWords {
        text: "Check the grid".into(),
        done_when: "Every square".into(),
        stop_when: "Before printing".into(),
    };
    let original = save(act(&mut agent, GoalAction::Save(words)));
    agent.handle_event(AgentEvent::Disconnected);
    agent.handle_intent(AgentIntent::DrawerClosed);
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
        unreachable!()
    };
    *preserved_thread = Some("t-1".into());
    agent.handle_event(connected);
    agent.handle_intent(AgentIntent::DrawerOpened);
    let old = read(act(&mut agent, GoalAction::Open));
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    let fresh = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&old, 1)).unwrap());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    let mut wrong = page(&fresh, 1);
    wrong["project"] = json!("two");
    agent.handle_event(parse_agent_event(&wrong).unwrap());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    let confirmed = read(act(&mut agent, GoalAction::Reload));
    agent.handle_event(parse_agent_event(&page(&confirmed, 1)).unwrap());
    assert!(agent.project().goals().unwrap().retry);
    assert_eq!(save(act(&mut agent, GoalAction::Retry)), original);
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    let saved = json!({"reply":"goal-changed","version":1,"key":original.key,"project":"one","thread":"t-1",
        "replayed":true,"goal":{"goal":"g-grid","turn":2,"source":ORIGINAL,"text":"Check the grid",
        "revision":1,"actor":"drawer","change":"add","state":"open","changed":3}});
    agent.handle_event(parse_agent_event(&saved).unwrap());
    let reopened = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&reopened, 1)).unwrap());
    let panel = agent.project().goals().unwrap();
    assert!(!panel.editing() && !panel.retry && !panel.saving());
}

#[test]
fn missing_older_source_cannot_be_inferred_from_a_newer_turn() {
    let mut agent = conversation();
    let query = read(act(
        &mut agent,
        GoalAction::Record {
            thread: "t-1".into(),
            turn: 1,
        },
    ));
    let mut lost = page(&query, 1);
    lost.as_object_mut().unwrap().remove("source");
    agent.handle_event(parse_agent_event(&lost).unwrap());
    let panel = agent.project().goals().unwrap();
    assert!(panel.edit.is_none());
    assert!(panel.ready && panel.latest.as_ref().unwrap().turn == 2);
    assert!(
        act(
            &mut agent,
            GoalAction::Save(GoalWords {
                text: "Orphan".into(),
                ..Default::default()
            })
        )
        .is_empty()
    );
}

#[test]
fn starting_from_a_confirmed_list_never_reuses_words_from_another_source_at_the_same_number() {
    let target = GoalTarget {
        id: "g-map".into(),
        revision: 1,
    };
    for action in [GoalAction::Add(2), GoalAction::Edit(target)] {
        let mut agent = loaded();
        act(&mut agent, action.clone());
        let words = GoalWords {
            text: "Keep with the original".into(),
            ..Default::default()
        };
        act(&mut agent, GoalAction::Typed(words.clone(), Default::default()));
        let query = read(act(&mut agent, GoalAction::Back));
        let mut replaced = page(&query, 1);
        replaced["latest"]["message"] = json!("Check the index");
        replaced["goals"][0]["source"] = json!("Check the index");
        agent.handle_event(parse_agent_event(&replaced).unwrap());
        act(&mut agent, action);
        let edit = agent.project().goals().unwrap().edit.as_ref().unwrap();
        assert_eq!(edit.source.message, "Check the index");
        assert_ne!(edit.words, words);
    }
}

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
    commands: Receiver<AgentCommand>,
}

impl<'a> Drawer<'a> {
    fn open(cx: &'a mut TestAppContext) -> Self {
        bind(cx);
        Self::configured(cx, |_| {})
    }

    fn configured(cx: &'a mut TestAppContext, configure: impl FnOnce(&mut crate::model::Model)) -> Self {
        let model = drawer_test_model(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |model, _| {
            model.agent = conversation();
            model.agent_tx = Some(tx);
            configure(model);
        });
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Conversation draft");
        win.run_until_parked();
        commands.try_iter().for_each(drop);
        let mut d = Self { view, win, commands };
        d.keys("ctrl-shift-g");
        d.receive(1);
        d
    }

    fn keys(&mut self, keys: &str) {
        self.win.simulate_keystrokes(keys);
        self.win.run_until_parked();
    }

    fn click(&mut self, id: &str) {
        click_drawer_control(&self.view, self.win, id);
    }

    fn intent(&mut self, intent: AgentIntent) {
        self.win
            .update(|w, cx| self.view.update(cx, |v, cx| v.dispatch_intent(intent, w, cx)));
        self.win.run_until_parked();
    }

    fn receive(&mut self, revision: u64) {
        let query = self
            .commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ProjectGoals(query) => Some(query),
                AgentCommand::ChangeGoal(_) => panic!("unexpected save"),
                _ => None,
            })
            .expect("read goals");
        deliver(&self.view, self.win, page(&query, revision));
        self.no_save();
    }

    fn no_save(&self) {
        assert!(
            !self
                .commands
                .try_iter()
                .any(|command| matches!(command, AgentCommand::ChangeGoal(_)))
        );
    }

    fn change(&self) -> GoalChange {
        let mut changes = self.commands.try_iter().filter_map(|command| match command {
            AgentCommand::ChangeGoal(request) => Some(request.change),
            _ => None,
        });
        let change = changes.next().expect("one save");
        assert!(changes.next().is_none());
        change
    }

    fn words(&self) -> GoalWords {
        self.view.read_with(self.win, |v, cx| v.goal_form().words(cx))
    }

    fn type_draft(&mut self) -> GoalWords {
        self.keys("ctrl-a");
        self.win.simulate_input("Compare maps");
        self.keys("tab");
        self.win.simulate_input("Every label");
        self.keys("tab");
        self.win.simulate_input("Before printing");
        self.win.run_until_parked();
        let words = self.words();
        assert_eq!(words.stop_when, "Before printing");
        words
    }

    fn paste(&mut self, index: usize, text: Option<String>) {
        let field = self
            .view
            .read_with(self.win, |v, _| v.goal_form().fields[index].clone());
        field.update(self.win, |field, cx| {
            let delay = cx.background_executor().timer(Duration::from_secs(2));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                text
            });
            field.receive_comment_paste(read, cx);
        });
        self.win.run_until_parked();
    }

    fn complete(&mut self) {
        self.win.executor().advance_clock(Duration::from_secs(3));
        self.win.run_until_parked();
    }
}

#[gpui::test]
fn closing_and_summoning_the_drawer_keeps_all_three_fields_private_until_the_confirmed_read(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n");
    let draft = d.type_draft();
    d.intent(AgentIntent::DrawerClosed);
    d.intent(AgentIntent::DrawerOpened);
    d.keys("ctrl-shift-g");
    assert!(!has(d.win, Role::MultilineTextInput, "Goal"));
    assert_eq!(d.words(), GoalWords::default());
    d.receive(1);
    assert_eq!(d.words(), draft);
    focus_is(d.win, "Goal");
    d.click("project-close");
    d.keys("ctrl-shift-g");
    assert_eq!(d.words(), GoalWords::default());
    d.receive(1);
    assert_eq!(d.words(), draft);
    assert_eq!(
        d.view
            .read_with(d.win, |v, cx| v.model.read(cx).agent.current_draft().to_owned()),
        "Conversation draft"
    );
}

#[gpui::test]
fn escape_preserves_the_edit_but_cancel_discards_only_that_draft(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("enter");
    let edit = d.type_draft();
    d.keys("escape");
    d.receive(1);
    d.keys("n ctrl-a");
    d.win.simulate_input("New from this turn");
    d.keys("escape");
    d.receive(1);
    d.keys("enter");
    assert_eq!(d.words(), edit);
    assert!(has(d.win, Role::Button, "Cancel draft"));
    d.click("goal-cancel");
    d.receive(1);
    d.keys("enter");
    assert_eq!(d.words().text, "Check the map");
    d.keys("escape");
    d.receive(1);
    d.keys("n");
    assert_eq!(d.words().text, "New from this turn");
}

#[gpui::test]
fn a_correction_after_close_stays_on_its_own_revision_and_does_not_replace_a_new_edit(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("down enter");
    let draft = d.type_draft();
    d.click("project-close");
    d.keys("ctrl-shift-g");
    d.receive(2);
    assert_eq!(d.words(), draft);
    d.keys("ctrl-enter");
    d.no_save();
    d.keys("escape");
    d.receive(2);
    d.keys("enter");
    assert_eq!(d.words().text, "Use the south key");
    d.keys("ctrl-a");
    d.win.simulate_input("Use both keys");
    d.keys("escape");
    d.receive(2);
    assert!(has(d.win, Role::Button, "Resume draft"));
    d.keys("d");
    d.receive(2);
    assert_eq!(d.words(), draft);
    d.keys("ctrl-enter");
    d.no_save();
}

#[gpui::test]
fn keyboard_save_waits_for_the_replacement_even_after_focus_leaves_the_field(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("enter ctrl-a");
    d.paste(0, Some("Check the legend".into()));
    d.keys("tab ctrl-enter");
    d.no_save();
    assert!(has(d.win, Role::Status, "Pasting text…"));
    d.complete();
    d.keys("ctrl-enter");
    assert!(matches!(d.change(), GoalChange::Edit { text, .. } if text == "Check the legend"));
}

#[gpui::test]
fn a_delayed_paste_cannot_follow_the_field_into_another_goal(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("enter tab");
    d.paste(1, Some("Only for the first goal".into()));
    d.keys("escape");
    d.receive(1);
    d.keys("down enter tab");
    d.complete();
    assert_eq!(d.words().text, "Prepare a key");
    assert_eq!(d.words().done_when, "");
    assert!(!has(d.win, Role::Status, "Pasting text…"));
    d.no_save();
}

#[gpui::test]
fn clicking_save_waits_for_both_conditions_and_shows_a_failed_paste(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n");
    d.paste(1, Some("Checked".into()));
    d.paste(2, None);
    d.click("goal-save");
    d.no_save();
    d.complete();
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Stop when”. Try again or edit that field."
    ));
    assert_eq!(d.words().done_when, "Checked");
    d.keys("ctrl-enter");
    d.no_save();
    d.paste(2, Some("Before printing".into()));
    d.complete();
    d.click("goal-save");
    assert!(
        matches!(d.change(), GoalChange::Add {done_when:Some(done),stop_when:Some(stop),..}
        if done == "Checked" && stop == "Before printing")
    );
}

#[gpui::test]
fn a_paste_that_exceeds_the_utf8_limit_keeps_the_whole_existing_condition(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n tab tab");
    d.win.simulate_input("Keep this limit");
    d.keys("ctrl-a");
    d.paste(2, Some("é".repeat(MAX_GOAL_BYTES / 2 + 1)));
    d.complete();
    assert_eq!(d.words().stop_when.len(), "Keep this limit".len());
    assert_eq!(d.words().stop_when, "Keep this limit");
    assert!(has(
        d.win,
        Role::Alert,
        "“Stop when” would exceed 4 KB. Paste less or edit that field."
    ));
    d.keys("ctrl-enter");
    d.no_save();
    d.paste(2, Some("é".repeat(MAX_GOAL_BYTES / 2)));
    d.complete();
    assert_eq!(d.words().stop_when.len(), MAX_GOAL_BYTES);
}

#[gpui::test]
fn goal_fields_show_the_editing_menu_and_let_it_handle_escape_and_cut(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n ctrl-a shift-f10");
    assert!(has(d.win, Role::Menu, "Text editing"));
    assert!(has(d.win, Role::MenuItem, "Cut"));
    d.keys("escape");
    assert!(!has(d.win, Role::Menu, "Text editing"));
    focus_is(d.win, "Goal");
    d.keys("shift-f10 enter");
    assert_eq!(d.words().text, "");
    d.keys("tab");
    d.win.simulate_input("Optional");
    d.keys("ctrl-a shift-f10");
    assert!(has(d.win, Role::MenuItem, "Copy"));
    d.keys("escape");
    focus_is(d.win, "Done when");
    d.no_save();
}

#[gpui::test]
fn the_source_label_describes_the_turn_opening_message_even_after_a_steer(cx: &mut TestAppContext) {
    let d = Drawer::open(cx);
    assert!(has(
        d.win,
        Role::Label,
        &format!("Latest turn you started · 2\n{ORIGINAL}")
    ));
}

#[test]
fn switching_projects_keeps_each_draft_with_its_source_and_retires_only_the_detached_owner() {
    let mut agent = conversation();
    let listing = |bound| {
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","project":"one","conversation":bound,"title":"Map","cwd":"/work/Books","turns":2},
            {"thread":"t-3","project":"two","conversation":true,"title":"Map","cwd":"/other/Books","turns":2}
        ]}))
        .unwrap()
    };
    agent.handle_event(listing(true));
    let visit = |agent: &mut AgentController, project: &str, thread: &str| {
        agent.handle_intent(AgentIntent::Action(ThreadAction::Open(thread.into())));
        let cwd = if project == "one" {
            "/work/Books"
        } else {
            "/other/Books"
        };
        agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":thread,"cwd":cwd,
            "project":project,"turns":[
                {"turn":1,"state":"done","message":"Read the map","answer":"Read."},
                {"turn":2,"state":"done","message":ORIGINAL,"answer":"Ready."}
            ]}))
            .unwrap(),
        );
        let query = read(act(agent, GoalAction::Open));
        assert_eq!((query.project.as_str(), query.thread.as_str()), (project, thread));
        assert!(!agent.project().goals().unwrap().editing());
        let mut result = page(
            &ProjectGoals {
                project: "one".into(),
                thread: "t-1".into(),
                ..query
            },
            1,
        );
        result["project"] = json!(project);
        result["thread"] = json!(thread);
        agent.handle_event(parse_agent_event(&result).unwrap());
        agent
            .project()
            .goals()
            .unwrap()
            .edit
            .as_ref()
            .map(|edit| edit.words.clone())
    };
    let draft = |text: &str| GoalWords {
        done_when: text.into(),
        ..Default::default()
    };
    let record = GoalAction::Record {
        thread: "t-1".into(),
        turn: 1,
    };
    let query = read(act(&mut agent, record.clone()));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    act(&mut agent, GoalAction::Save(draft("First project")));
    assert_eq!(visit(&mut agent, "two", "t-3"), None);
    act(&mut agent, GoalAction::Add(2));
    act(&mut agent, GoalAction::Save(draft("Second project")));
    assert_eq!(visit(&mut agent, "one", "t-1"), Some(draft("First project")));
    assert_eq!(agent.project().goals().unwrap().edit.as_ref().unwrap().source.turn, 1);
    agent.handle_event(listing(false));
    assert!(agent.project().goals().is_none());
    agent.handle_event(listing(true));
    assert_eq!(visit(&mut agent, "two", "t-3"), Some(draft("Second project")));
    assert_eq!(visit(&mut agent, "one", "t-1"), None);
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    let query = read(act(&mut agent, record));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert_eq!(
        agent.project().goals().unwrap().edit.as_ref().unwrap().words.text,
        "Read the map"
    );
}

#[gpui::test]
fn a_synchronous_clipboard_paste_must_also_fit_as_a_whole(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n ctrl-a");
    d.win
        .update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("a".repeat(MAX_GOAL_BYTES + 1))));
    d.keys("ctrl-v");
    assert_eq!(d.words().text.len(), ORIGINAL.len());
    assert_eq!(d.words().text, ORIGINAL);
    assert!(has(
        d.win,
        Role::Alert,
        "“Goal” would exceed 4 KB. Paste less or edit that field."
    ));
    d.keys("ctrl-enter");
    d.no_save();
}
