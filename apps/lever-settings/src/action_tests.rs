// SPDX-License-Identifier: MIT
use crate::backend::LiveEvent;
use crate::gallery::{GalleryBackend, sample_project, state_for_scene};
use crate::state::{PageId, PendingConfirm, ProviderDestination};
use crate::tree_tests::{click, focus_name, tab_to};
use crate::view::LeverSettingsView;
use crowbar_protocol::lever::{ProjectInfo, ProjectScript, ProjectSummary};
use crowbar_ui::assert_window_tree;
use crowbar_ui::crowbar_theme::typography::TextSize;
use gpui::{ClipboardItem, Entity, Role, TestAppContext, VisualTestContext, px, size};
use std::sync::{Arc, MutexGuard};

struct Page<'a> {
    view: Entity<LeverSettingsView>,
    window: &'a mut VisualTestContext,
    backend: Arc<GalleryBackend>,
    live: async_channel::Sender<LiveEvent>,
}

fn page<'a>(scene: &str, cx: &'a mut TestAppContext) -> Page<'a> {
    cx.update(crate::bind_settings_keys);
    let state = state_for_scene(scene).unwrap_or_else(|error| panic!("scene {scene} failed: {error}"));
    let (backend, providers) = GalleryBackend::for_scene(scene);
    let backend = Arc::new(backend);
    let (live, events) = async_channel::unbounded();
    let service = backend.clone();
    let (view, window) = cx.add_window_view(|w, cx| {
        let view = LeverSettingsView::new(state, providers, service, Some(events), None, w, cx);
        crate::gallery_view(view, w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    let mut page = Page {
        view,
        window,
        backend,
        live,
    };
    page.settle();
    page
}

impl Page<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
            self.window.update(gpui::Window::simulate_next_frame);
        }
        self.window.run_until_parked();
    }

    fn saved(&self) -> MutexGuard<'_, ProjectInfo> {
        self.backend
            .actions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn names(&self) -> Vec<String> {
        self.saved().scripts.iter().map(|script| script.name.clone()).collect()
    }

    fn click(&mut self, label: &str) {
        self.reveal(label);
        click(self.window, Role::Button, label);
        self.settle();
    }

    fn reveal(&mut self, label: &str) {
        for _ in 0..80 {
            let tree = assert_window_tree(self.window);
            if tree.controls.iter().any(|c| c.name == label && !c.hidden) {
                return;
            }
            self.window.simulate_keystrokes("tab");
            self.settle();
        }
        panic!("Tab did not reach {label}");
    }

    fn keys(&mut self, keys: &str) {
        self.window.simulate_keystrokes(keys);
        self.settle();
    }

    fn says(&mut self, words: &str) -> bool {
        assert_window_tree(self.window)
            .controls
            .iter()
            .any(|control| control.name.contains(words))
    }

    fn another_window_saves(&mut self, change: impl FnOnce(&mut ProjectInfo)) {
        let mut info = self.saved();
        change(&mut info);
        info.revision.push('*');
        drop(info);
    }

    fn announce(&mut self) {
        self.announce_projects(vec![sample_project()]);
    }

    fn announce_projects(&mut self, projects: Vec<ProjectSummary>) {
        self.live
            .try_send(LiveEvent::Projects(Ok(projects)))
            .unwrap_or_else(|error| panic!("the page stopped listening: {error}"));
        self.settle();
    }
}

#[gpui::test]
fn the_keyboard_adds_a_named_action_and_returns_to_add_without_running_or_trusting_it(cx: &mut TestAppContext) {
    let mut page = page("project-actions-empty", cx);
    assert!(page.says("Name a command such as Build PDF"));
    tab_to(page.window, "Add action");
    page.keys("enter");
    assert_eq!(focus_name(page.window), "Action name");
    page.window.simulate_input("  Build PDF ");
    page.keys("tab");
    assert_eq!(focus_name(page.window), "Command");
    page.window.simulate_input("make pdf");
    tab_to(page.window, "Folder");
    page.keys("enter tab tab enter");
    assert_eq!(focus_name(page.window), "Folder");
    tab_to(page.window, "Run this action after creating a copy");
    page.keys("space");
    assert!(page.says("The switch trusts nothing."));
    tab_to(page.window, "Save action");
    page.keys("enter");
    assert_eq!(
        page.saved().scripts,
        [ProjectScript {
            id: "action-1".into(),
            name: "Build PDF".into(),
            command: "make pdf".into(),
            icon: None,
            folder: Some("/projects/manual".into()),
            run_on_copy_create: true,
        }]
    );
    assert_eq!(page.saved().trusted_setup.as_deref(), Some(&[][..]));
    assert_eq!(focus_name(page.window), "Add action");
    assert!(!page.says("action-1"));
}

