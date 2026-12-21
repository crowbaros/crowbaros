// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, window};
use crowbar_actions::appearance::{
    AppearancePaths,
    drafts::{ColorChange, Draft, open_draft, save_draft, summaries},
};
use crowbar_theme::{Appearance, color::Rgb, editing::Role as Ink};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px, size};

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn pair(paths: &AppearancePaths) {
    let mut draft = Draft::blank();
    draft.name = "Brook".into();
    save_draft(paths, &draft).unwrap();
    draft.name = "River".into();
    draft
        .change_color(ColorChange::Set {
            role: Ink::Keyword,
            value: Rgb::from_color(0xffb877),
        })
        .unwrap();
    draft
        .change_color(ColorChange::Set {
            role: Ink::Ansi11,
            value: Rgb::from_color(0xff9988),
        })
        .unwrap();
    save_draft(paths, &draft).unwrap();
}

fn selected(cx: &mut VisualTestContext, name: &str) {
    let tree = assert_window_tree(cx);
    let button = tree.find(Role::Button, name).unwrap_or_else(|| {
        panic!(
            "no {name} in {:?}",
            tree.controls.iter().map(|c| &c.name).collect::<Vec<_>>()
        )
    });
    assert_eq!(button.toggled, Some(Toggled::True), "{name}");
}

fn status(cx: &mut VisualTestContext, text: &str) {
    let tree = assert_window_tree(cx);
    let descriptions = tree
        .controls
        .iter()
        .filter(|c| c.role == Role::Status)
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        descriptions.iter().any(|name| name.contains(text)),
        "missing {text} in {descriptions:?}"
    );
}

#[gpui::test]
fn comparison_uses_the_same_scenes_and_changes_one_tone_without_touching_the_editor(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    pair(&paths);
    let before = summaries(&paths).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    assert!(assert_window_tree(cx).find(Role::Button, "Compare drafts").is_some());
    keys(cx, "ctrl-shift-c");
    selected(cx, "A · Brook · Dark");
    status(cx, "Keyword · Editor");
    status(cx, "#ffb877");
    keys(cx, "right n");
    selected(cx, "B · River · Dark");
    status(cx, "11 · Bright yellow · Terminal");
    keys(cx, "p ctrl-l");
    selected(cx, "B · River · Light");
    keys(cx, "left");
    selected(cx, "A · Brook · Dark");
    keys(cx, "ctrl-s ctrl-shift-s ctrl-n ctrl-r ctrl-o ctrl-4 ctrl-e");
    assert!(!cx.did_prompt_for_paths());
    selected(cx, "A · Brook · Dark");
    keys(cx, "right ctrl-b home enter");
    selected(cx, "B · Brook · Dark");
    status(cx, "Same colors");
    keys(cx, "ctrl-t");
    status(cx, "launcher");
    keys(cx, "escape");
    keys(cx, "enter");
    selected(cx, "A · Brook · Dark");
    keys(cx, "escape");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.variant, Appearance::Dark);
        assert!(draft.unchanged() && !s.draft.is_dirty());
        assert_eq!(draft.id(), Some("brook"));
    });
    assert_eq!(summaries(&paths).unwrap(), before);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn unsaved_work_compares_to_its_last_save_and_narrow_switching_preserves_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    pair(&paths);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b end enter");
    keys(cx, "ctrl-l ctrl-shift-c");
    selected(cx, "A · River · Light · Unsaved");
    status(cx, "Save draft");
    keys(cx, "ctrl-t ctrl-s right");
    selected(cx, "B · River · Dark");
    cx.simulate_resize(size(px(330.), px(400.)));
    keys(cx, "pagedown left");
    selected(cx, "A · River · Light · Unsaved");
    keys(cx, "right ctrl-b escape");
    selected(cx, "B · River · Dark");
    keys(cx, "escape");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty());
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.variant, Appearance::Light);
        assert_eq!(draft.name, "River");
    });
    assert_eq!(open_draft(&paths, "river").unwrap().variant, Appearance::Dark);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn unsaved_comparison_uses_the_opened_revision_when_the_library_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    pair(&paths);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-l");
    let mut elsewhere = open_draft(&paths, "brook").unwrap();
    elsewhere.name = "Tide".into();
    elsewhere.variant = Appearance::WarmPaper;
    save_draft(&paths, &elsewhere).unwrap();
    keys(cx, "ctrl-r");
    keys(cx, "ctrl-shift-c");
    selected(cx, "A · Brook · Light · Unsaved");
    keys(cx, "b");
    selected(cx, "B · Brook · Dark");
    keys(cx, "ctrl-b");
    selected(cx, "Brook · Dark · Revision 1");
    click(cx, "Tide · Warm Paper · Revision 2");
    selected(cx, "B · Tide · Warm Paper");
    keys(cx, "escape");
    cx.update(|_, cx| studio.update(cx, |s, _| s.library.drafts.clear()));
    keys(cx, "ctrl-shift-c b");
    selected(cx, "B · Brook · Dark");
    keys(cx, "left");
    selected(cx, "A · Brook · Light · Unsaved");
    assert_eq!(open_draft(&paths, "brook").unwrap().name, "Tide");
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn single_row_layout_ignores_hidden_comparison_commands(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    cx.simulate_resize(size(px(209.), px(27.)));
    cx.run_until_parked();
    keys(cx, "b n end ctrl-l ctrl-b");
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.run_until_parked();
    selected(cx, "A · Brook · Dark");
    status(cx, "Keyword · Editor");
    let view = cx.debug_bounds("Comparison viewport").unwrap();
    assert!(view.contains(&cx.debug_bounds("Compared sample").unwrap().center()));
}

