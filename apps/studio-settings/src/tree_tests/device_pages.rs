use super::compact::{focused, resize, visible, wheel};
use super::tests::{click_control, fake_backends, keypress};
use crate::{Settings, pages::PageId};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext};

fn one_refresh(cx: &mut VisualTestContext) {
    let tree = assert_window_tree(cx);
    let buttons = tree
        .controls
        .iter()
        .filter(|c| c.role == Role::Button && c.name == "Refresh")
        .count();
    assert_eq!(buttons, 1);
    visible(cx, Role::Button, "Refresh");
    let refresh = tree.find(Role::Button, "Refresh").unwrap();
    let top = cx.update(|w, _| {
        let height = if crate::layout::Layout::fit(w) == crate::layout::Layout::Compact {
            crate::layout::Layout::ACTIONS
        } else {
            52.
        };
        f64::from((f32::from(w.viewport_size().height) - height) * w.scale_factor())
    });
    assert!(refresh.bounds.unwrap().y0 >= top);
}

#[gpui::test]
fn one_refresh_stays_in_the_footer_on_each_system_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for page in PageId::ALL.into_iter().skip(1).rev() {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page.label());
        one_refresh(cx);
        let wide = assert_window_tree(cx);
        let title = wide.controls.iter().find(|c| c.role == Role::Heading).unwrap();
        resize(cx, 213., 133.);
        one_refresh(cx);
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Button, &format!("Settings pages: {}", page.label()))
                .is_some()
        );
        assert!(tree.find(Role::Heading, &title.name).is_none());
        if matches!(page, PageId::Input | PageId::Power) {
            assert!(
                tree.find(Role::Status, "Live via Fulcrum")
                    .or_else(|| tree.find(Role::Status, "Saved locally"))
                    .is_some()
            );
        }
        assert!(tree.find(Role::Button, "Undo").is_none());
        assert!(tree.find(Role::Button, "Apply changes").is_none());
    }
}

#[gpui::test]
fn refresh_by_click_or_f5_rereads_the_active_page(cx: &mut TestAppContext) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let collect = backends.collect_system_info;
    backends.collect_system_info = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        collect()
    });
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    keypress(cx, "f5");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Refresh").unwrap().id);
    keypress(cx, "ctrl-l");
    keypress(cx, "f5");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    keypress(cx, "escape");
    keypress(cx, "f5");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[gpui::test]
fn the_display_draft_owns_the_footer_until_it_is_undone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    keypress(cx, "f5");
    resize(cx, 213., 133.);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Refresh").is_none());
    assert!(!tree.find(Role::Button, "Apply changes").unwrap().disabled);
    visible(cx, Role::Button, "Undo");
    visible(cx, Role::Button, "Apply changes");
    click_control(cx, Role::Button, "Undo");
    one_refresh(cx);
    assert!(assert_window_tree(cx).find(Role::Button, "Apply changes").is_none());
    keypress(cx, "ctrl-l");
    visible(cx, Role::Tab, "Displays");
}

#[gpui::test]
fn a_read_in_progress_and_a_failure_share_the_footer_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    let message = "The system summary could not be read.";
    view.update(cx, |this, cx| {
        this.pages.about.state.async_state.finish_load_failed(message);
        cx.notify();
    });
    cx.run_until_parked();
    one_refresh(cx);
    visible(cx, Role::Status, message);
    click_control(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Status, message).is_none());
    resize(cx, 213., 133.);
    view.update(cx, |this, cx| {
        assert!(this.pages.about.state.begin_refresh());
        cx.notify();
    });
    cx.run_until_parked();
    keypress(cx, "f5");
    let reading = assert_window_tree(cx);
    assert!(reading.find(Role::Button, "Refresh").unwrap().disabled);
    visible(cx, Role::Status, "Reading details…");
    view.update(cx, |this, cx| {
        this.pages.about.state.async_state.finish_load_failed(message);
        cx.notify();
    });
    cx.run_until_parked();
    one_refresh(cx);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, message);
    click_control(cx, Role::Button, "Refresh");
    one_refresh(cx);
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    keypress(cx, "ctrl-l");
    visible(cx, Role::Tab, "About");
}

