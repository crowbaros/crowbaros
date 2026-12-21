// SPDX-License-Identifier: MIT
use super::*;
use gpui::{TestAppContext, point};

fn visual_quote(request: QuoteRequest, picture: Picture) -> Result<QuoteRequest, String> {
    output::Output {
        picture,
        native: None,
        original: None,
        turns: 0,
    }
    .submit(request, &Arc::default())
}

#[gpui::test]
fn saving_a_rotation_or_crop_uses_the_picker_and_preserves_the_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.png");
    let copy = dir.path().join("photo-edited.png");
    let source = image::RgbaImage::from_fn(160, 120, |x, y| image::Rgba([x as u8, y as u8, 49, 255]));
    source.save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-r");
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| Some(path.clone()));
    win.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    win.simulate_keystrokes("k");
    let mut at = |x, y| {
        win.update(|w, cx| {
            let viewport = viewer
                .read(cx)
                .markup
                .as_ref()
                .unwrap()
                .editor
                .viewport(canvas(w, UiPalette::default()));
            let pos = viewport.screen(Pt::from_xy(x, y));
            point(px(pos.x), px(pos.y))
        })
    };
    let (a, b) = (at(10., 10.), at(100., 120.));
    win.simulate_mouse_down(a, MouseButton::Left, Default::default());
    win.simulate_mouse_move(b, MouseButton::Left, Default::default());
    win.simulate_mouse_up(b, MouseButton::Left, Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-p");
    win.run_until_parked();
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| None);
    win.run_until_parked();
    win.update(|_, cx| assert!(viewer.read(cx).markup.as_ref().unwrap().edited()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(copy.clone()));
    win.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let rotated = image::imageops::rotate90(&source);
    let expected = image::imageops::crop_imm(&rotated, 10, 10, 90, 110).to_image();
    assert_eq!(image::open(&copy).unwrap().into_rgba8(), expected);
}

#[test]
fn the_theme_handoff_refuses_a_replacement_for_the_saved_edit() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("edit.png");
    let saved = save_copy(&copy, &image::RgbaImage::new(2, 2)).unwrap();
    saved.verify().unwrap();
    std::fs::write(&copy, b"different picture").unwrap();
    assert!(handoff::open_saved_picture(&saved).unwrap_err().contains("changed"));
}

#[test]
fn saving_a_copy_refuses_existing_files_links_and_special_files() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    let link = dir.path().join("link.png");
    let alias = dir.path().join("alias.png");
    let fifo = dir.path().join("pipe.png");
    std::fs::write(&source, b"source").unwrap();
    std::os::unix::fs::symlink(&source, &link).unwrap();
    std::fs::hard_link(&source, &alias).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::RUSR).unwrap();
    for path in [&source, &link, &alias, &fifo] {
        assert!(save_copy(path, &image::RgbaImage::new(2, 2)).is_err());
    }
    assert_eq!(std::fs::read(source).unwrap(), b"source");
}

#[test]
fn selection_uses_the_original_page_coordinates_and_only_the_flattened_pixels() {
    let source = RgbaImage::from_pixel(64, 48, image::Rgba([26, 170, 96, 255]));
    let mut request = quote::document(
        "com.crowbaros.Viewer",
        Some(Path::new("/work/report.pdf")),
        None,
        Some(8),
    )
    .unwrap();
    let raster = Raster::new(64, 48, source.into_raw()).unwrap();
    let mut m = Markup::new(raster, request.clone(), true).unwrap();
    m.editor.document.picture.crop = PixelRect {
        x: 10,
        y: 4,
        width: 50,
        height: 40,
    };
    m.region = Some(Region {
        start: (18., 16.),
        end: (3., 2.),
    });
    let mut picture = m.editor.picture().clone();
    picture.layers.push(crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(9., 3.),
        end: Pt::from_xy(32., 24.),
        color: 0x000000,
        width: 2.,
    });
    picture.crop = m.selection().unwrap();
    request = visual_quote(request, picture).unwrap();
    let QuoteRequest::Submit {
        text, images, metadata, ..
    } = request;
    assert_eq!(text.as_deref(), Some("/work/report.pdf"));
    assert_eq!(metadata.page, Some(8));
    assert_eq!(
        metadata.region,
        Some(QuoteRegion {
            x: 13,
            y: 6,
            width: 15,
            height: 14
        })
    );
    let expected = RgbaImage::from_pixel(15, 14, image::Rgba([0, 0, 0, 255]));
    assert_eq!(images, [quote::png(&expected, "Viewer selection").unwrap()]);
}

