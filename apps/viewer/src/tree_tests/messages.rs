// SPDX-License-Identifier: MIT
use super::*;
use crowbar_theme::typography::TextSize;
use crowbar_ui::quote::Intake;
use gpui::Keystroke;
use std::time::Instant;

const SHORT: &str = "Pinned to the lock screen.";
const LONG: &str = "Could not open this file. The picture is damaged, too large or in a format that Viewer cannot read. \
    Choose another picture or open the folder in Files and look at the original.";

fn settled(win: &mut VisualTestContext, ready: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + media_view::tests::SOON;
    while !ready(win) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
        win.run_until_parked();
    }
}

fn logical(win: &mut VisualTestContext, role: Role, name: &str) -> Bounds<Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    let area = assert_window_tree(win).assert_visible(role, name).bounds.unwrap();
    let at = |value: f64| px(value as f32 / scale);
    Bounds::from_corners(
        gpui::point(at(area.x0), at(area.y0)),
        gpui::point(at(area.x1), at(area.y1)),
    )
}

#[track_caller]
fn assert_message_within(
    view: &Entity<Viewer>,
    win: &mut VisualTestContext,
    area: impl Fn(&mut VisualTestContext) -> Bounds<Pixels>,
) {
    for (width, text) in [(720., 13), (1000., 20)] {
        win.simulate_resize(size(px(width), px(600.)));
        let palette = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
        view.update(win, |view, cx| view.set_palette(palette, cx));
        for message in [SHORT, LONG] {
            view.update(win, |view, cx| {
                view.report(message, cx);
                cx.notify();
            });
            win.run_until_parked();
            let area = area(win);
            let shown = win.debug_bounds("Message").unwrap();
            let at = format!("{shown:?} in {area:?} at {width} with {text} px text");
            assert!(shown.left() >= area.left() && shown.right() <= area.right(), "{at}");
            assert!(shown.top() >= area.top() && shown.bottom() <= area.bottom(), "{at}");
            assert!((shown.center().x - area.center().x).abs() <= px(1.), "{at}");
        }
    }
}

#[gpui::test]
fn a_message_stays_over_the_picture_beside_image_tools(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    image::RgbaImage::new(30, 20).save(&file).unwrap();
    let (view, win) = window(cx, Some(file.clone()));
    let canvas = |win: &mut VisualTestContext| logical(win, Role::Group, "Picture or page");
    assert_message_within(&view, win, canvas);
    win.simulate_keystrokes("i");
    assert_message_within(&view, win, canvas);
    let canvas = canvas(win);
    assert_eq!(canvas.right(), px(1000. - app::INSPECTOR_WIDTH));

    image::RgbaImage::from_pixel(30, 20, image::Rgba([9; 4]))
        .save(&file)
        .unwrap();
    view.update(win, Viewer::reload_current);
    settled(win, |win| view.read_with(win, |view, _| view.previous.is_some()));
    view.update(win, |view, cx| {
        view.report(SHORT, cx);
        cx.notify();
    });
    win.run_until_parked();
    let offer = logical(win, Role::Button, "Updated · Compare");
    assert!(win.debug_bounds("Message").unwrap().bottom() <= offer.top());
}

#[gpui::test]
fn a_message_stays_over_the_page_between_the_panels_of_a_pdf(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_outlines();
    let (view, win) = window(cx, Some(pdf.path().into()));
    let page = |left: f32, right: f32| {
        move |win: &mut VisualTestContext| {
            let mut area = logical(win, Role::Group, "Picture or page");
            area.origin.x += px(left);
            area.size.width -= px(left + right);
            area
        }
    };
    let pages = view_model::PDF_THUMBNAIL_RAIL_WIDTH;
    assert_message_within(&view, win, page(pages, 0.));
    win.simulate_keystrokes("ctrl-shift-o");
    assert_message_within(&view, win, page(pages + view_model::PDF_OUTLINE_RAIL_WIDTH, 0.));
    win.simulate_keystrokes("ctrl-shift-o");
    view.update(win, |view, _| view.text = true);
    assert_message_within(&view, win, page(pages, view_model::PDF_TEXT_PANEL_WIDTH));
}