#[gpui::test]
fn a_failed_display_draft_cannot_be_discarded_by_an_error_action(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    let message = "The display did not accept the requested scale.";
    view.update(cx, |this, cx| {
        this.pages
            .displays
            .state
            .async_state
            .finish_mutation_err(message, "Display changes not applied.");
        cx.notify();
    });
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").is_none());
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Refresh").is_none());
    keypress(cx, "f5");
    keypress(cx, "escape");
    assert!(cx.read(|cx| view.read(cx).pages.displays.state.dirty()));
    click_control(cx, Role::Button, "Undo");
    one_refresh(cx);
}

#[gpui::test]
fn an_initial_display_error_offers_a_retry_until_a_read_succeeds(cx: &mut TestAppContext) {
    use crate::displays::DisplayError;
    use crate::pages::displays::DisplaysState;

    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    view.update(cx, |this, _| {
        let mut state = DisplaysState::new();
        let previous = state.begin_refresh().unwrap();
        state.finish_refresh(Err(DisplayError::Failed("No reply".into())), previous.as_deref());
        this.pages.displays.state = state;
    });
    click_control(cx, Role::Tab, "Displays");
    let retry = "Choose Refresh to read display settings again.";
    visible(cx, Role::Status, retry);
    visible(cx, Role::Status, "No reply");
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Could not read display settings.\nNo reply");
    keypress(cx, "f5");
    one_refresh(cx);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, retry).is_none());
    assert!(tree.find(Role::Button, "Error details").is_none());
    visible(cx, Role::Status, "Up to date");
}

#[gpui::test]
fn compact_display_errors_explain_an_unverified_partial_apply_through_undo(cx: &mut TestAppContext) {
    use crate::displays::{DisplayError, PartialApply};
    use crate::fulcrum::FulcrumControl;
    use crowbar_actions::displays::{OutputDraft, OutputInfo};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    struct PartialDisplays {
        outputs: Mutex<Vec<OutputInfo>>,
        unread: AtomicBool,
    }

    impl FulcrumControl for PartialDisplays {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            if self.unread.swap(false, Ordering::SeqCst) {
                return Err(DisplayError::Failed("No reply".into()));
            }
            Ok(self.outputs.lock().unwrap().clone())
        }

        fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
            assert!(
                live.iter()
                    .zip(drafts)
                    .all(|(output, draft)| !draft.matches_output(output))
            );
            self.outputs.lock().unwrap()[0].scale = drafts[0].scale;
            self.unread.store(true, Ordering::SeqCst);
            Err(PartialApply {
                applied: vec![live[0].name.clone()],
                error: DisplayError::Failed("Mode rejected".into()),
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.fulcrum = Arc::new(PartialDisplays {
        outputs: Mutex::new(backends.fulcrum.fetch_outputs().unwrap()),
        unread: AtomicBool::new(false),
    });
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    click_control(cx, Role::RadioButton, "Display HDMI-A-1");
    super::displays::change_scale(cx, "125%");
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Apply changes");
    let details = |cx: &mut VisualTestContext| {
        let tree = capture_window_tree(cx).unwrap();
        let button = assert_window_tree(cx).find(Role::Button, "Error details").unwrap().id;
        let node = tree.nodes.iter().find(|(id, _)| *id == button).unwrap();
        let description = node.1.description().unwrap().to_owned();
        click_control(cx, Role::Button, "Error details");
        let report = assert_window_tree(cx);
        let alert = report
            .controls
            .iter()
            .find(|control| control.role == Role::Alert)
            .unwrap();
        assert_eq!(alert.name, description);
        alert.name.clone()
    };
    assert_eq!(
        super::displays::summary_description(cx, "HDMI-A-1, 125%, 1920×1080 · 60 Hz").as_deref(),
        Some("Pending changes. Unverified · 100%")
    );
    let applied = details(cx);
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").is_none());
    keypress(cx, "end");
    keypress(cx, "escape");
    click_control(cx, Role::Button, "Undo");
    one_refresh(cx);
    let undone = details(cx);
    click_control(cx, Role::Button, "Refresh");
    focused(cx, Role::Button, "Settings pages: Displays");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    visible(cx, Role::Status, "Up to date");
    cx.read(|cx| {
        let state = &view.read(cx).pages.displays.state;
        let data = state.async_state.value().unwrap();
        assert_eq!((data.outputs[0].scale, data.outputs[1].scale), (180, 120));
        assert!(!state.dirty());
    });
    assert_eq!(undone, "Could not read display settings.\nMode rejected");
    assert_eq!(
        applied,
        "Applied to DP-1. Could not read the displays again to check the rest.\nMode rejected"
    );
}

fn about_error_details<'a>(cx: &'a mut TestAppContext, dir: &tempfile::TempDir) -> &'a mut VisualTestContext {
    let (paths, backends) = fake_backends(dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    resize(cx, 213., 133.);
    view.update(cx, |this, cx| {
        this.pages.about.state.async_state.finish_load_failed("Unavailable");
        cx.notify();
    });
    cx.run_until_parked();
    click_control(cx, Role::Button, "Error details");
    cx
}

#[gpui::test]
fn the_refresh_key_retries_a_system_error_from_its_details(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let cx = about_error_details(cx, &dir);
    keypress(cx, "f5");
    one_refresh(cx);
    focused(cx, Role::Button, "Settings pages: About");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
}

#[gpui::test]
fn widening_error_details_keeps_focus_on_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let cx = about_error_details(cx, &dir);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Refresh");
    resize(cx, 980., 720.);
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "enter");
    assert!(assert_window_tree(cx).find(Role::Status, "Unavailable").is_none());
}

