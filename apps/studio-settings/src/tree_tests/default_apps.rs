use super::compact::{focused, resize};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crowbar_actions::default_apps::AppCategory;
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled};
use std::fmt::Write as _;
use std::fs;

fn defaults(choices: &[(AppCategory, &str)]) -> String {
    let mut file = String::from("[Default Applications]\n");
    for (category, id) in choices {
        for kind in category.mimes() {
            writeln!(file, "{kind}={id}").unwrap();
        }
    }
    file
}

#[gpui::test]
fn default_apps_skips_a_browser_that_the_launcher_cannot_start(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("absent.desktop"),
        "[Desktop Entry]\nType=Application\nName=Absent\nExec=absent %U\nTryExec=missing/program\nCategories=WebBrowser;\n",
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    click_control(cx, Role::Button, "Web Browser: Not set");
    let choices = assert_window_tree(cx);
    assert!(choices.find(Role::RadioButton, "Web Browser: Absent").is_none());
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
}

#[gpui::test]
fn default_apps_rechecks_an_app_removed_while_the_list_is_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let path = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let firefox = backends.default_apps_paths.as_ref().unwrap().system_applications[0].join("firefox.desktop");
    let original = "[Default Applications]\ntext/plain=editor.desktop\n";
    fs::write(&path, original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    click_control(cx, Role::Button, "Web Browser: Not set");
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    fs::remove_file(firefox).unwrap();
    keypress(cx, "enter");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Web Browser: No apps available")
            .is_some()
    );
}

#[gpui::test]
fn a_repaired_list_recovers_from_an_initial_read_failure_without_a_manual_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let list = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    fs::write(&list, [0xff]).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    cx.read(|cx| {
        let state = &view.read(cx).pages.default_apps.state;
        assert!(state.categories().is_empty());
        assert!(
            state
                .async_state
                .error()
                .is_some_and(|message| message.contains("UTF-8"))
        );
        assert_eq!(state.footer_status(), "Default apps unavailable");
    });
    assert_eq!(fs::read(&list).unwrap(), [0xff]);
    fs::write(&list, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
    view.update(cx, |this, cx| this.pages.default_apps.observe(cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).pages.default_apps.state.async_state.error().is_none()));
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Web Browser: Firefox")
            .is_some()
    );
}

#[gpui::test]
fn an_external_edit_retires_open_choices_and_restores_keyboard_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let catalog = backends.default_apps_paths.as_ref().unwrap();
    let list = catalog.personal_mimeapps();
    let alternative = catalog.system_applications[0].join("second.desktop");
    fs::write(
        &alternative,
        "[Desktop Entry]\nType=Application\nName=Second\nExec=app %U\nCategories=WebBrowser;\n",
    )
    .unwrap();
    fs::write(&list, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let browser = "Web Browser: Firefox";
    let second = "Web Browser: Second";
    click_control(cx, Role::Button, browser);
    keypress(cx, "end");
    focused(cx, Role::RadioButton, second);

    let update = dir.path().join("update");
    fs::write(&update, defaults(&[(AppCategory::Browser, "second.desktop")])).unwrap();
    fs::rename(&update, &list).unwrap();
    view.update(cx, |this, cx| this.pages.default_apps.observe(cx));
    cx.run_until_parked();
    focused(cx, Role::Button, second);
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|n| n.role == Role::RadioButton)
    );
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, second);
    assert_eq!(
        assert_window_tree(cx).find(Role::RadioButton, second).unwrap().toggled,
        Some(Toggled::True)
    );
    keypress(cx, "home");
    focused(cx, Role::RadioButton, browser);
    keypress(cx, "enter");
    focused(cx, Role::Button, browser);
    view.update(cx, |this, cx| this.pages.default_apps.observe(cx));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.default_apps.state.footer_status()),
        "Default Web Browser set to Firefox."
    );
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, browser);
    fs::remove_file(alternative).unwrap();
    fs::write(&list, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
    view.update(cx, |this, cx| this.pages.default_apps.observe(cx));
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Group, browser).is_some());
}

