// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::{types::CatalogScope, wire::parse_agent_event};
use serde_json::json;

const PICKLE: &str = "opencode/big-pickle";
const FLINT: &str = "opencode/flint-v1.1-free";

fn settings(default: &str, hidden: &[&str]) -> AgentEvent {
    AgentEvent::Instances(
        serde_json::from_value(json!({
            "instances":[{"id":"opencode","name":"OpenCode","enabled":true,"kind":"opencode","program":"opencode",
                "state":"ready","free_hosted_models":true,"models":{"hidden":hidden}}],
            "new_thread":{"instance":"opencode","model":default}
        }))
        .unwrap(),
    )
}

fn offer(scope: CatalogScope, visible: bool) -> AgentEvent {
    let mut models = vec![json!({"id":PICKLE,"name":"Big Pickle"})];
    if visible {
        models.push(json!({"id":FLINT,"name":"Flint 1.1 Free"}));
    }
    AgentEvent::Catalog {
        scope,
        instance: Some("opencode".into()),
        reply: Box::new(
            parse_agent_event(&json!({
                "reply":"models","instance":"opencode","supported":true,"free_hosted_models":true,
                "default":PICKLE,"models":models
            }))
            .unwrap(),
        ),
    }
}

fn fetches(effects: &[AgentEffect]) -> usize {
    effects.iter().filter(|effect| matches!(
        effect, AgentEffect::SendLeverCommand(AgentCommand::FetchModes { instance: Some(id), .. }) if id == "opencode"
    )).count()
}

fn shown(ctrl: &AgentController, id: &str, name: &str) {
    assert_eq!(ctrl.state().shown_model().as_deref(), Some(id));
    assert_eq!(ctrl.state().model_label(id), name);
    assert!(ctrl.state().pending_model().is_none());
}

fn new_from_threads(ctrl: &mut AgentController) {
    act(ctrl, ThreadAction::List);
    assert!(ctrl.state().list_view());
    let effects = act(ctrl, ThreadAction::New);
    assert!(!ctrl.state().list_view());
    assert!(effects.contains(&AgentEffect::ResetScroll));
    assert_eq!(fetches(&effects), 0);
}

#[test]
fn returning_to_a_running_thread_after_a_sign_in_timeout_checks_its_steering_offer() {
    let mut ctrl = connected_controller();
    let instances = |state: &str| {
        AgentEvent::Instances(serde_json::from_value(json!({"instances":[
            {"id":"work","name":"Work","kind":"codex","enabled":true,"program":"example","state":state},
            {"id":"other","name":"Other","kind":"claude-code","enabled":true,"program":"example","state":"signed-in"}
        ]})).unwrap())
    };
    let open = |ctrl: &mut AgentController, id: &str, working: bool| {
        let mut effects = act(ctrl, ThreadAction::Open(id.into()));
        effects.extend(
            ctrl.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":id,"instance":id,"working":working,"cwd":"/tmp",
                    "turns":[{"turn":1,"message":"Read","state":if working {"working"} else {"done"}}]
                }))
                .unwrap(),
            ),
        );
        effects
    };
    let receive = |ctrl: &mut AgentController, id: &str, steering: bool| {
        ctrl.handle_event(AgentEvent::Catalog {
            scope: ctrl.state().catalog_scope(),
            instance: Some(id.into()),
            reply: Box::new(
                parse_agent_event(&json!({
                    "reply":"models","instance":id,"supported":true,"steering":steering,
                    "default":"reader","models":[{"id":"reader","name":"Reader"}]
                }))
                .unwrap(),
            ),
        });
    };
    ctrl.handle_event(instances("checking-sign-in"));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    open(&mut ctrl, "work", true);
    receive(&mut ctrl, "work", true);
    ctrl.handle_event(instances("sign-in-unknown"));
    assert!(ctrl.state().can_send());
    open(&mut ctrl, "other", false);
    receive(&mut ctrl, "other", false);
    let effects = open(&mut ctrl, "work", true);
    assert!(has_command(&effects, |cmd| matches!(cmd,
        AgentCommand::FetchModes {instance: Some(id), refresh: false, ..} if id == "work"
    )));
    assert!(!ctrl.state().can_send());
    receive(&mut ctrl, "work", true);
    assert!(ctrl.state().can_send());
    ctrl.handle_event(AgentEvent::Done {
        thread: "work".into(),
        turn: 1,
    });
    assert!(!ctrl.state().can_send());
}

