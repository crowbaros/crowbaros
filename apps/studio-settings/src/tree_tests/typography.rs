// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::{choose, reach};
use super::tests::{click_control, fake_backends, keypress, notify, palette, set};
use crate::{
    Settings,
    pages::appearance::{Given, Library, ROWS_DRAWN},
};
use crowbar_actions::{
    ActionError,
    appearance::{self, PreferenceEdits},
    packs::{AddedFonts, FontFamily, FontRefusal, FontSource, IconPack, Kind, PACKS, Pack, Progress, RemovedFont},
};
use crowbar_theme::{
    icons::PackName,
    typography::{FontEdits, FontName, TextSize},
};
use crowbar_ui::{FontFiles, NoFont, assert_window_tree};
use gpui::{ExternalPaths, FileDropEvent, Role, TestAppContext, Toggled, VisualTestContext, point, px};
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) fn text_app() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    app
}

pub(super) fn assert_text_size(cx: &mut VisualTestContext, size: TextSize) {
    let tree = assert_window_tree(cx);
    for stop in TextSize::STOPS {
        let option = tree.find(Role::RadioButton, &format!("Text size: {stop}")).unwrap();
        assert_eq!(
            option.toggled == Some(Toggled::True),
            stop == size,
            "{stop} with {size}"
        );
    }
}

pub(super) fn step_to(cx: &mut VisualTestContext, size: TextSize) {
    choose(cx, "Text size", &size.to_string());
    assert_text_size(cx, size);
}

pub(super) fn choose_font(cx: &mut VisualTestContext, field: &str, name: &str) {
    reach(cx, &format!("{field}: "));
    keypress(cx, "enter");
    cx.simulate_input(name);
    cx.run_until_parked();
    assert_eq!(options(cx)[0], name);
    keypress(cx, "enter");
    keypress(cx, "escape");
    focused(cx, Role::Button, &format!("{field}: {name}"));
}

pub(super) fn font(name: &str) -> FontName {
    FontName::new(name).unwrap()
}

fn family(name: &str, source: FontSource) -> FontFamily {
    FontFamily {
        name: font(name),
        symbols: name.contains("Nerd"),
        source,
    }
}

#[derive(Default)]
pub(super) struct Shop {
    pub(super) installed: Mutex<Vec<&'static str>>,
    pub(super) added: Mutex<Vec<FontName>>,
    pub(super) many: usize,
    pub(super) offline: bool,
    pub(super) refused: Option<(&'static str, FontRefusal)>,
    pub(super) held: Option<Gate>,
    pub(super) unpacks: Option<Gate>,
}

#[derive(Default)]
pub(super) struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
    pub(super) waiting: AtomicUsize,
}

impl Gate {
    fn wait(&self) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let open = self.open.lock().unwrap();
        drop(self.opened.wait_while(open, |open| !*open).unwrap());
    }

    pub(super) fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

pub(super) fn until(cx: &mut VisualTestContext, what: &str, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < limit, "still waiting: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl Shop {
    pub(super) fn open(self, cx: &mut TestAppContext) -> Arc<Self> {
        let shop = Arc::new(self);
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(Given(shop.clone()));
            cx.set_global(FontFiles::new(|_| Err(NoFont::Missing)));
            crowbar_ui::bind_text_input_keys(cx);
        });
        shop
    }
}

impl Library for Shop {
    fn fonts(&self) -> Result<[Vec<FontFamily>; 2], ActionError> {
        let mut lists = [
            vec![
                family("Manrope", FontSource::Bundled),
                family("Source Sans 3", FontSource::System),
            ],
            vec![
                family("IBM Plex Mono", FontSource::Bundled),
                family("JetBrains Mono", FontSource::System),
            ],
        ];
        lists[0].extend((0..self.many).map(|at| family(&format!("Family {at:03}"), FontSource::System)));
        lists[0].extend(self.added.lock().unwrap().iter().map(|name| FontFamily {
            name: *name,
            symbols: false,
            source: FontSource::Added,
        }));
        for id in self.installed.lock().unwrap().iter() {
            let pack = PACKS.iter().find(|pack| pack.id == *id).unwrap();
            if pack.is_font() {
                let list = usize::from(pack.kind == Kind::MonospaceFont);
                lists[list].push(family(pack.family, FontSource::Pack(pack.id.into())));
            }
        }
        Ok(lists)
    }

