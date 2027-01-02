// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::AgentIntent;
use crate::agent::types::AgentCommand;
use crate::agent::wire::parse_agent_event;
use crate::model::Model;
use crowbar_protocol::lever::{CONTINUE_MESSAGE, RESULT_WAITS, SendRetry};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::sync::mpsc::Receiver;

const RAN: &str = "This turn ran “make install”. Retry may repeat that work.";

pub(super) struct Drawer<'a> {
    model: Entity<Model>,
    view: Entity<super::super::AgentSurface>,
    pub(super) win: &'a mut VisualTestContext,
    pub(super) commands: Receiver<AgentCommand>,
}

impl<'a> Drawer<'a> {
    pub(super) fn open(cx: &'a mut TestAppContext, width: f32) -> Self {
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let model = child_drawer(cx);
        Self::with_model(cx, width, model)
    }

    pub(super) fn with_model(cx: &'a mut TestAppContext, width: f32, model: Entity<Model>) -> Self {
        let (tx, commands) = crate::agent::CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let surface = model.clone();
        let (view, win) = cx.add_window_view(|_, cx| {
            super::super::AgentSurface::new(surface, "Virtual-1".into(), 0., width, false, cx)
        });
        win.simulate_resize(size(px(width), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        Self {
            model,
            view,
            win,
            commands,
        }
    }

    pub(super) fn hear(&mut self, event: &Value) {
        self.happens(parse_agent_event(event).unwrap());
    }

    pub(super) fn happens(&mut self, event: crate::agent::AgentEvent) {
        self.model.update(self.win, |m, _| {
            let _ = m.agent.handle_event(event);
        });
        self.win.update(|w, _| w.refresh());
        self.win.run_until_parked();
    }

    pub(super) fn open_child(&mut self) {
        self.model.update(self.win, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::Open("child".into())));
        });
    }

    fn turn(&mut self, turn: &Value) {
        self.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[turn]}));
    }

    pub(super) fn labels(&mut self) -> Vec<String> {
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect()
    }

    pub(super) fn shows(&mut self, label: &str) -> bool {
        self.labels().iter().any(|shown| shown == label)
    }

    fn offers(&mut self, name: &str) -> bool {
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some(name))
    }

    pub(super) fn opens(&mut self, thread: &str) -> bool {
        self.commands
            .try_iter()
            .any(|command| matches!(command, AgentCommand::Select { thread: Some(id) } if id == thread))
    }

    pub(super) fn click(&mut self, control: &str) {
        click_drawer_control(&self.view, self.win, control);
    }

    pub(super) fn type_draft(&mut self, text: &str) {
        let input = self.view.read_with(self.win, |v, _| v.input.clone());
        input.update(self.win, |input, cx| input.set_text(text, cx));
        self.win.run_until_parked();
    }

    pub(super) fn draft(&mut self) -> String {
        self.model
            .read_with(self.win, |m, _| m.agent.current_draft().to_owned())
    }

    pub(super) fn composer_focused(&mut self) -> bool {
        let view = self.view.clone();
        self.win
            .update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w))
    }

    fn retries(&self) -> Vec<(String, SendRetry)> {
        let sent = self.commands.try_iter().filter_map(|command| match command {
            AgentCommand::Retry { thread, retry, .. } => Some((thread, retry)),
            AgentCommand::Send { text, .. } => panic!("sent {text}"),
            _ => None,
        });
        sent.collect()
    }
}

fn failed(turn: u64, failure: Value, retry: Value) -> Value {
    json!({"turn":turn,"message":"Install it","state":"failed","error":"ECONNREFUSED 10.0.0.1","failure":failure,"retry":retry})
}

fn cause(cause: &str) -> Value {
    json!({"cause":cause,"instance":"work","harness":"Codex"})
}

#[gpui::test]
fn an_unanswered_message_says_why_and_retry_sends_it_once_leaving_the_draft_alone(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.turn(&failed(1, cause("unreachable"), json!({})));
    let says = "Not answered. Codex could not reach its Model. Check your connection.";
    assert!(drawer.shows(says), "{:?}", drawer.labels());
    drawer.type_draft("Something else");
    drawer.click("retry:1");
    let retry = SendRetry {
        turn: 1,
        repeat: false,
        ..Default::default()
    };
    assert_eq!(drawer.retries(), [("parent".to_owned(), retry)]);
    assert_eq!(drawer.draft(), "Something else");
    assert!(!drawer.offers("Retry"), "a second press has nothing to press");
    assert!(drawer.composer_focused());
    drawer.hear(&json!({"reply":"sent","thread":"parent","turn":2}));
    drawer.hear(&json!({"event":"message","thread":"parent","turn":2,"text":"Install it"}));
    assert_eq!(drawer.draft(), "Something else");
    assert!(drawer.shows(says), "the failed turn stays");
    assert!(!drawer.offers("Retry"));
}

#[gpui::test]
fn retry_works_from_the_keyboard_and_a_held_key_sends_once(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    drawer.turn(&failed(1, cause("usage-limit"), json!({})));
    focus_button(drawer.win, "Retry");
    press_and_hold(drawer.win, "enter");
    assert_eq!(drawer.retries().len(), 1);
}