fn cold_composer() -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_event(AgentEvent::Status(StatusInfo {
        harness_started: false,
        ..status(true, true)
    }));
    ctrl.handle_event(settings(PICKLE, &[FLINT]));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::New);
    ctrl
}

#[test]
fn changes_do_not_start_a_cold_harness_or_leave_hidden_defaults_on_drafts() {
    let mut ctrl = cold_composer();
    assert_eq!(fetches(&ctrl.handle_event(settings(FLINT, &[]))), 0);
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    assert_eq!(ctrl.render_snapshot().unsent_threads[0].model.as_deref(), Some(FLINT));
    assert_eq!(fetches(&ctrl.handle_event(settings(FLINT, &[FLINT]))), 0);
    assert!(ctrl.render_snapshot().unsent_threads[0].model.is_none());
}

#[test]
fn a_loaded_catalog_tracks_saved_visibility_and_defaults_without_reopening_the_picker() {
    for drawer_closed in [false, true] {
        let mut ctrl = cold_composer();
        assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::PickerOpened)), 1);
        let stale = ctrl.state().catalog_scope();
        ctrl.handle_event(offer(stale.clone(), false));
        ctrl.handle_intent(AgentIntent::PickerClosed);
        shown(&ctrl, PICKLE, "Big Pickle");
        if drawer_closed {
            ctrl.handle_intent(AgentIntent::DrawerClosed);
        }
        let change = ctrl.handle_event(settings(PICKLE, &[]));
        let choose = ctrl.handle_event(settings(FLINT, &[]));
        if drawer_closed {
            assert_eq!(fetches(&change) + fetches(&choose), 0);
            assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::DrawerOpened)), 1);
        } else {
            assert_eq!(fetches(&change) + fetches(&choose), 1);
        }
        assert_eq!(ctrl.state().new_thread_model().as_deref(), Some(FLINT));
        new_from_threads(&mut ctrl);
        assert_eq!(ctrl.state().shown_model().as_deref(), Some(FLINT));
        ctrl.handle_event(offer(stale, false));
        assert_eq!(ctrl.state().shown_model().as_deref(), Some(FLINT));
        let refreshed = ctrl.state().catalog_scope();
        let effects = ctrl.handle_event(offer(refreshed.clone(), true));
        assert_eq!(fetches(&effects), 0);
        shown(&ctrl, FLINT, "Flint 1.1 Free");
        assert_eq!(ctrl.state().offer_models("opencode").unwrap().len(), 2);
        new_from_threads(&mut ctrl);
        shown(&ctrl, FLINT, "Flint 1.1 Free");
        if drawer_closed {
            ctrl.handle_intent(AgentIntent::DrawerClosed);
        }
        let hide = ctrl.handle_event(settings(FLINT, &[FLINT]));
        if drawer_closed {
            assert_eq!(fetches(&hide), 0);
            assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::DrawerOpened)), 1);
        } else {
            assert_eq!(fetches(&hide), 1);
        }
        assert_eq!(ctrl.state().new_thread_model(), None);
        assert_eq!(ctrl.state().shown_model(), None);
        new_from_threads(&mut ctrl);
        assert_eq!(ctrl.state().shown_model(), None);
        ctrl.handle_event(offer(refreshed, true));
        assert!(ctrl.state().offer_models("opencode").is_none());
        ctrl.handle_event(offer(ctrl.state().catalog_scope(), false));
        shown(&ctrl, PICKLE, "Big Pickle");
        assert_eq!(ctrl.state().offer_models("opencode").unwrap().len(), 1);
        new_from_threads(&mut ctrl);
        shown(&ctrl, PICKLE, "Big Pickle");
    }
}