#[gpui::test]
fn area_selection_can_be_adjusted_from_the_keyboard_and_empty_gestures_do_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.png");
    image::RgbaImage::new(160, 120).save(&path).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-l");
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    for decorations in [
        gpui::Decorations::Client {
            tiling: Default::default(),
        },
        gpui::Decorations::Server,
    ] {
        win.simulate_window_decorations_change(handle, decorations);
        win.run_until_parked();
        let (expected, scale) = win.update(|w, _| (canvas(w, UiPalette::default()).center, w.scale_factor()));
        let center = crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Image, "Markup preview")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        assert!(
            (f32::from(center.y) - expected.y).abs() < 1.,
            "{center:?} does not match {expected:?}"
        );
        assert!((f32::from(center.x) - expected.x).abs() < 1.);
    }
    let center = win.update(|w, _| {
        let c = canvas(w, UiPalette::default()).center;
        point(px(c.x), px(c.y))
    });
    for pos in [point(px(10.), px(165.)), center] {
        win.simulate_click(pos, Default::default());
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            let view = v.markup.as_ref().unwrap();
            assert!(view.lasso && view.region.is_none() && !view.selecting);
            assert!(!v.busy && v.status.is_empty());
        });
    }
    win.simulate_keystrokes("right shift-down");
    win.simulate_mouse_up(center, MouseButton::Left, Default::default());
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let view = v.markup.as_ref().unwrap();
        assert_eq!(
            view.selection(),
            Some(PixelRect {
                x: 41,
                y: 30,
                width: 80,
                height: 61
            })
        );
        assert!(!v.busy && v.status.is_empty());
    });
    win.simulate_keystrokes("escape");
    for tool in crowbar_markup::TOOLS {
        win.simulate_keystrokes(tool.details().1);
        win.run_until_parked();
        viewer.read_with(win, |v, _| {
            let view = v.markup.as_ref().unwrap();
            assert_eq!(view.editor.tool, tool);
            assert!(!view.lasso && view.region.is_none());
        });
    }
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(viewer.read_with(win, |v, _| v.markup.is_none()));
}

#[gpui::test]
fn closing_protects_open_labels_and_unsaved_marks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.png");
    image::RgbaImage::new(320, 200).save(&path).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    win.simulate_keystrokes("t");
    let center = win.update(|w, _| {
        let p = canvas(w, UiPalette::default()).center;
        point(px(p.x), px(p.y))
    });
    win.simulate_click(center, Default::default());
    win.run_until_parked();
    win.simulate_input("First");
    win.run_until_parked();
    assert!(!win.simulate_close());
    win.run_until_parked();
    let confirming = |win: &mut gpui::VisualTestContext| {
        crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Button, "Keep editing")
            .is_some()
    };
    assert!(confirming(win));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.simulate_input(" pass");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let m = v.markup.as_ref().unwrap();
        let crowbar_markup::Shape::Text { text, .. } = &m.editor.picture().layers[0].shape else {
            panic!("label expected");
        };
        assert_eq!(text.as_ref(), "First pass");
    });
    assert!(!win.simulate_close());
    win.run_until_parked();
    assert!(confirming(win));
    win.simulate_keystrokes("escape ctrl-q");
    win.run_until_parked();
    assert!(confirming(win));
    win.simulate_keystrokes("escape ctrl-z");
    win.run_until_parked();
    assert!(win.simulate_close());
}

#[test]
fn exhausting_the_undo_history_keeps_the_remaining_redaction_in_the_quote() {
    let request = quote::document("com.crowbaros.Viewer", Some(Path::new("/work/photo.png")), None, None).unwrap();
    let raster = Raster::new(16, 16, vec![255; 16 * 16 * 4]).unwrap();
    let mut m = Markup::new(raster, request, false).unwrap();
    assert!(!m.edited());
    let doc = &mut m.editor.document;
    for i in 0..65 {
        let mut next = doc.picture.clone();
        next.layers.push(crowbar_markup::Mark {
            shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
            start: Pt::zero(),
            end: Pt::from_xy(10., 10. + i as f32 / 32.),
            color: 0x000000,
            width: 2.,
        });
        doc.commit(next);
    }
    while doc.can_undo() {
        doc.undo();
    }
    assert!(m.edited());
    let QuoteRequest::Submit { images, .. } = visual_quote(m.request, m.editor.document.picture).unwrap();
    assert_eq!(images.len(), 1);
}