#[gpui::test]
fn browse_default_apps_by_name_without_writing_until_a_choice_is_made(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("second.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=Second browser\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n",
    )
    .unwrap();
    let original = defaults(&[
        (AppCategory::Browser, "firefox.desktop"),
        (AppCategory::TextEditor, "editor.desktop"),
    ]);
    fs::write(&mime, &original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let browser = "Web Browser: Firefox";
    let second = "Web Browser: Second browser";
    let page = assert_window_tree(cx);
    assert!(page.find(Role::Button, browser).is_some());
    assert!(!page.controls.iter().any(|c| c.role == Role::RadioButton));
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, browser);
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, browser);
    keypress(cx, "down");
    focused(cx, Role::RadioButton, second);
    assert_eq!(
        assert_window_tree(cx).find(Role::RadioButton, browser).unwrap().toggled,
        Some(Toggled::True)
    );
    keypress(cx, "escape");
    focused(cx, Role::Button, browser);
    assert_eq!(fs::read_to_string(&mime).unwrap(), original);
    click_control(cx, Role::Button, browser);
    keypress(cx, "end");
    focused(cx, Role::RadioButton, second);
    let external = "\n# Keep this entry\n[Added Associations]\ntext/plain = other.desktop;editor.desktop;\n";
    fs::write(&mime, format!("{original}{external}")).unwrap();
    click_control(cx, Role::RadioButton, second);
    focused(cx, Role::Button, second);
    let saved = fs::read_to_string(&mime).unwrap();
    assert!(saved.contains("x-scheme-handler/http=second.desktop"));
    assert!(saved.contains("x-scheme-handler/https=second.desktop"));
    assert!(saved.contains("text/plain=editor.desktop"));
    assert!(saved.ends_with(external));
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Button, second).is_some());
}

#[gpui::test]
fn matching_app_names_stay_distinct_and_a_rescan_retires_the_old_choices(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = backends.default_apps_paths.as_ref().unwrap().system_applications[0].clone();
    let entry = "[Desktop Entry]\nType=Application\nExec=app %U\nName=Firefox\nCategories=WebBrowser;\n";
    fs::write(apps.join("second.desktop"), entry).unwrap();
    let original = defaults(&[(AppCategory::Browser, "firefox.desktop")]);
    fs::write(&mime, &original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let first = "Web Browser: Firefox (firefox.desktop)";
    let second = "Web Browser: Firefox (second.desktop)";
    click_control(cx, Role::Button, first);
    focused(cx, Role::RadioButton, first);
    keypress(cx, "end");
    focused(cx, Role::RadioButton, second);
    fs::remove_file(apps.join("second.desktop")).unwrap();
    fs::write(apps.join("third.desktop"), entry).unwrap();
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.role == Role::RadioButton)
    );
    keypress(cx, "enter");
    assert_eq!(fs::read_to_string(&mime).unwrap(), original);
    click_control(cx, Role::Button, first);
    let third = "Web Browser: Firefox (third.desktop)";
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::RadioButton, second).is_none());
    assert_eq!(
        tree.find(Role::RadioButton, third).unwrap().toggled,
        Some(Toggled::False)
    );
    keypress(cx, "end");
    focused(cx, Role::RadioButton, third);
    keypress(cx, "space");
    focused(cx, Role::Button, third);
    assert!(
        fs::read_to_string(mime)
            .unwrap()
            .contains("x-scheme-handler/http=third.desktop")
    );
}

#[gpui::test]
fn losing_the_last_app_during_a_rescan_keeps_focus_on_a_visible_control(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = backends.default_apps_paths.as_ref().unwrap().system_applications[0].clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    click_control(cx, Role::Button, "Web Browser: Not set");
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Web Browser: Firefox")
            .unwrap()
            .toggled,
        Some(Toggled::False)
    );
    fs::remove_file(apps.join("firefox.desktop")).unwrap();
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    let tree = assert_window_tree(cx);
    assert!(!tree.controls.iter().any(|control| control.role == Role::RadioButton));
    assert!(tree.find(Role::Button, "Web Browser: Not set").is_none());
    keypress(cx, "enter");
    assert!(!mime.exists());
}