#[gpui::test]
fn actions_move_switch_and_come_back_after_removal_and_an_edit_revokes_their_trust(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    assert!(page.says("Revoke Build PDF in /copies/c-release/release"));
    page.click("Move Build PDF down");
    assert_eq!(page.names(), ["Run tests", "Build PDF"]);
    assert_eq!(focus_name(page.window), "Move Build PDF up");
    page.reveal("Run Run tests after creating a copy");
    click(page.window, Role::Switch, "Run Run tests after creating a copy");
    page.settle();
    assert!(page.saved().scripts[0].run_on_copy_create);
    assert_eq!(page.saved().trusted_setup.as_ref().unwrap().len(), 1);
    page.click("Remove Build PDF");
    assert_eq!(page.names(), ["Run tests"]);
    assert_eq!(focus_name(page.window), "Undo");
    assert!(!page.says("Revoke"));
    page.keys("enter");
    assert_eq!(page.names(), ["Run tests", "Build PDF"]);
    assert_eq!(page.saved().scripts[1].id, "pdf");
    assert_eq!(page.saved().trusted_setup.as_deref(), Some(&[][..]));
}

#[gpui::test]
fn revoking_a_trusted_copy_keeps_the_action(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.click("Revoke Build PDF in /copies/c-release/release");
    assert_eq!(page.saved().trusted_setup.as_deref(), Some(&[][..]));
    assert_eq!(page.names(), ["Build PDF", "Run tests"]);
    assert!(!page.says("Trusted copies"));
}