#[gpui::test]
async fn trying_a_saved_side_releases_only_the_preview_on_cancel_expiry_or_window_close(cx: &mut TestAppContext) {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::net::UnixListener,
        time::Duration,
    };
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let socket = dir.path().join("service");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let paths = AppearancePaths::from(&store).with_launcher_socket(socket);
    pair(&paths);
    let before = summaries(&paths).unwrap();
    let review = before
        .iter()
        .find(|d| d.info.id == "river")
        .unwrap()
        .review(Appearance::Light)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-l ctrl-shift-c right ctrl-b end enter ctrl-l");
    cx.update(|_, cx| studio.update(cx, |s, _| s.paths = paths.clone()));
    for finish in ["pending", "escape", "ctrl-t", "tiny", "expire", "ctrl-q"] {
        selected(cx, "B · River · Light");
        keys(cx, "ctrl-t");
        status(cx, "Starting desktop preview");
        let (mut owner, _) = listener.accept().unwrap();
        owner.set_nonblocking(false).unwrap();
        owner.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut line = String::new();
        BufReader::new(&owner).read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            serde_json::json!({
                "op":"theme_trial", "command":{"action":"preview_draft","review":review,"connected":true}
            })
        );
        if finish != "pending" {
            writeln!(
                owner,
                "{}",
                serde_json::json!({
                    "ok":true,"trial_id":"d".repeat(32),"theme_id":review.preview_id(),"background":null,
                    "sequence":4,"base_revision":8,"draft":review.choice,"keeps_photo":true,"expires_in_seconds":90
                })
            )
            .unwrap();
            cx.condition(&studio, |s, _| {
                s.comparison
                    .as_ref()
                    .unwrap()
                    .status()
                    .is_some_and(|m| m.starts_with("Trying B"))
            })
            .await;
            cx.run_until_parked();
            status(cx, "Keeping your photo");
            cx.simulate_resize(size(px(209.), px(27.)));
            cx.run_until_parked();
            let tiny = assert_window_tree(cx);
            let cancel = tiny
                .find(Role::Button, "Cancel desktop preview")
                .unwrap()
                .bounds
                .unwrap();
            let expand = tiny.find(Role::Button, "Full screen").unwrap().bounds.unwrap();
            assert!(cancel.x1 <= expand.x0);
            if finish == "tiny" {
                keys(cx, "ctrl-t");
                assert_eq!(owner.read(&mut [0]).unwrap(), 0);
            }
            cx.simulate_resize(size(px(960.), px(640.)));
            cx.run_until_parked();
        }
        if finish == "tiny" {
            status(cx, "Desktop preview canceled.");
            selected(cx, "B · River · Light");
            continue;
        }
        keys(cx, "left ctrl-b ctrl-l ctrl-s ctrl-shift-s");
        selected(cx, "B · River · Light");
        assert!(
            assert_window_tree(cx)
                .find(Role::Button, "Cancel desktop preview")
                .is_some()
        );
        if finish == "expire" {
            drop(owner);
            cx.condition(&studio, |s, _| {
                s.comparison.as_ref().unwrap().status().as_deref() == Some("Desktop preview ended.")
            })
            .await;
            cx.run_until_parked();
            status(cx, "Desktop preview ended.");
        } else {
            keys(cx, if finish == "pending" { "escape" } else { finish });
            assert_eq!(owner.read(&mut [0]).unwrap(), 0);
            if finish == "ctrl-q" {
                assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_some());
                keys(cx, "escape");
            } else {
                status(cx, "Desktop preview canceled.");
            }
        }
        assert_eq!(summaries(&paths).unwrap(), before);
        assert!(store.saved_appearance().unwrap().is_none());
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(s.draft.is_dirty());
            let work = s.design.as_ref().unwrap();
            assert_eq!(work.id(), Some("brook"));
            assert_eq!(work.variant, Appearance::Light);
        });
    }
}

