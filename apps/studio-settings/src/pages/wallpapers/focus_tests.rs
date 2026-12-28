// SPDX-License-Identifier: MIT

use super::{Filter, Made, WallpapersPage, header::Dimmer};
use crate::{
    Settings,
    pages::{
        PageId,
        appearance::{load, state::Choice},
    },
    tree_tests::{add_harbor, tests::fake_backends},
};
use crowbar_actions::appearance::WallpaperTarget;
use crowbar_theme::wallpaper::Source;
use crowbar_ui::{TextInput, TreeControl, audit_tree, capture_window_tree};
use gpui::{Context, Entity, FocusHandle, Role, TestAppContext, VisualTestContext, px, size};

type Size = (f32, f32);

enum Change {
    Page(fn(&mut WallpapersPage, bool, &mut Context<Settings>)),
    Window(Size),
}

const CHANGES: [(&str, Change); 16] = [
    (
        "the search finds nothing",
        Change::Page(|page, on, cx| {
            let words = if on { "zzz" } else { "" };
            page.gallery.search.update(cx, |search, cx| search.set_text(words, cx));
        }),
    ),
    (
        "the search has words",
        Change::Page(|page, on, cx| {
            let words = if on { "harbor" } else { "" };
            page.gallery.search.update(cx, |search, cx| search.set_text(words, cx));
        }),
    ),
    (
        "the list is empty",
        Change::Page(|page, on, _| {
            let mut read = load(&page.appearance.paths, true);
            if on {
                read.wallpapers = Some(Vec::new());
                page.library.query = "nothing".into();
            }
            page.appearance.state.observe(read);
            page.read_library();
        }),
    ),
    (
        "another filter",
        Change::Page(|page, on, cx| page.show_filter(if on { Filter::Generated } else { Filter::All }, cx)),
    ),
    (
        "a reference is chosen",
        Change::Page(|page, on, _| page.create.pretend_reference(on)),
    ),
    (
        "no Model makes pictures",
        Change::Page(|page, on, _| page.create.pretend_offered(!on)),
    ),
    (
        "a picture is being made",
        Change::Page(|page, on, _| page.create.pretend_running(on)),
    ),
    (
        "a step of Dim waits",
        Change::Page(|page, on, cx| {
            if on {
                page.hold_dim(Dimmer::Wallpaper, 5, None, cx);
            } else {
                page.controls.dimming = None;
                page.appearance.state.undo();
            }
        }),
    ),
    (
        "a removal is asked about",
        Change::Page(|page, on, _| page.removal = on.then(|| Source::Added("Sea.png".into()))),
    ),
    (
        "a new picture waits",
        Change::Page(|page, on, _| {
            page.made = on.then(|| Made {
                source: Source::Generated("dunes.png".into()),
                waits: true,
            });
        }),
    ),
    (
        "an error is shown while a new picture waits",
        Change::Page(|page, on, _| {
            page.made = Some(Made {
                source: Source::Generated("dunes.png".into()),
                waits: true,
            });
            page.appearance.state.error = on.then(|| "Something failed.".into());
        }),
    ),
    (
        "the adjustments are open",
        Change::Page(|page, on, _| page.controls.open = on),
    ),
    (
        "the Lock Screen tab is open",
        Change::Page(|page, on, cx| {
            let tab = if on {
                WallpaperTarget::Lock
            } else {
                WallpaperTarget::Desktop
            };
            page.show_tab(tab, cx);
        }),
    ),
    (
        "the lock screen follows the desktop",
        Change::Page(WallpapersPage::follow_desktop),
    ),
    ("a small window", Change::Window((620., 700.))),
    ("a very wide window", Change::Window((2600., 1400.))),
];

struct Page<'a> {
    view: Entity<Settings>,
    size: Size,
    cx: &'a mut VisualTestContext,
}

