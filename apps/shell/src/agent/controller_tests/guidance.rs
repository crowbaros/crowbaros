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
    ctrl.handle_event(AgentEvent::Error {
        code: crowbar_protocol::lever::ErrorCode::NoThread,
        message: "This thread is no longer available.".into(),
        request: None,
    });
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Unavailable)));
    assert_eq!(asks(&show(&mut ctrl, "one", ShowGuidance::Summary)), ["one"]);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(matches!(ctrl.guidance("one"), Some(GuidanceRead::Unavailable)));
    assert!(asks(&show(&mut ctrl, "two", ShowGuidance::Summary)).is_empty());
    assert!(ctrl.guidance("two").is_none());
}
