use super::*;
use crate::agent::wire::parse_agent_event;
use crate::agent::{GuidanceRead, ShowGuidance};
use serde_json::{Value, json};

fn show(ctrl: &mut AgentController, thread: &str, show: ShowGuidance) -> Vec<AgentEffect> {
    let thread = thread.to_owned();
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Guidance { thread, show }))
}

fn asks(effects: &[AgentEffect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Guidance { thread }) => Some(thread.as_str()),
            _ => None,
        })
        .collect()
}

fn arrive(ctrl: &mut AgentController, target: Value) -> Vec<AgentEffect> {
    let mut frame = json!({"reply":"guidance","harnesses":[]});
    frame
        .as_object_mut()
        .unwrap()
        .extend(target.as_object().unwrap().clone());
    ctrl.handle_event(parse_agent_event(&frame).unwrap())
}

fn refuse(ctrl: &mut AgentController, thread: &str) -> Vec<AgentEffect> {
    let frame = json!({"reply":"guidance-refused","thread":thread,"code":"no-thread",
        "message":"This thread is no longer available."});
    ctrl.handle_event(parse_agent_event(&frame).unwrap())
}

fn ready(ctrl: &AgentController, thread: &str) -> Option<bool> {
    match ctrl.guidance(thread) {
        Some(GuidanceRead::Ready { all, .. }) => Some(*all),
        _ => None,
    }
}

#[test]
fn a_threads_guidance_is_asked_for_when_opened_and_only_its_own_answer_fills_it() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(asks(&show(&mut ctrl, "one", ShowGuidance::Summary)), ["one"]);
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Loading)));
    for other in [json!({"thread":"two"}), json!({"project":"one"})] {
        assert!(arrive(&mut ctrl, other).is_empty());
        assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Loading)));
    }
    assert!(arrive(&mut ctrl, json!({"thread":"one"})).contains(&AgentEffect::NotifyDrawer));
    assert_eq!(ready(&ctrl, "one"), Some(false));
    assert!(asks(&show(&mut ctrl, "one", ShowGuidance::Everything)).is_empty());
    assert_eq!(ready(&ctrl, "one"), Some(true));
    show(&mut ctrl, "one", ShowGuidance::Hidden);
    assert!(ctrl.guidance("one").is_none());
    assert!(arrive(&mut ctrl, json!({"thread":"one"})).is_empty());
    assert!(ctrl.guidance("one").is_none());
    assert_eq!(asks(&show(&mut ctrl, "one", ShowGuidance::Summary)), ["one"]);
    assert!(refuse(&mut ctrl, "two").is_empty());
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Loading)));
    assert!(refuse(&mut ctrl, "one").contains(&AgentEffect::NotifyDrawer));
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Unavailable)));
    assert_eq!(asks(&show(&mut ctrl, "one", ShowGuidance::Summary)), ["one"]);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Unavailable)));
    assert!(asks(&show(&mut ctrl, "two", ShowGuidance::Summary)).is_empty());
    assert!(ctrl.guidance("two").is_none());
}

fn changed(ctrl: &mut AgentController, thread: &str) -> Vec<AgentEffect> {
    let frame = json!({"event":"thread-changes","threads":[{"thread":thread}],"removed":[]});
    ctrl.handle_event(parse_agent_event(&frame).unwrap())
}

#[test]
fn open_guidance_is_asked_for_again_when_its_thread_or_the_connection_changes() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.refresh_guidance().is_empty());
    show(&mut ctrl, "one", ShowGuidance::Summary);
    arrive(&mut ctrl, json!({"thread":"one"}));
    show(&mut ctrl, "one", ShowGuidance::Everything);
    assert!(asks(&changed(&mut ctrl, "two")).is_empty());
    assert_eq!(asks(&changed(&mut ctrl, "one")), ["one"]);
    assert_eq!(ready(&ctrl, "one"), Some(true));
    assert!(asks(&changed(&mut ctrl, "one")).is_empty());
    assert!(asks(&ctrl.refresh_guidance()).is_empty());
    let started = json!({"thread":"one","started":{"revision":null,"sources":[],"changed":false}});
    assert_eq!(asks(&arrive(&mut ctrl, started)), ["one"]);
    assert!(matches!(ctrl.guidance("one"),
        Some(GuidanceRead::Ready { guidance, all: true }) if guidance.started.is_some()));
    assert!(asks(&arrive(&mut ctrl, json!({"thread":"one"}))).is_empty());
    assert_eq!(asks(&ctrl.refresh_guidance()), ["one"]);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(ready(&ctrl, "one"), Some(true));
    assert!(ctrl.refresh_guidance().is_empty());
    let connected = AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    };
    assert_eq!(asks(&ctrl.handle_event(connected)), ["one"]);
    show(&mut ctrl, "one", ShowGuidance::Hidden);
    assert!(asks(&changed(&mut ctrl, "one")).is_empty());
}

#[test]
fn guidance_for_a_thread_that_goes_or_is_refused_leaves_the_conversation_and_its_message_alone() {
    let event = |value: Value| parse_agent_event(&value).unwrap();
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(event(json!({"reply":"resumed","thread":"t-1","turns":[
        {"turn":1,"message":"Keep me open","state":"done"}]})));
    ctrl.handle_intent(AgentIntent::DraftChanged("On its way".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    let held = |ctrl: &AgentController| {
        let state = ctrl.state();
        (
            state.thread().map(str::to_owned),
            state.turns().len(),
            state.sending(),
            state.error().map(str::to_owned),
        )
    };
    let before = held(&ctrl);
    assert!(before.0.is_some() && before.2, "{before:?}");
    show(&mut ctrl, "t-2", ShowGuidance::Summary);
    assert_eq!(asks(&ctrl.refresh_guidance()).len(), 0);
    refuse(&mut ctrl, "t-2");
    assert_eq!(held(&ctrl), before);
    ctrl.handle_event(event(json!({"event":"thread-changes","threads":[],"removed":["t-2"]})));
    assert!(ctrl.guidance("t-2").is_none());
    assert!(asks(&ctrl.refresh_guidance()).is_empty());
    refuse(&mut ctrl, "t-2");
    assert_eq!(held(&ctrl), before);
}

#[test]
fn another_error_leaves_guidance_alone_and_only_the_section_opened_last_is_asked_for() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    show(&mut ctrl, "one", ShowGuidance::Summary);
    ctrl.handle_event(AgentEvent::Error {
        code: crowbar_protocol::lever::ErrorCode::Working,
        message: "Try again.".into(),
        request: None,
    });
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Loading)));
    assert_eq!(asks(&show(&mut ctrl, "two", ShowGuidance::Summary)), ["two"]);
    assert!(ctrl.guidance("one").is_none());
    assert!(arrive(&mut ctrl, json!({"thread":"one"})).is_empty());
    arrive(&mut ctrl, json!({"thread":"two"}));
    assert_eq!(asks(&ctrl.refresh_guidance()), ["two"]);
    arrive(&mut ctrl, json!({"thread":"two"}));
    let list = json!({"event":"threads","threads":[{"thread":"one"}]});
    assert!(asks(&ctrl.handle_event(parse_agent_event(&list).unwrap())).is_empty());
    assert!(ctrl.guidance("two").is_none());
}
