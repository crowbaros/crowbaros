// SPDX-License-Identifier: MIT

use crate::agent::ThreadAction;
use crate::model::Model;
use crate::quote_intake::AgentIntake;
use crowbar_protocol::quote::QuoteErrorKind;
use crowbar_protocol::quote::agent::{AgentReply, AgentRequest};
use gpui::{App, Entity};

const NOT_OPENED: &str = "Could not open the Agent’s surface. Try again.";
const THREAD_IS_GONE: &str = "That thread is no longer there.";
const OFFLINE: &str = "Lever is offline. Try again when it reconnects.";
const NOT_THE_PERSONS: &str = "Only an app you opened yourself can use the Agent’s surface.";

pub(crate) fn handle(model: &Entity<Model>, intake: &AgentIntake, cx: &mut App) {
    if !intake.try_claim() {
        return;
    }
    let answer = match &intake.request {
        _ if !intake.from_person => Err(NOT_THE_PERSONS),
        AgentRequest::Ask { text } => ask(model, text, cx),
        AgentRequest::OpenThread { thread } => open_thread(model, thread, cx),
    };
    intake.respond(answer.map_err(|why| (QuoteErrorKind::Unavailable, why.to_owned())));
}

fn ask(model: &Entity<Model>, text: &str, cx: &mut App) -> Result<AgentReply, &'static str> {
    let m = model.read(cx);
    refuse_while_locked(m)?;
    let waits = m.agent.not_ready().map(|not_ready| not_ready.why);
    let send = waits.is_none();
    if let Some(why) = m.agent.refuses_prompt(send) {
        return Err(why);
    }
    let prompt = ThreadAction::LauncherPrompt {
        text: text.to_owned(),
        send,
    };
    if !crate::drawer::open_from_app(model, prompt, cx) {
        return Err(NOT_OPENED);
    }
    let agent = &model.read(cx).agent;
    let is_on_its_way = agent.first_message_waits();
    if !is_on_its_way && agent.current_draft() != text {
        return Err(NOT_OPENED);
    }
    let waits = waits.or_else(|| (!is_on_its_way).then(|| "It was not sent".to_owned()));
    Ok(AgentReply::Asked {
        waits: waits.map(|mut why| {
            if !why.ends_with(['.', '…', '?', '!']) {
                why.push('.');
            }
            format!("{why} Your words are in a draft in the Agent’s surface.")
        }),
    })
}

fn open_thread(model: &Entity<Model>, thread: &str, cx: &mut App) -> Result<AgentReply, &'static str> {
    let m = model.read(cx);
    refuse_while_locked(m)?;
    if !m.agent.state().connected() {
        return Err(OFFLINE);
    }
    if !m.agent.state().threads().iter().any(|row| row.thread == thread) {
        return Err(THREAD_IS_GONE);
    }
    if let Some(why) = m.agent.refuses_prompt(false) {
        return Err(why);
    }
    let opened = crate::drawer::open_from_app(model, ThreadAction::Open(thread.to_owned()), cx);
    let shown = model.read(cx).agent.state();
    let is_shown = opened && !shown.list_view() && shown.thread() == Some(thread);
    is_shown.then_some(AgentReply::Opened).ok_or(NOT_OPENED)
}