#[test]
fn a_selection_after_a_cut_reports_the_pixels_in_the_opened_image() {
    let mut editor: Editor = Editor::new(crowbar_markup::Document::new(
        Arc::new(RgbaImage::new(1000, 60)),
        1.,
        FONT,
    ));
    editor.choose(Tool::Cut);
    editor.begin(Pt::from_xy(100., 5.), 0.);
    editor.motion(Pt::from_xy(300., 5.), false, false);
    editor.finish();
    let mut picture = editor.document.picture;
    assert_eq!(picture.crop.width, 800);
    picture.crop = PixelRect {
        x: 400,
        y: 7,
        width: 100,
        height: 10,
    };
    let request = quote::document("com.crowbaros.Viewer", Some(Path::new("/work/image.png")), None, None).unwrap();
    let QuoteRequest::Submit { metadata, images, .. } = visual_quote(request, picture).unwrap();
    assert_eq!(
        metadata.region,
        Some(QuoteRegion {
            x: 600,
            y: 7,
            width: 100,
            height: 10
        })
    );
    assert_eq!(images.len(), 1);
}

#[gpui::test]
fn external_saves_wait_until_the_crop_and_discard_prompt_are_closed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    image::RgbaImage::new(64, 48).save(&path).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([path.clone()], w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    let crop = PixelRect {
        x: 10,
        y: 4,
        width: 50,
        height: 40,
    };
    let original = win.update(|_, cx| {
        viewer.update(cx, |s, cx| {
            s.markup.as_mut().unwrap().editor.document.picture.crop = crop;
            cx.notify();
            s.raster.as_ref().unwrap().image.clone()
        })
    });
    for (width, keys) in [(96, "ctrl-m"), (128, "escape")] {
        image::RgbaImage::new(width, 48).save(&path).unwrap();
        win.simulate_keystrokes(keys);
        win.update(|_, cx| viewer.update(cx, Viewer::reload_current));
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(!s.can_change_file() && !s.busy && !s.grid.visible);
            let m = s.markup.as_ref().unwrap();
            assert_eq!(m.editor.document.picture.crop, crop);
            assert_eq!(m.discard.is_some(), keys == "escape");
            assert!(Arc::ptr_eq(&original, &s.raster.as_ref().unwrap().image));
        });
    }
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(s.markup.is_none());
        assert_eq!(s.raster.as_ref().unwrap().width, 128);
        assert!(Arc::ptr_eq(&original, &s.previous.as_ref().unwrap().raster.image));
    });
}

#[gpui::test]
fn a_frame_offer_keeps_the_pixels_and_timestamp_frozen_at_markup_entry(cx: &mut TestAppContext) {
    if !crate::media_view::tests::in_player_session() {
        return;
    }
    use std::time::{Duration, Instant};
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let path = media::tests::fixture(dir.path(), "mp4");
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    let deadline = Instant::now() + Duration::from_secs(15);
    let wait = |win: &mut gpui::VisualTestContext, expected| loop {
        win.run_until_parked();
        if win.update(|_, cx| {
            let s = viewer.read(cx);
            let Some(Document::Media(media)) = &s.document else {
                return false;
            };
            let QuoteRequest::Submit { metadata, .. } = media.request(s.path.as_deref()).unwrap();
            !s.busy && metadata.timestamp_ms == Some(expected)
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "waiting for {expected}");
        std::thread::sleep(Duration::from_millis(10));
    };
    wait(win, 0);
    for (keys, shown) in [("i", true), ("tab", false), ("tab", true)] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        for label in ["Copy frame", "Back 5 s"] {
            assert_eq!(tree.find(Role::Button, label).is_some(), shown, "{keys} {label}");
        }
    }
    win.simulate_keystrokes("i tab ctrl-c");
    wait(win, 0);
    win.update(|_, cx| assert_eq!(viewer.read(cx).hud.text(), Some("Frame copied.")));
    win.simulate_keystrokes("tab ctrl-e");
    win.run_until_parked();
    let frozen = win.update(|_, cx| {
        viewer.update(cx, |s, cx| {
            let source = &s.markup.as_ref().unwrap().editor.document.picture.source;
            assert!(source.get_pixel(0, 0)[0] > 200);
            let expected = quote::png(source, "Video frame").unwrap();
            media_view::control(s, media::Control::Seek(1500), cx);
            expected
        })
    });
    wait(win, 1500);
    let (kind, offer) = win.update(|_, cx| {
        let s = viewer.read(cx);
        let QuoteRequest::Submit { metadata, .. } = s.quote(cx).unwrap();
        assert_eq!(metadata.timestamp_ms, Some(0));
        s.quote_offer(cx).unwrap()
    });
    assert_eq!(kind, QuoteOffer::Frame);
    assert_eq!(offer().unwrap().data_base64, frozen.data_base64);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|_, cx| {
        viewer.update(cx, |s, cx| {
            let path = s.path.as_ref().unwrap().as_os_str();
            let launch = lightbox::Launch::parse(
                [
                    path,
                    "--at-ms".as_ref(),
                    "0".as_ref(),
                    path,
                    "--at-ms".as_ref(),
                    "1500".as_ref(),
                ]
                .into_iter()
                .map(Into::into),
            )
            .unwrap();
            lightbox::open(s, launch, cx);
        });
    });
    wait(win, 1500);
    let (kind, offer) = win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(s.lightbox.is_some());
        let QuoteRequest::Submit { metadata, .. } = s.quote(cx).unwrap();
        assert_eq!(metadata.timestamp_ms, Some(0));
        s.quote_offer(cx).unwrap()
    });
    assert_eq!(kind, QuoteOffer::Frame);
    assert_eq!(offer().unwrap().data_base64, frozen.data_base64);
}