#[gpui::test]
fn a_missing_default_is_identified_but_cannot_be_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let original = defaults(&[
        (AppCategory::Browser, "uninstalled.desktop"),
        (AppCategory::TextEditor, "missing.desktop"),
    ]);
    fs::write(&mime, &original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let tree = assert_window_tree(cx);
    let missing = "Web Browser: uninstalled (unavailable)";
    assert!(tree.find(Role::Button, missing).is_some());
    assert!(tree.find(Role::Group, "Text Editor: missing (unavailable)").is_some());
    assert!(tree.find(Role::Group, "Terminal: No apps available").is_some());
    click_control(cx, Role::Button, missing);
    let choices = assert_window_tree(cx);
    assert_eq!(
        choices.controls.iter().filter(|n| n.role == Role::RadioButton).count(),
        1
    );
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    keypress(cx, "escape");
    focused(cx, Role::Button, missing);
    assert_eq!(fs::read_to_string(&mime).unwrap(), original);
}

#[gpui::test]
fn a_category_that_loses_its_alternatives_during_refresh_releases_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = backends.default_apps_paths.as_ref().unwrap().system_applications[0].clone();
    let original = defaults(&[(AppCategory::Browser, "firefox.desktop")]);
    fs::write(&mime, &original).unwrap();
    fs::write(
        apps.join("second.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=Second\nCategories=WebBrowser;\n",
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let browser = "Web Browser: Firefox";
    click_control(cx, Role::Button, browser);
    keypress(cx, "escape");
    focused(cx, Role::Button, browser);
    fs::remove_file(apps.join("second.desktop")).unwrap();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let prior = window.focused(cx).unwrap();
            this.reload(&crate::Reload, window, cx);
            assert!(this.footer_refresh_focus.is_focused(window));
            window.focus_prev(cx);
            assert!(prior.is_focused(window));
        });
    });
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, browser).is_some());
    assert!(tree.find(Role::Button, browser).is_none());
    keypress(cx, "enter");
    assert_eq!(fs::read_to_string(mime).unwrap(), original);
}

#[gpui::test]
fn a_name_that_matches_the_empty_state_is_still_a_choice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("other.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=Not set\nCategories=WebBrowser;\n",
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    click_control(cx, Role::Button, "Web Browser: Not set");
    let options = assert_window_tree(cx);
    assert!(
        options
            .controls
            .iter()
            .filter(|n| n.role == Role::RadioButton)
            .all(|n| n.toggled == Some(Toggled::False))
    );
    keypress(cx, "end");
    keypress(cx, "enter");
    assert!(
        fs::read_to_string(mime)
            .unwrap()
            .contains("x-scheme-handler/http=other.desktop")
    );
}

#[test]
fn the_first_app_and_long_names_leave_room_for_the_scrollbar() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let prefs = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    fs::write(prefs, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("extra.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=VeryLongBrowserNameWithoutAnySpacesForTesting\nCategories=WebBrowser;\n",
    )
    .unwrap();
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for width in [209., 213., 284., 356., 640., 704., 980.] {
        resize(cx, width, if width < 704. { 133. } else { 480. });
        keypress(cx, "home");
        let bounds = scroll.bounds();
        let first = cx.debug_bounds("Web Browser").unwrap();
        assert!(
            first.top() >= bounds.top() && first.bottom() <= bounds.bottom(),
            "first app at {width}: {first:?} in {bounds:?}"
        );
        assert!(first.right() <= bounds.right() - gpui::px(16.));
        click_control(cx, Role::Button, "Web Browser: Firefox");
        keypress(cx, "end");
        focused(
            cx,
            Role::RadioButton,
            "Web Browser: VeryLongBrowserNameWithoutAnySpacesForTesting",
        );
        keypress(cx, "escape");
        focused(cx, Role::Button, "Web Browser: Firefox");
    }
}

