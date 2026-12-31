use super::*;
use crowbar_protocol::lever::{CommandKind, SavedChoice, SavedDelegates};
use serde_json::json;

fn catalog() -> SavedDelegates {
    serde_json::from_value(json!({
        "revision": "a".repeat(40),
        "roles":{"codex":[
            {"name":"researcher","requires":"none"},
            {"name":"reviewer","requires":"none","blob":"b".repeat(40),"source":{"selected":"global/roles/reviewer.md","shadowed":[]}},
            {"name":"check","requires":"none"},
            {"name":"blocked","requires":"none","problem":"Repair the role in Lever Settings."}
        ]},
        "teams":[
            {"name":"second-look","members":[{"role":"researcher"},{"role":"reviewer"}]},
            {"name":"check","members":[{"role":"researcher"}]},
            {"name":"missing","members":[{"role":"absent"}],"problem":"absent is unavailable."},
            {"name":"settings","members":[{"role":"reviewer"}]},
            {"name":"back","members":[{"role":"reviewer"}]},
            {"name":"remove","members":[{"role":"reviewer"}]}
        ],
        "members":[{"team":"second-look","role":"reviewer","task":"task-one","child":"child-one",
            "access":"parent","mode":"full-access","target":{"instance":"codex","model":"gpt-5.4","effort":"high"}}]
    }))
    .unwrap()
}

fn offers(ctrl: &mut AgentController) {
    ctrl.handle_event(AgentEvent::DelegateTargets {
        saved: Some(Box::new(catalog())),
        key: ctrl.state().delegate_targets_key(),
        parent_mode: "full-access".into(),
        capacity: None,
        targets: sample_delegate_targets(),
    });
}

fn start(text: &str) -> AgentController {
    let mut ctrl = connected_parent_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
    offers(&mut ctrl);
    ctrl
}

fn take(ctrl: &mut AgentController, id: &str) -> Vec<AgentEffect> {
    let snapshot = ctrl.render_snapshot();
    let menu = snapshot.menu.unwrap_or_else(|| panic!("no menu for {id}"));
    let at = menu
        .items
        .iter()
        .position(|item| item.id == id)
        .unwrap_or_else(|| panic!("{id} missing from {menu:?}"));
    let from = snapshot.highlight;
    ctrl.handle_intent(AgentIntent::StepMenu(at as isize - from as isize));
    ctrl.handle_intent(AgentIntent::Enter)
}

fn staged(ctrl: &AgentController) -> Box<SavedChoice> {
    ctrl.render_snapshot().staged_delegate.unwrap().saved.unwrap()
}

fn manage(ctrl: &mut AgentController) {
    ctrl.handle_intent(AgentIntent::DraftChanged(format!("{}/team", ctrl.current_draft())));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    offers(ctrl);
}

#[test]
fn saved_member_choices_show_the_same_access_and_warning_as_an_individual_delegate() {
    let warning = "Nothing will review this delegate’s changes.";
    for id in ["role:reviewer", "team:second-look"] {
        let mut ctrl = start("Check @");
        let mut targets = sample_delegate_targets();
        targets[0].why = Some(warning.into());
        ctrl.handle_event(AgentEvent::DelegateTargets {
            saved: Some(Box::new(catalog())),
            key: ctrl.state().delegate_targets_key(),
            parent_mode: "auto".into(),
            capacity: None,
            targets,
        });
        let originals = ctrl.render_snapshot().menu.unwrap();
        let individual = originals
            .items
            .iter()
            .find(|item| item.id == "target:codex:gpt-5.4:high:parent")
            .unwrap();
        assert_eq!(individual.detail, "Full access · No Auto review");
        assert_eq!(individual.access_mismatch, Some(DelegateAccess::Parent));
        let reported = individual.explanation.as_deref().unwrap();
        assert!(reported.contains(warning));
        let returning = originals
            .items
            .iter()
            .find(|item| item.id == "return:child-one")
            .unwrap();
        let explanation = returning.explanation.as_deref().unwrap();
        assert_eq!(returning.access_mismatch, Some(DelegateAccess::Parent));
        assert!(explanation.contains(&individual.detail) && explanation.contains(reported));
        take(&mut ctrl, id);
        let rows = ctrl.render_snapshot().menu.unwrap();
        let models = rows
            .items
            .iter()
            .filter(|item| item.id.starts_with("pick:"))
            .collect::<Vec<_>>();
        assert!(!models.is_empty());
        for row in models {
            assert_eq!(row.access_mismatch, Some(DelegateAccess::Parent));
            assert_eq!(row.label, "Codex · gpt-5.4");
            assert!(matches!(row.tag.as_deref(), Some("High" | "Low")));
            assert_eq!(row.detail, individual.detail, "{id}");
            let explanation = row.explanation.as_deref().unwrap();
            assert!(explanation.contains(reported), "{id}");
            assert!(explanation.contains(&individual.detail), "{id} {explanation}");
        }
        if id.starts_with("team:") {
            take(&mut ctrl, "pick:researcher:codex:gpt-5.4:high:parent");
        }
        take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
        let choice = staged(&ctrl);
        let details = choice.details();
        assert_eq!(
            details.matches("Full access").count(),
            choice.members.len(),
            "{details}"
        );
        assert!(!details.contains("The parent’s access"), "{details}");
    }
}