#[gpui::test]
fn work_that_ran_is_named_and_a_second_press_never_repeats_it(cx: &mut TestAppContext) {
    for width in [320., 440., 900.] {
        let mut drawer = Drawer::open(cx, width);
        drawer.turn(&failed(1, cause("unreachable"), json!({"ask":RAN})));
        assert!(!drawer.shows(RAN));
        focus_button(drawer.win, "Retry");
        press_and_hold(drawer.win, "enter");
        press_and_hold(drawer.win, "enter");
        assert!(drawer.shows(RAN), "{:?}", drawer.labels());
        assert!(drawer.retries().is_empty());
        drawer.win.simulate_keystrokes("escape");
        drawer.win.run_until_parked();
        assert!(!drawer.shows(RAN), "Escape takes the question back");
        assert!(drawer.offers("Retry"));
        assert!(drawer.composer_focused());
        drawer.click("retry:1");
        drawer.click("cancel-retry");
        assert!(!drawer.shows(RAN));
        drawer.click("retry:1");
        focus_button(drawer.win, "Retry anyway");
        press_and_hold(drawer.win, "enter");
        let retry = SendRetry {
            turn: 1,
            repeat: true,
            ..Default::default()
        };
        assert_eq!(drawer.retries(), [("parent".to_owned(), retry)]);
    }
}

#[gpui::test]
fn continuing_instead_writes_an_editable_message_and_never_takes_the_place_of_a_draft(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    drawer.turn(&failed(1, cause("unreachable"), json!({"ask":RAN})));
    drawer.click("retry:1");
    drawer.type_draft("Mine");
    assert!(!drawer.offers("Continue instead"));
    drawer.type_draft("");
    drawer.click("continue-turn:1");
    assert_eq!(drawer.draft(), CONTINUE_MESSAGE);
    assert!(drawer.composer_focused());
    assert!(!drawer.shows(RAN));
    assert!(drawer.retries().is_empty());
}

#[gpui::test]
fn a_partial_reply_is_kept_and_called_unfinished(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let mut turn = failed(1, cause("unreachable"), json!({"ask":"Asked."}));
    turn["answer"] = json!("The first half");
    drawer.turn(&turn);
    assert!(drawer.shows("Not finished. Codex could not reach its Model. Check your connection."));
    let answer = |m: &Model| m.agent.state().turns()[0].answer.clone();
    assert_eq!(drawer.model.read_with(drawer.win, |m, _| answer(m)), "The first half");
}

#[gpui::test]
fn an_interrupted_turn_offers_retry_and_a_stopped_one_does_not(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let ended = |state: &str, failure: Value, retry: Value| json!({"turn":1,"message":"Install it","state":state,"failure":failure,"retry":retry});
    drawer.turn(&ended("interrupted", Value::Null, json!({"ask":"Asked."})));
    assert!(
        drawer.shows("Not answered. It was interrupted."),
        "{:?}",
        drawer.labels()
    );
    assert!(drawer.offers("Retry"));
    drawer.turn(&ended("interrupted", cause("harness-stopped"), json!({"ask":"Asked."})));
    assert!(drawer.shows("Not answered. Codex stopped before it finished."));
    drawer.turn(&ended("stopped", Value::Null, Value::Null));
    assert!(!drawer.offers("Retry"));
}

#[gpui::test]
fn retry_on_a_wait_turn_asks_before_repeating_work(cx: &mut TestAppContext) {
    for state in ["failed", "interrupted"] {
        let mut drawer = Drawer::open(cx, 440.);
        let message = "Install it.\n\n[A wait you set came: Every hour.]";
        drawer.turn(&json!({
            "turn":2,"origin":"wait","message":message,
            "state":state,"error":"It broke","retry":{"ask":RAN}
        }));
        assert!(drawer.offers("Retry"), "{:?}", drawer.labels());
        drawer.click("retry:2");
        assert!(drawer.shows(RAN));
        assert!(drawer.retries().is_empty());
        drawer.click("confirm-retry:2");
        let retry = SendRetry {
            turn: 2,
            repeat: true,
            ..Default::default()
        };
        assert_eq!(drawer.retries(), [("parent".to_owned(), retry)]);
        drawer.hear(&json!({"reply":"sent","thread":"parent","turn":3}));
        let latest = |m: &Model| {
            let turn = m.agent.state().turns().last().unwrap();
            (turn.turn, turn.from_wait)
        };
        assert_eq!(drawer.model.read_with(drawer.win, |m, _| latest(m)), (2, true));
        drawer.hear(&json!({"event":"message","thread":"parent","turn":3,"origin":"wait","text":message}));
        assert_eq!(drawer.model.read_with(drawer.win, |m, _| latest(m)), (3, true));
    }
}

#[gpui::test]
fn an_unknown_cause_shows_the_harness_words_and_keeps_the_whole_diagnostic(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let mut turn = failed(1, Value::Null, json!({}));
    turn["error"] = json!("Session ended");
    drawer.turn(&turn);
    assert!(drawer.shows("Session ended"));
    assert!(!drawer.offers("Show technical details"));
    let error = "Cannot read /tmp/example";
    turn["error"] = json!(error);
    drawer.turn(&turn);
    assert!(!drawer.shows(error));
    drawer.click("failure-details:1");
    assert!(drawer.shows(error));
    focus_button(drawer.win, "Hide technical details");
    press_and_hold(drawer.win, "space");
    assert!(!drawer.shows(error));
    focus_button(drawer.win, "Choose model");
    press_and_hold(drawer.win, "space");
    assert!(drawer.view.read_with(drawer.win, |v, _| v.picker_open));
}

