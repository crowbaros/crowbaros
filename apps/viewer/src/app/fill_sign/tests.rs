// SPDX-License-Identifier: MIT
use super::*;
use image::Rgba;
use proptest::prelude::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn fixture(path: &Path) {
    let stream = "BT /F1 14 Tf 70 153 Td (Searchable source) Tj ET\n0 0 1 rg 32 50 9 9 re f";
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /MediaBox [-10 20 390 320] /Kids [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R] /Count 5 >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
    ];
    for layout in [
        "/MediaBox [0 0 300 500]",
        "/MediaBox [0 0 400 300]",
        "/Rotate 90 /CropBox [0 40 380 310] /TrimBox [50 80 320 270] /UserUnit 2",
        "/Rotate 180",
        "/Rotate -90 /UserUnit 1.5",
    ] {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R {layout} /Contents 4 0 R /Resources << /Font << /F1 3 0 R >> >> >>"
        ));
    }
    let mut pdf = String::from("%PDF-1.7\n");
    let mut offsets = String::new();
    for (i, object) in objects.iter().enumerate() {
        writeln!(offsets, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
    }
    let xref = pdf.len();
    writeln!(
        pdf,
        "xref\n0 10\n0000000000 65535 f \n{offsets}trailer\n<< /Root 1 0 R /Size 10 >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    fs::write(path, pdf).unwrap();
}

fn stamp(page: usize, x: f32, y: f32, mark: Mark) -> Item {
    Item {
        page,
        mark,
        area: Area {
            x,
            y,
            width: 0.24,
            height: 0.08,
        },
    }
}

#[test]
fn signed_copy_reopens_with_original_vectors_text_and_upright_marks_only_on_edited_pages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    let dest = dir.path().join("Form-signed.pdf");
    fixture(&path);
    let hash = Sha256::digest(fs::read(&path).unwrap());
    let doc = PdfDocument::open(&path).unwrap();
    let ink = Signature::new(RgbaImage::from_fn(40, 20, |x, y| {
        if x < 20 && y < 10 {
            Rgba([234, 0, 0, 255])
        } else {
            Rgba([0; 4])
        }
    }))
    .unwrap();
    let mut items = Vec::new();
    for page in [0, 2, 3, 4] {
        items.push(stamp(page, 0.2, 0.2, Mark::Ink(ink.clone())));
        items.push(stamp(page, 0.4, 0.6, Mark::Text("Zoë (A)".into())));
        items.push(stamp(page, 0.6, 0.75, Mark::Date("10/12/2026".into())));
    }
    export::save(&doc, &path, &dest, &items).unwrap();
    assert_eq!(hash, Sha256::digest(fs::read(&path).unwrap()));
    pdf_document::run_pdf_tool("qpdf", &["--check".into(), dest.clone().into()], 1024 * 1024).unwrap();
    let metadata = pdf_document::run_pdf_tool(
        "qpdf",
        &[
            "--json=2".into(),
            "--json-key=pages".into(),
            "--json-key=qpdf".into(),
            dest.clone().into(),
        ],
        1024 * 1024,
    )
    .unwrap();
    let data: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
    let page = |i: usize| {
        let id = data["pages"][i]["object"].as_str().unwrap();
        &data["qpdf"][1][format!("obj:{id}")]["value"]
    };
    assert_eq!(page(2)["/Rotate"], 90);
    assert_eq!(page(2)["/UserUnit"].as_f64(), Some(2.));
    assert_eq!(page(4)["/UserUnit"].as_f64(), Some(1.5));
    assert!(page(4).get("/TrimBox").is_none());
    for (name, expected) in [
        ("/CropBox", [0., 40., 380., 310.]),
        ("/TrimBox", [50., 80., 320., 270.]),
    ] {
        let values: [f64; 4] = serde_json::from_value(page(2)[name].clone()).unwrap();
        assert_eq!(values, expected);
    }
    let copy = PdfDocument::open(&dest).unwrap();
    assert_eq!(copy.page_count(), 5);
    assert_eq!(doc.page_size(2).unwrap(), (300., 400.));
    assert_eq!(copy.page_size(2).unwrap(), (300., 400.));
    for page in 0..5 {
        let text = copy.page_text(page).unwrap();
        assert!(text.contains("Searchable source"), "{page} {text}");
        let before = doc.render_page_at_dpi(page, 144).unwrap();
        let after = copy.render_page_at_dpi(page, 144).unwrap();
        assert_eq!((before.width, before.height), (after.width, after.height));
        if page == 1 {
            assert_eq!(after.rgba, before.rgba);
            continue;
        }
        assert!(text.contains("Zoë (A)") && text.contains("10/12/2026"), "{page} {text}");
        let pixel = |x: f32, y: f32| {
            let i = ((y * after.height as f32) as usize * after.width as usize + (x * after.width as f32) as usize) * 4;
            &after.rgba[i..i + 3]
        };
        assert_eq!(pixel(0.25, 0.22), [234, 0, 0], "page {page}");
        assert_eq!(pixel(0.39, 0.22), [255; 3], "page {page}");
        assert_eq!(pixel(0.25, 0.27), [255; 3], "page {page}");
        let mut changed = [0; 2];
        for (i, (a, b)) in before
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(after.rgba.as_chunks::<4>().0.iter())
            .enumerate()
        {
            let x = (i % after.width as usize) as f32 / after.width as f32;
            let y = (i / after.width as usize) as f32 / after.height as f32;
            if a[2] > 200 && a[0] < 20 && a[1] < 20 {
                assert_eq!(a, b, "lost original ink on {page}");
            }
            if a != b && (0.4..=0.64).contains(&x) && (0.60..=0.68).contains(&y) {
                changed[0] += 1;
            }
            if a != b && (0.60..=0.84).contains(&x) && (0.75..=0.83).contains(&y) {
                changed[1] += 1;
            }
        }
        assert!(changed.iter().all(|n| *n > 15), "{page} {changed:?}");
    }
}