impl Page<'_> {
    fn make(&mut self, change: &Change, on: bool) {
        match change {
            Change::Page(change) => self.view.update(self.cx, |this, cx| {
                change(&mut this.pages.wallpapers, on, cx);
                cx.notify();
            }),
            Change::Window(other) => {
                let (width, height) = if on { *other } else { self.size };
                self.cx.simulate_resize(size(px(width), px(height)));
            }
        }
        self.cx.run_until_parked();
    }

    fn flash(&mut self, change: fn(&mut WallpapersPage, bool, &mut Context<Settings>)) {
        self.cx.update(|window, cx| {
            for on in [true, false] {
                self.view.update(cx, |this, cx| {
                    change(&mut this.pages.wallpapers, on, cx);
                    cx.notify();
                });
                window.refresh();
                window.draw(cx).clear(cx);
            }
        });
        self.cx.run_until_parked();
    }

    fn holder(&mut self) -> Option<TreeControl> {
        let tree = capture_window_tree(self.cx).unwrap();
        let report = audit_tree(Some(&tree)).unwrap();
        report.controls.into_iter().find(|control| control.id == tree.focus)
    }

    fn focused(&mut self) -> Option<FocusHandle> {
        self.cx.update(|window, cx| window.focused(cx))
    }

    fn controls(&mut self) -> Vec<(FocusHandle, String)> {
        let mut passed: Vec<(FocusHandle, String)> = Vec::new();
        for _ in 0..80 {
            self.cx.simulate_keystrokes("tab");
            let focus = self.focused().unwrap();
            if passed.iter().any(|(known, _)| *known == focus) {
                let around = |name: &str| {
                    ["Minimize", "Maximize", "Restore", "Close"].contains(&name)
                        || PageId::ALL.iter().any(|page| page.label() == name)
                };
                passed.retain(|(_, name)| !around(name));
                return passed;
            }
            let name = self.holder().unwrap().name;
            passed.push((focus, name));
        }
        panic!("Tab never returns to where it started");
    }

    fn hold(&mut self, focus: &FocusHandle) -> bool {
        self.cx.update(|window, cx| window.focus(focus, cx));
        self.cx.run_until_parked();
        self.focused().as_ref() == Some(focus)
    }

    fn check(&mut self, case: &str) {
        let control = self
            .holder()
            .unwrap_or_else(|| panic!("nothing has the keyboard: {case}"));
        let (width, height, scale) = self.cx.update(|window, _| {
            let size = window.viewport_size();
            let scale = f64::from(window.scale_factor());
            (
                f64::from(f32::from(size.width)) * scale,
                f64::from(f32::from(size.height)) * scale,
                scale,
            )
        });
        let bounds = control
            .bounds
            .unwrap_or_else(|| panic!("{} has no place: {case}", control.name));
        let whole =
            bounds.x0 >= -scale && bounds.y0 >= -scale && bounds.x1 <= width + scale && bounds.y1 <= height + scale;
        assert!(
            !control.hidden && whole,
            "{} is out of view at {bounds:?}: {case}",
            control.name
        );
        let before = self.focused();
        self.cx.simulate_keystrokes("tab");
        assert_ne!(self.focused(), before, "Tab stays on {}: {case}", control.name);
    }
}

fn walk(size: Size, tab: WallpaperTarget, filter: Filter, offered: bool, cx: &mut TestAppContext) {
    let (_dir, mut page) = open(size, cx);
    let mut walked = 0;
    for (what, change) in &CHANGES {
        for on in [true, false] {
            let settle = |page: &mut Page<'_>| {
                page.view.update(page.cx, |this, cx| {
                    let page = &mut this.pages.wallpapers;
                    page.show_tab(tab, cx);
                    page.gallery.search.update(cx, TextInput::clear);
                    page.show_filter(filter, cx);
                    page.made = None;
                    page.appearance.state.error = None;
                    page.library.query.clear();
                    page.read_library();
                    page.create.pretend_offered(offered);
                });
                page.make(change, !on);
            };
            settle(&mut page);
            let mut controls = page.controls();
            let mut index = 0;
            while let Some((focus, name)) = controls.get(index).cloned() {
                settle(&mut page);
                if !page.hold(&focus) {
                    controls = page.controls();
                    let renewed = controls.get(index).cloned();
                    if !renewed.is_some_and(|(focus, _)| page.hold(&focus)) {
                        index += 1;
                        continue;
                    }
                }
                index += 1;
                page.make(change, on);
                page.check(&format!("{name} at {size:?}, {filter:?}, {what} {on}"));
                walked += 1;
            }
            page.make(change, false);
            page.make(&Change::Window(size), true);
        }
    }
    assert!(walked > 200, "{walked}");
}

