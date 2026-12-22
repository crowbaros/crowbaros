// SPDX-License-Identifier: MIT
use super::{LockLayout, LockScreen, MAX_VISIBLE_DOTS, set_lock_screen};
use crate::{launcher_client::LauncherClient, tests::test_model, unlock::UnlockClient};
use gpui::{Bounds, Entity, Pixels, Role, TestAppContext, TestDispatcher, VisualTestContext, px, size};

fn screen(password: bool, cx: &mut TestAppContext) -> (Entity<LockScreen>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.lock_time = "12:58 AM".into();
        m.lock_date = "Wednesday, September 30".into();
        m.person = "A person with a very long display name ".repeat(5);
        if password {
            m.unlock_client = UnlockClient::with_socket("unused.sock".into());
        }
    });
    cx.update(|cx| set_lock_screen(&model, true, cx));
    let handle = model.read_with(cx, |m, _| m.lock.unwrap());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.run_until_parked();
    let lock = view.update(|w, _| w.root::<LockScreen>().unwrap().unwrap());
    (lock, view)
}

fn bounds(view: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    view.debug_bounds(name).unwrap_or_else(|| panic!("Missing {name}"))
}

fn fits(view: &mut VisualTestContext, width: f32, height: f32, password: bool) {
    view.simulate_resize(size(px(width), px(height)));
    view.run_until_parked();
    let clock = bounds(view, "Lock time");
    let name = bounds(view, "Sign-in name");
    let button = bounds(view, "Unlock");
    let controls = if password {
        bounds(view, "Password field")
    } else {
        button
    };
    let message = bounds(view, "Sign-in status");
    let layout = LockLayout::for_viewport(width, height);
    assert!(
        clock.size.height <= px(layout.clock_size + 1.),
        "wrapped clock at {width}×{height}: {clock:?}"
    );
    assert!(
        name.size.height <= px(34.) && name.size.width >= px(72.),
        "name at {width}×{height}: {name:?}"
    );
    assert!(
        button.size.width >= px(24.) && button.size.height >= px(24.),
        "{button:?}"
    );
    assert!(controls.contains(&button.center()) && controls.right() >= button.right());
    if let Some(caret) = view.debug_bounds("Password caret") {
        assert!(
            controls.left() < caret.left() && caret.right() < button.left(),
            "{caret:?} and {button:?}"
        );
    }
    let mut bottom = px(0.);
    for (label, rect) in [
        ("clock", Some(clock)),
        ("date", view.debug_bounds("Lock date")),
        ("name", Some(name)),
        ("field", Some(controls)),
        ("message", Some(message)),
        ("logo", view.debug_bounds("Lock logo")),
    ] {
        let Some(b) = rect else { continue };
        if label == "logo" {
            assert!(
                layout.logo_width >= 160. && b.top() >= bottom + px(layout.logo_height * 0.25),
                "logo {} at {width}×{height}: {b:?} after {bottom:?}",
                layout.logo_width
            );
        }
        assert!(
            b.left() >= px(4.)
                && b.right() <= px(width - 4.)
                && b.size.height >= px(12.)
                && b.top() >= bottom
                && b.bottom() <= px(height - 4.),
            "{label} at {width}×{height}: {b:?} after {bottom:?}"
        );
        bottom = b.bottom();
    }
}

fn desktop() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    cx
}

const SIZES: [(f32, f32); 16] = [
    (213., 133.),
    (232., 145.),
    (256., 160.),
    (284., 177.),
    (320., 200.),
    (426., 266.),
    (640., 400.),
    (800., 600.),
    (1280., 960.),
    (1600., 900.),
    (360., 740.),
    (320., 320.),
    (250., 500.),
    (213., 500.),
    (213., 256.),
    (213., 133.),
];

#[test]
fn signing_in_fits_a_short_desktop_even_with_a_long_name() {
    let mut cx = desktop();
    let (_lock, mut view) = screen(true, &mut cx);
    for (width, height) in SIZES {
        fits(&mut view, width, height, true);
    }
}

#[test]
fn the_unlock_button_and_enter_hint_fit_without_a_password_field() {
    let mut cx = desktop();
    let (_lock, mut view) = screen(false, &mut cx);
    for (width, height) in SIZES {
        fits(&mut view, width, height, false);
        assert!(view.debug_bounds("Password field").is_none());
    }
}