#[test]
fn large_signed_pdf_preserves_the_full_scan_and_the_searchable_overlay() {
    let file = pdf_document::tests::fixture_with_large_scan();
    let hash = || {
        let mut digest = Sha256::new();
        std::io::copy(&mut fs::File::open(file.path()).unwrap(), &mut digest).unwrap();
        digest.finalize()
    };
    let original = hash();
    let source = PdfDocument::open(file.path()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("signed.pdf");
    let item = stamp(0, 0.1, 0.1, Mark::Text("Approved".into()));
    export::save(&source, file.path(), &copy, &[item]).unwrap();
    let metadata = fs::metadata(&copy).unwrap();
    assert!(metadata.len() > 64 << 20);
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let signed = PdfDocument::open(&copy).unwrap();
    let text = signed.page_text(0).unwrap();
    assert!(text.contains("Original text") && text.contains("Approved"));
    assert_eq!(signed.page_count(), 2);
    let detail = |doc: &PdfDocument| doc.region(1, 72, [8176, 8176, 16, 16]).unwrap().rgba;
    assert_eq!(detail(&signed), detail(&source));
    assert_eq!(hash(), original);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_recoverable_cross_reference_warning_keeps_the_signed_copy_searchable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    let dest = dir.path().join("Form-signed.pdf");
    fixture(&path);
    let source = fs::read_to_string(&path).unwrap();
    let (body, _) = source.rsplit_once("startxref\n").unwrap();
    let repaired = format!("{body}startxref\n1\n%%EOF\n");
    fs::write(&path, &repaired).unwrap();
    let check = |file: &Path| pdf_document::run_pdf_tool("qpdf", &["--check".into(), file.into()], 1 << 20);
    assert!(check(&path).is_err());
    let doc = PdfDocument::open(&path).unwrap();
    let mark = stamp(0, 0.2, 0.2, Mark::Text("Approved".into()));
    export::save(&doc, &path, &dest, &[mark]).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), repaired);
    check(&dest).unwrap();
    let copy = PdfDocument::open(&dest).unwrap();
    assert_eq!(doc.page_count(), copy.page_count());
    let text = copy.page_text_layout(0).unwrap();
    assert!(text.plain_text.contains("Searchable source") && text.plain_text.contains("Approved"));
}