fn compact_pair(cx: &mut TestAppContext, seed: fn(&AppearancePaths)) -> (tempfile::TempDir, &mut VisualTestContext) {
    use crowbar_theme::typography::Weight;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    seed(&AppearancePaths::from(&store));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::large_text());
            s.palette.interface.weight = Weight::Bold;
            s.palette.contrast = crowbar_theme::accessibility::ContrastMode::High;
            cx.notify();
        });
    });
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-c f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.run_until_parked();
    (dir, cx)
}

#[gpui::test]
fn compact_tones_fit_the_active_selector_and_reselecting_a_draft_preserves_its_tone(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    keys(cx, "right ctrl-l ctrl-l");
    let label = "B · River · Warm Paper";
    selected(cx, label);
    let tree = assert_window_tree(cx);
    let rect = tree.find(Role::Button, label).unwrap().bounds.unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let tone = cx.debug_bounds("Compared tone").unwrap();
    assert!(
        f64::from(f32::from(tone.right())) * scale <= rect.x1 - 2. * scale,
        "{tone:?} in {rect:?}"
    );
    keys(cx, "ctrl-b enter");
    selected(cx, label);
}

#[gpui::test]
fn compact_navigation_reveals_the_changed_control_and_respects_manual_scrolling(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    for (key, role) in [("n", "Bright yellow"), ("p", "Keyword"), ("n", "Bright yellow")] {
        keys(cx, key);
        status(cx, role);
        let view = cx.debug_bounds("Comparison viewport").unwrap();
        let ink = cx
            .debug_bounds("Compared sample")
            .unwrap_or_else(|| panic!("{role} hidden"));
        assert!(view.contains(&ink.center()), "{role} {ink:?} in {view:?}");
        keys(cx, "end right");
        assert!(
            !cx.debug_bounds("Compared sample")
                .is_some_and(|r| view.contains(&r.center()))
        );
    }
}

#[gpui::test]
fn switching_between_unsaved_work_and_its_save_keeps_the_last_scene_in_view(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    keys(cx, "escape ctrl-l ctrl-shift-c");
    selected(cx, "A · Brook · Light · Unsaved");
    for (key, side) in [
        ("end", "A"),
        ("right", "B"),
        ("left", "A"),
        ("right end", "B"),
        ("ctrl-t", "B"),
        ("left", "A"),
    ] {
        keys(cx, key);
        let scene = format!("{side} · mpv");
        let view = cx.debug_bounds("Comparison viewport").unwrap();
        let tree = assert_window_tree(cx);
        let bounds = tree.find(Role::Group, &scene).and_then(|g| g.bounds);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            bounds.is_some_and(|b| b.y1 > f64::from(f32::from(view.top())) * scale
                && b.y0 < f64::from(f32::from(view.bottom())) * scale),
            "{scene} after {key} was {bounds:?} in {view:?}"
        );
    }
    keys(cx, "n");
    status(cx, "Surface");
    let view = cx.debug_bounds("Comparison viewport").unwrap();
    assert!(view.contains(&cx.debug_bounds("Compared sample").unwrap().center()));
}

