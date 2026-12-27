// SPDX-License-Identifier: MIT
mod animation;
mod app;
mod child;
mod file_kind;
mod fingerprint;
mod handoff;
mod headless;
mod image_document;
mod image_input;
mod jump;
mod large_image;
mod lightbox;
mod markup;
mod media;
mod media_desktop;
mod media_view;
mod media_worker;
mod modern;
mod mpv_ffi;
mod pdf_document;
mod pdf_layout;
mod pdf_outline;
mod playback_state;
mod quiet;
mod render;
mod render_queue;
mod shortcuts;
#[cfg(test)]
mod tree_tests;
mod trim;
mod view_model;
mod vips;
mod wallpaper;

use app::{Viewer, is_pdf};
use crowbar_actions::watch::TimeFormatWatcher;
use crowbar_ui::{UiPalette, bootstrap_component_app, watch_component_theme};
use gpui::{
    Action, AnyElement, AnyWindowHandle, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Image,
    ImageFormat, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, PinchEvent, Pixels,
    Point, RenderImage, Role, ScrollEvent, ScrollHandle, ScrollStrategy, Size, Subscription, UniformListScrollHandle,
    Window, WindowBounds, WindowOptions, actions, canvas, div, img, prelude::*, px, relative, rgb, rgba, size,
    uniform_list,
};
use gpui_component::{
    Root,
    input::{InputState, RopeExt, Textarea, TextareaState},
};
use image_document::{LoadedImage, ViewState};
use pdf_document::{PdfDocument, SearchHit};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = viewer, no_json)]
struct SeekTenth(u8);

actions!(
    viewer,
    [
        Open,
        Compare,
        Hold,
        AskAgent,
        OpenMenu,
        MarkUp,
        AskArea,
        SaveCopy,
        PlayNext,
        SmallPrevious,
        SmallNext,
        ChapterPrevious,
        ChapterNext,
        SpeedDown,
        SpeedUp,
        SpeedReset,
        ToggleLoop,
        VolumeUp,
        VolumeDown,
        FocusSlider,
        ToggleMute,
        CycleSubtitle,
        CycleAudio,
        Quit,
        ZoomIn,
        ZoomOut,
        Fit,
        Actual,
        Rotate,
        RotateBack,
        Inspector,
        Previous,
        Next,
        PreviousPage,
        NextPage,
        PanUp,
        PanDown,
        First,
        Last,
        Find,
        GoTo,
        FillSign,
        TrimVideo,
        Thumbnails,
        Outline,
        Text,
        CopyImage,
        SetWallpaper,
        FollowThemeWallpaper,
        PinLockScreen,
        FollowDesktopWallpaper,
        CreateTheme,
        CopyPageText,
        SelectAll,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        TogglePlayback,
        NextFrame,
        PreviousFrame,
        NextMatch,
        PreviousMatch,
        Confirm,
        Dismiss,
        ToggleChrome,
        ToggleFullscreen,
        Shortcuts,
        ToggleGrid,
        Delete,
        Undo,
        ComparePrevious,
        PreviousFile,
        NextFile,
        OpenTile
    ]
);