#[test]
fn a_planning_reviewer_can_return_when_its_model_cannot_take_fresh_work_in_auto() {
    let mut ctrl = start("Check @return");
    let mut saved = catalog();
    saved.members[0].mode = Some("plan".into());
    let mut targets = sample_delegate_targets();
    targets[0].status = crowbar_protocol::lever::DelegateStatus::IncompatibleAccess;
    targets[0].detail = Some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO.into());
    targets[0].models.clear();
    targets[0].mode = None;
    targets[0].access = None;
    ctrl.handle_event(AgentEvent::DelegateTargets {
        saved: Some(Box::new(saved)),
        key: ctrl.state().delegate_targets_key(),
        parent_mode: "auto".into(),
        capacity: None,
        targets,
    });
    take(&mut ctrl, "return:child-one");
    let returning = staged(&ctrl);
    assert_eq!(returning.members[0].mode.as_deref(), Some("plan"));
    assert_eq!(returning.members[0].continue_child.as_deref(), Some("child-one"));
}

#[test]
fn a_planning_reviewer_shows_its_own_mode_when_the_parent_has_full_access() {
    let mut ctrl = start("Check @return");
    let mut saved = catalog();
    saved.members[0].mode = Some("plan".into());
    ctrl.handle_event(AgentEvent::DelegateTargets {
        saved: Some(Box::new(saved)),
        key: ctrl.state().delegate_targets_key(),
        parent_mode: "full-access".into(),
        capacity: None,
        targets: sample_delegate_targets(),
    });
    let menu = ctrl.render_snapshot().menu.unwrap();
    let row = menu.items.iter().find(|item| item.id == "return:child-one").unwrap();
    let shown = format!("{} {}", row.detail, row.explanation.as_deref().unwrap());
    assert!(row.access_mismatch.is_none());
    assert!(shown.contains("Plan") && !shown.contains("Full access"), "{shown}");
    take(&mut ctrl, "return:child-one");
    assert!(staged(&ctrl).details().contains("Plan"));
}

#[test]
fn a_file_role_and_skill_with_the_same_name_can_be_used_and_removed_independently() {
    let draft = "Check @\"/tmp/reviewer\" ";
    let mut ctrl = start(&format!("{draft}@reviewer"));
    take(&mut ctrl, "role:reviewer");
    take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
    assert_eq!(ctrl.current_draft(), draft);
    let pick = staged(&ctrl);
    assert_eq!(
        pick.members[0].source.as_ref().unwrap().to_string(),
        "global/roles/reviewer.md"
    );
    assert!(pick.members[0].continue_child.is_none());
    assert!(pick.team.is_none());
    manage(&mut ctrl);
    let removed = take(&mut ctrl, "team-action:remove");
    assert!(removed.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(ctrl.render_snapshot().staged_delegate.is_none());
    assert_eq!(ctrl.current_draft(), draft);
    ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-parent".into()),
        instance: None,
        known: true,
        commands: vec![CommandInfo {
            kind: CommandKind::Skill,
            name: "reviewer".into(),
            ..Default::default()
        }],
    });
    ctrl.handle_intent(AgentIntent::DraftChanged(format!("{draft}$rev")));
    take(&mut ctrl, "skill:reviewer");
    assert_eq!(ctrl.current_draft(), format!("{draft}$reviewer "));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(
            &effects,
            |cmd| matches!(cmd,AgentCommand::Send{text,delegate:None,..} if text==&format!("{draft}$reviewer"))
        ),
        "{effects:?}"
    );
}

#[test]
fn a_team_keeps_the_draft_on_back_and_changes_only_the_chosen_member_for_this_message() {
    let draft = "Check the proofs ";
    let mut ctrl = start(&format!("{draft}@second-look"));
    take(&mut ctrl, "team:second-look");
    take(&mut ctrl, "pick:researcher:codex:gpt-5.4:high:parent");
    let back = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), format!("{draft}@second-look"));
    assert!(ctrl.menu().unwrap().title.unwrap().contains("researcher"));
    take(&mut ctrl, "pick:researcher:codex:gpt-5.4:low:parent");
    take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
    let first = staged(&ctrl);
    assert_eq!(first.team.as_deref(), Some("second-look"));
    assert_eq!(first.members[1].blob.as_deref(), Some("b".repeat(40).as_str()));
    assert_eq!(first.members.len(), 2);
    assert_eq!(ctrl.current_draft(), draft);
    manage(&mut ctrl);
    take(&mut ctrl, "member:reviewer");
    take(&mut ctrl, "team-action:back");
    assert_eq!(staged(&ctrl), first);
    take(&mut ctrl, "member:reviewer");
    take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:low:parent");
    let next = staged(&ctrl);
    assert_eq!(next.members[0], first.members[0]);
    assert_eq!(next.members[1].target.effort, "low");
    assert_eq!(first.members[1].target.effort, "high");
    assert_eq!(ctrl.current_draft(), draft);
    let send = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(
            &send,
            |cmd| matches!(cmd,AgentCommand::Send{text,delegate:Some(delegate),..}
        if text==draft.trim() && matches!(delegate.as_ref(),SendDelegate::Saved {choice} if choice==&next))
        ),
        "{send:?}"
    );
}