#[gpui::test]
fn retry_waits_while_something_else_must_be_answered_and_shows_only_where_lever_offers_it(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    drawer.turn(&failed(1, cause("unreachable"), Value::Null));
    assert!(
        !drawer.offers("Retry"),
        "an assignment, say, is not the person's to retry here"
    );
    drawer.turn(&failed(1, cause("unreachable"), json!({})));
    assert!(drawer.offers("Retry"));
    drawer.hear(&json!({"event":"thread-updated","thread":"parent","mode":"choose-access"}));
    assert!(!drawer.offers("Retry"));
    drawer.hear(&json!({"event":"thread-updated","thread":"parent","mode":"ask-first"}));
    assert!(drawer.offers("Retry"));
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[
        failed(1, cause("unreachable"), json!({})),
        {"turn":2,"message":"Next","state":"done","answer":"Yes"}
    ]}));
    assert!(!drawer.offers("Retry"));
}

fn instances(states: &[(&str, &str, &str, &str)]) -> Value {
    let list: Vec<Value> = states
        .iter()
        .map(|(id, kind, name, state)| {
            json!({"id":id,"kind":kind,"name":name,"program":kind,"enabled":true,"state":state})
        })
        .collect();
    json!({"reply":"instances","instances":list})
}

#[gpui::test]
fn a_turn_refused_for_want_of_a_sign_in_offers_that_instance_even_after_a_move(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.hear(&instances(&[
        ("work", "codex", "Codex", "signed-in"),
        ("claude", "claude-code", "Claude Code", "signed-in"),
    ]));
    let mut turn = failed(1, cause("not-signed-in"), json!({}));
    turn["failure"]["instance"] = json!("claude");
    turn["failure"]["harness"] = json!("Claude Code");
    turn["failure"]["offers_sign_in"] = json!(true);
    drawer.turn(&turn);
    drawer.type_draft("Keep this");
    assert!(drawer.shows("Not answered. Claude Code needs you to sign in."));
    assert!(drawer.offers("Retry"));
    drawer.click("sign-in:1:claude");
    drawer
        .model
        .read_with(drawer.win, |m, _| assert!(m.agent.state().sign_in_launched()));
    assert_eq!(drawer.draft(), "Keep this");
    assert!(drawer.retries().is_empty(), "signing in sends nothing");
}

#[gpui::test]
fn an_open_thread_shows_the_sign_in_check_on_send_without_suggesting_setup(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    drawer.hear(&instances(&[("work", "codex", "Codex", "checking-sign-in")]));
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[]}));
    drawer.type_draft("Write this down");
    drawer.model.read_with(drawer.win, |m, _| {
        assert_eq!(m.agent.render_snapshot().send_blocker(), Some("Checking sign-in…"));
    });
    drawer.hear(&instances(&[("work", "codex", "Codex", "sign-in-unknown")]));
    drawer.model.read_with(drawer.win, |m, _| {
        assert_eq!(
            m.agent.render_snapshot().send_blocker(),
            Some("Choose Check harnesses in Lever Settings")
        );
    });
    assert!(!drawer.offers("Sign in"));
    assert_eq!(drawer.draft(), "Write this down");
}

#[gpui::test]
fn repairing_the_settings_file_keeps_the_draft_and_clears_the_notice(cx: &mut TestAppContext) {
    use crate::agent::ThreadAction;

    for action in [ThreadAction::New, ThreadAction::NewInProject("one".into())] {
        let mut drawer = Drawer::open(cx, 320.);
        drawer.hear(&json!({"event":"projects","projects":[
            {"id":"one","name":"Books","primary":"/work/Books","folders":[]}
        ]}));
        drawer.model.update(drawer.win, |m, _| {
            let _ = m.agent.handle_intent(AgentIntent::Action(action));
        });
        drawer.hear(&json!({"event":"instances","instances":[],"settings_error":"Invalid field"}));
        drawer.type_draft("Keep this");
        let title = "Lever couldn’t read its settings file";
        assert!(drawer.shows(title), "{:?}", drawer.labels());
        assert!(!drawer.shows("No harness is on"));
        assert!(drawer.offers("Open Lever Settings"));
        drawer.win.simulate_keystrokes("enter");
        assert_eq!(drawer.draft(), "Keep this");
        assert!(drawer.retries().is_empty());
        drawer.hear(&instances(&[("work", "codex", "Codex", "signed-in")]));
        let labels = drawer.labels();
        assert!(!labels.iter().any(|label| label.contains(title)), "{labels:?}");
        assert_eq!(drawer.draft(), "Keep this");
    }
}

#[gpui::test]
fn with_no_harness_signed_in_the_drawer_says_so_offers_it_and_keeps_the_draft(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let (signed_out, signed_in) = (
        instances(&[("work", "codex", "Codex", "not-signed-in")]),
        instances(&[("work", "codex", "Codex", "signed-in")]),
    );
    drawer.hear(&signed_out);
    drawer.model.update(drawer.win, |m, _| {
        let _ = m
            .agent
            .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::New));
    });
    drawer.type_draft("Write this down");
    assert!(drawer.shows("No harness is signed in"), "{:?}", drawer.labels());
    let shown = drawer.labels();
    assert!(shown.iter().any(|label| label == "Codex (Not signed in)"), "{shown:?}");
    focus_button(drawer.win, "Sign in");
    press_and_hold(drawer.win, "enter");
    drawer
        .model
        .read_with(drawer.win, |m, _| assert!(m.agent.state().sign_in_launched()));
    assert_eq!(drawer.draft(), "Write this down");
    drawer.hear(&signed_in);
    assert!(!drawer.shows("No harness is signed in"));
    assert!(!drawer.offers("Sign in"));
    assert_eq!(drawer.draft(), "Write this down");
}