#[gpui::test]
fn compact_end_uses_the_last_line_for_the_playback_meter(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    keys(cx, "end");
    let view = cx.debug_bounds("Comparison viewport").unwrap();
    let scene = assert_window_tree(cx)
        .find(Role::Group, "A · mpv")
        .unwrap()
        .bounds
        .unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        (f64::from(f32::from(view.bottom())) * scale - scene.y1).abs() <= scale,
        "{scene:?} in {view:?}"
    );
}

#[gpui::test]
fn compact_save_guidance_keeps_the_same_scene_area_on_both_sides(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    keys(cx, "escape ctrl-l ctrl-shift-c");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for width in [213., 339., 340., 459., 460., 540., 679.] {
        cx.simulate_resize(size(px(width), px(133.)));
        keys(cx, "left");
        let tree = assert_window_tree(cx);
        let hint = tree
            .find(Role::Status, "Save draft to try A on the desktop.")
            .unwrap()
            .bounds
            .unwrap();
        let contrast = tree.find(Role::Status, "High contrast").unwrap().bounds.unwrap();
        let tone = tree.find(Role::Button, "Change tone for A").unwrap().bounds.unwrap();
        let expand = tree
            .find(Role::Button, "Exit full screen")
            .unwrap()
            .bounds
            .unwrap_or_else(|| panic!("Full screen hidden at {width}: {tone:?} {hint:?} {contrast:?}"));
        assert!(
            tone.x1 <= hint.x0
                && hint.x1 <= contrast.x0
                && contrast.x1 <= expand.x0
                && expand.x1 <= f64::from(width) * scale,
            "{width}: {tone:?} {hint:?} {contrast:?} {expand:?}"
        );
        let working = cx.debug_bounds("Comparison viewport").unwrap();
        keys(cx, "right");
        let saved = cx.debug_bounds("Comparison viewport").unwrap();
        assert_eq!(working, saved, "scene area at {width}");
        assert!(working.size.height >= px(43.), "{working:?}");
    }
}

#[gpui::test]
fn compact_background_examples_reveal_the_ground_below_the_scene_title(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    for (action, name) in [("right ctrl-l", "Canvas"), ("n n", "Elevated")] {
        keys(cx, action);
        status(cx, name);
        let viewport = cx.debug_bounds("Comparison viewport").unwrap();
        let mark = cx.debug_bounds("Compared sample").unwrap();
        cx.update(|w, _| {
            let scale = w.scale_factor();
            let center = mark.center().scale(scale);
            let quads = w.painted_quads();
            let header = quads
                .iter()
                .find(|q| {
                    q.bounds.contains(&center) && q.corner_radii.top_left.0 > 0. && q.corner_radii.bottom_left.0 == 0.
                })
                .expect("marked header");
            let shown = viewport.bottom().scale(scale).0 - header.bounds.bottom().0;
            assert!(shown >= 8. * scale, "{name} background only shows {shown} pixels");
        });
    }
}

#[gpui::test]
fn compact_comparison_names_the_display_override_and_keeps_offline_help_in_view(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    status(cx, "High contrast");
    keys(cx, "ctrl-t");
    status(cx, "launcher");
    let message = cx.debug_bounds("Preview message").unwrap();
    assert!(
        message.left() >= px(0.) && message.right() <= px(213.) && message.size.height < px(24.),
        "{message:?}"
    );
    let tree = assert_window_tree(cx);
    for name in [
        "Back to draft",
        "Change tone for A",
        "Try A on desktop",
        "Exit full screen",
    ] {
        let button = tree.find(Role::Button, name).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            button.x0 >= 0. && button.x1 <= 213. * scale && button.height() >= 24. * scale,
            "{name} {button:?}"
        );
    }
}