#[test]
fn default_app_status_fits_during_scans_and_updates() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    resize(cx, 209., 133.);
    let message = "Your choices take effect immediately.";
    super::device_pages::compact_status_fits(cx, message);
    click_control(cx, Role::Button, "Web Browser: Not set");
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Saves on selection")
            .is_some()
    );
    super::device_pages::compact_status_fits(cx, message);
    keypress(cx, "escape");
    view.update(cx, |this, cx| {
        assert!(this.pages.default_apps.state.begin_refresh());
        cx.notify();
    });
    cx.run_until_parked();
    super::device_pages::compact_status_fits(cx, "Scanning default applications…");
    let browser = AppCategory::Browser;
    view.update(cx, |this, cx| {
        let state = &mut this.pages.default_apps.state;
        state.finish_refresh(state.categories().to_vec());
        assert!(state.begin_update(browser, "Second browser"));
        cx.notify();
    });
    cx.run_until_parked();
    super::device_pages::compact_status_fits(cx, "Setting Web Browser to Second browser…");
    view.update(cx, |this, cx| {
        let state = &mut this.pages.default_apps.state;
        state
            .finish_update(browser, "Second browser", Ok(state.categories().to_vec()))
            .unwrap();
        cx.notify();
    });
    cx.run_until_parked();
    super::device_pages::compact_status_fits(cx, "Default Web Browser set to Second browser.");
}

#[gpui::test]
fn mixed_handlers_can_be_reunited_even_when_only_one_browser_is_installed(cx: &mut TestAppContext) {
    choose_the_only_browser(
        cx,
        "[Default Applications]\nx-scheme-handler/https=old.desktop\ntext/plain=editor.desktop\n",
        true,
    );
}

#[gpui::test]
fn the_only_browser_can_fill_missing_file_and_link_defaults(cx: &mut TestAppContext) {
    choose_the_only_browser(
        cx,
        "[Default Applications]\nx-scheme-handler/http=firefox.desktop\ntext/plain=editor.desktop\n",
        false,
    );
}

fn choose_the_only_browser(cx: &mut TestAppContext, original: &str, system_default: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    if system_default {
        let system = &backends.default_apps_paths.as_ref().unwrap().system_mimeapps;
        fs::create_dir_all(system.parent().unwrap()).unwrap();
        fs::write(system, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
        let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
        fs::write(
            apps.join("old.desktop"),
            "[Desktop Entry]\nType=Application\nExec=app %U\nName=Old\nCategories=Utility;\n",
        )
        .unwrap();
    }
    fs::write(&mime, original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let mixed = "Web Browser: Varies by type";
    assert!(assert_window_tree(cx).find(Role::Button, mixed).is_some());
    click_control(cx, Role::Button, mixed);
    let browser = "Web Browser: Firefox";
    focused(cx, Role::RadioButton, browser);
    assert_eq!(
        assert_window_tree(cx).find(Role::RadioButton, browser).unwrap().toggled,
        Some(Toggled::False)
    );
    keypress(cx, "escape");
    focused(cx, Role::Button, mixed);
    assert_eq!(fs::read_to_string(&mime).unwrap(), original);
    keypress(cx, "enter");
    keypress(cx, "space");
    focused(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Group, browser).is_some());
    let saved = fs::read_to_string(&mime).unwrap();
    for mime_type in AppCategory::Browser.mimes() {
        assert!(saved.contains(&format!("{mime_type}=firefox.desktop")));
    }
    assert!(saved.contains("text/plain=editor.desktop"));
}

#[gpui::test]
fn a_blank_application_name_is_unavailable_like_it_is_in_the_launcher(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("sample.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=   \nCategories=WebBrowser;\n",
    )
    .unwrap();
    let original = defaults(&[(AppCategory::Browser, "sample.desktop")]);
    fs::write(&mime, &original).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let field = "Web Browser: sample (unavailable)";
    assert!(assert_window_tree(cx).find(Role::Button, field).is_some());
    click_control(cx, Role::Button, field);
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Web Browser: sample")
            .is_none()
    );
    keypress(cx, "escape");
    focused(cx, Role::Button, field);
    assert_eq!(fs::read_to_string(mime).unwrap(), original);
}