#[test]
fn failed_exports_never_publish_a_partial_file_or_replace_an_alias() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    let doc = PdfDocument::open(&path).unwrap();
    let bytes = fs::read(&path).unwrap();
    let item = stamp(0, 0.1, 0.1, Mark::Text("Hello".into()));
    let copy = dir.path().join("Copy.pdf");
    for alias in [&path, &copy] {
        if alias == &copy {
            symlink(&path, alias).unwrap();
        }
        assert!(export::save(&doc, &path, alias, std::slice::from_ref(&item)).is_err());
    }
    fs::remove_file(&copy).unwrap();
    fs::hard_link(&path, &copy).unwrap();
    assert!(export::save(&doc, &path, &copy, std::slice::from_ref(&item)).is_err());
    fs::remove_file(&copy).unwrap();
    for items in [
        vec![],
        vec![item.clone(); MAX_ITEMS + 1],
        vec![Item {
            page: 5,
            ..item.clone()
        }],
        vec![stamp(0, f32::NAN, 0., Mark::Date("date".into()))],
        vec![stamp(0, 0.99, 0., Mark::Text("outside".into()))],
    ] {
        assert!(export::save(&doc, &path, &copy, &items).is_err());
        assert!(!copy.exists());
    }
    assert!(export::save(&doc, &path, &copy, &[stamp(0, 0.1, 0.1, Mark::Text("a".repeat(513)))]).is_err());
    assert!(!copy.exists());
    assert_eq!(bytes, fs::read(&path).unwrap());
    fs::write(&path, b"new source").unwrap();
    export::save(&doc, &path, &copy, &[item]).unwrap();
    assert!(
        PdfDocument::open(&copy)
            .unwrap()
            .page_text(0)
            .unwrap()
            .contains("Searchable source")
    );
    assert_eq!(fs::read(&path).unwrap(), b"new source");
}