    fn has(&self, pack: &Pack) -> bool {
        self.installed.lock().unwrap().contains(&pack.id)
    }

    fn icon_packs(&self) -> Vec<IconPack> {
        let installed = self.installed.lock().unwrap();
        let packs = PACKS
            .iter()
            .filter(|pack| !pack.is_font() && installed.contains(&pack.id));
        packs
            .map(|pack| IconPack {
                id: format!("crowbaros-{}", pack.id),
                name: pack.name.into(),
                pack: Some(pack.id.into()),
            })
            .collect()
    }

    fn icon(&self, _: Option<PackName>, _: &str) -> Option<Vec<u8>> {
        let edge = crowbar_protocol::launcher::ICON_EDGE as usize;
        Some([200, 40, 40, 255].repeat(edge * edge))
    }

    fn install(&self, pack: &'static Pack, progress: &Progress<'_>) -> Result<(), ActionError> {
        if self.offline {
            return Err(ActionError::unavailable(
                "Could not download it. Check the connection and try again.",
            ));
        }
        (progress.downloaded)(pack.bytes() / 2);
        if let Some(gate) = &self.held {
            gate.wait();
        }
        (progress.downloaded)(pack.bytes());
        if let Some(gate) = &self.unpacks {
            gate.wait();
        }
        if (progress.cancelled)() {
            return Err(ActionError::unavailable("The install was stopped."));
        }
        self.installed.lock().unwrap().push(pack.id);
        Ok(())
    }

    fn remove(&self, pack: &'static Pack) -> Result<bool, ActionError> {
        self.installed.lock().unwrap().retain(|id| *id != pack.id);
        Ok(true)
    }