fn open(size: Size, cx: &mut TestAppContext) -> (tempfile::TempDir, Page<'_>) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    add_harbor(&paths);
    let own = paths.pictures_dir().to_owned();
    std::fs::create_dir_all(own.join("Generated")).unwrap();
    for (name, color) in [("Sea.png", 90), ("Dune.png", 150), ("Generated/pines.png", 30)] {
        image::RgbImage::from_pixel(32, 18, image::Rgb([color; 3]))
            .save(own.join(name))
            .unwrap();
    }
    cx.executor().allow_parking();
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Wallpapers, w, cx));
    (dir, Page { view, size, cx })
}

#[gpui::test]
fn the_keyboard_has_a_place_after_a_control_came_and_went_at_once(cx: &mut TestAppContext) {
    let (_dir, mut page) = open((1200., 900.), cx);
    for offered in [false, true] {
        page.view
            .update(page.cx, |this, _| this.pages.wallpapers.create.pretend_offered(offered));
        for (what, change) in &CHANGES {
            let Change::Page(change) = change else { continue };
            let mut controls = page.controls();
            for index in 0..controls.len() {
                if !controls.get(index).is_some_and(|(focus, _)| page.hold(focus)) {
                    controls = page.controls();
                }
                let Some((focus, name)) = controls.get(index).cloned() else {
                    break;
                };
                page.hold(&focus);
                page.flash(*change);
                page.check(&format!("{name}, {what} for one frame"));
                page.view
                    .update(page.cx, |this, _| this.pages.wallpapers.create.pretend_offered(offered));
            }
        }
    }
}

#[gpui::test]
fn the_keyboard_always_has_a_place_on_an_ordinary_page(cx: &mut TestAppContext) {
    walk((1200., 900.), WallpaperTarget::Desktop, Filter::All, true, cx);
}

#[gpui::test]
fn the_keyboard_always_has_a_place_on_a_small_page(cx: &mut TestAppContext) {
    walk((620., 700.), WallpaperTarget::Desktop, Filter::All, true, cx);
}

#[gpui::test]
fn the_keyboard_always_has_a_place_on_the_lock_screen_tab(cx: &mut TestAppContext) {
    walk((1200., 900.), WallpaperTarget::Lock, Filter::All, true, cx);
}

#[gpui::test]
fn the_keyboard_always_has_a_place_on_a_small_lock_screen_tab(cx: &mut TestAppContext) {
    walk((620., 700.), WallpaperTarget::Lock, Filter::All, true, cx);
}

#[gpui::test]
fn the_keyboard_always_has_a_place_on_a_page_without_a_model(cx: &mut TestAppContext) {
    walk((1200., 900.), WallpaperTarget::Desktop, Filter::Added, false, cx);
}