#[test]
fn paper_threshold_removes_white_and_preserves_transparent_color_imports() {
    let mut photo = RgbaImage::from_pixel(5, 3, Rgba([255; 4]));
    photo.put_pixel(1, 1, Rgba([0, 0, 0, 255]));
    photo.put_pixel(3, 1, Rgba([160, 160, 160, 255]));
    let invisible = RgbaImage::from_pixel(2, 2, Rgba([42, 15, 19, 0]));
    assert!(ink::prepare(&invisible, 0).err().unwrap().contains("fully transparent"));
    let faint = ink::prepare(&photo, 220).unwrap();
    assert_eq!(faint.pixels.dimensions(), (3, 1));
    assert_eq!(faint.pixels.get_pixel(1, 0).0, [0; 4]);
    assert!(faint.pixels.get_pixel(2, 0)[3] > 0);
    assert_eq!(ink::prepare(&photo, 150).unwrap().pixels.dimensions(), (1, 1));
    assert!(ink::prepare(&RgbaImage::from_pixel(2, 2, Rgba([255; 4])), 255).is_err());
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("signatures");
    let transparent = RgbaImage::from_pixel(7, 5, Rgba([10, 20, 180, 132]));
    let path = ink::save(&library, &transparent).unwrap();
    assert_eq!(ink::load(&path).unwrap().pixels, transparent);
    assert_eq!(fs::metadata(&library).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let alias = library.join("link.png");
    symlink(&path, &alias).unwrap();
    assert!(ink::load(&alias).is_err());
    assert_eq!(ink::entries(&library).unwrap(), vec![path.clone()]);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(ink::load(&path).is_err());
    assert!(ink::entries(&library).unwrap().is_empty());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let hard_link = library.join("linked.png");
    fs::hard_link(&path, &hard_link).unwrap();
    assert!(ink::load(&hard_link).is_err());
    assert!(ink::entries(&library).unwrap().is_empty());
}

proptest! {
    #[test]
    fn motion_and_resize_keep_finite_positive_boxes_on_the_page(
        aspect in 0.01f32..100.,
        x in -10f32..10.,
        y in -10f32..10.,
        factor in -100f32..100.,
    ) {
        let area = Mark::Text("Text".into()).area(aspect, (x, y), None).unwrap();
        prop_assert!(area.valid());
        prop_assert!(area.moved(y, x).scaled(factor).valid());
    }

    #[test]
    fn higher_paper_threshold_preserves_ink_without_increasing_source_opacity(
        color in any::<[u8; 4]>(),
        a in 1u8..=255,
        b in 1u8..=255,
    ) {
        let mut photo = RgbaImage::from_pixel(5, 1, Rgba([0, 0, 0, 255]));
        photo.put_pixel(1, 0, Rgba(color));
        photo.put_pixel(2, 0, Rgba([255; 4]));
        photo.put_pixel(3, 0, Rgba([0, 0, 0, 0]));
        let lower = ink::prepare(&photo, a.min(b)).unwrap();
        let higher = ink::prepare(&photo, a.max(b)).unwrap();
        for prepared in [&lower, &higher] {
            prop_assert_eq!(prepared.pixels.dimensions(), (5, 1));
            prop_assert_eq!(prepared.pixels[(0, 0)].0, [0, 0, 0, 255]);
            prop_assert_eq!(prepared.pixels[(2, 0)].0, [0; 4]);
            prop_assert_eq!(prepared.pixels[(3, 0)].0, [0; 4]);
        }
        prop_assert!(lower.pixels[(1, 0)][3] <= higher.pixels[(1, 0)][3]);
        prop_assert!(higher.pixels[(1, 0)][3] <= color[3]);
    }
}

#[test]
fn dates_follow_the_time_locale() {
    let date = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
    assert!(format_date(date, "en_US.UTF-8").starts_with("12/19/"));
    assert!(format_date(date, "en_GB.UTF-8").starts_with("19/12/"));
    assert!(format_date(date, "de_DE").starts_with("19.12."));
    assert_eq!(format_date(date, "unknown"), "2026-12-19");
}

fn click(win: &mut gpui::VisualTestContext, label: &str) {
    let scale = win.update(|w, _| w.scale_factor());
    let tree = crowbar_ui::assert_window_tree(win);
    let b = tree
        .find(gpui::Role::Button, label)
        .unwrap_or_else(|| panic!("Missing {label}"));
    assert!(!b.disabled && !b.hidden, "disabled {label}");
    win.simulate_click(b.center_logical(scale).unwrap(), gpui::Modifiers::none());
    win.run_until_parked();
}

#[gpui::test]
fn the_toolbar_keeps_every_action_in_the_window_at_every_text_size(cx: &mut gpui::TestAppContext) {
    use crowbar_ui::crowbar_theme::typography::TextSize;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.simulate_resize(size(px(720.), px(600.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    win.run_until_parked();
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for width in [720., crate::app::ROOMY_WINDOW - 1., crate::app::ROOMY_WINDOW, 1280.] {
        win.simulate_resize(size(px(width), px(600.)));
        let mut widths = Vec::new();
        for text in TextSize::STOPS {
            let palette = UiPalette::default().with_text_size(text);
            view.update(win, |viewer, cx| {
                crowbar_ui::sync_component_theme(palette, cx);
                viewer.set_palette(palette, cx);
            });
            win.run_until_parked();
            let fitted = crate::app::fitted_palette(palette, px(width));
            let tree = crowbar_ui::assert_window_tree(win);
            let mut right = 0.;
            for label in [
                "Signature",
                "Library",
                "Text",
                "Date",
                "Next item",
                "Edit",
                "Delete",
                "Save copy…",
                "Done",
            ] {
                let control = tree
                    .find(gpui::Role::Button, label)
                    .unwrap_or_else(|| panic!("missing {label}"));
                let at = format!("{} px in {width}: {label}", text.px());
                let b = control.bounds.unwrap_or_else(|| panic!("{at} is not drawn"));
                assert!(
                    !control.hidden && b.x0 >= right && b.x1 <= f64::from(width) * scale,
                    "{at} {b:?}"
                );
                assert_eq!(b.height(), f64::from(f32::from(fitted.grow(32.))) * scale, "{at}");
                right = b.x1;
            }
            win.update(|_, cx| {
                let viewer = view.read(cx);
                let drawn = f32::from(viewer.scroll.0.borrow().base_handle.bounds().size.height);
                let measured = viewer.pdf_pane_size().1;
                assert!(
                    (measured - drawn).abs() < 0.5,
                    "{} px in {width}: {measured} against {drawn}",
                    text.px()
                );
            });
            widths.push(tree.find(gpui::Role::Button, "Done").unwrap().bounds.unwrap().width());
        }
        let grows = widths.last() > widths.get(2);
        assert_eq!(grows, width >= crate::app::ROOMY_WINDOW, "{width}: {widths:?}");
    }
}

#[gpui::test]
fn keyboard_pointer_and_picker_edit_a_copy_in_the_window(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, Role, point};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.simulate_resize(size(px(720.), px(600.)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    for theme in [
        crowbar_theme::builtin::nullkeel_light(),
        crowbar_theme::builtin::nullkeel_dark(),
    ] {
        win.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.palette = UiPalette::from_theme(&theme);
                cx.notify();
            });
        });
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        for label in [
            "Signature",
            "Text",
            "Date",
            "Edit",
            "Delete",
            "Library",
            "Next item",
            "Save copy…",
            "Done",
        ] {
            let control = tree
                .find(Role::Button, label)
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(
                !control.hidden && control.bounds.unwrap().x1 <= 720. * f64::from(scale),
                "{label} {:?}",
                control.bounds
            );
        }
    }
    for _ in 0..16 {
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        if win.update(|w, cx| view.read(cx).fill.controls.get(&"Text").unwrap().is_focused(w)) {
            break;
        }
    }
    assert!(win.update(|w, cx| view.read(cx).fill.controls.get(&"Text").unwrap().is_focused(w)));
    win.simulate_keystrokes("enter");
    win.simulate_input("Test");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let before = win.update(|_, cx| view.read(cx).fill.items[0].area);
    win.simulate_keystrokes("right shift-right enter ctrl-a");
    win.simulate_input("Edited");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let after = win.update(|_, cx| view.read(cx).fill.items[0].area);
    assert!(after.x > before.x && after.height > before.height);
    let tree = crowbar_ui::assert_window_tree(win);
    let center = tree
        .find(Role::Group, "Text Edited, page 1, item 1")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    let end = center + point(px(30.), px(40.));
    win.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
    win.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    win.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    win.run_until_parked();
    let moved = win.update(|_, cx| view.read(cx).fill.items[0].area);
    assert!(moved.y > after.y);
    let tree = crowbar_ui::assert_window_tree(win);
    let bounds = tree
        .find(Role::Group, "Text Edited, page 1, item 1")
        .unwrap()
        .bounds
        .unwrap();
    let corner = point(px(bounds.x1 as f32 / scale - 1.), px(bounds.y1 as f32 / scale - 1.));
    let end = corner + point(px(24.), px(10.));
    win.simulate_mouse_down(corner, MouseButton::Left, Modifiers::none());
    win.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    win.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    win.run_until_parked();
    let resized = win.update(|_, cx| view.read(cx).fill.items[0].area);
    assert!(resized.width > moved.width && resized.height > moved.height);
    assert_eq!((resized.x, resized.y), (moved.x, moved.y));
    win.simulate_keystrokes("d delete pagedown");
    win.run_until_parked();
    click(win, "Date");
    win.update(|_, cx| {
        let items = &view.read(cx).fill.items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].page, 1);
    });
    win.simulate_keystrokes("ctrl-s");
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| None);
    win.run_until_parked();
    click(win, "Save copy…");
    let dest = dir.path().join("Form-signed.pdf");
    win.simulate_new_path_selection(|_| Some(dest.clone()));
    win.run_until_parked();
    assert!(
        PdfDocument::open(&dest)
            .unwrap()
            .page_text(0)
            .unwrap()
            .contains("Edited")
    );
    assert!(
        !PdfDocument::open(&path)
            .unwrap()
            .page_text(0)
            .unwrap()
            .contains("Edited")
    );
}