fn init(cx: &mut gpui::App) {
    bootstrap_component_app(cx);
    crowbar_ui::bind_text_input_keys(cx);
    cx.bind_keys(shortcuts::bindings());
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Location {
    #[default]
    Start,
    Page(usize),
    Time(u64),
    /// The start of a video, with Trim open.
    Trim,
}

fn location(args: &[std::ffi::OsString]) -> Result<Location, String> {
    let [.., flag, value] = args else {
        return Ok(Location::Start);
    };
    let value = value.to_str().unwrap_or_default();
    if flag == "--page" {
        return value
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=2000).contains(n))
            .map(|n| Location::Page(n - 1))
            .ok_or_else(|| "Choose a PDF page from 1 to 2000.".into());
    }
    if flag == "--at" {
        let seconds = crowbar_actions::viewer::seconds(value).map_err(|e| e.to_string())?;
        return media_worker::milliseconds(seconds)
            .map(Location::Time)
            .ok_or_else(|| "Invalid media time.".into());
    }
    Ok(Location::Start)
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!(
            "{} {}",
            crowbar_actions::viewer::VIEWER_PROGRAM,
            env!("CARGO_PKG_VERSION")
        );
        return std::process::ExitCode::SUCCESS;
    }
    if first.as_deref() == Some(std::ffi::OsStr::new(crowbar_actions::viewer::HEADLESS)) {
        return headless::run();
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--inspect")) {
        let result = args
            .next()
            .ok_or("A file path is required.".to_string())
            .and_then(|path| {
                let path = view_model::parse_open_path(&path)?;
                if is_pdf(&path) {
                    let d = PdfDocument::open(&path)?;
                    Ok(serde_json::json!({"kind":"pdf","pages":d.page_count()}))
                } else {
                    let d = image_document::load_image(&path)?;
                    let (width, height) = d.dimensions();
                    Ok(serde_json::json!({"kind":"image","width":width,"height":height}))
                }
            });
        return match result {
            Ok(v) => {
                println!("{v}");
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let trimming = first.as_deref() == Some(std::ffi::OsStr::new(crowbar_actions::viewer::TRIM));
    let (paths, comparison, location) = if trimming {
        let (Some(path), None) = (args.next(), args.next()) else {
            eprintln!("Choose one video to trim.");
            return std::process::ExitCode::FAILURE;
        };
        (vec![PathBuf::from(path)], None, Location::Trim)
    } else if first.as_deref() == Some(std::ffi::OsStr::new("compare")) {
        match lightbox::Launch::parse(args) {
            Ok(launch) => (Vec::new(), Some(launch), Location::Start),
            Err(error) => {
                eprintln!("{error}");
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        let mut paths: Vec<_> = first.into_iter().chain(args).collect();
        let location = match location(&paths) {
            Ok(location) => location,
            Err(error) => {
                eprintln!("{error}");
                return std::process::ExitCode::FAILURE;
            }
        };
        if location != Location::Start {
            paths.truncate(paths.len() - 2);
            if paths.is_empty() {
                eprintln!("Choose a file for this location.");
                return std::process::ExitCode::FAILURE;
            }
        }
        (paths.into_iter().map(PathBuf::from).collect(), None, location)
    };
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            crowbar_ui::time_format::follow(cx, |updates| {
                TimeFormatWatcher::for_user(move |format| updates.force_send(format).is_ok()).ok()
            });
            let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
            if let Err(e) = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("com.crowbaros.Viewer".into()),
                    window_min_size: Some(size(px(720.), px(480.))),
                    ..Default::default()
                },
                move |w, cx| {
                    let v = cx.new(|cx| {
                        let mut viewer = Viewer::new(None, w, cx);
                        jump::start(cx);
                        if let Some(launch) = comparison {
                            lightbox::open(&mut viewer, launch, cx);
                        } else if !paths.is_empty() {
                            viewer.open_at(paths, location, cx);
                        }
                        viewer
                    });
                    cx.new(|cx| Root::new(v, w, cx))
                },
            ) {
                eprintln!("Could not open Viewer: {e}");
                cx.quit();
            }
        }));
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::app::{readable_pdf_text, rotated_pixels};
    use super::*;
    #[gpui::test]
    fn viewer_startup_uses_the_requested_page_without_clamping_invalid_citations(cx: &mut gpui::TestAppContext) {
        let file = pdf_document::tests::fixture_with_outlines();
        cx.update(init);
        for page in ["2", "4"] {
            let target = location(&["--page".into(), page.into()]).unwrap();
            let (viewer, win) = cx.add_window_view(|w, cx| {
                let mut viewer = Viewer::new(None, w, cx);
                viewer.open_at(vec![file.path().into()], target, cx);
                viewer
            });
            win.run_until_parked();
            win.update(|_, cx| {
                let viewer = viewer.read(cx);
                if page == "2" {
                    assert_eq!(viewer.position(), Some((1, 3)));
                    assert_eq!(viewer.text_page, Some(1));
                    assert!(viewer.pages.contains_key(&1));
                } else {
                    assert!(viewer.document.is_none());
                    assert!(!viewer.status.is_empty());
                }
            });
        }
        assert_eq!(
            location(&["--at".into(), "01:02.125".into()]).unwrap(),
            Location::Time(62125)
        );
        assert!(location(&["--page".into(), "0".into()]).is_err());
    }

    #[gpui::test]
    fn a_large_image_opens_in_view_and_manual_zoom_survives_rotation(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Panorama.png");
        image::RgbaImage::new(4096, 64).save(&path).unwrap();
        cx.update(init);
        let (view, cx) = cx.add_window_view(|w, cx| Viewer::new(None, w, cx));
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.raster.is_some());
            assert!(s.view.zoom > 0. && s.view.zoom * 4096. <= f32::from(w.viewport_size().width));
        });
        cx.simulate_keystrokes("ctrl-r");
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.view.zoom * 4096. <= f32::from(w.viewport_size().height));
        });
        cx.simulate_keystrokes("ctrl-1 ctrl-r");
        cx.run_until_parked();
        cx.update(|_, cx| assert!((view.read(cx).view.zoom - 1.).abs() < f32::EPSILON));
    }

    #[gpui::test]
    fn page_keys_still_browse_pictures(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("A.png");
        let second = dir.path().join("B.png");
        for path in [&first, &second] {
            image::RgbaImage::new(4, 3).save(path).unwrap();
        }
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first.clone()), w, cx));
        win.run_until_parked();
        for (key, expected) in [("pagedown", second), ("pageup", first)] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            win.update(|_, cx| assert_eq!(view.read(cx).path.as_ref(), Some(&expected)));
        }
    }

    #[gpui::test]
    fn opening_from_files_keeps_the_picture_until_another_is_ready(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("Early frost.png");
        let second = dir.path().join("Late frost.png");
        image::RgbaImage::new(4, 3).save(&first).unwrap();
        image::RgbaImage::new(8, 6).save(&second).unwrap();
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| Viewer::new(Some(first.clone()), window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-r");
        cx.run_until_parked();
        let original = cx.update(|_, cx| view.read(cx).raster.as_ref().unwrap().image.clone());
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).view.quarter_turns, 1));
        for answer in [
            None,
            Some(vec![dir.path().join("missing.png")]),
            Some(Vec::new()),
            Some(vec![PathBuf::from("relative.png")]),
        ] {
            cx.simulate_keystrokes("ctrl-o ctrl-o");
            assert!(cx.did_prompt_for_paths());
            let error = answer.is_some();
            cx.simulate_path_prompt_response(|options| {
                assert!(options.files && !options.directories && options.multiple);
                answer
            });
            cx.run_until_parked();
            assert!(!cx.did_prompt_for_paths());
            cx.update(|_, cx| {
                let s = view.read(cx);
                assert!(!s.busy && s.prompt.is_none());
                assert_eq!(s.path.as_ref(), Some(&first));
                assert!(Arc::ptr_eq(&s.raster.as_ref().unwrap().image, &original));
                assert_eq!(s.status.contains("Could not"), error);
            });
        }
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![second.clone()]));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert_eq!(s.path.as_ref(), Some(&second));
            let image = s.raster.as_ref().unwrap();
            assert_eq!((image.width, image.height), (8, 6));
            assert!((s.view.zoom - 1.).abs() < f32::EPSILON);
            assert!(s.status.is_empty() && !s.busy);
        });
    }
    #[gpui::test]
    fn quiet_layers_unwind_in_order_and_single_keys_stay_out_of_text(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            image::RgbaImage::new(40, 30).save(dir.path().join(name)).unwrap();
        }
        cx.update(init);
        let first = dir.path().join("a.png");
        let (view, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(first.clone()), w, cx));
        cx.run_until_parked();
        let layers = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| view.read(cx).layers());

        cx.simulate_keystrokes("tab");
        assert!(layers(cx).chrome_hidden && !layers(cx).chrome_shown());
        cx.update(|_, cx| assert!(view.read(cx).hud.text().is_some(), "hiding chrome says how to return"));
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert_eq!(s.path.as_deref(), Some(dir.path().join("c.png").as_path()));
            assert_eq!(
                s.hud.text(),
                Some("3 / 3"),
                "position shows in the HUD while chrome is hidden"
            );
        });
        cx.simulate_keystrokes("home");
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).path.as_ref(), Some(&first)));
        cx.simulate_keystrokes("+");
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!((s.view.zoom - 1.2).abs() < 1e-4);
            assert_eq!(s.hud.text(), Some("120%"));
        });
        cx.simulate_keystrokes("1 shift-r");
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).view.quarter_turns, 3));

        cx.simulate_keystrokes("f ?");
        let open = layers(cx);
        assert!(open.fullscreen && open.sheet && open.chrome_hidden);
        cx.update(|w, _| assert!(w.is_fullscreen()));
        cx.simulate_keystrokes("escape");
        assert!(!layers(cx).sheet && layers(cx).fullscreen);
        cx.simulate_keystrokes("escape");
        cx.update(|w, _| assert!(!w.is_fullscreen()));
        assert!(!layers(cx).fullscreen && layers(cx).chrome_hidden);
        cx.simulate_keystrokes("escape");
        assert!(layers(cx).chrome_shown());
        cx.update(|_, cx| assert_eq!(view.read(cx).hud.text(), None, "showing chrome clears the HUD"));
        cx.simulate_keystrokes("escape");
        assert_eq!(layers(cx), quiet::Open::default());

        cx.simulate_keystrokes("?");
        assert!(layers(cx).sheet);
        cx.simulate_keystrokes("?");
        assert!(!layers(cx).sheet);
    }

    #[gpui::test]
    fn quiet_controls_follow_confirmed_fullscreen_changes(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        image::RgbaImage::new(32, 20).save(&path).unwrap();
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        win.run_until_parked();
        win.update(|w, _| w.toggle_fullscreen());
        win.simulate_resize(size(px(1280.), px(960.)));
        win.run_until_parked();
        win.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.fullscreen);
            assert!(s.hud.text().is_some_and(|hint| hint.contains("fullscreen")));
        });
        win.update(|w, _| w.toggle_fullscreen());
        win.simulate_resize(size(px(800.), px(600.)));
        win.run_until_parked();
        win.update(|_, cx| {
            let s = view.read(cx);
            assert!(!s.fullscreen);
            assert_eq!(s.hud.text(), None);
        });
        win.simulate_keystrokes("tab 1");
        win.update(|_, cx| assert_eq!(view.read(cx).hud.text(), Some("100%")));
        win.simulate_keystrokes("0");
        win.update(|_, cx| {
            let s = view.read(cx);
            assert_eq!(s.hud.text(), Some(format!("{:.0}%", s.view.zoom * 100.).as_str()));
        });
        win.simulate_keystrokes("ctrl-o");
        win.simulate_path_prompt_response(|_| Some(vec![dir.path().join("missing.png")]));
        win.run_until_parked();
        win.update(|_, cx| assert!(view.read(cx).hud.text().unwrap().contains("Could not")));
    }

    #[gpui::test]
    fn reading_all_shortcuts_from_the_keyboard_leaves_the_picture_alone(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.png");
        for name in ["a.png", "b.png"] {
            image::RgbaImage::new(40, 30).save(dir.path().join(name)).unwrap();
        }
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(first.clone()), w, cx));
        win.simulate_resize(size(px(720.), px(480.)));
        win.run_until_parked();
        win.simulate_keystrokes("?");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(Role::ListItem, "Tab, Hide or show controls").is_some());
        assert!(tree.find(Role::ListItem, "?, Show these shortcuts").is_some());
        win.simulate_keystrokes("pagedown");
        win.run_until_parked();
        win.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.sheet && s.sheet_focus.is_focused(w));
            assert_eq!(s.path.as_ref(), Some(&first));
            assert!(s.sheet_scroll.offset().y < px(0.));
        });
        win.simulate_keystrokes("end");
        win.run_until_parked();
        win.update(|_, cx| {
            let scroll = &view.read(cx).sheet_scroll;
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        });
        win.simulate_keystrokes("home");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).sheet_scroll.offset().y, px(0.)));
        win.simulate_keystrokes("r ctrl-o");
        win.run_until_parked();
        assert!(!win.did_prompt_for_paths());
        win.update(|_, cx| assert_eq!(view.read(cx).view.quarter_turns, 0));
        win.simulate_keystrokes("escape pagedown");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(view.read(cx).path, Some(dir.path().join("b.png"))));
    }

    #[gpui::test]
    fn the_bars_grow_with_the_text_size_and_the_picture_still_fits_between_them(cx: &mut gpui::TestAppContext) {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Portrait.png");
        image::RgbaImage::new(900, 1500).save(&path).unwrap();
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        for (width, height) in [(1000_f32, 720_f32), (640., 480.)] {
            win.simulate_resize(gpui::size(px(width), px(height)));
            for text in [11, 13, 20, 13] {
                let chosen = crowbar_ui::UiPalette::default().with_text_size(TextSize::new(text).unwrap());
                view.update(win, |viewer, cx| {
                    crowbar_ui::sync_component_theme(chosen, cx);
                    viewer.set_palette(chosen, cx);
                });
                win.run_until_parked();
                let palette = app::fitted_palette(chosen, px(width));
                let size = palette.text_size();
                assert_eq!(
                    size.px() == text,
                    width >= app::ROOMY_WINDOW || text <= 13,
                    "{width} at {text}px"
                );
                let at = format!("{width}x{height} at {text}px");
                let tree = crowbar_ui::assert_window_tree(win);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                for control in tree.controls.iter().filter(|c| !c.hidden) {
                    if let Some(b) = control.bounds {
                        assert!(
                            b.x0 >= 0.
                                && b.y0 >= 0.
                                && b.x1 <= f64::from(width) * scale
                                && b.y1 <= f64::from(height) * scale,
                            "{at}: {} {b:?}",
                            control.name
                        );
                    }
                }
                let bars = crowbar_ui::titlebar_height(palette) + palette.grow(app::FOOTER_HEIGHT);
                assert_eq!(
                    bars,
                    px(size.grow(crowbar_ui::TITLEBAR_HEIGHT) + size.grow(app::FOOTER_HEIGHT))
                );
                win.update(|_, cx| {
                    assert_eq!(view.read(cx).palette, palette, "{at}");
                    assert_eq!(
                        gpui_component::Theme::global(cx).font_size,
                        palette.interface.px(16.),
                        "{at}"
                    );
                });
                win.update(|_, cx| {
                    let viewer = view.read(cx);
                    let pane = viewer.image_scroll.bounds();
                    assert_eq!(pane.top(), crowbar_ui::titlebar_height(palette), "{at}");
                    assert_eq!(pane.size.height, px(height) - bars, "{at}");
                    let picture = 1500. * viewer.view.zoom + 2. * app::CANVAS_PADDING;
                    assert!(px(picture) <= pane.size.height + px(0.5), "{at}: {picture} in {pane:?}");
                    assert!(px(picture) >= pane.size.height - px(1.5), "{at}: {picture} in {pane:?}");
                });
            }
        }
    }

    #[gpui::test]
    fn wheel_zoom_keeps_an_off_center_stripe_under_the_pointer_in_the_window(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Landscape.png");
        image::RgbaImage::new(1500, 900).save(&path).unwrap();
        cx.update(init);
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        win.simulate_resize(gpui::size(px(1000.), px(720.)));
        win.run_until_parked();
        let stripe = |win: &mut gpui::VisualTestContext| {
            win.update(|_, cx| {
                let viewer = view.read(cx);
                let scroll = &viewer.image_scroll;
                let pane = scroll.bounds();
                let width = 1500. * viewer.view.zoom;
                let outset = ((f32::from(pane.size.width) - width) / 2.).max(app::CANVAS_PADDING);
                let x = pane.origin.x + scroll.offset().x + px(outset + width * 0.65);
                gpui::point(x, pane.center().y)
            })
        };
        let at = stripe(win);
        for _ in 0..3 {
            win.simulate_event(ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(45.))),
                ..Default::default()
            });
            win.run_until_parked();
            let after = stripe(win);
            assert!(
                (f32::from(after.x) - f32::from(at.x)).abs() < 1.,
                "{at:?} moved to {after:?}"
            );
        }
        win.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.image_scroll.offset().x < px(-400.));
            let actual = s.image_scroll.bounds_for_item(0).unwrap().size;
            assert!((f32::from(actual.width) - (1500. * s.view.zoom + 2. * app::CANVAS_PADDING)).abs() < 1.);
        });
    }

    #[gpui::test]
    fn hud_messages_expire_and_wheel_zoom_follows_the_pointer(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Wide.png");
        image::RgbaImage::new(400, 300).save(&path).unwrap();
        cx.update(init);
        let (view, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        cx.update(|_, cx| assert!(view.read(cx).hud.text().is_some()));
        cx.executor().advance_clock(quiet::HUD_DURATION);
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).hud.text(), None));
        cx.simulate_keystrokes("tab");

        let zoom = cx.update(|_, cx| view.read(cx).view.zoom);
        let center = cx.update(|_, cx| view.read(cx).image_scroll.bounds().center());
        cx.simulate_event(ScrollEvent {
            position: center,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 1.)),
            ..Default::default()
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(
                (s.view.zoom - zoom * quiet::ZOOM_STEP).abs() < 1e-4,
                "a wheel notch zooms one step"
            );
            assert!(s.scale == app::ImageScale::Manual);
        });
        cx.simulate_event(ScrollEvent {
            position: center,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-45.))),
            ..Default::default()
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(
                (view.read(cx).view.zoom - zoom).abs() < 1e-4,
                "a Fulcrum wheel notch in pixels reverses the line-based zoom"
            );
        });
        cx.simulate_mouse_move(center, None, gpui::Modifiers::none());
        for (phase, delta, scale) in [
            (gpui::TouchPhase::Started, 0., 1.),
            (gpui::TouchPhase::Moved, 0.25, 1.25),
            (gpui::TouchPhase::Moved, 0.25, 1.5),
            (gpui::TouchPhase::Ended, 0., 1.5),
            (gpui::TouchPhase::Started, 0., 1.5),
            (gpui::TouchPhase::Moved, -0.5, 0.75),
            (gpui::TouchPhase::Cancelled, 0., 1.5),
        ] {
            cx.simulate_event(gpui::PinchEvent {
                position: center,
                delta,
                phase,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|_, cx| assert!((view.read(cx).view.zoom - zoom * scale).abs() < 1e-3));
        }
    }

    #[gpui::test]
    fn finite_animations_hold_the_last_frame_until_replayed_or_stepped(cx: &mut gpui::TestAppContext) {
        use image::codecs::gif::{GifEncoder, Repeat};
        let dir = tempfile::tempdir().unwrap();
        cx.update(init);
        for (name, plays) in [("Once.gif", 1), ("Twice.gif", 2), ("Twice.webp", 2)] {
            let path = dir.path().join(name);
            if name.ends_with(".gif") {
                let mut encoder = GifEncoder::new(std::fs::File::create(&path).unwrap());
                if plays > 1 {
                    encoder.set_repeat(Repeat::Finite(plays - 1)).unwrap();
                }
                for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                    let buffer = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
                    let delay = image::Delay::from_numer_denom_ms(50, 1);
                    encoder
                        .encode_frame(image::Frame::from_parts(buffer, 0, 0, delay))
                        .unwrap();
                }
            } else {
                let mut bytes = include_bytes!("testdata/two-frames.webp").to_vec();
                let at = bytes.windows(4).position(|id| id == b"ANIM").unwrap() + 12;
                bytes[at..at + 2].copy_from_slice(&plays.to_le_bytes());
                std::fs::write(&path, bytes).unwrap();
            }
            let (view, win) = cx.add_window_view(|w, cx| {
                let mut s = Viewer::new(None, w, cx);
                s.motion = || true;
                s
            });
            win.simulate_keystrokes("ctrl-o");
            win.simulate_path_prompt_response(|_| Some(vec![path]));
            win.run_until_parked();
            let state = |win: &mut gpui::VisualTestContext| {
                win.update(|_, cx| {
                    let playback = view.read(cx).playback.unwrap();
                    (playback.displayed(), playback.playing())
                })
            };
            for index in 0..usize::from(plays) * 2 {
                assert_eq!(state(win), (index % 2, true), "{name} at {index}");
                let delay = win.update(|_, cx| {
                    let Some(app::Document::Image(loaded, ..)) = &view.read(cx).document else {
                        panic!()
                    };
                    let animation = loaded.animation.as_ref().unwrap();
                    assert_eq!(animation.index, index % 2);
                    animation.delay
                });
                win.executor().advance_clock(delay);
                win.run_until_parked();
            }
            assert_eq!(state(win), (1, false), "{name}");
            win.simulate_keystrokes("space");
            win.run_until_parked();
            assert_eq!(state(win), (0, true));
            win.simulate_keystrokes(",");
            win.run_until_parked();
            assert_eq!(state(win), (1, false));
            win.simulate_keystrokes(".");
            win.run_until_parked();
            assert_eq!(state(win), (0, false));
        }
    }

    #[gpui::test]
    fn reduced_motion_opens_an_animation_paused_until_space(cx: &mut gpui::TestAppContext) {
        use image::codecs::gif::{GifEncoder, Repeat};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Blink.gif");
        {
            let mut encoder = GifEncoder::new(std::fs::File::create(&path).unwrap());
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let buffer = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
                let delay = image::Delay::from_numer_denom_ms(50, 1);
                encoder
                    .encode_frame(image::Frame::from_parts(buffer, 0, 0, delay))
                    .unwrap();
            }
        }
        cx.update(init);
        let (view, cx) = cx.add_window_view(|w, cx| {
            let mut viewer = Viewer::new(None, w, cx);
            viewer.motion = || false;
            viewer
        });
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        cx.run_until_parked();
        let playback = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| view.read(cx).playback.unwrap());
        assert!(!playback(cx).playing());
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(playback(cx).frame(), 0, "a paused animation never advances on its own");
        cx.simulate_keystrokes("space");
        cx.executor().advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        assert!(playback(cx).playing() && playback(cx).frame() == 1, "Space plays it");
    }

    #[gpui::test]
    fn an_animated_gif_plays_pauses_and_steps_frames(cx: &mut gpui::TestAppContext) {
        use image::codecs::gif::{GifEncoder, Repeat};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Spinner.gif");
        {
            let mut encoder = GifEncoder::new(std::fs::File::create(&path).unwrap());
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for color in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
                let buffer = image::RgbaImage::from_pixel(6, 4, image::Rgba(color));
                let delay = image::Delay::from_numer_denom_ms(100, 1);
                encoder
                    .encode_frame(image::Frame::from_parts(buffer, 0, 0, delay))
                    .unwrap();
            }
        }
        cx.update(init);
        let (view, cx) = cx.add_window_view(|w, cx| {
            let mut viewer = Viewer::new(None, w, cx);
            viewer.motion = || true;
            viewer
        });
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        cx.run_until_parked();
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let s = view.read(cx);
                let playback = s.playback.expect("a GIF with three frames animates");
                (
                    playback.frame(),
                    playback.playing(),
                    s.raster.as_ref().unwrap().image.clone(),
                )
            })
        };
        let (frame, playing, first) = state(cx);
        assert_eq!((frame, playing), (0, true));

        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        let (frame, playing, second) = state(cx);
        assert_eq!((frame, playing), (1, true));
        assert!(!Arc::ptr_eq(&first, &second), "the next frame is drawn");

        cx.simulate_keystrokes("space");
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(state(cx).0, 1, "a paused animation keeps its frame");
        assert!(!state(cx).1);

        cx.simulate_keystrokes(". .");
        cx.run_until_parked();
        assert_eq!(state(cx).0, 0, "stepping wraps past the last frame");
        cx.simulate_keystrokes(",");
        cx.run_until_parked();
        assert_eq!(state(cx).0, 2);
        cx.simulate_keystrokes("r");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let raster = view.read(cx).raster.as_ref().unwrap();
            assert_eq!((raster.width, raster.height), (4, 6));
            view.update(cx, |s, cx| {
                s.rotate(false, cx);
                s.toggle_playback(cx);
                s.toggle_playback(cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = view.read(cx);
            let raster = s.raster.as_ref().unwrap();
            assert_eq!(
                (raster.width, raster.height),
                (6, 4),
                "pausing while the frame renders keeps the rotation"
            );
            assert_eq!(s.playback.unwrap().frame(), 2);
        });

        cx.simulate_keystrokes("space");
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(state(cx), (0, true, state(cx).2));

        cx.simulate_keystrokes("ctrl-i");
        cx.update(|_, cx| {
            let s = view.read(cx);
            let Some(app::Document::Image(loaded, _)) = &s.document else {
                panic!("an image is open");
            };
            assert!(loaded.metadata.iter().any(|(k, v)| k == "Frames" && v == "3"));
            assert!(
                loaded
                    .metadata
                    .iter()
                    .any(|(k, v)| k == "Format" && v == "Animated GIF")
            );
        });
        let displayed = state(cx).2;
        cx.simulate_keystrokes("ctrl-e");
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).markup.is_some()));
        let (frame, playing, current) = state(cx);
        assert_eq!((frame, playing), (0, false));
        assert!(Arc::ptr_eq(&displayed, &current));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.step_frame(true, cx);
                s.step_frame(false, cx);
                s.step_frame(true, cx);
                s.begin_markup(true, w, cx);
            });
        });
        cx.run_until_parked();
        let (frame, playing, current) = state(cx);
        assert_eq!((frame, playing), (0, false));
        assert!(Arc::ptr_eq(&displayed, &current));
    }

    #[gpui::test]
    #[ignore = "peer for the saved appearance journey"]
    fn appearance_journey_viewer(cx: &mut gpui::TestAppContext) {
        use std::io::Write;
        let (_, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
        cx.update(crowbar_ui::with_user_theme(bootstrap_component_app));
        let (viewer, cx) = cx.add_window_view(|window, cx| Viewer::new(None, window, cx));
        cx.run_until_parked();
        let active = crowbar_ui::load_user_active_theme();
        let palette = cx.update(|_, cx| viewer.read(cx).palette);
        assert_eq!(palette, UiPalette::from_active(&active));
        let report = serde_json::json!({
            "theme_id": active.theme_id, "background": active.background,
            "accent": crowbar_theme::hex(palette.accent), "canvas": crowbar_theme::hex(palette.canvas),
            "icons": palette.icons.treatment,
            "neutral_folders": palette.icons.folder == palette.text,
        });
        writeln!(driver, "{report}").unwrap();
    }

    #[test]
    fn pdf_routing_uses_contents_when_the_name_has_no_pdf_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("download");
        std::fs::write(&path, b"%PDF-1.4\n").unwrap();
        assert!(is_pdf(&path));
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(!is_pdf(&path));
    }
    #[test]
    fn optional_pdf_text_failure_leaves_a_readable_notice() {
        assert!(readable_pdf_text(Err("Copying is restricted.".into())).contains("Text is unavailable"));
        assert_eq!(readable_pdf_text(Ok("Page content".into())), "Page content");
    }
    #[test]
    fn copying_and_displaying_use_the_same_rotation() {
        let loaded = LoadedImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            metadata: vec![],
            original: None,
            native_format: None,
            animation: None,
        };
        let rotated = rotated_pixels(&loaded, 0, 1).unwrap();
        assert_eq!(rotated.dimensions(), (1, 2));
        assert_eq!(rotated.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(rotated.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert_eq!(rotated_pixels(&loaded, 0, 4).unwrap().into_raw(), loaded.rgba);
    }

    #[gpui::test]
    fn multiple_files_from_the_picker_keep_the_returned_order_and_repetitions(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let [a, b, c] = ["a.png", "b.png", "c.png"].map(|name| dir.path().join(name));
        for path in [&a, &b, &c] {
            image::RgbaImage::new(4, 3).save(path).unwrap();
        }
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(None, w, cx));
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-o");
        let files = vec![c.clone(), a, c];
        win.simulate_path_prompt_response(|options| {
            assert!(options.multiple);
            Some(files.clone())
        });
        win.run_until_parked();
        for (i, path) in files.iter().enumerate() {
            win.update(|_, cx| {
                let s = viewer.read(cx);
                assert_eq!(s.path.as_ref(), Some(path));
                assert_eq!(s.position(), Some((i, 3)));
            });
            win.simulate_keystrokes("alt-right");
            win.run_until_parked();
        }
    }
}