#[gpui::test]
fn proofing_redlines_the_chosen_variant_and_quotes_only_the_edited_crop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");
    image::RgbaImage::new(40, 40).save(&first).unwrap();
    let source = image::RgbaImage::from_pixel(240, 160, image::Rgba([5, 42, 99, 255]));
    source.save(&second).unwrap();
    let launch = lightbox::Launch::parse(
        [
            first.as_os_str(),
            second.as_os_str(),
            "--thread".as_ref(),
            "review".as_ref(),
        ]
        .into_iter()
        .map(Into::into),
    )
    .unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        let mut v = Viewer::new(None, w, cx);
        lightbox::open(&mut v, launch, cx);
        v
    });
    win.run_until_parked();
    win.simulate_keystrokes("right p");
    win.run_until_parked();
    let (kind, offer) = win.update(|_, cx| {
        let view = viewer.read(cx);
        let QuoteRequest::Submit {
            destination,
            text,
            images,
            metadata,
        } = view.quote(cx).unwrap();
        assert_eq!(destination.unwrap().thread, "review");
        assert!(text.unwrap().contains("Picked variant 2"));
        assert!(images.is_empty());
        assert_eq!(metadata.file_path.as_deref(), second.to_str());
        view.quote_offer(cx).unwrap()
    });
    assert_eq!(kind, QuoteOffer::VisibleImage);
    assert_eq!(
        offer().unwrap().data_base64,
        quote::png(&source, "Compared image").unwrap().data_base64
    );
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    win.simulate_keystrokes("a");
    let (start, end) = win.update(|w, cx| {
        let m = viewer.read(cx).markup.as_ref().unwrap();
        assert_eq!(m.editor.picture().source.as_ref(), &source);
        let viewport = m.editor.viewport(canvas(w, UiPalette::default()));
        let at = |x, y| {
            let pos = viewport.screen(Pt::from_xy(x, y));
            point(px(pos.x), px(pos.y))
        };
        (at(90., 55.), at(150., 100.))
    });
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-l right");
    win.run_until_parked();
    viewer.read_with(win, |v, _| {
        let m = v.markup.as_ref().unwrap();
        let mut picture = m.editor.picture().clone();
        assert_eq!(picture.layers.len(), 1);
        picture.crop = m.selection().unwrap();
        let QuoteRequest::Submit {
            metadata,
            images,
            text,
            destination,
        } = visual_quote(m.request.clone(), picture.clone()).unwrap();
        assert_eq!(destination.unwrap().thread, "review");
        assert_eq!(metadata.file_path.as_deref(), second.to_str());
        assert!(text.unwrap().contains("Picked variant 2"));
        assert_eq!(
            metadata.region,
            Some(QuoteRegion {
                x: 61,
                y: 40,
                width: 120,
                height: 80
            })
        );
        let rendered = picture.render().unwrap();
        assert_eq!(rendered.dimensions(), (120, 80));
        assert!(rendered.pixels().any(|p| p != &source[(0, 0)]));
        assert_eq!(images, [quote::png(&rendered, "Viewer selection").unwrap()]);
    });
}