#[gpui::test]
fn an_unanswered_sign_in_check_keeps_other_harnesses_and_the_draft_available(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let work = ("work", "claude-code", "Claude Code", "sign-in-unknown");
    drawer.hear(&instances(&[work]));
    drawer.model.update(drawer.win, |m, _| {
        let _ = m
            .agent
            .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::New));
    });
    drawer.type_draft("Write this down");
    assert!(drawer.shows("Lever couldn’t check sign-in"), "{:?}", drawer.labels());
    assert!(drawer.offers("Open Lever Settings"), "{:?}", drawer.labels());
    drawer.hear(&instances(&[work, ("codex", "codex", "Codex", "not-signed-in")]));
    assert!(!drawer.shows("No harness is signed in"));
    assert!(drawer.offers("Open Lever Settings"), "{:?}", drawer.labels());
    assert!(drawer.offers("Sign in to Codex"), "{:?}", drawer.labels());
    drawer.hear(&instances(&[work, ("codex", "codex", "Codex", "signed-in")]));
    assert!(!drawer.shows("Lever couldn’t check sign-in"));
    assert!(!drawer.offers("Sign in to Codex"));
    assert_eq!(drawer.draft(), "Write this down");
}

#[gpui::test]
fn a_harness_that_is_not_installed_does_not_hide_the_one_to_sign_in_to(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    drawer.hear(&instances(&[
        ("work", "claude-code", "Claude Code", "not-installed"),
        ("codex", "codex", "Codex", "not-signed-in"),
    ]));
    drawer.model.update(drawer.win, |m, _| {
        let _ = m
            .agent
            .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::New));
    });
    drawer.type_draft("Write this down");
    assert!(drawer.shows("No harness is signed in"), "{:?}", drawer.labels());
    assert!(drawer.offers("Sign in to Codex"), "{:?}", drawer.labels());
    drawer.click("sign-in");
    drawer
        .model
        .read_with(drawer.win, |m, _| assert!(m.agent.state().sign_in_launched()));
    assert_eq!(drawer.draft(), "Write this down");
    drawer.hear(&instances(&[
        ("work", "claude-code", "Claude Code", "not-installed"),
        ("codex", "codex", "Codex", "signed-in"),
    ]));
    assert!(!drawer.shows("No harness is signed in"));
    assert!(!drawer.offers("Sign in to Codex"));
}

#[gpui::test]
fn work_heard_of_only_when_retry_is_pressed_still_asks_first(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    drawer.turn(&failed(1, cause("unreachable"), json!({})));
    drawer.click("retry:1");
    assert_eq!(drawer.retries().len(), 1);
    drawer.hear(&json!({"reply":"error","code":"may-repeat","message":RAN,"request":"send-1"}));
    assert!(drawer.shows(RAN), "{:?}", drawer.labels());
    drawer.click("confirm-retry:1");
    let retry = SendRetry {
        turn: 1,
        repeat: true,
        ..Default::default()
    };
    assert_eq!(drawer.retries(), [("parent".to_owned(), retry)]);
}

#[gpui::test]
fn retry_waits_for_the_failed_turns_own_helper(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let mut turn = failed(1, cause("unreachable"), json!({"ask":RAN}));
    turn["subagents"] = json!([{"id":"sub-1","title":"Search","state":"working","started":1}]);
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","working":true,"turns":[turn]}));
    assert!(!drawer.offers("Retry"));
    for repeat in [false, true] {
        let press = crate::agent::ThreadAction::RetryTurn { turn: 1, repeat };
        drawer.model.update(drawer.win, |m, _| {
            let _ = m.agent.handle_intent(AgentIntent::Action(press));
        });
    }
    assert!(drawer.retries().is_empty());
    turn["subagents"][0]["state"] = json!("interrupted");
    drawer.turn(&turn);
    assert!(drawer.offers("Retry"));
}

#[gpui::test]
fn shares_left_out_and_messages_that_wait_are_told(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let mut turn = failed(1, cause("unreachable"), json!({"leaves_out_shares":true}));
    turn["queued"] = json!([{"queued":"q-1","text":"Then list it","state":"queued"}]);
    drawer.turn(&turn);
    let held = "Waiting, because the last turn did not finish. Retry it or send another message.";
    assert!(drawer.shows("Retry leaves out what you shared with this message."));
    assert!(drawer.shows(held), "{:?}", drawer.labels());
    turn["failure"] = cause("model-unavailable");
    turn["retry"] = json!({});
    drawer.turn(&turn);
    assert!(!drawer.shows(held));
    assert!(drawer.shows("Queued for a later turn"));
    assert!(!drawer.shows("Retry leaves out what you shared with this message."));
    turn["state"] = json!("interrupted");
    turn["retry"] = Value::Null;
    drawer.turn(&turn);
    assert!(drawer.shows("Waiting, because the last turn did not finish. Send another message to go on."));
}