#[gpui::test]
fn refreshing_after_undo_shows_the_display_read_in_progress(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    click_control(cx, Role::Button, "Undo");
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "Display changes reset.");
    view.update(cx, |this, cx| {
        assert!(this.pages.displays.state.begin_refresh().is_some());
        cx.notify();
    });
    cx.run_until_parked();
    visible(cx, Role::Status, "Reading displays…");
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").unwrap().disabled);
}

fn tab_to_natural_scrolling(cx: &mut VisualTestContext) {
    for label in [
        "Keyboard layout: English (US)",
        "Repeat rate: 25 keys/s",
        "Repeat delay: 200 ms",
        "Pointer speed: Default",
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Button, label);
    }
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Natural scrolling");
}

fn natural_in_view(cx: &mut VisualTestContext) -> bool {
    let tree = assert_window_tree(cx);
    let switch = tree.find(Role::Switch, "Natural scrolling").unwrap();
    let refresh = tree.find(Role::Button, "Refresh").unwrap().bounds.unwrap();
    let top = tree
        .find(Role::Button, "Settings pages: Input")
        .unwrap()
        .bounds
        .unwrap()
        .y1;
    switch
        .bounds
        .is_some_and(|b| !switch.hidden && b.y0 >= top && b.y1 <= refresh.y0)
}

#[gpui::test]
fn page_keys_scroll_the_contents_without_moving_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 640., 240.);
    let refresh = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .find(Role::Button, "Refresh")
            .unwrap()
            .bounds
            .unwrap()
    };
    let initial = refresh(cx);
    assert!(!natural_in_view(cx));
    for (down, up) in [
        ("end", "home"),
        ("pagedown", "pageup"),
        ("shift-pagedown", "shift-pageup"),
    ] {
        for _ in 0..8 {
            keypress(cx, down);
            if natural_in_view(cx) {
                break;
            }
        }
        assert!(natural_in_view(cx), "{down}");
        assert_eq!(refresh(cx), initial);
        keypress(cx, up);
        assert!(!natural_in_view(cx), "{up}");
        keypress(cx, "home");
        assert_eq!(refresh(cx), initial);
    }
    focused(cx, Role::Button, "Settings pages: Input");
    keypress(cx, "end");
    keypress(cx, "ctrl-l");
    keypress(cx, "end");
    focused(cx, Role::Tab, "Storage");
    keypress(cx, "escape");
    assert!(natural_in_view(cx));
    keypress(cx, "ctrl-l");
    keypress(cx, "down");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Settings pages: Power");
    let tree = assert_window_tree(cx);
    let scope = tree
        .find(Role::Status, "Live via Fulcrum")
        .or_else(|| tree.find(Role::Status, "Saved locally"))
        .unwrap();
    visible(cx, Role::Status, &scope.name);
}

#[gpui::test]
fn the_page_thumb_and_wheel_can_browse_away_from_a_focused_switch(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 640., 240.);
    let start = point(px(632.), px(43.));
    let end = point(px(567.), px(209.));
    cx.simulate_mouse_move(start, None, Modifiers::none());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(natural_in_view(cx));
    wheel(cx, 24.);
    assert!(!natural_in_view(cx));
    tab_to_natural_scrolling(cx);
    assert!(natural_in_view(cx));
    wheel(cx, 24.);
    assert!(!natural_in_view(cx));
    wheel(cx, -24.);
    assert!(natural_in_view(cx));
    one_refresh(cx);
}