fn panorama(dir: &Path) -> PathBuf {
    let path = dir.join("panorama.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="40960" height="80"><rect width="40960" height="80" fill="red"/><rect x="40001" width="1" height="80" fill="blue"/></svg>"#).unwrap();
    path
}

#[gpui::test]
fn the_clipboard_and_saved_copy_keep_native_panorama_pixels(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = panorama(dir.path());
    let original = std::fs::read(&path).unwrap();
    let saved = dir.path().join("copy.png");
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-c");
    win.run_until_parked();
    win.update(|_, cx| {
        let item = cx.read_from_clipboard().unwrap();
        let [gpui::ClipboardEntry::Image(png)] = item.entries() else {
            panic!("Expected a PNG")
        };
        let copy = image::load_from_memory(&png.bytes).unwrap().into_rgba8();
        assert_eq!(copy.dimensions(), (40960, 80));
        assert_eq!(copy[(40001, 30)].0, [0, 0, 255, 255]);
        assert_eq!(viewer.read(cx).raster.as_ref().unwrap().width, 2048);
    });
    win.simulate_keystrokes("ctrl-r");
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(saved.clone()));
    win.run_until_parked();
    let copy = image::open(&saved).unwrap().into_rgba8();
    assert_eq!(copy.dimensions(), (80, 40960));
    assert_eq!(copy[(49, 40001)].0, [0, 0, 255, 255]);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[gpui::test]
fn a_deferred_markup_offer_keeps_the_redaction_and_the_native_crop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = panorama(dir.path());
    let saved = dir.path().join("marked.png");
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    let (request, offer) = win.update(|_, cx| {
        viewer.update(cx, |v, cx| {
            let m = v.markup.as_mut().unwrap();
            let p = &mut m.editor.document.picture;
            p.crop = PixelRect {
                x: 2000,
                y: 1,
                width: 4,
                height: 2,
            };
            p.layers.push(crowbar_markup::Mark {
                shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
                start: Pt::from_xy(2002., 1.),
                end: Pt::from_xy(2003., 3.),
                color: 0,
                width: 1.,
            });
            (v.quote(cx).unwrap(), v.quote_offer(cx).unwrap().1)
        })
    });
    let QuoteRequest::Submit { metadata, images, .. } = request;
    assert!(images.is_empty());
    let expected = RgbaImage::from_fn(80, 40, |x, _| {
        image::Rgba(match x {
            1 => [0, 0, 255, 255],
            40..60 => [0, 0, 0, 255],
            _ => [255, 0, 0, 255],
        })
    });
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(saved.clone()));
    win.run_until_parked();
    assert!(offer().unwrap().data_base64 == quote::png(&expected, "Visible image").unwrap().data_base64);
    assert_eq!(
        metadata.region,
        Some(QuoteRegion {
            x: 40000,
            y: 20,
            width: 80,
            height: 40
        })
    );
    assert!(image::open(&saved).unwrap().into_rgba8() == expected);
}

#[test]
fn quote_flattens_a_marked_native_crop_before_resizing_it() {
    let dir = tempfile::tempdir().unwrap();
    let image = image_document::load_image(&panorama(dir.path())).unwrap();
    let mut output = Raster::photo(&image, 0, 0).unwrap().output().unwrap();
    output.picture.crop = PixelRect {
        x: 1870,
        y: 0,
        width: 150,
        height: 4,
    };
    output.picture.layers.push(crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(1965., 1.),
        end: Pt::from_xy(1970., 3.),
        color: 0,
        width: 1.,
    });
    let saved = dir.path().join("marked.png");
    output.save(&saved, &Arc::default()).unwrap();
    let native = image::open(&saved).unwrap().into_rgba8();
    assert_eq!(native.dimensions(), (3000, 80));
    assert_eq!(native[(1900, 30)].0, [0, 0, 0, 255]);
    assert_eq!(native[(2601, 30)].0, [0, 0, 255, 255]);
    let attachment = output.attachment("Crop", &Arc::default()).unwrap();
    assert!(attachment == quote::png(&native, "Crop").unwrap());
}

#[test]
fn an_unmarked_crop_uses_the_same_transparent_pixel_reduction_as_shared_quote() {
    let file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    let source = RgbaImage::from_fn(4096, 16, |x, y| match (x + y) % 3 {
        0 => image::Rgba([255, 0, 0, 0]),
        1 => image::Rgba([0, 255, 0, 135]),
        _ => image::Rgba([0, 0, 255, 255]),
    });
    source.save(file.path()).unwrap();
    file.as_file().set_len(9 << 20).unwrap();
    let image = image_document::load_image(file.path()).unwrap();
    for turns in 0..4 {
        let mut output = Raster::photo(&image, 0, turns).unwrap().output().unwrap();
        let preview = output.picture.source.dimensions();
        let crop = PixelRect {
            x: 1,
            y: 1,
            width: preview.0 - 2,
            height: preview.1 - 2,
        };
        output.picture.crop = crop;
        let mut oriented = source.clone();
        for _ in 0..turns {
            oriented = image::imageops::rotate90(&oriented);
        }
        let rect = large_image::project(crop, preview, oriented.dimensions()).unwrap();
        let exact = image::imageops::crop_imm(&oriented, rect.x, rect.y, rect.width, rect.height).to_image();
        let actual = output.attachment("Crop", &Arc::default()).unwrap();
        assert!(actual == quote::png(&exact, "Crop").unwrap(), "rotation {turns}");
    }
}