#[gpui::test]
fn a_result_that_waits_behind_the_turn_is_told_until_the_person_goes_on(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let task = |state: &str| {
        json!({"access":"files-only","mode":"read-only+never","id":"check","group":"group","turn":1,"position":0,"state":state,"instance":"work","model":"example",
            "independent":true,"return_pending":true,"started":1})
    };
    let mut shown = |state: &str, cause: Value, more: bool| {
        let asked =
            json!({"turn":1,"message":"Check the count","state":"done","answer":"Checking","tasks":[task(state)]});
        let mut turns = vec![asked, failed(2, cause, json!({}))];
        if more {
            turns.push(json!({"turn":3,"message":"Go on","state":"working"}));
        }
        drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":turns}));
        drawer.shows(RESULT_WAITS)
    };
    assert!(shown("done", cause("unreachable"), false));
    assert!(!shown("working", cause("unreachable"), false), "it has no result yet");
    assert!(!shown("done", cause("model-unavailable"), false));
    assert!(!shown("done", cause("unreachable"), true));
}

#[gpui::test]
fn two_turns_that_need_the_same_sign_in_have_a_control_each(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    drawer.hear(&instances(&[("work", "codex", "Codex", "signed-in")]));
    let mut turns = [1, 2].map(|turn| failed(turn, cause("not-signed-in"), Value::Null));
    for turn in &mut turns {
        turn["failure"]["offers_sign_in"] = json!(true);
    }
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":turns}));
    for turn in [1, 2] {
        drawer.click(&format!("sign-in:{turn}:work"));
    }
    let shown = drawer.labels();
    assert_eq!(shown.iter().filter(|label| *label == "Sign in").count(), 2, "{shown:?}");
}

#[gpui::test]
fn a_long_harness_name_never_pushes_sign_in_out_of_a_narrow_drawer(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let name = "Codex for the garden and the greenhouse";
    drawer.hear(&instances(&[
        ("work", "claude-code", "Claude Code at the workshop", "not-installed"),
        ("codex", "codex", name, "not-signed-in"),
    ]));
    drawer.model.update(drawer.win, |m, _| {
        let _ = m
            .agent
            .handle_intent(AgentIntent::Action(crate::agent::ThreadAction::New));
    });
    drawer.win.run_until_parked();
    assert!(drawer.offers(&format!("Sign in to {name}")), "{:?}", drawer.labels());
    let bounds = drawer.view.read_with(drawer.win, |v, _| {
        let frame = v.frame.borrow();
        frame.controls.iter().find(|(id, ..)| id == "sign-in").unwrap().1
    });
    assert!(bounds.right() <= px(344.), "{bounds:?}");
    assert!(bounds.size.width >= px(60.), "{bounds:?}");
}

fn limited(drawer: &mut Drawer<'_>, reset: Option<i64>, ask: bool) {
    drawer.hear(&instances(&[
        ("work", "codex", "Codex", "signed-in"),
        ("claude", "claude-code", "Claude Code", "signed-in"),
        ("other", "claude-code", "Other account", "signed-in"),
        ("guest", "claude-code", "Guest", "not-signed-in"),
        ("unverified", "acp", "Unverified", "ready"),
        ("oc", "opencode", "OpenCode", "signed-in"),
    ]));
    let mut limit = cause("usage-limit");
    limit["resets_at"] = json!(reset);
    let retry = if ask { json!({"ask":RAN}) } else { json!({}) };
    drawer.hear(
        &json!({"reply":"resumed","thread":"parent","instance":"work","cwd":"/books",
        "mode":"workspace-write+automatic","turns":[failed(1, limit, retry)]}),
    );
    for instance in ["oc", "guest", "unverified"] {
        available(drawer, instance, "Hidden Model");
    }
}

fn available(drawer: &mut Drawer<'_>, instance: &str, label: &str) {
    drawer.hear(
        &json!({"reply":"models","instance":instance,"supported":true,"default":"available",
        "models":[{"id":"manual","name":"Manual Model","auto_unavailable":true},{"id":"available","name":label}],
        "modes":[{"id":"auto","name":"Auto"},{"id":"full-access","name":"Full access"}]}),
    );
}