#[gpui::test]
fn import_adjust_reuse_and_remove_a_signature_without_deleting_placements(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    let photo = dir.path().join("paper.jpg");
    image::RgbImage::from_fn(120, 60, |x, y| {
        if x == y || x + y == 60 {
            image::Rgb([0; 3])
        } else {
            image::Rgb([255; 3])
        }
    })
    .save(&photo)
    .unwrap();
    cx.update(init);
    let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    click(win, "Fill & Sign");
    let library = dir.path().join("signatures");
    win.update(|_, cx| view.update(cx, |s, _| s.fill.directory = Some(library.clone())));
    win.simulate_keystrokes("s");
    win.run_until_parked();
    let empty = crowbar_ui::assert_window_tree(win);
    empty.assert_visible(Role::Toolbar, "Signatures");
    empty.assert_visible(Role::Status, "No saved signatures");
    click(win, "Import…");
    win.simulate_path_prompt_response(|_| Some(vec![photo]));
    win.run_until_parked();
    win.simulate_keystrokes("left left");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(win);
    let scale = win.update(|w, _| w.scale_factor());
    let slider = tree.find(gpui::Role::Slider, "Paper threshold").unwrap();
    assert_eq!(slider.numeric_value, Some(190.));
    win.simulate_click(slider.center_logical(scale).unwrap(), gpui::Modifiers::none());
    win.run_until_parked();
    assert!(win.update(|_, cx| view.read(cx).fill.threshold.abs_diff(128)) < 3);
    click(win, "Keep and place");
    assert_eq!(ink::entries(&library).unwrap().len(), 1);
    win.simulate_keystrokes("s");
    win.run_until_parked();
    click(win, "Library");
    let library_controls = crowbar_ui::assert_window_tree(win);
    for label in ["Previous signature", "Next signature"] {
        assert!(library_controls.assert_visible(Role::Button, label).disabled);
    }
    click(win, "Remove");
    let remove = crowbar_ui::assert_window_tree(win);
    remove.assert_visible(Role::AlertDialog, "Remove this saved signature?");
    remove.assert_visible(Role::Button, "Back");
    win.simulate_keystrokes("i");
    win.run_until_parked();
    assert!(!win.did_prompt_for_paths());
    click(win, "Confirm removal");
    assert!(ink::entries(&library).unwrap().is_empty());
    assert_eq!(win.update(|_, cx| view.read(cx).fill.items.len()), 2);
    let png = dir.path().join("blue.png");
    let mut ink = RgbaImage::from_pixel(30, 15, Rgba([20, 10, 235, 192]));
    ink.put_pixel(0, 0, Rgba([10, 20, 30, 0]));
    ink.save(&png).unwrap();
    win.simulate_keystrokes("i");
    win.simulate_path_prompt_response(|_| Some(vec![png]));
    win.run_until_parked();
    assert!(
        crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Slider, "Paper threshold")
            .is_none()
    );
    click(win, "Keep and place");
    let paths = ink::entries(&library).unwrap();
    assert_eq!(paths.len(), 1);
    ink.put_pixel(0, 0, Rgba([0; 4]));
    assert_eq!(ink::load(&paths[0]).unwrap().pixels, ink);
    assert_eq!(win.update(|_, cx| view.read(cx).fill.items.len()), 3);
}