#[gpui::test]
fn the_picker_keeps_its_keyboard_row_inside_the_list_after_resizing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut work = Draft::blank();
    for i in 0..18 {
        work.name = format!("Tide {i:02}");
        save_draft(&paths, &work).unwrap();
    }
    cx.update(init);
    let (_studio, cx) = window(cx, store, None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-c right ctrl-b end");
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.run_until_parked();
    let last = "Tide 17 · Dark · Revision 1";
    let report = assert_window_tree(cx);
    let row = report
        .find(Role::Button, last)
        .unwrap()
        .bounds
        .expect("last draft has hidden keyboard focus");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(row.height() >= 50. * scale && row.y1 <= 133. * scale, "{row:?}");
    keys(cx, "enter");
    selected(cx, "B · Tide 17 · Dark");
}

#[gpui::test]
fn pointer_comparison_keeps_the_scene_rows_aligned_as_the_reader_pages(cx: &mut TestAppContext) {
    use crowbar_theme::review::SCENES;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    pair(&paths);
    cx.update(init);
    let (_studio, cx) = window(cx, store, None);
    keys(cx, "ctrl-b home enter");
    click(cx, "Compare drafts");
    click(cx, "B · River · Dark");
    click(cx, "Next color difference");
    status(cx, "11 · Bright yellow · Terminal");
    click(cx, "Change tone for B");
    selected(cx, "B · River · Light");
    keys(cx, "home");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..SCENES.len() {
        let tree = assert_window_tree(cx);
        for scene in SCENES {
            let rect = |side| {
                tree.find(Role::Group, &format!("{side} · {}", scene.title))
                    .and_then(|group| group.bounds)
            };
            match (rect('A'), rect('B')) {
                (None, None) => {}
                (Some(a), Some(b)) => {
                    assert!(
                        a.x1 < b.x0 && (a.y0 - b.y0).abs() < 0.5 && (a.y1 - b.y1).abs() < 0.5,
                        "{} {a:?} {b:?}",
                        scene.title
                    );
                    seen.insert(scene.title);
                }
                _ => panic!("unpaired {}", scene.title),
            }
        }
        if seen.len() == SCENES.len() {
            break;
        }
        keys(cx, "pagedown");
    }
    assert_eq!(seen.len(), SCENES.len(), "{seen:?}");
    click(cx, "Choose draft B");
    click(cx, "Brook · Dark · Revision 1");
    status(cx, "Same colors");
    click(cx, "Back to draft");
    assert!(assert_window_tree(cx).find(Role::Button, "Edit colors").is_some());
}