#[test]
fn usage_limit_choices_fit_and_take_the_keyboard_with_large_text_in_a_narrow_drawer() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let mut drawer = Drawer::with_model(&mut cx, 320., model);
    let now = crate::agent::types::unix_now();
    let at = now + 3600;
    limited(&mut drawer, Some(at), false);
    available(&mut drawer, "claude", "Example");
    let format = drawer.win.update(|_, cx| crowbar_ui::time_format::current(cx));
    let clock = crate::agent::types::format_local_time(at, now, format).unwrap();
    let timed = format!("Continue at {clock}");
    let says = format!("Not answered. Codex has reached a usage limit. It resets at {clock}.");
    assert!(drawer.shows(&says), "{:?}", drawer.labels());
    for (id, label) in [
        ("retry:1", "Retry"),
        ("retry-in:1", "Continue in Claude Code"),
        ("choose-model:1", "Choose model"),
        ("retry-at:1", timed.as_str()),
    ] {
        assert!(drawer.offers(label), "{label} {:?}", drawer.labels());
        focus_button(drawer.win, label);
        let bounds = drawer.view.read_with(drawer.win, |view, _| {
            view.frame
                .borrow()
                .controls
                .iter()
                .find(|(key, ..)| key == id)
                .unwrap()
                .1
        });
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(320.) && bounds.size.width > px(30.),
            "{id} {bounds:?}"
        );
    }
    press_and_hold(drawer.win, "enter");
    let expected = SendRetry {
        turn: 1,
        at: Some(at),
        ..Default::default()
    };
    assert_eq!(drawer.retries(), [("parent".to_owned(), expected)]);
    assert!(!drawer.offers(&timed));
    let mut wait =
        json!({"wait":"w-000000000001","thread":"parent","on":"time","what":"At the reset","next":at,"retry_turn":1});
    let mut unrelated = wait.clone();
    unrelated["thread"] = json!("other");
    unrelated["wait"] = json!("w-000000000002");
    drawer.hear(&json!({"event":"wait","state":"waiting","wait":unrelated}));
    assert!(!drawer.offers(&timed));
    drawer.hear(&json!({"event":"wait","state":"waiting","wait":wait}));
    assert!(drawer.shows(&format!("Retry scheduled for {clock}.")));
    assert!(!drawer.offers(&timed));
    wait["held"] = json!("stop");
    drawer.hear(&json!({"event":"wait","state":"held","wait":wait}));
    assert!(
        drawer.shows("Stop is holding this retry. A new message cancels it. Cancel it to choose the reset time again.")
    );
    focus_button(drawer.win, "Cancel retry");
    press_and_hold(drawer.win, "space");
    assert!(
        drawer
            .commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::EndWait { wait } if wait == "w-000000000001"))
    );
    drawer.hear(&json!({"event":"wait","state":"ended","why":"ended","wait":wait}));
    assert!(drawer.offers(&timed));
}

#[gpui::test]
fn usage_limit_a_declined_goal_omits_only_the_timed_choice(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let at = crate::agent::types::unix_now() + 3600;
    limited(&mut drawer, Some(at), false);
    let mut limit = cause("usage-limit");
    limit["resets_at"] = json!(at);
    drawer.hear(
        &json!({"reply":"resumed","thread":"parent","instance":"work","cwd":"/books",
        "mode":"workspace-write+automatic","turns":[failed(1, limit, json!({"reset_hold":"declined"}))]}),
    );
    available(&mut drawer, "claude", "Example");
    assert!(
        drawer.offers("Retry") && drawer.offers("Continue in Claude Code"),
        "{:?}",
        drawer.labels()
    );
    assert!(
        !drawer.labels().iter().any(|label| label.starts_with("Continue at ")),
        "{:?}",
        drawer.labels()
    );
    assert!(
        drawer.shows("You declined a request. Review the remaining work before sending a new message."),
        "{:?}",
        drawer.labels()
    );
    assert!(drawer.retries().is_empty());
}

#[gpui::test]
fn usage_limit_a_running_session_job_hides_only_the_switch_until_it_ends(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let at = crate::agent::types::unix_now() + 3600;
    drawer.hear(&instances(&[
        ("work", "claude-code", "Work account", "signed-in"),
        ("claude", "claude-code", "Claude Code", "signed-in"),
    ]));
    let limit = json!({"cause":"usage-limit","instance":"work","harness":"Work account","resets_at":at});
    drawer.hear(
        &json!({"reply":"resumed","thread":"parent","instance":"work","cwd":"/books",
        "mode":"auto","turns":[failed(1, limit, json!({}))]}),
    );
    available(&mut drawer, "claude", "Example");
    let mut job = json!({"on":"session","thread":"other","wait":"w-job","what":"Check the proof",
        "jobs":[{"label":"Every five minutes"}],"repeat":true});
    drawer.hear(&json!({"event":"wait","state":"waiting","wait":job}));
    assert!(drawer.offers("Continue in Claude Code"));
    job["thread"] = json!("parent");
    job["wait"] = json!("w-current");
    drawer.hear(&json!({"event":"wait","state":"waiting","wait":job}));
    assert!(!drawer.offers("Continue in Claude Code"), "{:?}", drawer.labels());
    assert!(drawer.offers("Retry") && drawer.labels().iter().any(|label| label.starts_with("Continue at ")));
    assert!(
        drawer.shows("Stop the Claude Code jobs in this thread or wait for them to finish before changing harnesses."),
        "{:?}",
        drawer.labels()
    );
    drawer.hear(&json!({"event":"wait","state":"ended","why":"ended","wait":job}));
    assert!(drawer.offers("Continue in Claude Code"));
    assert!(drawer.retries().is_empty());
}

#[test]
fn usage_limit_stopped_retry_details_explain_supersession_and_a_new_choice() {
    let wait: crate::agent::types::WaitWire = serde_json::from_value(json!({"wait":"w-time","thread":"parent",
        "on":"time","what":"Retry","retry_turn":3,"held":"stop"}))
    .unwrap();
    let (line, tone) = super::wait_line(
        &wait,
        chrono::NaiveDate::default(),
        crowbar_actions::time_format::TimeFormat::TwentyFourHour,
    );
    assert_eq!(tone, super::WaitTone::Held);
    assert!(
        line.contains("A new message cancels it.") && line.contains("choose the reset time again."),
        "{line}"
    );
}

