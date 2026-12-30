use super::*;
use crowbar_ui::UiPalette;
use crowbar_ui::crowbar_theme::{builtin::builtin_themes, typography::TextSize};

const ENTRY: &str = "Review definitions from a paired machine";
const PROJECT: &str = "Review project/tide/instructions/project.md";
const GLOBAL: &str = "Review global/instructions/style.md";
const INCOMING: &str = "List the fixes first. Include a link to each issue.";

pub(crate) fn inspect(window: &mut VisualTestContext) {
    press(window, ENTRY);
    assert_eq!(focus_name(window), "Sharing address");
    let inspect = format!("Inspect offer from Notebook · {}", "B".repeat(43));
    press(window, &inspect);
    assert_eq!(focus_name(window), "Sharing address");
    assert_window_tree(window).assert_visible(
        Role::Status,
        "Enter the other machine’s IP address and port from fleet share-home.",
    );
    window.simulate_input("127.0.0.1:7143");
    press(window, &inspect);
    assert_eq!(focus_name(window), "Back");
}

#[gpui::test]
fn settings_compares_the_exact_printable_text_and_project_choices(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let text = "Don't use \"force\".\tUse a\\b.";
    assert!(change_elsewhere(&view, window, text).is_some());
    inspect(window);
    press(window, PROJECT);
    assert!(assert_window_tree(window).find(Role::Label, text).is_some());
    press(window, "Skip");
    press(window, "Review project/tide/project.json");
    assert!(
        assert_window_tree(window)
            .find(Role::Label, r#"{"name":"Book","icon":"pencil","pinned":true}"#)
            .is_some()
    );
    press(window, "Skip");
    press(window, "Review project/tide/instructions/check.md");
    let comparison = "Check the release notes before publishing.⟦CR⟧\nUse the literal text \"\\r\" in examples.";
    assert!(assert_window_tree(window).find(Role::Label, comparison).is_some());
}

fn escape(window: &mut VisualTestContext, focus: &str) {
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(focus_name(window), focus);
}

#[gpui::test]
fn immediate_escape_takes_one_step_back_and_leaves_the_selection_intact(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let saved = saved_instructions(&view, window);
    press(window, ENTRY);
    assert_eq!(focus_name(window), "Sharing address");
    let inspect = format!("Inspect offer from Notebook · {}", "B".repeat(43));
    window.simulate_input("127.0.0.1:7143");
    tab_to(window, &inspect);
    window.simulate_keystrokes("enter escape");
    assert_eq!(focus_name(window), "Sharing address");
    assert_eq!(
        assert_window_tree(window)
            .assert_visible(Role::TextInput, "Sharing address")
            .value
            .as_deref(),
        Some("127.0.0.1:7143")
    );
    press(window, &inspect);
    tab_to(window, PROJECT);
    window.simulate_keystrokes("enter escape");
    assert_eq!(focus_name(window), PROJECT);
    assert!(assert_window_tree(window).find(Role::Button, "Replace here").is_none());
    assert_eq!(saved_instructions(&view, window), saved);
}

#[gpui::test]
fn a_new_local_edit_ends_the_comparison_and_a_fresh_review_shows_the_edit(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    inspect(window);
    press(window, PROJECT);
    let updated = "Check the current local release first.";
    assert!(change_elsewhere(&view, window, updated).is_some());
    press(window, "Replace here");
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Status, "The saved definition changed. Review it again.");
    assert!(tree.find(Role::Button, "Replace here").is_none());
    assert_eq!(saved_instructions(&view, window).as_deref(), Some(updated));
    press(window, PROJECT);
    assert!(assert_window_tree(window).find(Role::Label, updated).is_some());
    press(window, "Skip");
    assert_eq!(saved_instructions(&view, window).as_deref(), Some(updated));
}

#[gpui::test]
fn reviewing_a_linked_definition_preserves_a_draft_and_returns_to_the_same_row(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let saved = saved_instructions(&view, window);
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Unfinished. ");
    let draft = field_text(window, INSTRUCTIONS);
    inspect(window);
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, GLOBAL).is_none());
    assert!(tree.find(Role::Button, PROJECT).is_some());
    press(window, PROJECT);
    assert_eq!(focus_name(window), "Back");
    let comparison = assert_window_tree(window);
    assert!(comparison.find(Role::Label, INCOMING).is_some());
    assert!(comparison.find(Role::Button, "Replace here").is_some());
    escape(window, PROJECT);
    assert_eq!(saved_instructions(&view, window), saved);
    press(window, PROJECT);
    press(window, "Replace here");
    assert_eq!(saved_instructions(&view, window).as_deref(), Some(INCOMING));
    press(window, PROJECT);
    let same = assert_window_tree(window);
    assert!(same.find(Role::Button, "Replace here").is_none());
    assert!(same.find(Role::Status, "Already the same. Nothing to save.").is_some());
    escape(window, PROJECT);
    escape(window, "Sharing address");
    escape(window, ENTRY);
    assert_eq!(field_text(window, INSTRUCTIONS), draft);
    assert_eq!(
        instructions_status(window),
        crate::state::instructions::CHANGED_ELSEWHERE
    );
}