#[test]
fn removing_a_harness_before_the_first_settings_snapshot_discards_prefetched_models() {
    for received in [false, true] {
        let mut ctrl = connected_controller();
        assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::DrawerOpened)), 1);
        assert!(ctrl.state().instances().is_empty());
        let stale = ctrl.state().catalog_scope();
        if received {
            ctrl.handle_event(offer(stale.clone(), false));
        }
        let disabled = AgentEvent::Instances(Default::default());
        assert_eq!(fetches(&ctrl.handle_event(disabled.clone())), 0);
        ctrl.handle_event(offer(stale, false));
        assert!(ctrl.state().offer_models("opencode").is_none());
        assert!(!ctrl.state().modes_loading());
        let retired = ctrl.state().catalog_scope();
        ctrl.handle_event(disabled);
        assert_eq!(ctrl.state().catalog_scope(), retired);
        assert_eq!(fetches(&ctrl.handle_event(settings(FLINT, &[]))), 1);
        ctrl.handle_event(offer(ctrl.state().catalog_scope(), true));
        shown(&ctrl, FLINT, "Flint 1.1 Free");
    }
}

#[test]
fn re_enabling_the_only_harness_refreshes_the_models_it_offers() {
    for removed in [false, true] {
        let mut ctrl = cold_composer();
        let AgentEvent::Instances(mut snapshot) = settings(PICKLE, &[FLINT]) else {
            unreachable!()
        };
        snapshot.new_thread = Default::default();
        ctrl.handle_event(AgentEvent::Instances(snapshot.clone()));
        ctrl.handle_intent(AgentIntent::PickerOpened);
        let stale = ctrl.state().catalog_scope();
        ctrl.handle_event(offer(stale.clone(), false));
        ctrl.handle_intent(AgentIntent::PickerClosed);
        shown(&ctrl, PICKLE, "Big Pickle");

        if removed {
            ctrl.handle_event(AgentEvent::Status(StatusInfo {
                harness_started: false,
                harnesses: vec![],
                harness_ids: vec![],
                ..status(false, false)
            }));
            snapshot.instances.clear();
        } else {
            snapshot.instances[0].config.enabled = false;
            snapshot.instances[0].state = crowbar_protocol::lever::InstanceState::Off;
        }
        assert_eq!(fetches(&ctrl.handle_event(AgentEvent::Instances(snapshot))), 0);
        assert_eq!(ctrl.state().active_instance(), None);
        ctrl.handle_event(offer(stale, false));
        assert!(ctrl.state().offer_models("opencode").is_none());

        let effects = ctrl.handle_event(settings(FLINT, &[]));
        assert_eq!(fetches(&effects), 1);
        assert_eq!(ctrl.state().shown_model().as_deref(), Some(FLINT));
        ctrl.handle_event(offer(ctrl.state().catalog_scope(), true));
        shown(&ctrl, FLINT, "Flint 1.1 Free");
    }
}

#[test]
fn switching_from_a_disabled_harness_restores_the_next_cached_offer() {
    let mut ctrl = cold_composer();
    let AgentEvent::Instances(mut snapshot) = settings(PICKLE, &[FLINT]) else {
        unreachable!()
    };
    snapshot
        .instances
        .push(crate::agent::tests::harness_instance("other", "opencode", "Other"));
    ctrl.handle_event(AgentEvent::Instances(snapshot.clone()));
    ctrl.handle_event(offer(ctrl.state().catalog_scope(), false));
    ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("other".into()),
        ..sample_offer()
    }));
    shown(&ctrl, PICKLE, "Big Pickle");
    snapshot.instances[0].config.enabled = false;
    snapshot.instances[0].state = crowbar_protocol::lever::InstanceState::Off;
    assert_eq!(fetches(&ctrl.handle_event(AgentEvent::Instances(snapshot))), 0);
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert!(ctrl.state().offer_known());
    assert!(ctrl.state().offer_models("opencode").is_none());
    shown(&ctrl, "acme/small", "Small");
}

#[test]
fn a_hidden_harness_default_is_named_without_pinning_it_in_the_draft() {
    let mut ctrl = cold_composer();
    ctrl.handle_event(settings(PICKLE, &[PICKLE]));
    let mut fallback = sample_offer();
    fallback.instance = Some("opencode".into());
    fallback.default_model = Some(PICKLE.into());
    ctrl.handle_event(AgentEvent::Offer(fallback));
    assert!(ctrl.state().new_thread_model().is_none());
    shown(&ctrl, PICKLE, "Big Pickle");
    assert!(ctrl.state().models().iter().all(|model| model.id != PICKLE));
}