#[gpui::test]
fn usage_limit_missing_reset_or_eligible_destination_keeps_retry_without_guessing(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    assert!(drawer.offers("Retry"));
    assert!(
        !drawer.labels().iter().any(|label| label.starts_with("Continue ")),
        "{:?}",
        drawer.labels()
    );
    drawer.hear(&json!({"reply":"models","instance":"claude","supported":true,
        "models":[{"id":"manual","name":"Manual Model","auto_unavailable":true}],
        "modes":[{"id":"auto","name":"Auto"}]}));
    drawer.hear(&json!({"reply":"models","instance":"other","supported":true,
        "models":[{"id":"available","name":"Other Model"}],"modes":[{"id":"full-access"}]}));
    assert!(!drawer.labels().iter().any(|label| label.starts_with("Continue ")));
    available(&mut drawer, "claude", "Example");
    assert!(drawer.offers("Continue in Claude Code"), "{:?}", drawer.labels());
    assert!(!drawer.labels().iter().any(|label| label.starts_with("Continue at ")));
    drawer.hear(&json!({"event":"thread-updated","thread":"parent","mode":"read-only"}));
    assert!(!drawer.labels().iter().any(|label| label.starts_with("Continue in")));
    assert!(drawer.retries().is_empty());
}

#[gpui::test]
fn usage_limit_repeated_work_confirmation_keeps_the_chosen_time_even_when_it_arrives_late(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let now = crate::agent::types::unix_now();
    let at = now + 86400;
    limited(&mut drawer, Some(at), false);
    drawer.click("retry-at:1");
    let mut retry = SendRetry {
        turn: 1,
        at: Some(at),
        ..Default::default()
    };
    let request = drawer
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::Retry {
                thread,
                retry: sent,
                request,
                ..
            } => {
                assert_eq!(thread, "parent");
                assert_eq!(sent, retry);
                request
            }
            _ => None,
        })
        .expect("the scheduled retry needs a request ID");
    drawer.hear(&json!({"reply":"error","code":"may-repeat","message":RAN,"request":request}));
    assert!(drawer.shows(RAN), "{:?}", drawer.labels());
    let format = drawer.win.update(|_, cx| crowbar_ui::time_format::current(cx));
    let when = crate::agent::types::format_local_time(at, now, format).unwrap();
    focus_button(drawer.win, &format!("Retry at {when}"));
    press_and_hold(drawer.win, "enter");
    retry.repeat = true;
    assert_eq!(drawer.retries(), [("parent".to_owned(), retry)]);
}

#[gpui::test]
fn usage_limit_keeps_an_attached_assignment_on_its_harness_and_explains_why(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    drawer.open_child();
    let mut limit = cause("usage-limit");
    limit["resets_at"] = json!(crate::agent::types::unix_now() + 900);
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","instance":"work","mode":"workspace-write+automatic",
        "cwd":"/books","parent":{"thread":"parent","turn":1,"group":"g","task":"job","access":"parent"},
        "turns":[failed(1,limit.clone(),Value::Null), failed(2,limit,json!({}))]}),
    );
    available(&mut drawer, "claude", "Example");
    let shown = drawer.labels();
    assert_eq!(
        shown
            .iter()
            .filter(|label| *label == "This thread stays on its harness so the parent can track its work and access.")
            .count(),
        1,
        "{shown:?}"
    );
    assert!(
        !drawer
            .labels()
            .iter()
            .any(|label| label.starts_with("Continue in") || label.starts_with("Continue at"))
    );
    assert!(drawer.retries().is_empty());
}

#[gpui::test]
fn usage_limit_move_asks_about_repeating_work_before_disclosure_then_sends_once(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, true);
    available(&mut drawer, "claude", "Example");
    drawer.type_draft("Save for later");
    focus_button(drawer.win, "Continue in Claude Code");
    press_and_hold(drawer.win, "enter");
    assert!(drawer.shows(RAN));
    assert!(!drawer.offers("Move and retry"));
    assert!(drawer.retries().is_empty());
    press_and_hold(drawer.win, "enter");
    assert!(drawer.shows(RAN));
    assert!(drawer.retries().is_empty());
    drawer.win.simulate_keystrokes("tab");
    drawer.win.run_until_parked();
    press_and_hold(drawer.win, "enter");
    let question = "Move this thread to Claude Code and retry with Example? Claude Code uses its own plan. It resumes a shared session or gets a shortened history.";
    assert!(drawer.shows(question), "{:?}", drawer.labels());
    assert!(drawer.retries().is_empty());
    drawer.win.simulate_keystrokes("escape");
    drawer.win.run_until_parked();
    assert!(!drawer.shows(question));
    assert!(drawer.composer_focused());
    drawer.click("retry-in:1");
    drawer.click("confirm-retry:1");
    press_and_hold(drawer.win, "enter");
    assert!(drawer.retries().is_empty());
    drawer.win.simulate_keystrokes("tab");
    drawer.win.run_until_parked();
    press_and_hold(drawer.win, "enter");
    let sent = drawer.retries();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "parent");
    let retry = &sent[0].1;
    assert!(retry.repeat && retry.turn == 1 && retry.at.is_none());
    let dest = retry.move_to.as_ref().unwrap();
    assert_eq!(
        (&*dest.instance, &*dest.model, &*dest.cwd, &*dest.mode),
        ("claude", "available", "/books", "workspace-write+automatic")
    );
    assert_eq!(drawer.draft(), "Save for later");
}