#[gpui::test]
fn placing_and_reselecting_items_keeps_them_in_view_on_a_zoomed_page(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.simulate_resize(size(px(720.), px(520.)));
    win.run_until_parked();
    for _ in 0..7 {
        win.simulate_keystrokes("ctrl-=");
    }
    win.run_until_parked();
    win.update(|_, cx| {
        view.update(cx, |s, cx| {
            assert_eq!(s.view.zoom, 3.);
            s.set_pdf_scroll_x(0., cx);
        });
    });
    win.run_until_parked();
    win.update(|_, cx| view.update(cx, |s, cx| s.pan_pdf_vertical(1400., cx)));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s d");
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    let is_visible = |win: &mut gpui::VisualTestContext| {
        let tree = crowbar_ui::assert_window_tree(win);
        let item = tree
            .controls
            .iter()
            .find(|c| c.role == gpui::Role::Group && c.selected == Some(true))
            .unwrap();
        let pos = item.center_logical(scale).unwrap();
        assert!(
            !item.hidden && pos.x > px(0.) && pos.x < px(720.) && pos.y > px(75.) && pos.y < px(488.),
            "{pos:?}"
        );
    };
    let first = win.update(|_, cx| view.read(cx).fill.items[0].area);
    assert!(first.y > 0.45 && first.x < 0.45, "{first:?}");
    is_visible(win);
    let spot = gpui::point(px(455.), px(310.));
    win.simulate_click(spot, gpui::Modifiers::none());
    win.simulate_keystrokes("t");
    win.simulate_input("Here");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(win);
    let pos = tree
        .find(gpui::Role::Group, "Text Here, page 1, item 2")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    assert!(
        f32::from(pos.x - spot.x).abs() < 2. && f32::from(pos.y - spot.y).abs() < 2.,
        "{pos:?}"
    );
    win.simulate_keystrokes("pagedown");
    win.run_until_parked();
    click(win, "Next item");
    is_visible(win);
}