fn refuse_while_locked(m: &Model) -> Result<(), &'static str> {
    if m.snapshot.locked {
        return Err("The desktop is locked.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AgentController, AgentIntent, connected_controller, wire::parse_agent_event};
    use crate::channel::channel;
    use crate::quote_intake::{Intake, start_with_timeouts};
    use crowbar_protocol::quote::QuoteSubmitError;
    use crowbar_protocol::quote::agent::{ask_at, open_thread_at};
    use gpui::TestAppContext;
    use std::time::Duration;

    const PATIENCE: Duration = Duration::from_secs(20);
    const FIND: &str = "Find an app called “localsend” for me";

    fn model(agent: AgentController, cx: &mut TestAppContext) -> Entity<Model> {
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let model = crate::tests::test_model(Default::default(), cx);
        model.update(cx, |m, _| m.agent = agent);
        model
    }

    fn answered<T: Send + 'static>(
        model: &Entity<Model>,
        from_person: bool,
        cx: &mut TestAppContext,
        ask: impl FnOnce(&std::path::Path) -> T + Send + 'static,
    ) -> T {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("quote");
        let (tx, rx) = channel();
        start_with_timeouts(&socket, None, tx, PATIENCE, PATIENCE).unwrap();
        let app = std::thread::spawn(move || ask(&socket));
        let Ok(Intake::Agent(mut intake)) = rx.recv_blocking() else {
            panic!("a request to the Agent arrives");
        };
        intake.from_person = from_person;
        cx.update(|cx| handle(model, &intake, cx));
        cx.run_until_parked();
        app.join().unwrap()
    }

    fn ask(model: &Entity<Model>, cx: &mut TestAppContext) -> Result<Option<String>, String> {
        answered(model, true, cx, |socket| ask_at(socket, FIND, PATIENCE)).map_err(refusal)
    }

    fn open(model: &Entity<Model>, thread: &'static str, cx: &mut TestAppContext) -> Result<(), String> {
        answered(model, true, cx, move |socket| open_thread_at(socket, thread, PATIENCE)).map_err(refusal)
    }

    fn refusal(error: QuoteSubmitError) -> String {
        match error {
            QuoteSubmitError::Rejected {
                kind: QuoteErrorKind::Unavailable,
                message,
            } => message,
            error => panic!("{error:?}"),
        }
    }

    fn with_a_thread(model: &Entity<Model>, cx: &mut TestAppContext) {
        let row = |thread, title| serde_json::json!({"thread": thread, "title": title});
        let rows = [row("t-1", "LocalSend"), row("t-2", "Something else")];
        let threads = serde_json::json!({"event": "threads", "threads": rows});
        model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&threads).unwrap()));
    }

    fn is_sending(model: &Entity<Model>, cx: &TestAppContext) -> bool {
        model.read_with(cx, |m, _| m.agent.state().sending())
    }

    #[gpui::test]
    fn the_person_s_own_program_has_its_words_sent_one_request_at_a_time(cx: &mut TestAppContext) {
        let model = model(connected_controller(), cx);
        assert_eq!(ask(&model, cx), Ok(None));
        assert!(is_sending(&model, cx));
        model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_some());
            assert_eq!(m.agent.current_draft(), FIND);
        });
        let still = "Your last message is still being sent. Try again in a moment.";
        assert_eq!(ask(&model, cx), Err(still.into()));
    }

    #[gpui::test]
    fn no_other_program_raises_the_surface_or_puts_words_where_an_enter_would_send_them(cx: &mut TestAppContext) {
        let model = model(connected_controller(), cx);
        with_a_thread(&model, cx);
        let asked = answered(&model, false, cx, |socket| ask_at(socket, FIND, PATIENCE)).map_err(refusal);
        assert_eq!(asked, Err(NOT_THE_PERSONS.into()));
        let opened = answered(&model, false, cx, |socket| open_thread_at(socket, "t-1", PATIENCE)).map_err(refusal);
        assert_eq!(opened, Err(NOT_THE_PERSONS.into()));
        assert!(!is_sending(&model, cx));
        assert!(cx.windows().is_empty());
        model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_none());
            assert_eq!(m.agent.current_draft(), "");
            assert_eq!(m.agent.state().thread(), None);
        });
    }

    #[gpui::test]
    fn asking_during_a_sign_in_check_explains_where_the_draft_is(cx: &mut TestAppContext) {
        let mut agent = connected_controller();
        let status = serde_json::json!({
            "reply": "status", "version": "test", "models_chosen": false,
            "harnesses": [{"id": "work", "kind": "codex", "name": "Work", "state": "checking-sign-in"}]
        });
        agent.handle_event(parse_agent_event(&status).unwrap());
        let model = model(agent, cx);
        assert_eq!(
            ask(&model, cx).unwrap().as_deref(),
            Some("Checking sign-in… Your words are in a draft in the Agent’s surface.")
        );
        assert!(!is_sending(&model, cx));
        assert_eq!(model.read_with(cx, |m, _| m.agent.current_draft().to_owned()), FIND);
    }

    #[gpui::test]
    fn an_unanswered_sign_in_check_keeps_the_launcher_draft_and_explains_how_to_retry(cx: &mut TestAppContext) {
        let mut agent = connected_controller();
        let status = serde_json::json!({
            "reply": "status", "version": "test", "models_chosen": false,
            "harnesses": [{"id":"work","kind":"codex","name":"Work","state":"sign-in-unknown"}]
        });
        agent.handle_event(parse_agent_event(&status).unwrap());
        let model = model(agent, cx);
        assert_eq!(
            ask(&model, cx).unwrap().as_deref(),
            Some(
                "Lever couldn’t check sign-in. Choose Check harnesses in Lever Settings. Your words are in a draft in the Agent’s surface."
            )
        );
        assert!(!is_sending(&model, cx));
        assert_eq!(model.read_with(cx, |m, _| m.agent.current_draft().to_owned()), FIND);
    }

    #[gpui::test]
    fn an_unanswered_sign_in_check_leaves_available_free_hosted_models_in_the_launcher(cx: &mut TestAppContext) {
        for (kind, state, free, sends) in [
            ("opencode", "not-signed-in", true, true),
            ("opencode", "not-signed-in", false, false),
            ("opencode", "not-installed", true, false),
            ("antigravity", "not-signed-in", false, true),
        ] {
            let mut agent = connected_controller();
            let status = serde_json::json!({
                "reply":"status", "version":"test", "models_chosen":true, "free_hosted_models":free,
                "harnesses":[
                    {"id":"open","kind":kind,"name":"Open","state":state},
                    {"id":"work","kind":"codex","name":"Work","state":"sign-in-unknown"}
                ]
            });
            agent.handle_event(parse_agent_event(&status).unwrap());
            let model = model(agent, cx);
            let waits = ask(&model, cx).unwrap();
            assert_eq!(waits.is_none(), sends, "{kind} {state} {free} {waits:?}");
            assert_eq!(is_sending(&model, cx), sends);
        }
    }

    #[gpui::test]
    fn an_agent_that_is_not_ready_keeps_the_words_and_says_what_the_launcher_says(cx: &mut TestAppContext) {
        let without_a_harness = || {
            let mut agent = connected_controller();
            let status = serde_json::json!({
                "reply": "status", "version": "0.1.0", "harness_started": false, "harnesses": [],
                "free_hosted_models": false, "models_chosen": false,
            });
            agent.handle_event(parse_agent_event(&status).unwrap());
            agent
        };
        for (agent, why) in [
            (AgentController::new(true), "Lever is offline"),
            (without_a_harness(), "No harness is on"),
        ] {
            let model = model(agent, cx);
            let waits = ask(&model, cx).unwrap().unwrap();
            assert_eq!(
                waits,
                format!("{why}. Your words are in a draft in the Agent’s surface.")
            );
            assert!(!is_sending(&model, cx));
            assert_eq!(model.read_with(cx, |m, _| m.agent.current_draft().to_owned()), FIND);
        }
    }

    #[gpui::test]
    fn a_locked_desktop_and_a_surface_that_waits_for_an_answer_take_nothing(cx: &mut TestAppContext) {
        let model = model(connected_controller(), cx);
        model.update(cx, |m, _| m.snapshot.locked = true);
        assert_eq!(ask(&model, cx), Err("The desktop is locked.".into()));
        assert_eq!(open(&model, "t-1", cx), Err("The desktop is locked.".into()));
        model.update(cx, |m, _| {
            m.snapshot.locked = false;
            m.agent.handle_intent(AgentIntent::DrawerOpened);
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::AddProject));
        });
        let busy = "Finish the current action in the Agent’s surface first.";
        assert_eq!(ask(&model, cx), Err(busy.into()));
        model.read_with(cx, |m, _| {
            assert_eq!(m.agent.current_draft(), "");
            assert!(m.agent.project_form_open());
        });
    }

    #[gpui::test]
    fn a_thread_that_is_there_opens_and_one_that_went_is_said_to_be_gone(cx: &mut TestAppContext) {
        let model = model(connected_controller(), cx);
        assert_eq!(open(&model, "t-1", cx), Err(THREAD_IS_GONE.into()));
        with_a_thread(&model, cx);
        for (before, thread) in [
            (None, "t-1"),
            (None, "t-2"),
            (Some(ThreadAction::List), "t-2"),
            (Some(ThreadAction::New), "t-1"),
        ] {
            if let Some(before) = before {
                model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::Action(before)));
            }
            assert_eq!(open(&model, thread, cx), Ok(()));
            model.read_with(cx, |m, _| {
                assert_eq!(m.agent.state().thread(), Some(thread));
                assert!(!m.agent.state().list_view());
                assert!(m.agent_window.is_some());
            });
        }
        model.update(cx, |m, _| m.agent.handle_event(crate::agent::AgentEvent::Disconnected));
        assert_eq!(open(&model, "t-1", cx), Err(OFFLINE.into()));
    }
}