#[gpui::test]
fn usage_limit_filtered_model_picker_never_moves_on_browse_or_search(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    available(&mut drawer, "claude", "First Model");
    available(&mut drawer, "other", "Second Model");
    focus_button(drawer.win, "Continue in…");
    press_and_hold(drawer.win, "enter");
    assert!(drawer.view.read_with(drawer.win, |v, _| v.picker_open));
    assert!(drawer.offers("First Model"), "{:?}", drawer.labels());
    assert!(!drawer.offers("Manual Model"));
    drawer.win.simulate_input("Model");
    drawer.win.run_until_parked();
    let labels = drawer.labels();
    for unwanted in ["Manual Model", "Hidden Model", "Current mode", "Lever Settings"] {
        assert!(!labels.iter().any(|label| label.contains(unwanted)), "{labels:?}");
    }
    assert!(drawer.retries().is_empty());
    focus_button_matching(drawer.win, "Second Model", |label| label.starts_with("Second Model"));
    press_and_hold(drawer.win, "enter");
    assert!(!drawer.view.read_with(drawer.win, |v, _| v.picker_open));
    assert!(drawer.labels().iter().any(|label| {
        label.contains("Other account uses its own plan. It resumes a shared session or gets a shortened history.")
    }));
    assert!(drawer.retries().is_empty());
    drawer.hear(&instances(&[
        ("work", "codex", "Codex", "signed-in"),
        ("other", "claude-code", "Other account", "not-signed-in"),
    ]));
    assert!(!drawer.offers("Move and retry"));
    drawer.click("cancel-retry");
    assert!(drawer.retries().is_empty());
    assert!(drawer.offers("Retry"));
}

#[gpui::test]
fn usage_limit_named_delegate_explains_why_only_an_ordinary_retry_is_available(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    let mut limit = cause("usage-limit");
    limit["resets_at"] = json!(crate::agent::types::unix_now() + 900);
    let mut turn = failed(1, limit, json!({}));
    turn["delegate"] = json!({"instance":"claude","model":"example","effort":"high","access":"commands"});
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","mode":"workspace-write+automatic","cwd":"/books","turns":[turn]}));
    available(&mut drawer, "claude", "Example");
    let shown = drawer.labels();
    assert!(
        !shown
            .iter()
            .any(|label| label.starts_with("Continue in") || label.starts_with("Continue at")),
        "{shown:?}"
    );
    assert!(
        drawer.shows("This message names a delegate. Choose Retry to check its folder and access again."),
        "{shown:?}"
    );
    focus_button(drawer.win, "Retry");
    press_and_hold(drawer.win, "enter");
    assert_eq!(
        drawer.retries(),
        [(
            "parent".to_owned(),
            SendRetry {
                turn: 1,
                ..Default::default()
            }
        )]
    );
}

#[gpui::test]
fn usage_limit_choose_model_opens_the_ordinary_picker_without_sending(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    available(&mut drawer, "work", "Current harness");
    focus_button(drawer.win, "Choose model");
    press_and_hold(drawer.win, "space");
    assert!(drawer.view.read_with(drawer.win, |v, _| v.picker_open));
    assert!(
        drawer
            .model
            .read_with(drawer.win, |model, _| model.agent.picking_retry().is_none())
    );
    assert!(drawer.retries().is_empty());
}

#[gpui::test]
fn usage_limit_only_an_independent_child_with_ordinary_access_can_choose_a_new_harness(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    limited(&mut drawer, None, false);
    drawer.open_child();
    let mut limit = cause("usage-limit");
    limit["resets_at"] = json!(crate::agent::types::unix_now() + 900);
    for access in ["files-only", "parent"] {
        drawer.hear(&json!({"reply":"resumed","thread":"child","instance":"work","mode":"workspace-write+automatic",
            "cwd":"/books","parent":{"thread":"parent","turn":1,"group":"g","task":"job","access":access,"independent":true},
            "turns":[failed(1,limit.clone(),Value::Null), failed(2,limit.clone(),json!({}))]}));
        available(&mut drawer, "claude", "First Model");
        available(&mut drawer, "other", "Second Model");
        let labels = drawer.labels();
        assert!(drawer.offers("Retry"), "{labels:?}");
        assert_eq!(
            labels.iter().any(|label| label.starts_with("Continue at")),
            access == "parent",
            "{labels:?}"
        );
        assert_eq!(drawer.offers("Continue in…"), access == "parent", "{labels:?}");
        assert_eq!(
            drawer.shows("This child can only read. Choose Retry to check its original session and access."),
            access == "files-only",
            "{labels:?}"
        );
    }
    focus_button(drawer.win, "Continue in…");
    press_and_hold(drawer.win, "enter");
    assert!(drawer.offers("First Model"), "{:?}", drawer.labels());
    assert!(drawer.offers("Other account"), "{:?}", drawer.labels());
    drawer.win.simulate_input("Second");
    drawer.win.run_until_parked();
    let labels = drawer.labels();
    assert!(
        labels.iter().any(|label| label.starts_with("Second Model")),
        "{labels:?}"
    );
    focus_button_matching(drawer.win, "Second Model", |label| label.starts_with("Second Model"));
    press_and_hold(drawer.win, "enter");
    assert!(drawer.offers("Move and retry"), "{:?}", drawer.labels());
    assert!(drawer.retries().is_empty());
}