#[gpui::test]
fn tab_reveals_each_storage_control_above_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = super::storage::open(cx, &dir, |_| {});
    resize(cx, 640., 222.);
    for (role, name) in [
        (Role::TextInput, "Snapshot name"),
        (Role::Button, "Create snapshot…"),
        (Role::Button, "Restore snapshot pre-upgrade"),
        (Role::Button, "Refresh"),
    ] {
        keypress(cx, "tab");
        focused(cx, role, name);
        if role == Role::TextInput {
            keypress(cx, "home");
            keypress(cx, "end");
            focused(cx, role, name);
        }
    }
    keypress(cx, "home");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Restore snapshot pre-upgrade");
}

#[gpui::test]
fn a_switch_scrolled_out_of_sight_cannot_be_activated_by_enter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 640., 240.);
    let before = cx.read(|cx| view.read(cx).pages.input.state.current());
    tab_to_natural_scrolling(cx);
    wheel(cx, 24.);
    assert!(!natural_in_view(cx));
    keypress(cx, "enter");
    assert_eq!(cx.read(|cx| view.read(cx).pages.input.state.current()), before);
    assert!(!natural_in_view(cx));
    tab_to_natural_scrolling(cx);
    keypress(cx, "home");
    assert!(!natural_in_view(cx));
    keypress(cx, "space");
    assert_eq!(cx.read(|cx| view.read(cx).pages.input.state.current()), before);
    assert!(!natural_in_view(cx));
}

#[gpui::test]
fn a_short_device_page_can_still_drag_its_thumb_to_the_end(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for height in [88., 94., 100., 133.] {
        resize(cx, 316., height);
        keypress(cx, "home");
        let area = scroll.bounds();
        let start = point(area.right() - px(8.), area.top() + px(9.));
        let end = point(start.x, area.bottom());
        assert!(scroll.max_offset().y > px(0.));
        assert_eq!(scroll.offset().y, px(0.));
        cx.simulate_mouse_move(start, None, Modifiers::none());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(scroll.offset().y, -scroll.max_offset().y, "height {height}");
        one_refresh(cx);
    }
}

#[gpui::test]
fn refresh_keeps_focus_off_a_replacement_for_the_selected_snapshot(cx: &mut TestAppContext) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let collect = backends.collect_storage;
    let reads = AtomicUsize::new(0);
    backends.collect_storage = Arc::new(move || {
        let mut report = collect()?;
        let snapshots = &mut report.inventory.as_mut().unwrap().snapshots;
        match reads.fetch_add(1, Ordering::SeqCst) {
            0 => (),
            1 => snapshots[0].label = "after-update".into(),
            2 => snapshots[0].label = "after-restart".into(),
            3 => snapshots.clear(),
            _ => report.inventory = Err("The snapshot list could not be read.".into()),
        }
        Ok(report)
    });
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Storage");
    resize(cx, 640., 222.);
    for _ in 0..3 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Restore snapshot pre-upgrade");
    keypress(cx, "f5");
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(report.find(Role::Button, "Restore snapshot pre-upgrade").is_none());
    let replacement = report.find(Role::Button, "Restore snapshot after-update").unwrap();
    assert_ne!(tree.focus, replacement.id, "Refresh put focus on another snapshot");
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Restore snapshot after-update");
    let tab_back_during_refresh = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.reload(&crate::Reload, window, cx);
                window.focus_prev(cx);
            });
        });
        cx.run_until_parked();
    };
    tab_back_during_refresh(cx);
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let replacement = report.find(Role::Button, "Restore snapshot after-restart").unwrap();
    assert_ne!(
        tree.focus, replacement.id,
        "Shift+Tab during Refresh focused another snapshot"
    );
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Restore snapshot after-restart");
    keypress(cx, "f5");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Restore snapshot after-restart")
            .is_none()
    );
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Create snapshot…");
    tab_back_during_refresh(cx);
    assert!(assert_window_tree(cx).find(Role::TextInput, "Snapshot name").is_none());
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "ctrl-l");
    focused(cx, Role::Tab, "Storage");
}