#[gpui::test]
fn a_change_elsewhere_keeps_the_typed_text_and_waits_for_another_save(cx: &mut TestAppContext) {
    for announced in [true, false] {
        let mut page = page("project-actions", cx);
        page.click("Edit Build PDF");
        page.keys("tab end");
        page.window.simulate_input(" --fast");
        page.another_window_saves(|info| {
            info.scripts[0].command = "make pdf --slow".into();
            info.scripts[1].name = "Check everything".into();
        });
        if announced {
            page.announce();
        } else {
            page.click("Save action");
        }
        let typed = "make pdf && cp build/manual.pdf ~/Documents/ --fast";
        assert_eq!(
            page.saved().scripts[0].command,
            "make pdf --slow",
            "announced: {announced}"
        );
        assert!(page.says("Your text is kept."));
        assert!(page.says("Saved now: Build PDF: make pdf --slow in /projects/tide/release"));
        page.view.read_with(page.window, |view, _| {
            assert_eq!(view.projects.actions.form.as_ref().unwrap().script.command, typed);
        });
        page.click("Save again");
        assert_eq!(page.saved().scripts[0].command, typed);
        assert_eq!(page.names(), ["Build PDF", "Check everything"]);
        page.window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_starting_choice_changed_elsewhere_is_no_conflict_for_an_open_action(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.click("Edit Build PDF");
    page.keys("tab end");
    page.window.simulate_input(" --fast");
    page.another_window_saves(|info| {
        info.defaults.switches.insert("fast".into(), true);
    });
    page.announce();
    assert!(!page.says("The project changed"));
    page.click("Save action");
    assert_eq!(
        page.saved().scripts[0].command,
        "make pdf && cp build/manual.pdf ~/Documents/ --fast"
    );
    assert!(page.saved().defaults.switches["fast"]);
}

#[gpui::test]
fn an_action_removed_elsewhere_is_added_again_only_by_another_save(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.click("Edit Build PDF");
    page.window.simulate_input(" draft");
    page.another_window_saves(|info| {
        info.scripts.remove(0);
    });
    page.announce();
    assert!(page.says("This action was removed. Saving adds it again."));
    assert_eq!(page.names(), ["Run tests"]);
    page.click("Save again");
    assert_eq!(page.names(), ["Run tests", "Build PDF draft"]);
}

#[gpui::test]
fn a_change_elsewhere_stops_a_move_or_a_removal_from_overwriting_it(cx: &mut TestAppContext) {
    for control in ["Move Build PDF down", "Remove Build PDF"] {
        let mut page = page("project-actions", cx);
        page.another_window_saves(|info| info.scripts[1].command = "make check".into());
        page.click(control);
        assert!(page.says("nothing was saved"), "{control}");
        assert_eq!(page.names(), ["Build PDF", "Run tests"]);
        assert_eq!(page.saved().scripts[1].command, "make check");
        page.window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn unsaved_text_survives_escape_another_page_and_a_close_request(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.click("Edit Build PDF");
    page.keys("escape");
    assert_eq!(focus_name(page.window), "Edit Build PDF");
    page.keys("enter");
    page.window.simulate_input(" for print");
    page.keys("escape");
    assert!(page.says("Save or cancel the open action first."));
    click(page.window, Role::Tab, "General");
    click(page.window, Role::Tab, "Projects");
    page.settle();
    let closes = page.view.update(page.window, |view, cx| {
        cx.notify();
        view.request_close(cx)
    });
    assert!(!closes);
    page.settle();
    assert!(page.says("You have unsaved project action edits."));
    page.keys("escape");
    page.view.read_with(page.window, |view, _| {
        assert_eq!(
            view.projects.actions.form.as_ref().unwrap().script.name,
            "Build PDF for print"
        );
    });
    page.click("Cancel");
    assert_eq!(page.names(), ["Build PDF", "Run tests"]);
    assert!(page.view.update(page.window, |view, cx| view.request_close(cx)));
}

#[gpui::test]
fn closing_and_leaving_wait_for_an_action_that_is_still_saving(cx: &mut TestAppContext) {
    use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};
    let page = page("project-actions", cx);
    let mut saving = |on: bool| {
        page.view.update_in(page.window, |view, window, cx| {
            view.projects.actions.saving = on;
            let closes = view.request_close(cx);
            let request = ControlRequest::Navigate {
                target: Some("general".into()),
                trial_invitation: None,
            };
            (closes, view.handle_external_navigation(request, window, cx))
        })
    };
    let went = |outcome| ControlReply::Ok { outcome };
    assert_eq!(saving(true), (false, went(NavigateOutcome::BlockedByDraft)));
    assert_eq!(saving(false), (true, went(NavigateOutcome::Navigated)));
}

#[gpui::test]
fn an_action_whose_folder_left_the_project_can_be_given_another_and_saved(cx: &mut TestAppContext) {
    let mut page = page("project-actions-empty", cx);
    page.another_window_saves(|info| {
        info.scripts.push(ProjectScript {
            id: "pdf".into(),
            name: "Build PDF".into(),
            command: "make pdf".into(),
            icon: None,
            folder: Some("/projects/before".into()),
            run_on_copy_create: false,
        });
    });
    page.saved().folders.clear();
    page.announce();
    assert!(page.says("/projects/before"));
    page.click("Edit Build PDF");
    page.window.simulate_input(" again");
    page.click("Save action");
    assert!(page.says("The chosen folder is no longer in this project."));
    tab_to(page.window, "Folder");
    page.keys("enter tab enter");
    page.click("Save action");
    assert_eq!(page.names(), ["Build PDF again"]);
    assert_eq!(page.saved().scripts[0].folder, None);
}

#[gpui::test]
fn a_long_command_is_shown_whole_and_too_long_a_one_is_explained(cx: &mut TestAppContext) {
    let mut page = page("project-actions-empty", cx);
    page.click("Add action");
    page.window.simulate_input("Build PDF");
    page.keys("tab");
    let long = "make chapter ".repeat(12);
    page.window.write_to_clipboard(ClipboardItem::new_string(long.clone()));
    page.keys("ctrl-v");
    assert!(page.says(&format!("Whole command: {}", long.trim())));
    page.window
        .write_to_clipboard(ClipboardItem::new_string("x".repeat(4097)));
    page.keys("ctrl-a ctrl-v");
    assert!(page.says("Shorten the command to 4 KB"));
    let tree = assert_window_tree(page.window);
    assert!(tree.find(Role::Button, "Save action").unwrap().disabled);
}

#[gpui::test]
fn sixteen_actions_leave_nothing_to_add_and_every_control_fits_with_large_text(cx: &mut TestAppContext) {
    let mut page = page("project-actions-empty", cx);
    page.another_window_saves(|info| {
        info.scripts.extend((0..16).map(|n| ProjectScript {
            id: format!("a{n}"),
            name: format!("Prepare the illustrated edition {n}"),
            command: "make print-edition ".repeat(8).trim().into(),
            icon: None,
            folder: None,
            run_on_copy_create: false,
        }));
    });
    page.announce();
    for text in [11, 20] {
        page.view.update(page.window, |view, cx| {
            view.palette = view.palette.with_text_size(TextSize::new(text).unwrap());
            view.sync_input_palettes(cx);
            cx.notify();
        });
        page.settle();
        let tree = assert_window_tree(page.window);
        assert!(tree.find(Role::Button, "Add action").unwrap().disabled);
        assert!(tree.crossings().is_empty());
    }
    assert!(page.says("A project can have 16 actions."));
}

fn another_project() -> ProjectSummary {
    ProjectSummary {
        id: "another".into(),
        name: "Another".into(),
        primary: "/projects/another".into(),
        ..sample_project()
    }
}

#[gpui::test]
fn text_for_an_action_whose_project_is_gone_stays_readable_and_can_be_left(cx: &mut TestAppContext) {
    for remaining in [vec![another_project()], Vec::new()] {
        let mut page = page("project-actions", cx);
        page.click("Edit Build PDF");
        page.window.simulate_input(" for print");
        page.announce_projects(remaining.clone());
        assert!(page.says("This project is no longer available, so this action can’t be saved."));
        assert!(page.says("Action name"));
        page.reveal("Cancel");
        assert!(
            assert_window_tree(page.window)
                .find(Role::Button, "Save action")
                .unwrap()
                .disabled
        );
        page.view.read_with(page.window, |view, _| {
            assert_eq!(
                view.projects.actions.form.as_ref().unwrap().script.name,
                "Build PDF for print"
            );
        });
        page.click("Cancel");
        if !remaining.is_empty() {
            tab_to(page.window, "Project");
            page.keys("enter tab enter");
            page.view.read_with(page.window, |view, _| {
                assert_eq!(view.projects.selected.as_deref(), Some("another"));
            });
        }
        assert!(page.view.update(page.window, |view, cx| view.request_close(cx)));
        page.window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn escape_reaches_the_close_question_when_the_unsaved_action_is_not_on_screen(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.click("Edit Build PDF");
    page.window.simulate_input(" for print");
    page.live
        .try_send(LiveEvent::Disconnected("Lever is offline.".into()))
        .unwrap_or_else(|error| panic!("the page stopped listening: {error}"));
    page.settle();
    page.keys("escape");
    assert!(page.says("You have unsaved project action edits."));
}

#[gpui::test]
fn discarding_provider_edits_keeps_an_unsaved_action(cx: &mut TestAppContext) {
    let mut page = page("project-actions", cx);
    page.announce_projects(vec![sample_project(), another_project()]);
    page.click("Edit Build PDF");
    page.window.simulate_input(" for print");
    page.view.update(page.window, |view, cx| {
        view.state.page = PageId::Providers;
        view.state.confirm = Some(PendingConfirm::DiscardUnsavedProvider {
            target: ProviderDestination::Project("another".into()),
        });
        cx.notify();
    });
    page.settle();
    page.click("Discard edits");
    assert!(page.says("Save or cancel the open action first."));
    page.view.read_with(page.window, |view, _| {
        assert_eq!(view.state.page, PageId::Projects);
        assert_eq!(view.projects.current().unwrap().id, sample_project().id);
        assert_eq!(
            view.projects.actions.form.as_ref().unwrap().script.name,
            "Build PDF for print"
        );
    });
}