#[test]
fn redactions_crossing_streamed_bands_match_the_native_copy_and_the_quote() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("poster.png");
    let color = image::Rgba([33, 68, 113, 179]);
    RgbaImage::from_pixel(4096, 1024, color).save(&path).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(9 << 20)
        .unwrap();
    let image = image_document::load_image(&path).unwrap();
    let mut output = Raster::photo(&image, 0, 0).unwrap().output().unwrap();
    assert_eq!(output.picture.source.dimensions(), (2048, 512));
    output.picture.crop = PixelRect {
        x: 12,
        y: 2,
        width: 2024,
        height: 508,
    };
    output.picture.layers.push(crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(1000., 470.),
        end: Pt::from_xy(1060., 509.),
        color: 0,
        width: 1.,
    });
    let mut expected = RgbaImage::from_pixel(4048, 1016, color);
    for y in 936..1014 {
        for x in 1976..2096 {
            expected[(x, y)] = image::Rgba([0, 0, 0, 255]);
        }
    }
    let saved = dir.path().join("copy.png");
    output.save(&saved, &Arc::default()).unwrap();
    assert!(image::open(saved).unwrap().into_rgba8() == expected);
    let actual = output.attachment("Crop", &Arc::default()).unwrap();
    assert!(actual == quote::png(&expected, "Crop").unwrap());
}

#[test]
fn every_native_pixel_touched_by_a_redaction_is_opaque_at_fractional_scales() {
    let dir = tempfile::tempdir().unwrap();
    let path = panorama(dir.path());
    let svg = std::fs::read_to_string(&path).unwrap().replace("40960", "40961");
    std::fs::write(&path, svg).unwrap();
    let image = image_document::load_image(&path).unwrap();
    let mut output = Raster::photo(&image, 0, 0).unwrap().output().unwrap();
    output.picture.crop = PixelRect {
        x: 2000,
        y: 1,
        width: 4,
        height: 2,
    };
    output.picture.layers.push(crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(2002., 1.),
        end: Pt::from_xy(2003., 3.),
        color: 0,
        width: 1.,
    });
    let saved = dir.path().join("covered.png");
    output.save(&saved, &Arc::default()).unwrap();
    let pixels = image::open(saved).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (81, 40));
    for y in 0..40 {
        for x in 40..61 {
            assert_eq!(pixels[(x, y)].0, [0, 0, 0, 255], "at {x},{y}");
        }
    }
}

#[test]
fn a_full_size_export_does_not_restore_a_cut_band_or_fill_inserted_space() {
    let dir = tempfile::tempdir().unwrap();
    let image = image_document::load_image(&panorama(dir.path())).unwrap();
    let raster = Raster::photo(&image, 0, 0).unwrap();
    let request = quote::document("com.crowbaros.Viewer", Some(Path::new("/work/poster.svg")), None, None).unwrap();
    let mut m = Markup::new(raster, request, false).unwrap();
    for insert in [false, true] {
        m.editor.choose(Tool::Cut);
        if insert {
            m.editor.choose(Tool::Cut);
        }
        assert_eq!(m.editor.insert, insert);
        m.editor.begin(Pt::from_xy(1999., 1.), 0.);
        m.editor.motion(Pt::from_xy(2001., 1.), false, false);
        m.editor.finish();
    }
    m.editor.document.picture.crop = PixelRect {
        x: 1998,
        y: 0,
        width: 4,
        height: 4,
    };
    let saved = dir.path().join("bands.png");
    let output = m.output();
    output.save(&saved, &Arc::default()).unwrap();
    let copy = image::open(&saved).unwrap().into_rgba8();
    assert_eq!(copy.dimensions(), (80, 80));
    assert!(output.attachment("Crop", &Arc::default()).unwrap() == quote::png(&copy, "Crop").unwrap());
    for (x, _y, p) in copy.enumerate_pixels() {
        assert_eq!(
            p.0,
            if (20..60).contains(&x) {
                [0; 4]
            } else {
                [255, 0, 0, 255]
            }
        );
    }
}