#[test]
fn the_first_lines_of_system_pages_leave_room_for_the_scrollbar() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (page, label) in [("Default Apps", "Web Browser"), ("Displays", "Display summary")] {
        resize(cx, 980., 720.);
        click_control(cx, Role::Tab, page);
        for width in [209., 213., 284., 316., 456., 640.] {
            resize(cx, width, 133.);
            let line = cx.debug_bounds(label).unwrap();
            assert!(line.right() <= gpui::px(width - 16.), "{label} at {width}: {line:?}");
            assert!(line.size.height > gpui::px(0.));
        }
    }
}

#[test]
fn the_display_status_fits_beside_the_actions_in_a_compact_window() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    for draft in [true, false] {
        if draft {
            super::displays::change_scale(cx, "150%");
        } else {
            keypress(cx, "ctrl-z");
            keypress(cx, "f5");
        }
        for width in [209., 213., 284.] {
            resize(cx, width, 133.);
            compact_status_fits(
                cx,
                if draft {
                    "Pending display changes · not applied"
                } else {
                    "Display settings up to date"
                },
            );
        }
    }
}

pub(super) fn compact_status_fits(cx: &mut VisualTestContext, description: &str) {
    use gpui::{TextRun, font, px};
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let status = report.controls.iter().find(|c| c.role == Role::Status).unwrap();
    let caption = &status.name;
    let needed = cx.update(|w, _| {
        let run = TextRun {
            font: font(crowbar_ui::FONT_UI),
            len: caption.len(),
            ..Default::default()
        };
        let line = w
            .text_system()
            .shape_line(caption.clone().into(), px(12.), &[run], None);
        f64::from(f32::from(line.width()) * w.scale_factor())
    });
    let available = status.bounds.unwrap().width();
    assert!(available >= needed, "{caption} needs {needed}, has {available}");
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == status.id).unwrap();
    assert_eq!(node.description(), Some(description));
}

fn remove_focused_adapter(cx: &mut TestAppContext, page: &str, role: Role, control: &str, steps: usize) {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let missing = super::tests::removable_adapters(&mut backends);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, page);
    if role == Role::PasswordInput {
        click_control(cx, Role::Button, "CoffeeShop");
        click_control(cx, Role::Button, "Connect to CoffeeShop");
    }
    resize(cx, 640., 400.);
    click_control(cx, Role::Button, "Refresh");
    for _ in 0..steps {
        keypress(cx, "shift-tab");
    }
    focused(cx, role, control);
    missing.store(true, Ordering::SeqCst);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let prior = window.focused(cx).unwrap();
            this.reload(&crate::Reload, window, cx);
            assert!(this.footer_refresh_focus.is_focused(window));
            for _ in 0..steps {
                window.focus_prev(cx);
            }
            assert!(prior.is_focused(window));
        });
    });
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(role, control).is_none());
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Refresh");
    missing.store(false, Ordering::SeqCst);
    keypress(cx, "f5");
    assert!(assert_window_tree(cx).find(Role::Button, "Scan").is_some());
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
    keypress(cx, "ctrl-l");
    focused(cx, Role::Tab, page);
}

#[gpui::test]
fn losing_bluetooth_during_refresh_returns_focus_from_power(cx: &mut TestAppContext) {
    remove_focused_adapter(cx, "Bluetooth", Role::Switch, "Bluetooth power", 4);
}

#[gpui::test]
fn losing_bluetooth_during_refresh_returns_focus_from_scan(cx: &mut TestAppContext) {
    remove_focused_adapter(cx, "Bluetooth", Role::Button, "Scan", 3);
}

#[gpui::test]
fn losing_wifi_during_refresh_returns_focus_from_scan(cx: &mut TestAppContext) {
    remove_focused_adapter(cx, "Network", Role::Button, "Scan", 3);
}

#[gpui::test]
fn losing_wifi_during_refresh_dismisses_the_focused_prompt(cx: &mut TestAppContext) {
    remove_focused_adapter(cx, "Network", Role::PasswordInput, "Wi-Fi passphrase", 6);
}