    fn add_fonts(&self, files: &[PathBuf]) -> Result<AddedFonts, ActionError> {
        let mut added = AddedFonts::default();
        for file in files {
            if file.extension().is_some_and(|kind| kind == "ttf") {
                let name = font(file.file_stem().unwrap().to_str().unwrap());
                self.added.lock().unwrap().push(name);
                added.names.push(name);
                added.changed = true;
            } else {
                let left_out = if file.starts_with("/fonts/gone") {
                    &mut added.unread
                } else {
                    &mut added.refused
                };
                left_out.push(file.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        if added.names.is_empty() {
            return Err(ActionError::invalid_input("notes.txt is not a font."));
        }
        Ok(added)
    }

    fn remove_added(&self, name: FontName) -> Result<Option<RemovedFont>, ActionError> {
        self.added.lock().unwrap().retain(|added| *added != name);
        Ok(Some(RemovedFont {
            names: vec![name],
            kept: Vec::new(),
            trashed: true,
        }))
    }

    fn refusal(&self, name: FontName) -> Option<FontRefusal> {
        self.refused
            .filter(|(refused, _)| name.as_str() == *refused)
            .map(|(_, why)| why)
    }
}

fn options(cx: &mut VisualTestContext) -> Vec<String> {
    let tree = assert_window_tree(cx);
    let options = tree
        .controls
        .iter()
        .filter(|item| item.role == Role::ListBoxOption && !item.hidden);
    options.map(|item| item.name.clone()).collect()
}

pub(super) fn chosen(cx: &mut VisualTestContext, field: &str) -> String {
    let tree = assert_window_tree(cx);
    let start = format!("{field}: ");
    let mut names = tree.controls.iter().filter_map(|item| item.name.strip_prefix(&start));
    names.next().unwrap().to_owned()
}

pub(super) fn says(cx: &mut VisualTestContext, text: &str) -> bool {
    assert_window_tree(cx)
        .controls
        .iter()
        .any(|item| item.role == Role::Status && item.name.contains(text))
}

#[gpui::test]
fn a_font_is_searched_and_chosen_from_the_keyboard_while_the_list_stays_open(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    let across = |cx: &mut VisualTestContext| {
        let bounds = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.bounds());
        (bounds.left(), bounds.size.width)
    };
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let page = across(cx);
    focused(cx, Role::Button, "Interface font: Manrope");
    keypress(cx, "enter");
    let offered = ["Inter", "Geist", "IBM Plex Sans"];
    let mut all = vec!["Manrope", "Source Sans 3"];
    all.extend(offered);
    assert_eq!(options(cx), all);
    keypress(cx, "down");
    focused(cx, Role::ListBoxOption, "Source Sans 3");
    keypress(cx, "enter");
    assert_eq!(chosen(cx, "Interface font"), "Source Sans 3");
    assert_eq!(options(cx), all);
    assert_eq!(across(cx), page, "the page keeps its place when a font is tried");
    cx.simulate_input("ma");
    cx.run_until_parked();
    assert_eq!(options(cx), ["Manrope"]);
    keypress(cx, "enter");
    assert_eq!(chosen(cx, "Interface font"), "Manrope");
    cx.simulate_input("source");
    cx.run_until_parked();
    assert_eq!(
        options(cx),
        ["Source Sans 3"],
        "a name typed after a choice starts a new search"
    );
    cx.simulate_input("zzz");
    cx.run_until_parked();
    assert!(options(cx).is_empty() && says(cx, "No interface font has this name."));
    keypress(cx, "escape");
    focused(cx, Role::Button, "Interface font: Manrope");
    assert!(options(cx).is_empty());

    click_control(cx, Role::Button, "Interface font: Manrope");
    click_control(cx, Role::Button, "Monospace font: IBM Plex Mono");
    let mono: Vec<_> = PACKS
        .iter()
        .filter(|pack| pack.kind == Kind::MonospaceFont)
        .map(|pack| pack.name)
        .collect();
    assert_eq!(options(cx)[..2], ["IBM Plex Mono", "JetBrains Mono"]);
    assert_eq!(options(cx)[2..], mono);
    click_control(cx, Role::ListBoxOption, "JetBrains Mono");
    keypress(cx, "escape");
    let saved = appearance::get(&paths).unwrap().typography;
    assert_eq!(
        (saved.interface, saved.monospace),
        (font("Manrope"), font("JetBrains Mono"))
    );
}

#[gpui::test]
fn a_font_is_installed_chosen_and_removed_in_the_list_and_nothing_starts_by_itself(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let shop = Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    click_control(cx, Role::ListBoxOption, "Geist");
    assert!(
        shop.installed.lock().unwrap().is_empty(),
        "a click on the row is not Install"
    );
    click_control(cx, Role::Button, "Install Geist");
    until(cx, "Geist", |cx| says(cx, "Geist is installed."));
    assert_eq!(*shop.installed.lock().unwrap(), ["geist"]);
    assert_eq!(options(cx)[..3], ["Manrope", "Source Sans 3", "Geist"]);
    assert_eq!(chosen(cx, "Interface font"), "Manrope");
    cx.simulate_input("geist");
    cx.run_until_parked();
    keypress(cx, "enter");
    assert_eq!(chosen(cx, "Interface font"), "Geist");
    keypress(cx, "down");
    keypress(cx, "delete");
    assert!(shop.installed.lock().unwrap().is_empty());
    assert!(says(cx, "Geist is removed."));
    assert!(assert_window_tree(cx).find(Role::Button, "Install Geist").is_some());
    assert_eq!(chosen(cx, "Interface font"), "Geist", "the choice is kept");
    assert!(says(cx, "Geist is not installed. Manrope is shown until it is."));
    assert_eq!(palette(cx, &view).interface.family, "Manrope");
}

#[gpui::test]
fn every_catalog_font_is_found_by_the_name_people_know_and_by_its_family(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    for (field, kind, searches) in [
        (
            "Interface font: Manrope",
            Kind::InterfaceFont,
            vec![("inter", "Inter"), ("geist", "Geist"), ("plex sans", "IBM Plex Sans")],
        ),
        (
            "Monospace font: IBM Plex Mono",
            Kind::MonospaceFont,
            vec![
                ("cascadia", "Cascadia Mono Nerd Font"),
                ("Cascadia Mono", "Cascadia Mono Nerd Font"),
                ("caskaydia", "Cascadia Mono Nerd Font"),
                ("fira code", "Fira Code Nerd Font"),
                ("firacode", "Fira Code Nerd Font"),
                ("maple mono", "Maple Mono Nerd Font"),
                ("iosevka", "Iosevka Nerd Font"),
                ("jetbrains mono nerd", "JetBrains Mono Nerd Font"),
            ],
        ),
    ] {
        reach(cx, field);
        for (search, expected) in &searches {
            keypress(cx, "enter");
            cx.simulate_input(search);
            cx.run_until_parked();
            assert_eq!(options(cx), [*expected], "{search}");
            keypress(cx, "escape");
        }
        let known = PACKS.iter().filter(|pack| pack.kind == kind);
        for pack in known {
            assert!(searches.iter().any(|(_, name)| *name == pack.name), "{}", pack.name);
        }
    }
}

#[gpui::test]
fn tab_goes_through_an_open_list_and_on_to_the_next_choice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop {
        many: 60,
        ..Default::default()
    }
    .open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    focused(cx, Role::TextInput, "Search interface fonts");
    for name in ["3 more to install", "Add font files…", "Monospace font: IBM Plex Mono"] {
        keypress(cx, "tab");
        focused(cx, Role::Button, name);
    }
}

#[gpui::test]
fn installs_under_way_hold_up_neither_a_choice_nor_each_other(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let shop = Shop {
        held: Some(Gate::default()),
        ..Default::default()
    }
    .open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    let offered = ["Inter", "Geist", "IBM Plex Sans"];
    for name in offered {
        click_control(cx, Role::Button, &format!("Install {name}"));
    }
    let gate = shop.held.as_ref().unwrap();
    until(cx, "three downloads", |_| gate.waiting.load(Ordering::Acquire) == 3);
    choose(cx, "Text size", "18 px");
    assert_eq!(appearance::get(&paths).unwrap().text_size.px(), 18);
    assert!(shop.installed.lock().unwrap().is_empty());
    gate.open();
    until(cx, "the installs", |_| shop.installed.lock().unwrap().len() == 3);
    until(cx, "the notice", |cx| says(cx, "is installed."));
}

#[gpui::test]
fn a_failed_install_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop {
        offline: true,
        ..Default::default()
    }
    .open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "enter");
    cx.simulate_input("inter");
    cx.run_until_parked();
    keypress(cx, "enter");
    until(cx, "a reason", |cx| says(cx, "Check the connection and try again."));
    assert!(assert_window_tree(cx).find(Role::Button, "Install Inter").is_some());
}