#[test]
fn an_original_is_checked_for_changes_and_cancelled_exports_are_never_published() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("width.png");
    let source = RgbaImage::from_fn(32769, 4, |x, y| image::Rgba([x as u8, y as u8, 255, 255]));
    source.save(&path).unwrap();
    let data = std::fs::read(&path).unwrap();
    let image = image_document::load_image(&path).unwrap();
    for turns in 0..4 {
        let raster = Raster::photo(&image, 0, turns).unwrap();
        let name = dir.path().join("oriented.png");
        let output = raster.output().unwrap();
        output.save(&name, &Arc::default()).unwrap();
        let copied = image::open(&name).unwrap().into_rgba8();
        let mut expected = source.clone();
        for _ in 0..turns {
            expected = image::imageops::rotate90(&expected);
        }
        assert!(expected == copied, "Rotation {turns}");
        let clipboard = raster.clipboard(&Arc::default()).unwrap();
        assert!(
            image::load_from_memory(&clipboard).unwrap().into_rgba8() == expected,
            "Clipboard rotation {turns}"
        );
        std::fs::remove_file(name).unwrap();
    }
    assert_eq!(std::fs::read(&path).unwrap(), data);
    let out = Raster::photo(&image, 0, 0).unwrap().output().unwrap();
    let copy = dir.path().join("unpublished.png");
    assert!(out.save(&copy, &Arc::new(true.into())).is_err());
    std::fs::write(&path, b"new picture").unwrap();
    assert!(out.save(&copy, &Arc::default()).unwrap_err().contains("changed"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn lasso_rounds_at_native_pixels_only_once_after_an_edit_and_a_crop() {
    let dir = tempfile::tempdir().unwrap();
    let path = panorama(dir.path());
    let image = image_document::load_image(&path).unwrap();
    let raster = Raster::photo(&image, 0, 0).unwrap();
    let request = quote::document("com.crowbaros.Viewer", Some(&path), None, None).unwrap();
    let mut markup = Markup::new(raster, request, true).unwrap();
    markup.editor.document.picture.crop = PixelRect {
        x: 1990,
        y: 1,
        width: 40,
        height: 3,
    };
    markup.region = Some(Region {
        start: (12.75, 1.75),
        end: (10.25, 0.25),
    });
    let redacted = crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(2001., 1.),
        end: Pt::from_xy(2002., 3.),
        color: 0,
        width: 1.,
    };
    for marked in [false, true] {
        if marked {
            markup.editor.document.picture.layers.push(redacted.clone());
        }
        let output = markup.output();
        let QuoteRequest::Submit { metadata, images, .. } =
            output.submit(markup.request.clone(), &Arc::default()).unwrap();
        assert_eq!(
            metadata.region,
            Some(QuoteRegion {
                x: 40005,
                y: 25,
                width: 50,
                height: 30
            })
        );
        let expected = RgbaImage::from_fn(50, 30, |x, _| {
            image::Rgba(if marked && (15..35).contains(&x) {
                [0, 0, 0, 255]
            } else {
                [255, 0, 0, 255]
            })
        });
        assert_eq!(images, [quote::png(&expected, "Viewer selection").unwrap()]);
        let saved = dir.path().join(format!("selection-{marked}.png"));
        output.save(&saved, &Arc::default()).unwrap();
        assert!(image::open(saved).unwrap().into_rgba8() == expected);
    }
}

#[test]
fn exact_lasso_edges_fit_the_native_copy_and_attachment() {
    let dir = tempfile::tempdir().unwrap();
    for (width, height, top, bottom, y, rows, columns) in [
        (10_700, 4096, 49., 200., 256, 789, 6),
        (11_450, 4384, 0., 147., 0, 822, 7),
    ] {
        let path = dir.path().join(format!("{width}.svg"));
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><rect width="{width}" height="{height}" fill="red"/></svg>"#
        );
        std::fs::write(&path, svg).unwrap();
        let image = image_document::load_image(&path).unwrap();
        assert_eq!((image.width, image.height), (2048, 784));
        let raster = Raster::photo(&image, 0, 0).unwrap();
        let request = quote::document("com.crowbaros.Viewer", Some(&path), None, None).unwrap();
        let mut markup = Markup::new(raster, request, true).unwrap();
        markup.region = Some(Region {
            start: (1., top),
            end: (2., bottom),
        });
        let output = markup.output();
        let saved = path.with_extension("png");
        output.save(&saved, &Arc::default()).unwrap();
        let copy = image::open(saved).unwrap().into_rgba8();
        assert_eq!(copy.dimensions(), (columns, rows));
        let QuoteRequest::Submit { metadata, images, .. } = output.submit(markup.request, &Arc::default()).unwrap();
        assert_eq!(
            metadata.region,
            Some(QuoteRegion {
                x: 5,
                y,
                width: columns,
                height: rows
            })
        );
        assert_eq!(images, [quote::png(&copy, "Viewer selection").unwrap()]);
    }
}