#[test]
fn a_return_is_explicit_and_the_same_name_can_start_fresh() {
    let mut ctrl = start("Check again @reviewer");
    take(&mut ctrl, "return:child-one");
    let returning = staged(&ctrl);
    assert_eq!(returning.members[0].continue_child.as_deref(), Some("child-one"));
    assert_eq!(ctrl.current_draft(), "Check again ");
    manage(&mut ctrl);
    take(&mut ctrl, "member:reviewer");
    take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
    let fresh = staged(&ctrl);
    assert!(fresh.members[0].continue_child.is_none());
    assert_eq!(fresh.members[0].target, returning.members[0].target);
    assert_eq!(ctrl.current_draft(), "Check again ");
}

#[test]
fn a_return_keeps_the_teammates_messages_but_a_fresh_start_does_not() {
    let mut ctrl = start("Check again @return");
    let mut saved = catalog();
    saved.members[0].messages = true;
    saved.members[0].access = DelegateAccess::Commands;
    saved.members[0].mode = None;
    let mut targets = sample_delegate_targets();
    targets[0].read_only = Some(crowbar_protocol::lever::ReadOnlyTarget {
        status: crowbar_protocol::lever::DelegateStatus::Available,
        detail: None,
        access: vec![DelegateAccess::Commands],
        models: targets[0].models.clone(),
        messages: true,
    });
    ctrl.handle_event(AgentEvent::DelegateTargets {
        saved: Some(Box::new(saved)),
        key: ctrl.state().delegate_targets_key(),
        parent_mode: "full-access".into(),
        capacity: None,
        targets,
    });
    let menu = ctrl.render_snapshot().menu.unwrap();
    assert!(menu.items[0].detail.contains("Messages on"));
    take(&mut ctrl, "return:child-one");
    assert!(staged(&ctrl).messages);
    manage(&mut ctrl);
    take(&mut ctrl, "team:second-look");
    take(&mut ctrl, "pick:researcher:codex:gpt-5.4:high:parent");
    take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
    assert!(!staged(&ctrl).messages);
}

#[test]
fn ambiguous_or_unavailable_names_do_not_select_a_nearby_choice_or_send() {
    for (name, reason) in [
        ("check", "Choose a role, team or returning teammate"),
        ("blocked", "Repair the role"),
        ("missing", "absent is unavailable"),
    ] {
        let text = format!("Check @{name}");
        let mut ctrl = start(&text);
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            ctrl.state().error().is_some_and(|error| error.contains(reason)),
            "{:?}",
            ctrl.state().error()
        );
        assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
        assert!(ctrl.render_snapshot().staged_delegate.is_none());
        assert_eq!(ctrl.current_draft(), text);
    }
}

#[test]
fn team_management_waits_for_the_choices_before_highlighting_the_first_team() {
    let mut ctrl = connected_parent_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this /team".into()));
    let request = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&request, |cmd| matches!(
        cmd,
        AgentCommand::FetchDelegateTargets { .. }
    )));
    assert!(ctrl.menu().unwrap().items.is_empty());
    offers(&mut ctrl);
    let snapshot = ctrl.render_snapshot();
    let menu = snapshot.menu.unwrap();
    assert_eq!(menu.items[snapshot.highlight].id, "team:second-look");
    let back = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Keep this ");
    assert!(ctrl.menu().is_none());
}

#[test]
fn a_team_named_after_a_control_can_be_chosen_and_removed_by_keyboard() {
    for name in ["settings", "back", "remove"] {
        let mut ctrl = start("Read the change ");
        manage(&mut ctrl);
        take(&mut ctrl, &format!("team:{name}"));
        take(&mut ctrl, "pick:reviewer:codex:gpt-5.4:high:parent");
        assert_eq!(staged(&ctrl).team.as_deref(), Some(name));
        manage(&mut ctrl);
        let ids = ctrl
            .menu()
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), ids.iter().collect::<std::collections::BTreeSet<_>>().len());
        take(&mut ctrl, "team-action:remove");
        assert!(ctrl.render_snapshot().staged_delegate.is_none());
        assert_eq!(ctrl.current_draft(), "Read the change ");
    }
}

#[test]
fn team_management_opens_settings_without_discarding_the_draft() {
    let mut ctrl = start("Keep this ");
    manage(&mut ctrl);
    let settings = take(&mut ctrl, "team-action:settings");
    assert!(
        settings.contains(&AgentEffect::LaunchSettings {
            page: Some("threads".into())
        }),
        "{settings:?}"
    );
    assert_eq!(ctrl.current_draft(), "Keep this ");
}