#[test]
fn a_new_default_keeps_an_explicit_draft_pick_and_an_existing_threads_model() {
    let mut ctrl = cold_composer();
    ctrl.handle_intent(AgentIntent::PickerOpened);
    ctrl.handle_event(offer(ctrl.state().catalog_scope(), false));
    ctrl.handle_intent(AgentIntent::PickerClosed);
    ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickModel(PICKLE.into())));
    ctrl.handle_event(settings(FLINT, &[]));
    ctrl.handle_event(offer(ctrl.state().catalog_scope(), true));
    assert_eq!(ctrl.state().pending_model(), Some(PICKLE));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some(PICKLE));
    assert!(ctrl.state().turns().is_empty());
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    let sending = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &sending,
        |cmd| matches!(cmd, AgentCommand::Send {model:Some(id), ..} if id == PICKLE)
    ));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "first".into(),
        turn: 1,
    });
    ctrl.handle_event(AgentEvent::Done {
        thread: "first".into(),
        turn: 1,
    });
    ctrl.handle_event(settings(FLINT, &[PICKLE]));
    assert_eq!(ctrl.state().thread(), Some("first"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some(PICKLE));
}

#[test]
fn a_late_catalog_cannot_move_a_model_pick_to_another_harness() {
    for intent in [
        AgentIntent::Enter,
        AgentIntent::TakeMenuRow,
        AgentIntent::ClickMenuRow(1),
    ] {
        let mut ctrl = cold_composer();
        let AgentEvent::Instances(mut snapshot) = settings(PICKLE, &[]) else {
            unreachable!()
        };
        snapshot
            .instances
            .push(crate::agent::tests::harness_instance("other", "opencode", "Other"));
        ctrl.handle_event(AgentEvent::Instances(snapshot));
        let catalog = |instance: &str| {
            AgentEvent::Offer(Offer {
                instance: Some(instance.into()),
                ..sample_offer()
            })
        };
        ctrl.handle_event(catalog("other"));
        ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
        ctrl.handle_intent(AgentIntent::HoverMenuRow(1));
        assert_eq!(ctrl.menu().unwrap().items[1].id, "choice:other:acme/large");
        ctrl.handle_event(catalog("opencode"));
        assert_eq!(ctrl.state().offer_models("opencode").unwrap().len(), 3);
        let effects = ctrl.handle_intent(intent);
        assert!(has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::SetLastPick { instance: Some(instance), model: Some(model), .. }
                if instance == "other" && model == "acme/large"
        )));
        assert_eq!(ctrl.state().pending_instance(), Some("other"));
        assert_eq!(ctrl.state().pending_model(), Some("acme/large"));
    }
}

#[test]
fn incoming_models_cannot_replace_the_selected_model() {
    for remove in [false, true] {
        let mut ctrl = controller_with_two_threads();
        let mut offer = sample_offer();
        ctrl.handle_event(AgentEvent::Offer(offer.clone()));
        ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
        let selected = ctrl
            .menu()
            .unwrap()
            .items
            .iter()
            .position(|item| item.id == "choice:acme/large")
            .unwrap();
        ctrl.handle_intent(AgentIntent::HoverMenuRow(selected));
        if remove {
            offer.models.remove(1);
        } else {
            offer.models.swap(0, 1);
        }
        ctrl.handle_event(AgentEvent::Offer(offer));
        let menu = ctrl.menu().unwrap();
        assert_eq!(menu.items[selected].id, "choice:acme/large");
        assert_eq!(menu.items[selected].refusal.is_some(), remove);
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        let picked = effects.iter().find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::SetModel { model, .. }) => Some(model.as_str()),
            _ => None,
        });
        assert_eq!(picked, (!remove).then_some("acme/large"), "remove {remove}");
        assert_eq!(ctrl.current_draft().is_empty(), !remove);
        if remove {
            ctrl.handle_intent(AgentIntent::StepProvider(1));
            let other = ctrl.menu().unwrap();
            assert_eq!(other.items.len(), 1);
            assert_eq!(other.items[0].id, "choice:beta/pro");
            ctrl.handle_intent(AgentIntent::StepProvider(-1));
            let fresh = ctrl.menu().unwrap();
            assert_eq!(fresh.items.len(), 1);
            assert_eq!(fresh.items[0].id, "choice:acme/small");
        }
    }
}