#[gpui::test]
fn closing_or_opening_another_file_requires_a_choice_until_the_copy_is_saved(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s d");
    win.run_until_parked();
    assert!(!win.simulate_close());
    win.run_until_parked();
    click(win, "Keep editing");
    win.simulate_keystrokes("ctrl-s");
    win.simulate_new_path_selection(|_| None);
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-o");
    win.run_until_parked();
    click(win, "Keep editing");
    assert_eq!(win.update(|_, cx| viewer.read(cx).fill.items.len()), 1);
    win.simulate_keystrokes("ctrl-s");
    win.simulate_new_path_selection(|_| Some(dir.path().join("Form-signed.pdf")));
    win.run_until_parked();
    assert!(win.simulate_close());
    win.simulate_keystrokes("right escape ctrl-q");
    win.run_until_parked();
    click(win, "Keep editing");
    assert_eq!(win.update(|_, cx| viewer.read(cx).fill.items.len()), 1);
}

#[gpui::test]
fn navigation_prompts_can_replace_each_other_but_keep_unfinished_form_text(cx: &mut gpui::TestAppContext) {
    use crate::app::Prompt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-f");
    win.simulate_input("Search");
    win.simulate_keystrokes("ctrl-g");
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(matches!(s.prompt, Some(Prompt::Page)));
        assert!(s.field.read(cx).value().is_empty());
    });
    win.simulate_keystrokes("ctrl-f");
    win.run_until_parked();
    assert!(win.update(|_, cx| matches!(viewer.read(cx).prompt, Some(Prompt::Find))));
    win.simulate_keystrokes("escape ctrl-shift-s t");
    win.simulate_input("Signed");
    win.simulate_keystrokes("ctrl-g ctrl-f");
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(matches!(s.prompt, Some(Prompt::FillText(..))));
        assert_eq!(s.field.read(cx).value().as_str(), "Signed");
    });
}

#[gpui::test]
fn an_encrypted_form_stays_readable_without_starting_an_unsavable_draft(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    let encrypted = pdf_document::run_pdf_tool(
        "qpdf",
        &[
            "--encrypt".into(),
            "".into(),
            "example".into(),
            "256".into(),
            "--".into(),
            path.clone().into(),
            "-".into(),
        ],
        1 << 20,
    )
    .unwrap();
    fs::write(&path, encrypted).unwrap();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(s.visible_raster().is_some());
        assert!(!s.fill.active);
        assert!(s.status.contains("unencrypted"), "{}", s.status);
    });
}

#[gpui::test]
fn tab_moves_past_the_outline_in_both_directions_while_signing(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    for key in ["tab", "shift-tab"] {
        win.simulate_keystrokes("ctrl-shift-o");
        win.run_until_parked();
        assert!(win.update(|w, cx| viewer.read(cx).outline.focus.is_focused(w)));
        win.simulate_keystrokes(key);
        win.run_until_parked();
        win.update(|w, cx| {
            let view = viewer.read(cx);
            assert!(view.fill.active && view.outline_open);
            assert!(!view.outline.focus.is_focused(w), "{key}");
        });
        win.simulate_keystrokes("ctrl-shift-o");
        win.run_until_parked();
    }
}

#[gpui::test]
fn cancelling_a_new_text_entry_keeps_the_previous_placement_point(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    for point in [None, Some((0, 0.3, 0.4))] {
        win.update(|_, cx| viewer.update(cx, |s, _| s.fill.anchor = point));
        win.simulate_keystrokes("t escape");
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.fill.active && s.prompt.is_none() && s.fill.items.is_empty());
            assert_eq!(s.fill.anchor, point);
        });
    }
}

