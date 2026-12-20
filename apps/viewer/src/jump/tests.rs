// SPDX-License-Identifier: MIT
use super::*;
use crowbar_actions::{
    ErrorKind,
    viewer::{JumpArgs, Presentation, bind_jump, jump_socket, launch_person},
};
use gpui::{TestAppContext, VisualTestContext};
use std::{process::Command, thread, time::Instant};

pub(crate) fn attach(runtime: &Path, id: &'static str, cx: &mut Context<Viewer>) {
    let (sender, receiver) = async_channel::bounded(1);
    let server = JumpServer::listen(
        runtime,
        None,
        move || Ok(Some((id.into(), 1))),
        move |request| {
            sender.try_send(request).unwrap();
        },
    )
    .unwrap()
    .unwrap();
    listen(server, receiver, cx);
}

pub(crate) fn exchange(
    win: &mut VisualTestContext,
    root: &Path,
    id: &str,
    page: Option<u32>,
    highlight: Option<&str>,
    at: Option<&str>,
) -> Result<(), ActionError> {
    let args = JumpArgs {
        window: id.to_owned(),
        page,
        highlight: highlight.map(str::to_owned),
        at: at.map(str::to_owned),
    };
    thread::scope(|scope| {
        let client = scope.spawn(|| {
            launch_person(
                &Presentation::Jump(bind_jump(args, root)?),
                Command::new(std::env::current_exe().unwrap()),
                root,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(8);
        while !client.is_finished() && Instant::now() < deadline {
            win.run_until_parked();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(client.is_finished(), "The Viewer jump client did not receive a reply.");
        win.run_until_parked();
        client.join().unwrap()
    })
}

#[gpui::test]
fn a_window_opened_while_locked_registers_when_its_id_becomes_available(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().to_owned();
    let socket = jump_socket(dir.path(), None, "0x1").unwrap();
    let unlocked = Arc::new(AtomicBool::new(false));
    let mapped = unlocked.clone();
    let file = pdf_document::tests::fixture_with_outlines();
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        register(cx, move |sender| {
            if !mapped.load(Ordering::Acquire) {
                return Ok(None);
            }
            JumpServer::listen(
                &runtime,
                None,
                || Ok(Some(("0x1".into(), 1))),
                move |request| sender.try_send(request).unwrap(),
            )
        });
        Viewer::new(Some(file.path().into()), w, cx)
    });
    win.run_until_parked();
    for _ in 0..12 {
        win.executor().advance_clock(Duration::from_secs(2));
        win.run_until_parked();
        assert!(!socket.exists());
    }
    unlocked.store(true, Ordering::Release);
    win.executor().advance_clock(Duration::from_secs(2));
    win.run_until_parked();
    assert!(socket.exists());
    exchange(win, dir.path(), "0x1", Some(2), None, None).unwrap();
    viewer.read_with(win, |s, _| assert_eq!(s.page, 1));
}

#[gpui::test]
fn jumps_use_the_selected_window_preserve_focus_and_reveal_accessible_pdf_highlights(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = pdf_document::tests::fixture_with_outlines();
    cx.update(init);
    let (other, _) = cx.add_window_view(|w, cx| {
        attach(root, "0x1", cx);
        Viewer::new(Some(file.path().into()), w, cx)
    });
    let (viewer, win) = cx.add_window_view(|w, cx| {
        attach(root, "0x2", cx);
        Viewer::new(Some(file.path().into()), w, cx)
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-t");
    win.run_until_parked();
    let focus = win.update(|w, cx| w.focused(cx).unwrap());
    exchange(win, root, "0x2", Some(2), Some("outlined page"), None).unwrap();
    win.update(|w, cx| {
        let view = viewer.read(cx);
        assert_eq!(view.page, 1);
        assert_eq!(other.read(cx).page, 0);
        assert!(view.text);
        assert!(focus.is_focused(w));
        assert!(view.search_query.is_empty());
        let citation = view.citation.as_ref().unwrap();
        assert_eq!(citation.page, 1);
        assert!(!citation.rects.is_empty());
        assert!(
            citation
                .rects
                .iter()
                .all(|&(x, y, w, h)| x > 0. && y > 0. && w > 0. && h > 0.)
        );
    });
    let tree = win.activate_a11y().unwrap();
    assert!(
        tree.nodes.iter().any(|(_, node)| node.role() == gpui::Role::Status
            && node.label() == Some("Page 2 · Highlighted “outlined page”"))
    );
    for (page, highlight, at) in [
        (Some(4), None, None),
        (Some(1), Some("missing text"), None),
        (Some(3), Some("299,299,2,2"), None),
        (None, None, Some("1.5")),
    ] {
        assert_eq!(
            exchange(win, root, "0x2", page, highlight, at).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        viewer.read_with(win, |s, _| assert_eq!(s.citation.as_ref().unwrap().page, 1));
    }
    viewer.update(win, |s, cx| s.zoom_at(3., None, cx));
    win.run_until_parked();
    exchange(win, root, "0x2", Some(3), Some("240,240,30,30"), None).unwrap();
    viewer.read_with(win, |s, _| {
        assert_eq!(s.page, 2);
        let (x, y, width, height) = s.citation.as_ref().unwrap().rects[0];
        assert!((x - 0.8).abs() < 0.001 && (y - 0.8).abs() < 0.001);
        assert!((width - 0.1).abs() < 0.001 && (height - 0.1).abs() < 0.001);
        let placement = s.pdf_page_placement(2);
        let (pane_w, pane_h) = s.pdf_pane_size();
        let left = placement.left + x * placement.page_w;
        let top = f32::from(s.scroll.0.borrow().base_handle.offset().y)
            + 2. * s.pdf_layout().1
            + placement.top
            + y * placement.page_h;
        assert!(
            left >= 0. && left + width * placement.page_w <= pane_w,
            "left {left} in {pane_w}"
        );
        assert!(
            top >= 0. && top + height * placement.page_h <= pane_h,
            "top {top} in {pane_h}"
        );
    });
    exchange(win, root, "0x2", Some(1), None, None).unwrap();
    viewer.read_with(win, |s, _| {
        assert_eq!(s.page, 0);
        assert!(s.citation.is_none());
    });
    win.simulate_keystrokes("ctrl-f");
    win.run_until_parked();
    assert_eq!(
        exchange(win, root, "0x2", Some(2), None, None).unwrap_err().kind,
        ErrorKind::Conflict
    );
    drop(viewer);
    win.update(|w, _| w.remove_window());
    cx.run_until_parked();
    assert!(!jump_socket(root, None, "0x2").unwrap().exists());
    assert!(jump_socket(root, None, "0x1").unwrap().exists());
}

#[gpui::test]
fn an_uncached_scan_accepts_a_rectangle_without_a_text_layer_and_escape_clears_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let file = pdf_document::tests::fixture_with_streams(&["0.5 g 50 60 40 20 re f"; 10]);
    cx.update(init);
    let (viewer, win) = cx.add_window_view(|w, cx| {
        attach(dir.path(), "0x9", cx);
        Viewer::new(Some(file.path().into()), w, cx)
    });
    win.run_until_parked();
    viewer.read_with(win, |s, _| assert!(!s.pages.contains_key(&9)));
    exchange(win, dir.path(), "0x9", Some(10), Some("50,220,40,20"), None).unwrap();
    viewer.read_with(win, |s, _| {
        assert_eq!(s.page, 9);
        assert!(s.pages.contains_key(&9));
        assert!(s.is_current_page_scanned());
        assert_eq!(s.citation.as_ref().unwrap().rects.len(), 1);
    });
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    viewer.read_with(win, |s, _| assert!(s.citation.is_none()));
}
