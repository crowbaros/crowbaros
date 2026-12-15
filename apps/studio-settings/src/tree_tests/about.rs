use super::compact::resize;
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use gpui::{Role, TestAppContext, px};

#[test]
fn long_system_details_stay_inside_the_page_and_wrap_at_high_scale() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let collect = backends.collect_system_info;
    backends.collect_system_info = std::sync::Arc::new(move || {
        let mut info = collect();
        info.os_name = "Example Linux for workstation computers, long term support edition".into();
        info.kernel = "6.18.0-".to_owned() + &"example".repeat(8);
        info.cpu = "Example workstation processor with 64 cores and 128 threads".into();
        info
    });
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (213., 133.),
        (209., 133.),
        (284., 160.),
        (456., 330.),
        (640., 400.),
        (704., 490.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        keypress(cx, "home");
        for label in [
            "Hostname",
            "Operating system",
            "Kernel",
            "Processor",
            "Memory",
            "Graphics",
            "Root storage",
            "Version",
            "Software",
        ] {
            let value = cx.debug_bounds(label).unwrap_or_else(|| panic!("missing {label}"));
            let area = scroll.bounds();
            assert!(
                value.left() >= area.left() && value.right() <= area.right() - px(16.),
                "{label} at {width}px: {value:?} in {area:?}"
            );
            if width < 300. && matches!(label, "Operating system" | "Kernel" | "Processor") {
                let line = cx.debug_bounds("Version").unwrap().size.height;
                assert!(value.size.height >= line * 2., "{label} on one line: {value:?}");
            }
        }
        keypress(cx, "end");
        let last = cx.debug_bounds("Software").unwrap();
        let label = cx.debug_bounds("Software label").unwrap();
        assert!(
            label.top() >= scroll.bounds().top(),
            "Software label at {width}px: {label:?} in {:?}",
            scroll.bounds()
        );
        assert!(
            last.bottom() <= scroll.bounds().bottom() + px(1.) && last.bottom() > scroll.bounds().top(),
            "unreachable last line at {width}px: {last:?}"
        );
        keypress(cx, "home");
    }
}

#[gpui::test]
fn about_keeps_the_full_value_with_each_label_on_refresh(cx: &mut TestAppContext) {
    use crowbar_ui::{audit_tree, capture_window_tree};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let collect = backends.collect_system_info;
    let reads = AtomicUsize::new(0);
    backends.collect_system_info = Arc::new(move || {
        let mut info = collect();
        let index = reads.fetch_add(1, Ordering::SeqCst);
        info.hostname = format!("example-computer-{index}");
        info.kernel = format!("6.18.{index}-example");
        info
    });
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    for (index, width, height) in [(0, 980., 720.), (1, 213., 133.), (2, 640., 400.), (3, 704., 480.)] {
        resize(cx, width, height);
        if index > 0 {
            keypress(cx, "f5");
        }
        let tree = capture_window_tree(cx).unwrap();
        let report = audit_tree(Some(&tree)).unwrap();
        for (label, value) in [
            ("Hostname", format!("example-computer-{index}")),
            ("Operating system", "CrowbarOS".into()),
            ("Kernel", format!("6.18.{index}-example")),
            ("Processor", "Test CPU".into()),
            ("Memory", "2.0 GiB / 8.0 GiB used".into()),
            ("Graphics", "VirtIO GPU".into()),
            ("Root storage", "4.0 GiB / 32.0 GiB (btrfs)".into()),
            ("Version", env!("CARGO_PKG_VERSION").into()),
            ("Software", "Rust / GPUI 0.3.15 / Wayland".into()),
        ] {
            let detail = report
                .find(Role::Group, label)
                .unwrap_or_else(|| panic!("missing {label}"));
            let node = tree.nodes.iter().find(|(id, _)| *id == detail.id).unwrap();
            assert_eq!(node.1.description(), Some(value.as_str()));
        }
        if width < 704. {
            let status = report.find(Role::Status, "Details loaded").unwrap();
            let node = tree.nodes.iter().find(|(id, _)| *id == status.id).unwrap();
            let summary = format!("example-computer-{index} · Linux 6.18.{index}-example");
            assert_eq!(node.1.description(), Some(summary.as_str()));
        }
    }
}

#[test]
fn the_about_status_fits_before_and_during_a_refresh() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "About");
    resize(cx, 209., 133.);
    super::device_pages::compact_status_fits(cx, "crowbar-test · Linux 6.18.0");
    view.update(cx, |this, cx| {
        assert!(this.pages.about.state.begin_refresh());
        cx.notify();
    });
    cx.run_until_parked();
    super::device_pages::compact_status_fits(cx, "Reading system summary…");
}