#[gpui::test]
fn comparing_the_first_unsaved_design_preserves_companion_and_undo(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-e ctrl-l escape ctrl-shift-c");
    selected(cx, "A · bay · Light · Unsaved");
    keys(cx, "b ctrl-t");
    selected(cx, "B · bay · Dark · Unsaved");
    status(cx, "Save draft");
    keys(cx, "ctrl-l ctrl-l escape ctrl-e ctrl-z");
    let check = |cx: &mut VisualTestContext, tone, partner| {
        cx.update(|_, cx| {
            let work = studio.read(cx).design.as_ref().unwrap();
            assert_eq!(work.variant, tone);
            assert_eq!(work.plan.partner(tone), partner);
        });
    };
    check(cx, Appearance::Dark, None);
    keys(cx, "ctrl-y");
    check(cx, Appearance::Light, Some(Appearance::Dark));
    assert!(summaries(&paths).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn every_changed_role_reveals_its_example_in_a_compact_window(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, |paths| {
        let mut work = Draft::blank();
        let colors = work.colors();
        work.name = "Brook".into();
        save_draft(paths, &work).unwrap();
        work.name = "River".into();
        for &role in Ink::ALL {
            work.change_color(ColorChange::Set {
                role,
                value: Rgb::from_color(role.rgb(&colors) ^ 0xffffff),
            })
            .unwrap();
        }
        save_draft(paths, &work).unwrap();
    });
    for (i, role) in Ink::ALL.iter().enumerate() {
        status(cx, &format!("{} / 36 · {} · ", i + 1, role.label()));
        let view = cx.debug_bounds("Comparison viewport").unwrap();
        let ink = cx
            .debug_bounds("Compared sample")
            .unwrap_or_else(|| panic!("{role:?} hidden"));
        assert!(view.contains(&ink.center()), "{role:?} {ink:?} in {view:?}");
        keys(cx, "n");
    }
    status(cx, "1 / 36 · Canvas");
}

#[gpui::test]
fn comparison_controls_fit_at_each_layout_transition_with_large_bold_text(cx: &mut TestAppContext) {
    let (_dir, cx) = compact_pair(cx, pair);
    keys(cx, "right n");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let mut offscreen = Vec::new();
    for width in [213., 280., 340., 460., 540., 680., 720., 760., 824., 960.] {
        cx.simulate_resize(size(px(width), px(215.)));
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        for row in [
            [
                "Back to draft",
                "Change tone for B",
                "Try B on desktop",
                "Exit full screen",
            ]
            .as_slice(),
            &[
                "A · Brook · Dark",
                "Choose draft A",
                "B · River · Dark",
                "Choose draft B",
            ],
            &["Previous color difference", "Next color difference"],
        ] {
            let mut left = 0.;
            for label in row {
                let b = tree.find(Role::Button, label).unwrap().bounds.unwrap();
                if b.x0 < left || b.x1 > f64::from(width) * scale || b.width() < 21. * scale {
                    offscreen.push((width, *label, b));
                }
                left = b.x1;
            }
        }
    }
    assert!(offscreen.is_empty(), "{offscreen:?}");
}

#[gpui::test]
fn the_comparison_keeps_its_insets_at_every_text_size(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    keys(cx, "ctrl-n ctrl-shift-c");
    let mut insets = Vec::new();
    for stop in [0, 2, 7] {
        cx.update(|w, cx| {
            let palette = studio.update(cx, |s, cx| {
                s.palette = s.palette.with_text_size(TextSize::STOPS[stop]);
                cx.notify();
                s.palette
            });
            crowbar_ui::sync_component_theme(palette, cx);
            w.refresh();
        });
        cx.run_until_parked();
        let rem = cx.update(|w, _| w.rem_size());
        assert_eq!(rem, px(TextSize::STOPS[stop].scale(16.)));
        insets.push(cx.debug_bounds("Comparison viewport").unwrap().left());
    }
    assert!(insets.iter().all(|inset| *inset == insets[0]), "{insets:?}");
}

#[gpui::test]
fn paired_scene_headings_follow_the_inside_of_the_rounded_frames(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (_studio, cx) = window(cx, store, None);
    keys(cx, "ctrl-n ctrl-shift-c");
    let tree = assert_window_tree(cx);
    cx.update(|w, _| {
        let scale = w.scale_factor();
        let quads = w.painted_quads();
        for side in ['A', 'B'] {
            let group = tree
                .find(Role::Group, &format!("{side} · Files"))
                .unwrap()
                .bounds
                .unwrap();
            let header = quads
                .iter()
                .find(|q| {
                    let bounds = q.bounds;
                    q.content_mask.bounds.contains(&bounds.origin)
                        && (bounds.top().0 - group.y0 as f32 - scale).abs() < 1.
                        && (bounds.left().0 - group.x0 as f32 - scale).abs() < 1.
                        && (bounds.size.width.0 - group.width() as f32 + 2. * scale).abs() < 1.
                })
                .expect("inset scene heading");
            let corners = header.corner_radii;
            assert_eq!(corners.top_left, px(crowbar_ui::RADIUS_CARD - 1.).scale(scale));
            assert_eq!(corners.top_right, corners.top_left);
            assert_eq!(corners.bottom_left, px(0.).scale(scale));
            assert_eq!(corners.bottom_right, corners.bottom_left);
        }
    });
}