#[gpui::test]
fn font_files_dropped_on_the_page_join_the_list_and_others_are_named(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let shop = Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let drop = |cx: &mut VisualTestContext, files: &[&str]| {
        let position = point(px(900.), px(300.));
        let files = files.iter().map(|file| PathBuf::from("/fonts").join(file)).collect();
        cx.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(files),
        });
        cx.simulate_event(FileDropEvent::Submit { position });
        cx.run_until_parked();
    };
    drop(cx, &["Mine.ttf", "notes.txt"]);
    assert!(says(cx, "Mine is added. notes.txt is not a font."));
    drop(cx, &["Mine.ttf", "notes.txt", "gone/a.otf"]);
    assert!(says(
        cx,
        "Mine is added. notes.txt is not a font. a.otf could not be read."
    ));
    drop(cx, &["notes.txt"]);
    assert!(says(cx, "notes.txt is not a font."));
    keypress(cx, "enter");
    assert!(options(cx).contains(&"Mine".to_owned()));
    click_control(cx, Role::Button, "Remove Mine");
    assert!(shop.added.lock().unwrap().is_empty());
    assert!(says(cx, "Mine is in the Trash."));
}

#[gpui::test]
fn hundreds_of_fonts_draw_only_the_rows_in_view_and_the_last_is_a_key_away(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop {
        many: 600,
        ..Default::default()
    }
    .open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    ROWS_DRAWN.set(0);
    keypress(cx, "enter");
    assert!(options(cx).len() < 16);
    let drawn = ROWS_DRAWN.get();
    assert!((1..600).contains(&drawn), "{drawn} rows were made for a few frames");
    keypress(cx, "down");
    keypress(cx, "end");
    assert_eq!(options(cx).last().map(String::as_str), Some("IBM Plex Sans"));
    keypress(cx, "escape");
    keypress(cx, "enter");
    assert!(!options(cx).contains(&"Inter".to_owned()));
    click_control(cx, Role::Button, "3 more to install");
    focused(cx, Role::ListBoxOption, "Inter");
    assert_eq!(
        options(cx)[options(cx).len() - 3..],
        ["Inter", "Geist", "IBM Plex Sans"]
    );
    cx.simulate_input("family 599");
    cx.run_until_parked();
    assert_eq!(options(cx), ["Family 599"]);
}