#[gpui::test]
fn a_message_stays_over_the_video_beside_media_tools(cx: &mut TestAppContext) {
    if !media_view::tests::in_player_session() {
        return;
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let video = media::tests::fixture(dir.path(), "mp4");
    let (view, win) = window(cx, Some(video));
    settled(win, |win| win.debug_bounds("Playback timeline").is_some());
    let stage = |win: &mut VisualTestContext| {
        let canvas = logical(win, Role::Group, "Picture or page");
        let timeline = win.debug_bounds("Playback timeline").unwrap();
        Bounds::from_corners(
            gpui::point(timeline.left(), canvas.top()),
            gpui::point(timeline.right(), timeline.top()),
        )
    };
    assert_message_within(&view, win, stage);
    view.update(win, |view, _| view.inspector = true);
    assert_message_within(&view, win, stage);
    assert!(stage(win).right() < px(1000. - 200.));
}

#[gpui::test]
fn results_and_instructions_are_shown_in_full_in_a_narrow_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    image::RgbaImage::new(30, 20).save(&file).unwrap();
    let (view, win) = window(cx, Some(file));
    win.simulate_resize(size(px(720.), px(600.)));
    let shown = |win: &mut VisualTestContext, message: &str| {
        win.run_until_parked();
        assert_window_tree(win).assert_visible(Role::Status, message);
        let toast = view.read_with(win, |view, _| view.hud.text().map(str::to_owned));
        assert_eq!(toast.as_deref(), Some(message));
        assert!(win.debug_bounds("Message").is_some(), "{message}");
    };
    win.dispatch_action(Hold);
    settled(win, |win| view.read_with(win, |view, _| view.held.is_some()));
    shown(win, "Choose another view and press Compare.");
    win.dispatch_action(Hold);
    win.dispatch_action(Compare);
    win.simulate_path_prompt_response(|_| Some(vec!["relative.png".into()]));
    shown(win, "Choose up to 11 local files.");
    win.dispatch_action(Compare);
    let missing = dir.path().join("missing.png");
    win.simulate_path_prompt_response(|_| Some(vec![missing]));
    win.run_until_parked();
    settled(win, |win| view.read_with(win, |view, _| !view.busy));
    let error = view.read_with(win, |view, _| view.status.clone());
    assert!(!error.is_empty() && view.read_with(win, |view, _| view.lightbox.is_none()));
    shown(win, &error);
    view.update_in(win, |view, w, cx| {
        view.raster = None;
        view.begin_markup(false, w, cx);
    });
    shown(win, "Wait for the picture or page to load.");
}

#[gpui::test]
fn fill_and_sign_says_what_to_do_in_full_in_a_narrow_window(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_outlines();
    let (view, win) = window(cx, Some(pdf.path().into()));
    win.simulate_resize(size(px(720.), px(600.)));
    let shown = |win: &mut VisualTestContext, message: &str| {
        win.run_until_parked();
        assert_window_tree(win).assert_visible(Role::Status, message);
        assert!(win.debug_bounds("Message").is_some(), "{message}");
    };
    win.simulate_keystrokes("ctrl-shift-s");
    shown(win, "Click a spot or drag an item. Arrows move · Shift+arrows resize");
    let page = logical(win, Role::Group, "Picture or page");
    let low = gpui::point(page.center().x + px(72.), page.bottom() - px(40.));
    win.simulate_click(low, gpui::Modifiers::default());
    let beside_the_spot = |win: &mut VisualTestContext, message: &str| {
        win.run_until_parked();
        assert_window_tree(win).assert_visible(Role::Status, message);
        assert!(win.debug_bounds("Message").is_none(), "{message} covers the page");
    };
    beside_the_spot(win, "Page 1 · S Signature · T Text · D Date");
    let placed = "Page 1 · Drag to move · Shift+arrows resize";
    win.simulate_keystrokes("d");
    beside_the_spot(win, placed);
    win.simulate_keystrokes("left");
    win.run_until_parked();
    assert!(win.debug_bounds("Message").is_none(), "a position stays in the footer");
    win.simulate_click(low, gpui::Modifiers::default());
    win.simulate_keystrokes("t");
    win.simulate_input("Paid");
    win.simulate_keystrokes("enter");
    beside_the_spot(win, placed);
    win.simulate_keystrokes("delete");
    shown(win, "Item removed.");
    win.simulate_keystrokes("t enter");
    let refused = view.read_with(win, |view, _| view.status.clone());
    assert!(!refused.is_empty() && view.read_with(win, |view, _| view.prompt.is_some()));
    shown(win, &refused);
}

#[gpui::test]
fn an_agent_error_after_markup_is_closed_is_shown_in_full(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    if Intake::isolated(dir.path(), &[]).is_none() {
        return;
    }
    std::fs::remove_file(std::env::var_os("CROWBAR_QUOTE_SOCKET").unwrap()).unwrap();
    let file = dir.path().join("photo.png");
    image::RgbaImage::new(300, 200).save(&file).unwrap();
    let (view, win) = window(cx, Some(file));
    win.simulate_resize(size(px(720.), px(600.)));
    win.dispatch_action(AskArea);
    settled(win, |win| view.read_with(win, |view, _| view.markup.is_some()));
    win.simulate_keystrokes("right");
    let press = |win: &mut VisualTestContext, key: &'static str| {
        let key = Keystroke::parse(key).unwrap();
        win.update(|w, cx| w.dispatch_keystroke(key, cx));
    };
    press(win, "enter");
    assert!(view.read_with(win, |view, _| view.busy));
    while view.read_with(win, |view, _| view.busy) {
        assert!(win.executor().tick());
    }
    press(win, "escape");
    press(win, "escape");
    assert!(view.read_with(win, |view, _| view.markup.is_none() && view.status.is_empty()));
    let error = "Could not reach the Agent drawer. Try again.";
    settled(win, |win| view.read_with(win, |view, _| view.status == error));
    assert_window_tree(win).assert_visible(Role::Status, error);
    assert!(win.debug_bounds("Message").is_some());
}