#[test]
fn a_full_row_of_masked_characters_leaves_the_caret_and_submit_button_in_view() {
    let mut cx = desktop();
    let (lock, mut view) = screen(true, &mut cx);
    view.simulate_input(&"a".repeat(MAX_VISIBLE_DOTS + 5));
    assert_eq!(lock.read_with(&cx, |v, _| v.password.len()), MAX_VISIBLE_DOTS + 5);
    for factor in [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5, 2.75, 3.] {
        view.simulate_scale_factor_change(factor);
        for (width, height) in SIZES {
            fits(&mut view, width, height, true);
            let caret = bounds(&mut view, "Password caret");
            let tree = crowbar_ui::assert_window_tree(&mut view);
            let field = tree.find(Role::PasswordInput, "Password").unwrap();
            let text = field.bounds.unwrap();
            let scale = f64::from(view.update(|w, _| w.scale_factor()));
            let physical = |position: Pixels| (f64::from(f32::from(position)) * scale).round();
            assert!(field.value.is_none());
            assert!(
                text.x0.round() <= physical(caret.left()) && physical(caret.right()) <= text.x1.round(),
                "{caret:?} outside {text:?} at {width}×{height} and {scale}× scale"
            );
            assert!(caret.size.width >= px(1.));
            assert!(!tree.find(Role::Button, "Unlock").unwrap().disabled);
        }
    }
    view.simulate_keystrokes("backspace");
    assert_eq!(lock.read_with(&cx, |v, _| v.password.len()), MAX_VISIBLE_DOTS + 4);
    view.simulate_keystrokes("escape");
    assert!(lock.read_with(&cx, |v, _| v.password.is_empty()));
}

#[test]
fn progress_and_an_error_leave_the_field_in_place() {
    let mut cx = desktop();
    let (lock, mut view) = screen(true, &mut cx);
    for (width, height) in SIZES {
        lock.update(&mut cx, |v, cx| v.answered(Ok(()), cx));
        fits(&mut view, width, height, true);
        let before = bounds(&mut view, "Password field");
        lock.update(&mut cx, |v, cx| {
            v.busy = true;
            cx.notify();
        });
        fits(&mut view, width, height, true);
        assert_eq!(before, bounds(&mut view, "Password field"));
        assert!(view.debug_bounds("Password caret").is_none());
        lock.update(&mut cx, |v, cx| {
            v.answered(Err("The unlock helper did not answer".into()), cx);
        });
        fits(&mut view, width, height, true);
        assert_eq!(before, bounds(&mut view, "Password field"));
    }
}

#[test]
fn the_sign_in_column_stays_on_the_dark_side_of_nightwatch() {
    for (width, height) in SIZES {
        let layout = LockLayout::for_viewport(width, height);
        let wing = width - layout.art_height * 0.64;
        assert!(
            layout.left_pad + layout.field_width <= wing,
            "sign-in ends at {}, wing starts near {wing} at {width}×{height}",
            layout.left_pad + layout.field_width
        );
    }
}

#[test]
fn a_long_message_stays_clear_of_the_logo_at_every_height_change() {
    let mut cx = desktop();
    let (lock, mut view) = screen(true, &mut cx);
    lock.update(&mut cx, |v, cx| {
        v.answered(Err("The unlock helper did not answer".into()), cx);
    });
    for height in [133., 179., 180., 181., 255., 256., 257., 299., 300., 301., 499., 500.] {
        for width in [213., 318., 425., 639., 640., 1024.] {
            fits(&mut view, width, height, true);
        }
    }
}

#[test]
fn sign_in_announces_progress_and_errors_without_exposing_the_input() {
    let mut cx = desktop();
    let (lock, mut view) = screen(true, &mut cx);
    fits(&mut view, 213., 133., true);
    let idle = crowbar_ui::assert_window_tree(&mut view);
    assert!(idle.find(Role::Status, "Enter to sign in").is_some());
    assert!(idle.find(Role::Button, "Unlock").unwrap().disabled);
    lock.update(&mut cx, |v, cx| {
        v.busy = true;
        cx.notify();
    });
    view.run_until_parked();
    let busy = crowbar_ui::assert_window_tree(&mut view);
    assert!(busy.find(Role::Status, "Checking password…").is_some());
    assert!(busy.find(Role::PasswordInput, "Password").unwrap().disabled);
    lock.update(&mut cx, |v, cx| v.answered(Err("Wrong password".into()), cx));
    view.run_until_parked();
    let error = crowbar_ui::assert_window_tree(&mut view);
    assert!(error.find(Role::Alert, "Wrong password").is_some());
    view.simulate_input("abc");
    let typed = crowbar_ui::assert_window_tree(&mut view);
    assert!(typed.find(Role::Alert, "Wrong password").is_none());
    assert!(typed.find(Role::PasswordInput, "Password").unwrap().value.is_none());
    assert!(typed.controls.iter().all(|c| !c.name.contains("abc")));
}