#[test]
fn a_large_marked_lasso_cannot_include_pixels_outside_the_native_crop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("poster.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="16384" height="12288"><rect width="16384" height="12288" fill="red"/><rect width="207" height="12288" fill="blue"/></svg>"#).unwrap();
    let image = image_document::load_image(&path).unwrap();
    let raster = Raster::photo(&image, 0, 0).unwrap();
    let request = quote::document("com.crowbaros.Viewer", Some(&path), None, None).unwrap();
    let mut markup = Markup::new(raster, request, true).unwrap();
    markup.region = Some(Region {
        start: (25.875, 14.375),
        end: (526., 389.5),
    });
    markup.editor.document.picture.layers.push(crowbar_markup::Mark {
        shape: crowbar_markup::Shape::Redact(crowbar_markup::Redaction::Solid),
        start: Pt::from_xy(40., 30.),
        end: Pt::from_xy(46., 40.),
        color: 0,
        width: 1.,
    });
    let output = markup.output();
    let QuoteRequest::Submit { metadata, images, .. } = output.submit(markup.request.clone(), &Arc::default()).unwrap();
    assert_eq!(
        metadata.region,
        Some(QuoteRegion {
            x: 207,
            y: 115,
            width: 4001,
            height: 3001
        })
    );
    let mut expected = RgbaImage::from_pixel(4001, 3001, image::Rgba([255, 0, 0, 255]));
    for y in 125..205 {
        for x in 113..161 {
            expected[(x, y)] = image::Rgba([0, 0, 0, 255]);
        }
    }
    assert!(images == [quote::png(&expected, "Viewer selection").unwrap()]);
}

#[gpui::test]
fn a_zoomed_page_selection_keeps_the_rendered_detail_after_the_document_closes(cx: &mut TestAppContext) {
    let file = pdf_document::tests::fixture_with_streams(&["0 g 150 0 0.1 300 re f"]);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(file.path().into()), w, cx));
    win.run_until_parked();
    viewer.update(win, |v, cx| v.zoom_at(4., None, cx));
    win.run_until_parked();
    let (original, dpi, size) = viewer.read_with(win, |view, _| {
        let Some(Document::Pdf(doc)) = &view.document else {
            panic!("Expected a PDF")
        };
        let points = doc.page_size(0).unwrap();
        let dpi = pdf_document::viewport_dpi(points, view.pdf_page_placement(0).page_w, view.window_scale_factor);
        let size = pdf_document::page_pixel_size(points, dpi);
        assert!(size.0 > view.pages[&0].width);
        (doc.clone(), dpi, size)
    });
    win.simulate_keystrokes("ctrl-shift-l");
    win.run_until_parked();
    let (output, request) = viewer.update(win, |s, _| {
        let markup = s.markup.as_mut().unwrap();
        let preview = markup.editor.picture().source.dimensions();
        let center = f64::from(preview.0) / 2.;
        markup.region = Some(Region {
            start: (center - 16., center - 16.),
            end: (center + 16., center + 16.),
        });
        (markup.output(), markup.request.clone())
    });
    let preview = output.picture.source.dimensions();
    let selection = large_image::project(output.picture.crop, preview, size).unwrap();
    let PixelRect { x, y, width, height } = selection;
    let crop = original.region(0, dpi, [x, y, width, height]).unwrap();
    let expected = RgbaImage::from_raw(width, height, crop.rgba).unwrap();
    assert!(expected.pixels().any(|p| p[0] < 120));
    original.cancel();
    let QuoteRequest::Submit { metadata, images, .. } = output.submit(request, &Arc::default()).unwrap();
    assert_eq!(metadata.page, Some(1));
    assert_eq!(metadata.region, Some(QuoteRegion { x, y, width, height }));
    assert!(images == [quote::png(&expected, "Viewer selection").unwrap()]);
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("scan.png");
    output.save(&saved, &Arc::default()).unwrap();
    assert!(image::open(saved).unwrap().into_rgba8() == expected);
}