#[gpui::test]
fn clicking_a_network_at_the_end_reveals_its_form_once(cx: &mut TestAppContext) {
    use crate::network::WifiState;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Network");
    let scroll = view.update(cx, |this, cx| {
        let snapshot = this.pages.network.state.async_state.value_mut().unwrap();
        let WifiState::Available(station) = &mut snapshot.wifi else {
            unreachable!()
        };
        let network = station.networks.last().unwrap().clone();
        station.networks = (1..=20)
            .map(|index| crate::network::WifiNetwork {
                path: format!("/example/{index}"),
                ssid: format!("Example {index}"),
                ..network.clone()
            })
            .collect();
        cx.notify();
        this.navigation.content.clone()
    });
    resize(cx, 640., 240.);
    keypress(cx, "end");
    click_control(cx, Role::Button, "Example 20");
    click_control(cx, Role::Button, "Connect to Example 20");
    focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
    let form = assert_window_tree(cx);
    let bounds = form
        .find(Role::PasswordInput, "Wi-Fi passphrase")
        .unwrap()
        .bounds
        .unwrap();
    let scale = cx.update(|window, _| f64::from(window.scale_factor()));
    assert!(bounds.y0 >= f64::from(f32::from(scroll.bounds().top())) * scale);
    assert!(bounds.y1 <= f64::from(f32::from(scroll.bounds().bottom())) * scale);
    let before = scroll.offset().y;
    keypress(cx, "down");
    assert!(scroll.offset().y < before);
    keypress(cx, "home");
    assert!(scroll.offset().y < gpui::px(0.));
    focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
    wheel(cx, -100.);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    focused(cx, Role::Group, "Network settings");
    keypress(cx, "escape");
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
    focused(cx, Role::Button, "Scan");
    keypress(cx, "end");
    click_control(cx, Role::Button, "Example 20");
    click_control(cx, Role::Button, "Connect to Example 20");
    focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
    click_control(cx, Role::Button, "Cancel");
    focused(cx, Role::Button, "Scan");
    keypress(cx, "end");
    click_control(cx, Role::Button, "Example 20");
    click_control(cx, Role::Button, "Connect to Example 20");
    cx.simulate_input("example");
    cx.run_until_parked();
    click_control(cx, Role::Button, "Submit passphrase for Example 20");
    focused(cx, Role::Button, "Scan");
}

fn retry_from_watcher(cx: &mut TestAppContext, page: PageId) {
    use crate::async_state::AsyncState;
    use crowbar_actions::{
        input::Input,
        power::Power,
        watch::{InputSnapshot, PowerSnapshot},
    };
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, page.label());
    view.update(cx, |this, cx| {
        if page == PageId::Input {
            let state = &mut this.pages.input.state;
            state.async_state = AsyncState::new();
            state.finish_refresh(Err("Could not read input settings.".into()));
        } else {
            let state = &mut this.pages.power.state;
            state.async_state = AsyncState::new();
            state.finish_refresh(Err("Could not read power timers.".into()));
        }
        cx.notify();
    });
    cx.run_until_parked();
    for _ in PageId::ALL.iter().skip(page.index()) {
        keypress(cx, "tab");
    }
    if page == PageId::Input {
        focused(cx, Role::Switch, "Check spelling as I type");
        keypress(cx, "tab");
    }
    let failed = assert_window_tree(cx);
    assert!(failed.find(Role::Switch, "Natural scrolling").is_none());
    assert!(!failed.controls.iter().any(|c| c.role == Role::RadioButton));
    assert!(failed.find(Role::Status, "Saved locally").is_none());
    let unavailable = if page == PageId::Input {
        "Input settings unavailable"
    } else {
        "Power settings unavailable"
    };
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.active(page).footer_status()),
        unavailable
    );
    focused(cx, Role::Button, "Refresh");
    view.update(cx, |this, cx| {
        if page == PageId::Input {
            let state = &mut this.pages.input.state;
            assert!(state.should_refresh_for_external_snapshot(InputSnapshot {
                settings: Ok(Some(Default::default()))
            }));
            assert!(state.begin_refresh());
        } else {
            let state = &mut this.pages.power.state;
            assert!(state.should_refresh_for_external_snapshot(PowerSnapshot {
                settings: Ok(Some(Default::default()))
            }));
            assert!(state.begin_refresh());
        }
        cx.notify();
    });
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    let pending = assert_window_tree(cx);
    assert!(pending.find(Role::Switch, "Natural scrolling").is_none());
    assert!(!pending.controls.iter().any(|c| c.role == Role::RadioButton));
    assert!(pending.find(Role::Button, "Refresh").unwrap().disabled);
    assert!(pending.find(Role::Status, "Saved locally").is_none());
    view.update(cx, |this, cx| {
        if page == PageId::Input {
            this.pages
                .input
                .state
                .finish_refresh(Ok(Input::from_settings(&Default::default(), true)));
        } else {
            this.pages
                .power
                .state
                .finish_refresh(Ok(Power::from_settings(&Default::default(), true)));
        }
        cx.notify();
    });
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    let ready = assert_window_tree(cx);
    assert!(!ready.find(Role::Button, "Refresh").unwrap().disabled);
    assert!(ready.find(Role::Status, "Live via Fulcrum").is_some());
    keypress(cx, "ctrl-l");
    focused(cx, Role::Tab, page.label());
}