#[test]
fn an_implicit_provider_stays_selected_when_the_catalog_changes_its_default() {
    for (mut ctrl, instance) in [
        (controller_with_two_threads(), None),
        (cold_composer(), Some("opencode")),
    ] {
        for initially_single in [true, false] {
            let mut initial = sample_offer();
            initial.instance = instance.map(str::to_owned);
            if initially_single {
                initial.models.retain(|m| m.provider.as_deref() == Some("acme"));
            }
            ctrl.handle_event(AgentEvent::Offer(initial));
            ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
            assert_eq!(ctrl.menu().unwrap().rail.is_empty(), initially_single);
            ctrl.handle_intent(AgentIntent::HoverMenuRow(1));
            assert_eq!(ctrl.menu().unwrap().items[1].id, "choice:acme/large");
            let mut refresh = sample_offer();
            refresh.instance = instance.map(str::to_owned);
            refresh.models.reverse();
            refresh.default_model = Some("beta/pro".into());
            ctrl.handle_event(AgentEvent::Offer(refresh));
            let menu = ctrl.menu().unwrap();
            assert_eq!(menu.provider.as_deref(), Some("acme"));
            assert_eq!(menu.items.len(), 2);
            assert_eq!(menu.items[1].id, "choice:acme/large");
            assert!(menu.items[1].refusal.is_none());
            assert_eq!(ctrl.render_snapshot().highlight, 1);
            ctrl.handle_intent(AgentIntent::StepProvider(1));
            let beta = ctrl.menu().unwrap();
            assert_eq!(beta.provider.as_deref(), Some("beta"));
            assert_eq!(beta.items.len(), 1);
            assert_eq!(beta.items[0].id, "choice:beta/pro");
            ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
        }
    }
}

#[test]
fn losing_a_provider_keeps_its_model_disabled_until_another_is_chosen() {
    let mut ctrl = controller_with_two_threads();
    let mut offer = sample_offer();
    ctrl.handle_event(AgentEvent::Offer(offer.clone()));
    ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    ctrl.handle_intent(AgentIntent::HoverMenuRow(1));
    assert_eq!(ctrl.menu().unwrap().items[1].id, "choice:acme/large");
    offer.models.retain(|m| m.id == "beta/pro");
    offer.default_model = Some("beta/pro".into());
    ctrl.handle_event(AgentEvent::Offer(offer));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !has_command(&effects, |cmd| matches!(cmd, AgentCommand::SetModel { .. })),
        "{effects:?}"
    );
    assert_eq!(ctrl.current_draft(), "/model ");
    let menu = ctrl.menu().unwrap();
    let selected = &menu.items[ctrl.render_snapshot().highlight];
    assert_eq!(selected.id, "choice:acme/large");
    assert!(selected.refusal.is_some());
    ctrl.handle_intent(AgentIntent::StepMenu(1));
    let pick = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &pick,
        |cmd| matches!(cmd, AgentCommand::SetModel { model, .. } if model == "beta/pro")
    ));
}

#[test]
fn arriving_choices_cannot_replace_a_skill_or_send_the_unfinished_draft() {
    let skills = |names: &[&str]| AgentEvent::Commands {
        thread: Some("t-1".into()),
        instance: None,
        commands: names
            .iter()
            .map(|name| CommandInfo {
                kind: crowbar_protocol::lever::CommandKind::Skill,
                name: (*name).into(),
                ..Default::default()
            })
            .collect(),
        known: true,
    };
    for after in [vec!["lint"], vec!["chart"], vec!["check", "chart"]] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(skills(&["chart", "check"]));
        ctrl.handle_intent(AgentIntent::DraftChanged("Use $ch".into()));
        let pick = ctrl
            .menu()
            .unwrap()
            .items
            .iter()
            .position(|i| i.id == "skill:check")
            .unwrap();
        ctrl.handle_intent(AgentIntent::HoverMenuRow(pick));
        ctrl.handle_event(skills(&after));
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            !has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })),
            "{effects:?}"
        );
        if after.contains(&"check") {
            assert_eq!(ctrl.current_draft(), "Use $check ");
        } else {
            assert_eq!(ctrl.current_draft(), "Use $ch");
            let menu = ctrl.menu().unwrap();
            assert_eq!(menu.items[pick].id, "skill:check");
            assert!(menu.items[pick].refusal.is_some());
            ctrl.handle_intent(AgentIntent::DraftChanged("Use $li".into()));
            assert_eq!(ctrl.menu().is_some(), after.contains(&"lint"));
        }
    }
}