#[gpui::test]
fn the_keyboard_goes_to_the_control_beside_the_one_that_went(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.executor().allow_parking();
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Wallpapers, w, cx));
    let mut page = Page {
        view,
        size: (1200., 900.),
        cx,
    };
    page.make(&Change::Window((1200., 900.)), true);
    page.make(&Change::Page(|page, _, _| page.create.pretend_offered(true)), true);
    for (what, from, key, role, to) in [
        (
            "a reference is chosen",
            "Remove reference",
            "enter",
            Role::Button,
            "Add a reference picture",
        ),
        (
            "the search finds nothing",
            "Clear search",
            "enter",
            Role::TextInput,
            "Search wallpapers",
        ),
        (
            "a step of Dim waits",
            "Undo the last change",
            "enter",
            Role::Slider,
            "Dim",
        ),
        (
            "a new picture waits",
            "Show it",
            "enter",
            Role::RadioButton,
            "Generated wallpapers",
        ),
        (
            "a removal is asked about",
            "Cancel",
            "enter",
            Role::RadioButton,
            "Wallpaper: Signal Feather",
        ),
    ] {
        let change = &CHANGES.iter().find(|(name, _)| *name == what).unwrap().1;
        page.make(change, true);
        if what == "the search finds nothing" {
            page.make(&CHANGES[3].1, true);
        }
        let controls = page.controls();
        let (focus, _) = controls
            .iter()
            .find(|(_, name)| name == from)
            .unwrap_or_else(|| panic!("{from}"));
        assert!(page.hold(focus));
        page.cx.simulate_keystrokes(key);
        page.cx.run_until_parked();
        let near = page.holder().unwrap_or_else(|| panic!("nothing after {from}"));
        assert_eq!((near.role, near.name.as_str()), (role, to), "after {from}");
        page.check(from);
        page.make(&CHANGES[3].1, false);
    }
}

#[gpui::test]
fn a_picture_on_its_way_to_the_trash_is_not_asked_about_again(cx: &mut TestAppContext) {
    let (_dir, mut page) = open((1200., 900.), cx);
    page.cx.run_until_parked();
    let dune = Source::Added("Dune.png".into());
    let ask = |page: &mut Page<'_>, first_time: bool| {
        page.view.update_in(page.cx, |this, window, cx| {
            let page = &mut this.pages.wallpapers;
            if first_time {
                page.show_filter(Filter::Added, cx);
            }
            if let Some(index) = page.position(&Choice::Picture(dune.clone())) {
                page.ask_to_remove(index, window, cx);
                assert_eq!(page.removal.is_some(), first_time);
                page.answer(true, window, cx);
            }
        });
    };
    ask(&mut page, true);
    ask(&mut page, false);
    while page.cx.executor().tick() {
        ask(&mut page, false);
    }
    page.view.read_with(page.cx, |this, _| {
        let page = &this.pages.wallpapers;
        assert_eq!(page.appearance.state.error, None);
        assert_eq!(page.status, "Moved Dune to the Trash.");
        assert!(page.position(&Choice::Picture(dune.clone())).is_none());
        assert_eq!(page.library.results().len(), 1);
    });
}

#[gpui::test]
fn an_added_picture_is_waited_for_only_until_the_folder_was_read_without_it(cx: &mut TestAppContext) {
    let (_dir, mut page) = open((1200., 900.), cx);
    page.cx.run_until_parked();
    let read = |page: &mut Page<'_>, asked_again: bool| {
        page.view.update(page.cx, |this, cx| {
            let page = &mut this.pages.wallpapers;
            page.appearance.state.observe(load(&page.appearance.paths, true));
            if asked_again {
                page.read_library();
            } else {
                page.library_read(cx);
            }
            cx.notify();
        });
        page.cx.run_until_parked();
    };
    let write = |page: &mut Page<'_>, name: &str, shade: u8| {
        let own = page.view.read_with(page.cx, |this, _| {
            this.pages.wallpapers.appearance.paths.pictures_dir().join(name)
        });
        image::RgbImage::from_pixel(32, 18, image::Rgb([shade; 3]))
            .save(own)
            .unwrap();
    };
    for (name, shade, asked_again) in [("Late.png", 60, true), ("Gone.png", 70, false)] {
        page.view.update(page.cx, |this, cx| {
            this.pages
                .wallpapers
                .bring_up(Filter::Added, Some(Choice::Picture(Source::Added(name.into()))), cx);
        });
        let search = page.view.read_with(page.cx, |this, cx| {
            gpui::Focusable::focus_handle(this.pages.wallpapers.gallery.search.read(cx), cx)
        });
        assert!(page.hold(&search));
        read(&mut page, asked_again);
        write(&mut page, name, shade);
        read(&mut page, false);
        let holder = page.holder().unwrap().name;
        let expected = if asked_again {
            "Wallpaper: Late"
        } else {
            "Search wallpapers"
        };
        assert_eq!(holder, expected);
    }
}