#[gpui::test]
fn an_input_watcher_retry_after_a_failed_first_read_keeps_focus_on_refresh(cx: &mut TestAppContext) {
    retry_from_watcher(cx, PageId::Input);
}

#[gpui::test]
fn a_power_watcher_retry_after_a_failed_first_read_keeps_focus_on_refresh(cx: &mut TestAppContext) {
    retry_from_watcher(cx, PageId::Power);
}

fn lose_control_while_closing(cx: &mut TestAppContext, page: PageId, role: Role, control: &str) {
    use std::sync::{Arc, atomic::Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let missing = super::tests::removable_adapters(&mut backends);
    let collect = backends.collect_storage;
    let browser = backends.default_apps_paths.desktop_dirs[0].join("firefox.desktop");
    let retired = missing.clone();
    backends.collect_storage = Arc::new(move || {
        let mut report = collect()?;
        if retired.load(Ordering::SeqCst) {
            report.inventory.as_mut().unwrap().snapshots.clear();
        }
        Ok(report)
    });
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Displays");
    super::displays::change_scale(cx, "150%");
    click_control(cx, Role::Tab, page.label());
    click_control(cx, Role::Button, "Refresh");
    let steps = match page {
        PageId::Network => 3,
        PageId::Bluetooth => 4,
        _ => 1,
    };
    for _ in 0..steps {
        keypress(cx, "shift-tab");
    }
    focused(cx, role, control);
    missing.store(true, Ordering::SeqCst);
    if page == PageId::DefaultApps {
        std::fs::remove_file(browser).unwrap();
    }
    cx.update(|window, cx| {
        let prior = window.focused(cx).unwrap();
        view.update(cx, |this, cx| {
            this.reload(&crate::Reload, window, cx);
            assert!(this.footer_refresh_focus.is_focused(window));
            this.quit(&crate::Quit, window, cx);
            assert!(this.keep_editing_focus.is_focused(window));
        });
        window.draw(cx).clear(cx);
        for _ in 0..steps {
            window.focus_prev(cx);
        }
        assert!(prior.is_focused(window));
    });
    cx.run_until_parked();
    let prompt = assert_window_tree(cx);
    assert!(prompt.find(role, control).is_none());
    assert!(prompt.find(Role::Button, "Refresh").is_none());
    focused(cx, Role::Button, "Keep editing");
    keypress(cx, "escape");
    focused(cx, Role::Tab, page.label());
    one_refresh(cx);
    click_control(cx, Role::Tab, "Displays");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Apply changes")
            .unwrap()
            .disabled
    );
}

#[gpui::test]
fn losing_bluetooth_while_closing_returns_to_keep_editing(cx: &mut TestAppContext) {
    lose_control_while_closing(cx, PageId::Bluetooth, Role::Switch, "Bluetooth power");
}

#[gpui::test]
fn losing_wifi_while_closing_returns_to_keep_editing(cx: &mut TestAppContext) {
    lose_control_while_closing(cx, PageId::Network, Role::Button, "Scan");
}

#[gpui::test]
fn losing_the_browser_while_closing_returns_to_keep_editing(cx: &mut TestAppContext) {
    lose_control_while_closing(cx, PageId::DefaultApps, Role::Button, "Web Browser: Not set");
}

#[gpui::test]
fn losing_a_snapshot_while_closing_returns_to_keep_editing(cx: &mut TestAppContext) {
    lose_control_while_closing(cx, PageId::Storage, Role::Button, "Restore snapshot pre-upgrade");
}