#[gpui::test]
fn a_failed_default_write_leaves_the_choice_available_for_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    resize(cx, 213., 133.);
    let browser = "Web Browser: Not set";
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, browser);
    keypress(cx, "enter");
    fs::create_dir(&mime).unwrap();
    keypress(cx, "space");
    focused(cx, Role::Button, browser);
    let error = "Error details";
    assert!(assert_window_tree(cx).find(Role::Button, error).is_some());
    assert!(mime.is_dir());
    fs::remove_dir(&mime).unwrap();
    click_control(cx, Role::Button, error);
    keypress(cx, "f5");
    assert!(assert_window_tree(cx).find(Role::Button, error).is_none());
    assert!(!mime.exists());
    click_control(cx, Role::Button, browser);
    focused(cx, Role::RadioButton, "Web Browser: Firefox");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Refresh");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, browser).is_none());
    assert!(tree.find(Role::Group, "Web Browser: Firefox").is_some());
    assert!(tree.find(Role::Status, "Saved").is_some());
    assert!(
        fs::read_to_string(mime)
            .unwrap()
            .contains("x-scheme-handler/http=firefox.desktop")
    );
}

#[gpui::test]
fn all_six_app_purposes_stay_with_their_values_and_only_choices_take_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("terminal.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=Foot\nCategories=TerminalEmulator;\n",
    )
    .unwrap();
    let mime = backends.default_apps_paths.as_ref().unwrap().personal_mimeapps();
    fs::write(&mime, defaults(&[(AppCategory::Browser, "firefox.desktop")])).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    for (width, height) in [(980., 720.), (213., 133.)] {
        resize(cx, width, height);
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        for category in AppCategory::ALL {
            let (role, name) = match category {
                AppCategory::Browser => (Role::Group, "Firefox"),
                AppCategory::Terminal => (Role::Button, "Not set"),
                _ => (Role::Group, "No apps available"),
            };
            let field = report.find(role, &format!("{}: {name}", category.label())).unwrap();
            let node = &tree.nodes.iter().find(|(id, _)| *id == field.id).unwrap().1;
            assert_eq!(
                node.description(),
                Some(crate::pages::default_apps::description(category))
            );
        }
    }
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Terminal: Not set");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Terminal: Foot");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Terminal: Not set");
    assert!(!fs::read_to_string(mime).unwrap().contains("terminal.desktop"));
}

#[test]
fn the_first_and_last_apps_keep_their_names_and_purposes_in_view() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let apps = &backends.default_apps_paths.as_ref().unwrap().system_applications[0];
    fs::write(
        apps.join("player.desktop"),
        "[Desktop Entry]\nType=Application\nExec=app %U\nName=mpv Media Player\nCategories=AudioVideo;\n",
    )
    .unwrap();
    fs::write(
        backends.default_apps_paths.as_ref().unwrap().personal_mimeapps(),
        defaults(&[
            (AppCategory::Browser, "firefox.desktop"),
            (AppCategory::MediaPlayer, "player.desktop"),
        ]),
    )
    .unwrap();
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Default Apps");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for width in [209., 213., 284., 356., 640.] {
        resize(cx, width, 133.);
        keypress(cx, "home");
        let bounds = scroll.bounds();
        let first = cx.debug_bounds("Web Browser").unwrap();
        assert!(
            first.top() >= bounds.top() && first.bottom() <= bounds.bottom(),
            "first app at {width}: {first:?} in {bounds:?}"
        );
        keypress(cx, "end");
        let last = cx.debug_bounds("Media Player").unwrap();
        assert!(
            last.top() >= bounds.top() && last.bottom() <= bounds.bottom(),
            "last app at {width}: {last:?} in {bounds:?}"
        );
    }
}