#[gpui::test]
fn replacing_a_linked_skill_keeps_the_unfinished_local_draft(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_view, window) = open("project-instructions", cx);
    let field = "Skill in project/release/skills/check/SKILL.md";
    press(window, "Open project/release/skills/check/SKILL.md");
    let original = field_text(window, field);
    let draft = original.replace("its ticket", "the release plan");
    assert_ne!(draft, original);
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input(&draft);
    inspect(window);
    press(window, "Review project/tide/skills/check/SKILL.md");
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Label, &original).is_some());
    let incoming = "---\nname: check\ndescription: Review the release notes.\n---\nCheck each link.";
    assert!(tree.find(Role::Label, incoming).is_some());
    press(window, "Replace here");
    escape(window, "Sharing address");
    escape(window, ENTRY);
    assert_eq!(field_text(window, field), draft);
    assert_eq!(
        instructions_status(window),
        crate::state::instructions::CHANGED_ELSEWHERE
    );
    press(window, "Discard");
    assert_eq!(field_text(window, field), incoming);
}

#[gpui::test]
fn a_paired_save_updates_the_open_role_list_without_asking_for_a_refresh(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_view, window) = open("threads", cx);
    press(window, "Manage roles");
    let edit = "Edit global/roles/style.md";
    assert!(assert_window_tree(window).find(Role::Button, edit).is_none());
    press(window, "General");
    inspect(window);
    press(window, "Review global/roles/style.md");
    press(window, "Save here");
    press(window, "Threads");
    press(window, edit);
    assert_eq!(
        field_text(window, "Role in global/roles/style.md"),
        "Check the references."
    );
}

#[gpui::test]
fn a_paired_role_or_team_save_keeps_the_draft_and_shows_the_new_definition_on_discard(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    for (kind, path, incoming) in [
        ("Role", "global/roles/style.md", "Check the references."),
        ("Team", "global/teams/style.json", r#"{"members":[{"role":"style"}]}"#),
    ] {
        let (_view, window) = open("threads", cx);
        press(window, &format!("Manage {}s", kind.to_lowercase()));
        window.simulate_input("style");
        press(window, "Open or create");
        let field = format!("{kind} in {path}");
        window.simulate_input("Unfinished draft.");
        press(window, "General");
        inspect(window);
        press(window, &format!("Review {path}"));
        press(window, "Save here");
        press(window, "Threads");
        assert_eq!(field_text(window, &field), "Unfinished draft.");
        let warning = "This file changed elsewhere. Discard to read it or save again to replace it.";
        assert!(assert_window_tree(window).find(Role::Status, warning).is_some());
        press(window, "Discard");
        assert_eq!(field_text(window, &field), incoming);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn general_reviews_only_non_project_definitions_and_a_page_change_dismisses_the_review(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    for theme in builtin_themes().into_iter().take(2) {
        let (view, window) = open("general", cx);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.set_palette(
                    UiPalette::from_theme(&theme).with_text_size(TextSize::new(18).unwrap()),
                    cx,
                );
            });
        });
        inspect(window);
        let tree = assert_window_tree(window);
        assert!(tree.find(Role::Button, PROJECT).is_none());
        assert!(tree.find(Role::Button, GLOBAL).is_some());
        press(window, GLOBAL);
        let comparison = assert_window_tree(window);
        assert!(comparison.find(Role::Button, "Save here").is_some());
        let width = 800. * f64::from(window.update(|w, _| w.scale_factor()));
        for control in comparison.controls {
            if let Some(bounds) = control.bounds
                && !control.hidden
            {
                assert!(bounds.x0 >= 0. && bounds.x1 <= width, "{} {bounds:?}", control.name);
            }
        }
        press(window, "Skip");
        assert_eq!(focus_name(window), GLOBAL);
        press(window, GLOBAL);
        click(window, Role::Tab, "Threads");
        click(window, Role::Tab, "General");
        assert!(assert_window_tree(window).find(Role::Button, "Save here").is_none());
        view.read_with(window, |view, _| {
            let Ok(AgentHomeReply::List { paths, .. }) = view.backend.agent_home(AgentHomeRequest::List {}) else {
                panic!()
            };
            assert!(paths.is_empty());
        });
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn long_removals_can_be_read_with_the_keyboard_and_skipped_before_an_explicit_removal(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let path =
        crowbar_protocol::lever::DefinitionPath::try_from("project/release/instructions/old.md".to_owned()).unwrap();
    let text = "Keep this note until the release.\n".repeat(80);
    let home = |window: &mut VisualTestContext, request| view.read_with(window, |v, _| v.backend.agent_home(request));
    let AgentHomeReply::Saved { revision, .. } = home(
        window,
        AgentHomeRequest::Edit {
            path: path.clone(),
            expected: None,
            text: text.clone(),
        },
    )
    .unwrap() else {
        panic!()
    };
    inspect(window);
    let removal = "Review removal project/tide/instructions/old.md";
    press(window, removal);
    window.simulate_keystrokes("end");
    window.run_until_parked();
    assert_window_tree(window).assert_visible(Role::Button, "Remove here");
    window.simulate_keystrokes("home");
    window.run_until_parked();
    assert_window_tree(window).assert_visible(Role::Button, "Back");
    press(window, "Skip");
    assert_eq!(focus_name(window), removal);
    let read = |at| AgentHomeRequest::Read { path: path.clone(), at };
    assert!(home(window, read(None)).is_ok());
    press(window, removal);
    press(window, "Remove here");
    assert!(home(window, read(None)).is_err());
    let AgentHomeReply::Read { text: restored, .. } = home(window, read(Some(revision))).unwrap() else {
        panic!()
    };
    assert_eq!(restored, text);
}