#[gpui::test]
fn spelling_keeps_saved_words_and_reports_unavailability_and_failed_writes_beside_the_switch(cx: &mut TestAppContext) {
    use crowbar_actions::spelling::{self, SpellingPaths, SpellingWordArgs};
    use gpui::Toggled;

    const LABEL: &str = "Check spelling as I type";
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let prefs = SpellingPaths::in_dir(paths.config_dir().to_owned());
    let lock = paths.config_dir().join("spelling.lock");
    backends.spelling_available = || false;
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    resize(cx, 640., 240.);
    tab_to_natural_scrolling(cx);
    keypress(cx, "tab");
    let check = |cx: &mut VisualTestContext, on: bool, description: &str| {
        focused(cx, Role::Switch, LABEL);
        let report = assert_window_tree(cx);
        assert_eq!(
            report
                .controls
                .iter()
                .filter(|c| c.name == LABEL && c.role == Role::Switch)
                .count(),
            1
        );
        let control = report.find(Role::Switch, LABEL).unwrap();
        assert_eq!(control.toggled, Some(if on { Toggled::True } else { Toggled::False }));
        assert!(!control.disabled);
        let tree = capture_window_tree(cx).unwrap();
        let node = tree.nodes.iter().find(|(id, _)| *id == control.id).unwrap();
        assert_eq!(node.1.description(), Some(description));
        assert_eq!(spelling::get(&prefs).unwrap().enabled, on);
    };
    let unavailable = "The US English dictionary is unavailable. Choose Refresh to try again.";
    check(cx, true, unavailable);
    std::fs::create_dir(&lock).unwrap();
    keypress(cx, "space");
    check(cx, true, "Could not save the spelling setting. Try again.");
    std::fs::remove_dir(lock).unwrap();
    spelling::add(
        &prefs,
        &SpellingWordArgs {
            word: "Northwind".into(),
        },
    )
    .unwrap();
    keypress(cx, "space");
    check(cx, false, unavailable);
    assert_eq!(spelling::snapshot(&prefs).unwrap().words, ["Northwind"]);
    keypress(cx, "enter");
    check(cx, true, unavailable);
    assert_eq!(spelling::snapshot(&prefs).unwrap().words, ["Northwind"]);
}

#[gpui::test]
#[ignore = "peer for the spelling desktop check"]
fn spelling_desktop(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::AppearancePaths;
    use crowbar_ui::spelling::desktop::{Desktop, Stage};
    use gpui::Toggled;

    let (stage, mut desktop) = Desktop::connect().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (_, mut backends) = fake_backends(&dir);
    backends.spelling_available = || crowbar_spelling::Checker::desktop_for_tests().is_ok();
    let paths = AppearancePaths::for_user().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Input");
    const LABEL: &str = "Check spelling as I type";
    let check = |cx: &mut VisualTestContext, enabled: Toggled, available: bool| {
        let report = assert_window_tree(cx);
        let control = report.find(Role::Switch, LABEL).unwrap();
        assert_eq!(control.toggled, Some(enabled));
        assert!(!control.disabled);
        let tree = capture_window_tree(cx).unwrap();
        let (_, switch) = tree.nodes.iter().find(|(id, _)| *id == control.id).unwrap();
        let detail = if available {
            "Check US English offline in writing fields. Your saved words stay when checking is off."
        } else {
            "The US English dictionary is unavailable. Choose Refresh to try again."
        };
        assert_eq!(switch.description(), Some(detail));
    };
    check(cx, Toggled::True, stage != Stage::Recover);
    match stage {
        Stage::Add => desktop.meet("retry").unwrap(),
        Stage::Remove => {
            desktop.meet("remove").unwrap();
            resize(cx, 640., 240.);
            tab_to_natural_scrolling(cx);
            keypress(cx, "tab");
            focused(cx, Role::Switch, LABEL);
            desktop.meet("paste").unwrap();
            keypress(cx, "space");
            check(cx, Toggled::False, true);
            desktop.meet("disabled").unwrap();
            keypress(cx, "enter");
            check(cx, Toggled::True, true);
        }
        Stage::Recover => {
            desktop.meet("corrupt").unwrap();
            click_control(cx, Role::Button, "Refresh");
            check(cx, Toggled::True, false);
            desktop.meet("repair").unwrap();
            click_control(cx, Role::Button, "Refresh");
            check(cx, Toggled::True, true);
        }
    }
}
