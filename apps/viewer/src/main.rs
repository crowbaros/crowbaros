// SPDX-License-Identifier: MIT
mod app;
mod image_document;
mod markup;
mod pdf_document;
mod pdf_layout;
mod pdf_outline;
mod render;
mod view_model;
mod wallpaper;

use app::{Viewer, is_pdf};
use crowbar_ui::{UiPalette, bootstrap_component_app, watch_component_theme};
use gpui::{
    Action, AnyElement, AnyWindowHandle, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Image,
    ImageFormat, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, RenderImage,
    ScrollEvent, ScrollHandle, ScrollStrategy, Size, Subscription, UniformListScrollHandle, Window, WindowBounds,
    WindowOptions, actions, canvas, div, img, prelude::*, px, rgb, rgba, size, uniform_list,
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

actions!(
    viewer,
    [
        Open,
        AskAgent,
        MarkUp,
        AskArea,
        SaveCopy,
        Quit,
        ZoomIn,
        ZoomOut,
        Fit,
        Actual,
        Rotate,
        Inspector,
        Previous,
        Next,
        PreviousPage,
        NextPage,
        PanUp,
        PanDown,
        Find,
        GoTo,
        FillSign,
        Thumbnails,
        Outline,
        Text,
        CopyImage,
        SetWallpaper,
        FollowThemeWallpaper,
        CopyPageText,
        SelectAll,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        NextMatch,
        PreviousMatch,
        Confirm,
        Dismiss
    ]
);

fn init(cx: &mut gpui::App) {
    bootstrap_component_app(cx);
    crowbar_ui::bind_text_input_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-e", MarkUp, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("ctrl-shift-l", AskArea, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("ctrl-s", SaveCopy, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("ctrl-shift-a", AskAgent, Some("Viewer && !Signing")),
        KeyBinding::new("ctrl-o", Open, Some("Viewer")),
        KeyBinding::new("ctrl-q", Quit, Some("Viewer")),
        KeyBinding::new("ctrl-=", ZoomIn, Some("Viewer")),
        KeyBinding::new("ctrl-+", ZoomIn, Some("Viewer")),
        KeyBinding::new("ctrl--", ZoomOut, Some("Viewer")),
        KeyBinding::new("ctrl-0", Fit, Some("Viewer")),
        KeyBinding::new("ctrl-1", Actual, Some("Viewer")),
        KeyBinding::new("ctrl-r", Rotate, Some("Viewer")),
        KeyBinding::new("ctrl-shift-w", SetWallpaper, Some("Viewer && !Input")),
        KeyBinding::new("ctrl-alt-w", FollowThemeWallpaper, Some("Viewer && !Input")),
        KeyBinding::new("ctrl-i", Inspector, Some("Viewer")),
        KeyBinding::new("ctrl-b", Thumbnails, Some("Viewer")),
        KeyBinding::new("ctrl-shift-o", Outline, Some("Viewer")),
        KeyBinding::new("ctrl-shift-s", FillSign, Some("Viewer && !Input")),
        KeyBinding::new("ctrl-t", Text, Some("Viewer && !Signing")),
        KeyBinding::new("left", Previous, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("right", Next, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("up", PanUp, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("down", PanDown, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("pageup", PreviousPage, Some("Viewer && !Input")),
        KeyBinding::new("pagedown", NextPage, Some("Viewer && !Input")),
        KeyBinding::new("f3", NextMatch, Some("Viewer && !Signing")),
        KeyBinding::new("shift-f3", PreviousMatch, Some("Viewer && !Signing")),
        KeyBinding::new("ctrl-shift-c", CopyPageText, Some("Viewer")),
        KeyBinding::new("ctrl-f", Find, Some("Viewer && !Signing")),
        KeyBinding::new("ctrl-f", Find, Some("Viewer && !Signing > Input")),
        KeyBinding::new("ctrl-g", GoTo, Some("Viewer")),
        KeyBinding::new("ctrl-c", CopyImage, Some("Viewer && !Input")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("shift-left", SelectLeft, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("shift-right", SelectRight, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("shift-up", SelectUp, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("shift-down", SelectDown, Some("Viewer && !Input && !Signing")),
        KeyBinding::new("enter", Confirm, Some("ViewerPrompt > Input")),
        KeyBinding::new("up", PanUp, Some("ViewerOutline")),
        KeyBinding::new("down", PanDown, Some("ViewerOutline")),
        KeyBinding::new("enter", Confirm, Some("ViewerOutline")),
        KeyBinding::new("escape", Dismiss, Some("Viewer")),
    ]);
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("crowbaros-viewer {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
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
                    Ok(serde_json::json!({"kind":"image","width":d.width,"height":d.height}))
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
    let path = first.map(PathBuf::from);
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
            if let Err(e) = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("com.crowbaros.Viewer".into()),
                    window_min_size: Some(size(px(720.), px(480.))),
                    ..Default::default()
                },
                move |w, cx| {
                    let v = cx.new(|cx| Viewer::new(path, w, cx));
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
                assert!(options.files && !options.directories && !options.multiple);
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
        };
        let rotated = rotated_pixels(&loaded, 1).unwrap();
        assert_eq!(rotated.dimensions(), (1, 2));
        assert_eq!(rotated.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(rotated.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert_eq!(rotated_pixels(&loaded, 4).unwrap().into_raw(), loaded.rgba);
    }
}