#[gpui::test]
fn signing_keeps_image_shortcuts_out_of_the_unsigned_page(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s d ctrl-e ctrl-shift-l");
    win.run_until_parked();
    assert!(win.update(|_, cx| viewer.read(cx).markup.is_none()));
    win.simulate_keystrokes("ctrl-s");
    assert!(win.did_prompt_for_new_path());
    win.simulate_new_path_selection(|_| Some(dir.path().join("Form-signed.pdf")));
    win.run_until_parked();
    assert!(dir.path().join("Form-signed.pdf").is_file());
    win.simulate_keystrokes("escape ctrl-e");
    win.run_until_parked();
    assert!(win.update(|_, cx| viewer.read(cx).markup.is_some()));
}

#[gpui::test]
fn a_pending_text_box_survives_close_and_a_failed_or_canceled_open(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    fixture(&path);
    let other = dir.path().join("Next.pdf");
    fixture(&other);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s t");
    win.simulate_input("Note");
    assert!(!win.simulate_close());
    win.run_until_parked();
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.simulate_input("s");
    for selection in [None, Some(vec![dir.path().join("missing.pdf")])] {
        win.simulate_keystrokes("ctrl-o");
        win.run_until_parked();
        win.simulate_keystrokes("tab enter");
        win.run_until_parked();
        win.simulate_path_prompt_response(|_| selection);
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert_eq!(s.path.as_ref(), Some(&path));
            assert_eq!(s.field.read(cx).value().as_str(), "Notes");
            assert!(!s.fill.draft.confirming_close);
        });
    }
    win.simulate_keystrokes("enter ctrl-o");
    win.run_until_parked();
    assert_eq!(win.update(|_, cx| viewer.read(cx).fill.items.len()), 1);
    click(win, "Discard edits");
    win.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert_eq!(s.path.as_ref(), Some(&other));
        assert!(s.prompt.is_none() && s.fill.items.is_empty() && !s.fill.active);
    });
    assert!(win.simulate_close());
}

#[gpui::test]
fn reload_and_trash_wait_for_active_hidden_and_confirming_signature_edits(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Form.pdf");
    let first = dir.path().join("First.png");
    image::RgbaImage::new(8, 4).save(&first).unwrap();
    fixture(&path);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([first.clone(), path.clone()], w, cx));
    win.run_until_parked();
    win.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(dir.path().join("Trash"))));
    win.simulate_keystrokes("delete");
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-shift-s");
    win.run_until_parked();
    let signature = Signature::new(RgbaImage::new(30, 10)).unwrap();
    let before = win.update(|_, cx| {
        viewer.update(cx, |s, _| {
            s.fill.signature = Some(signature.clone());
            s.pages[&0].image.clone()
        })
    });
    win.simulate_keystrokes("s");
    win.run_until_parked();
    fixture(&path);
    for keys in ["ctrl-z", "escape delete ctrl-z ctrl-m alt-left", "ctrl-o"] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        win.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                s.reload_current(cx);
                s.delete_current(cx);
                s.undo_delete(cx);
            });
        });
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.pending_reload && !s.busy);
            assert_eq!(s.fill.draft.confirming_close, keys == "ctrl-o");
            assert!(matches!(&s.fill.items[0].mark, Mark::Ink(i) if Arc::ptr_eq(i,&signature)));
            assert!(!s.grid.visible && s.trash.can_undo());
            assert!(Arc::ptr_eq(&before, &s.pages[&0].image));
        });
        assert!(path.exists() && !first.exists());
    }
    click(win, "Keep editing");
    win.simulate_keystrokes("ctrl-shift-s ctrl-s");
    win.run_until_parked();
    win.simulate_new_path_selection(|_| Some(dir.path().join("copy.pdf")));
    win.run_until_parked();
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|_, cx| {
        let s = viewer.read(cx);
        assert!(!s.pending_reload && !s.fill.active);
        assert!(Arc::ptr_eq(&before, &s.previous.as_ref().unwrap().raster.image));
        assert!(!Arc::ptr_eq(&before, &s.pages[&0].image));
    });
}