#[gpui::test]
fn a_font_the_rest_of_the_desktop_cannot_show_is_said_so_beside_the_choice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop {
        refused: Some(("Manrope Wide", FontRefusal::TooLarge)),
        ..Default::default()
    }
    .open(cx);
    cx.update(|cx| {
        cx.set_global(FontFiles::new(|_| Err(NoFont::NotNow)));
        crate::bind_settings_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    let choose = |cx: &mut VisualTestContext, name: &str| {
        let fonts = FontEdits {
            interface: Some(font(name)),
            monospace: None,
        };
        set(
            &paths,
            PreferenceEdits {
                typography: fonts,
                ..Default::default()
            },
        );
        notify(cx, &view);
    };
    choose(cx, "Manrope Wide");
    let words = "The bar, the dock and the Agent show Manrope. The files of Manrope Wide are too large for them.";
    assert!(says(cx, words));
    choose(cx, "Manrope");
    assert!(!says(cx, "are too large"));
}

#[gpui::test]
fn a_font_chosen_elsewhere_shows_beside_the_one_chosen_here(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    choose_font(cx, "Interface font", "Source Sans 3");
    set(
        &paths,
        PreferenceEdits {
            typography: FontEdits {
                interface: None,
                monospace: Some(font("JetBrains Mono")),
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    let tree = assert_window_tree(cx);
    for name in ["Interface font: Source Sans 3", "Monospace font: JetBrains Mono"] {
        assert!(tree.find(Role::Button, name).is_some(), "{name}");
    }
    let saved = appearance::get(&paths).unwrap().typography;
    assert_eq!(
        (saved.interface, saved.monospace),
        (font("Source Sans 3"), font("JetBrains Mono"))
    );
}

#[test]
fn bundled_weights_cover_interface_and_technical_labels_within_the_line_box() {
    use crowbar_ui::{FONT_MONO, FONT_UI, Typeface};
    use gpui::FontWeight;
    let app = text_app();
    app.run_until_parked();
    app.update(|cx| {
        let system = cx.text_system();
        let mut faces = std::collections::HashSet::new();
        for (family, base) in [(FONT_UI, 13.), (FONT_MONO, 11.)] {
            for weight in [FontWeight::NORMAL, FontWeight::SEMIBOLD, FontWeight::BOLD] {
                for text_size in TextSize::STOPS {
                    let face = Typeface {
                        family,
                        text_size,
                        leading: text_size,
                    };
                    let id = system.resolve_font(&gpui::Font { weight, ..face.font() });
                    faces.insert(id);
                    assert_eq!(system.get_font_for_id(id).unwrap().family.as_ref(), family);
                    let em = face.px(base);
                    let height = system.ascent(id, em) - system.descent(id, em);
                    assert!(height >= em && height <= em * 1.4, "{face:?} {height:?}");
                    let digit = system.advance(id, em, '0').unwrap().width;
                    for ch in (' '..='~').chain("Café · façade … —".chars()) {
                        let glyph = system
                            .advance(id, em, ch)
                            .unwrap_or_else(|_| panic!("{face:?} lacks {ch:?}"));
                        assert!(glyph.width > px(0.));
                        if family == FONT_MONO {
                            assert_eq!(glyph.width, digit, "{face:?} {ch}");
                        }
                    }
                }
            }
        }
        assert_eq!(faces.len(), 6);
    });
}
