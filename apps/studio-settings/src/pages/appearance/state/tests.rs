// SPDX-License-Identifier: MIT

mod promises;
mod sequences;

use super::*;
use crate::{
    pages::appearance::{load, save},
    tree_tests::{add_harbor, tests::window_paths},
};
use crowbar_actions::ErrorKind;
use crowbar_actions::appearance::{
    self, AppearancePaths, PersonalPicture, PreferenceEdits, WallpaperAddArgs, WallpaperChange, WallpaperTarget,
};
use crowbar_theme::{
    accessibility::ContrastMode,
    cursor,
    icons::{AppIcons, FolderColor, IconStyle, PackName, Treatment},
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout},
    style::{Border, Corners, Density, Size, Style, StyleSettings},
    typography::{FontName, TextSize, Typography},
    wallpaper::{Dim, SetupEdits},
};
use std::fs;

struct Account {
    dir: tempfile::TempDir,
    paths: AppearancePaths,
}

impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir_in("/dev/shm")
            .or_else(|_| tempfile::tempdir())
            .unwrap();
        let paths = window_paths(&dir, "xdg/crowbaros");
        Self { dir, paths }
    }

    fn open(&self) -> AppearanceState {
        let mut state = AppearanceState::new();
        self.read(&mut state);
        state
    }

    fn read(&self, state: &mut AppearanceState) {
        state.observe(load(&self.paths, state.wallpapers().is_none()));
    }

    fn apply(&self, change: AppearanceChange) -> u64 {
        let saved = appearance::apply(&self.paths, &change).unwrap();
        saved.revision.choice().revision()
    }

    fn apply_theme(&self, id: &str, background: &str) -> u64 {
        self.apply(AppearanceChange {
            theme: Some(id.into()),
            wallpaper: Some(WallpaperChange::Background(background.into())),
            ..Default::default()
        })
    }

    fn set(&self, preferences: PreferenceEdits) -> u64 {
        self.apply(AppearanceChange {
            preferences,
            ..Default::default()
        })
    }

    fn write(&self, state: &mut AppearanceState, step: Step) {
        state.finish(save(&self.paths, &step));
    }

    fn settle(&self, state: &mut AppearanceState) -> usize {
        let mut writes = 0;
        while let Some(step) = state.next() {
            self.write(state, step);
            writes += 1;
        }
        writes
    }

    fn add(&self, picture: &str, shade: u8) -> Source {
        let generated = picture.starts_with("@generated");
        let path = self.dir.path().join(picture.rsplit_once('/').unwrap().1);
        draw(&path, shade);
        appearance::add_wallpaper(&self.paths, &WallpaperAddArgs { path, generated }).unwrap()
    }

    fn pin(&self) {
        let (shown, _) = appearance::load_for_edit(&self.paths).unwrap();
        appearance::set_personal_wallpaper(&self.paths, &shown, (1, 1), 1, 1, &[42; 4]).unwrap();
    }
}

fn draw(path: &std::path::Path, shade: u8) {
    image::RgbaImage::from_pixel(2, 1, image::Rgba([shade, 32, 68, 255]))
        .save(path)
        .unwrap();
}

fn keep(on: bool) -> SetupEdits {
    SetupEdits {
        keep: Some(on),
        ..SetupEdits::default()
    }
}

fn choose(state: &mut AppearanceState, id: &str) -> bool {
    assert!(state.entry(id).is_some(), "{id}");
    state.choose_theme(id)
}

fn choose_nth(state: &mut AppearanceState, index: usize) -> bool {
    let entry = state.entry_on_show().unwrap();
    let (theme, name) = (entry.theme().id.clone(), entry.theme().backgrounds[index].clone());
    state.choose_background(&theme, &name)
}

fn pick(state: &mut AppearanceState, source: &Source) -> bool {
    state.choose_wallpaper(&Choice::Picture(source.clone()))
}

fn motion(allowed: bool) -> PreferenceEdits {
    PreferenceEdits {
        reduced_motion: Some(!allowed),
        ..Default::default()
    }
}

fn shown(state: &AppearanceState) -> &str {
    &state.theme().unwrap().id
}

#[test]
fn an_edit_names_exactly_the_settings_that_differ() {
    let saved = AppearancePreferences::default();
    let wanted = AppearancePreferences {
        visuals: StyleSettings {
            style: Style::Soft,
            density: Density::Compact,
            corners: Corners::Square,
            frame_border: Border::Bold,
            bar_and_dock: Size::Large,
        },
        typography: Typography {
            interface: FontName::new("Inter").unwrap(),
            monospace: FontName::new("Space Mono").unwrap(),
        },
        text_size: TextSize::new(18).unwrap(),
        icons: IconStyle {
            treatment: Treatment::Duotone,
            folder: FolderColor::Gold,
            apps: AppIcons::Pack(PackName::new("Papirus").unwrap()),
        },
        cursor: cursor::Cursor {
            family: Treatment::Solid,
            size: cursor::Size::ALL[4],
        },
        reduced_motion: false,
        lock_layout: LockScreenLayout::Split,
        lock_card_timeout: CardTimeout::Never,
        lock_card_reveal: CardReveal::Keyboard,
        lock_clock_dim: ClockDim::new(25).unwrap(),
        lock_hide_clock: true,
    };
    let all = serde_json::to_value(PreferenceEdits::between(&saved, &wanted)).unwrap();
    let mut single = Vec::new();
    for (group, value) in all.as_object().unwrap() {
        match value.as_object() {
            Some(fields) => single.extend(
                fields
                    .iter()
                    .map(|(name, value)| serde_json::json!({ group: { name: value } })),
            ),
            None => single.push(serde_json::json!({ group: value })),
        }
    }
    assert_eq!(single.len(), 19);
    for from in [saved, wanted] {
        assert!(PreferenceEdits::between(&from, &from).is_empty());
    }
    for edit in single {
        let edit: PreferenceEdits = serde_json::from_value(edit).unwrap();
        let mut next = saved;
        edit.apply(&mut next);
        assert_ne!(next, saved);
        assert_eq!(PreferenceEdits::between(&saved, &next), edit);
        let mut back = next;
        PreferenceEdits::between(&next, &wanted).apply(&mut back);
        assert_eq!(back, wanted);
    }
}

#[test]
fn a_new_account_saves_even_the_theme_on_show_once_it_is_chosen() {
    let account = Account::new();
    let mut state = account.open();
    assert_eq!(shown(&state), "nullkeel-dark");
    assert_eq!(state.selected_background().as_deref(), Some("signal-feather.png"));
    assert!(!state.offers_undo() && state.next().is_none());
    assert!(!account.paths.theme_store().appearance_directory().exists());
    assert!(choose(&mut state, "nullkeel-dark"));
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(state.saved().revision(), 1);
    assert!(!state.offers_undo());
    assert!(!choose(&mut state, "nullkeel-dark"));
    assert_eq!(account.settle(&mut state), 0);
}

#[test]
fn a_choice_shows_before_it_is_written_and_writes_what_the_shared_action_writes() {
    let [ui, action] = [Account::new(), Account::new()];
    let mut state = ui.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(choose_nth(&mut state, 2));
    state.edit(|preferences| preferences.reduced_motion = false);
    assert_eq!(shown(&state), "nullkeel-light");
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
    assert!(!state.colors().is_dark && !state.preferences().reduced_motion);
    assert_eq!(state.saved().revision(), 0);
    assert_eq!(ui.settle(&mut state), 1);
    assert_eq!(state.saved().revision(), 1);
    assert!(state.apps_to_reopen().is_some() && state.error.is_none());
    action.apply(AppearanceChange {
        preferences: motion(true),
        theme: Some("nullkeel-light".into()),
        wallpaper: Some(WallpaperChange::Background("nightwatch.png".into())),
        ..Default::default()
    });
    let [mine, theirs] = [&ui, &action].map(|account| {
        let mut saved = appearance::get(&account.paths).unwrap();
        saved.background_revision = None;
        saved.wallpaper_revision = None;
        saved.lock_screen.wallpaper_revision = None;
        saved
    });
    assert_eq!(mine, theirs);
    for name in [
        "foot/theme.ini",
        "gtk-3.0/colors.css",
        "gtk-4.0/colors.css",
        "crowbaros/ghostty.conf",
    ] {
        let [mine, theirs] = [&ui, &action].map(|account| fs::read(account.paths.xdg_config_dir().join(name)).unwrap());
        assert_eq!(mine, theirs, "{name}");
    }
}

#[test]
fn apps_to_reopen_are_named_until_the_desktop_looks_as_it_did_when_they_started() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    assert_eq!(state.apps_to_reopen(), None);
    for id in ["nullkeel-light", "warm-paper"] {
        assert!(choose(&mut state, id));
        account.settle(&mut state);
        assert_eq!(state.apps_to_reopen().as_deref(), Some("Foot and GTK apps"), "{id}");
    }
    account.set(PreferenceEdits {
        lock_layout: Some(LockScreenLayout::Split),
        lock_hide_clock: Some(true),
        ..Default::default()
    });
    account.read(&mut state);
    assert!(state.apps_to_reopen().is_some());
    assert!(choose(&mut state, "nord"));
    account.settle(&mut state);
    assert_eq!(state.apps_to_reopen(), None);

    assert!(choose(&mut state, "warm-paper"));
    account.settle(&mut state);
    assert!(state.apps_to_reopen().is_some());
    appearance::undo(&account.paths, None).unwrap();
    account.read(&mut state);
    assert_eq!(state.apps_to_reopen(), None, "undone from another app");
}

#[test]
fn a_waiting_choice_is_given_up_aloud_when_the_record_turns_out_unreadable() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    state.hold_dim(WallpaperTarget::Desktop, Dim::new(40).unwrap());
    assert!(state.queue.unsaved() && state.next().is_none());
    fs::write(account.paths.theme_store().active_path(), b"partial").unwrap();
    account.read(&mut state);
    assert!(!state.queue.unsaved());
    assert_eq!(state.error.as_deref(), Some(WALLPAPER_REFUSED));
}

#[test]
fn ten_quick_choices_write_the_first_and_the_last() {
    let account = Account::new();
    let mut state = account.open();
    let ids: Vec<String> = state.library.iter().map(|entry| entry.theme().id.clone()).collect();
    assert!(choose(&mut state, &ids[1]));
    let first = state.next().unwrap();
    for id in ids.iter().cycle().skip(2).take(9) {
        assert!(choose(&mut state, id));
        assert!(state.next().is_none(), "one write at a time");
        assert_eq!(shown(&state), id);
    }
    let last = shown(&state).to_owned();
    account.write(&mut state, first);
    assert_eq!(state.saved().theme_id(), ids[1]);
    assert_eq!(shown(&state), last, "an older result never shows over a newer choice");
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!((state.saved().theme_id(), state.saved().revision()), (last.as_str(), 2));
}

#[test]
fn undo_takes_back_a_choice_that_is_still_being_written() {
    let account = Account::new();
    account.apply_theme("nord", "quiet-signal.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    let sent = state.next().unwrap();
    assert!(choose(&mut state, "warm-paper"));
    assert!(state.undo());
    assert_eq!(shown(&state), "nullkeel-light", "the choice that waited is dropped");
    assert!(state.undo());
    assert_eq!(shown(&state), "nord");
    account.write(&mut state, sent);
    assert_eq!(shown(&state), "nord", "the change on its way out never flashes past");
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(state.saved().theme_id(), "nord");
    assert_eq!(state.selected_background().as_deref(), Some("quiet-signal.png"));
    assert!(state.undo());
    account.settle(&mut state);
    assert_eq!(state.saved().theme_id(), "nullkeel-light");
}

#[test]
fn undo_stops_when_the_desktop_changed_a_moment_before() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    account.apply_theme("nord", "quiet-signal.png");
    let mut state = account.open();
    account.apply_theme("warm-paper", "signal-feather.png");
    assert!(state.undo());
    account.settle(&mut state);
    assert_eq!(
        state.error.as_deref(),
        Some("The desktop changed a moment ago, so nothing was undone.")
    );
    account.read(&mut state);
    assert_eq!(shown(&state), "warm-paper");
}

#[test]
fn a_refused_choice_goes_back_and_says_what_was_not_applied() {
    let account = Account::new();
    let harbor = add_harbor(&account.paths);
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    let mut state = account.open();
    let store = account.paths.theme_store();
    let file = store.resolve_background_path(&harbor, Some("harbor-east.png")).unwrap();
    let bytes = fs::read(&file).unwrap();
    fs::write(&file, b"broken").unwrap();
    assert!(choose(&mut state, "harbor"));
    let sent = state.next().unwrap();
    assert!(choose_nth(&mut state, 1));
    state.edit(|preferences| preferences.reduced_motion = false);
    account.write(&mut state, sent);
    let message = state.error.clone().unwrap();
    assert!(message.starts_with("Harbor was not applied. "), "{message}");
    assert_eq!(shown(&state), "nullkeel-dark");
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
    assert!(!state.preferences().reduced_motion, "a later change of its own stays");
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(state.saved().theme_id(), "nullkeel-dark");
    assert!(!state.saved().preferences().reduced_motion);
    assert_eq!(state.error, Some(message), "the next change does not hide the reason");

    fs::write(file, bytes).unwrap();
    assert!(choose(&mut state, "harbor"));
    assert_eq!(state.error, None);
    account.settle(&mut state);
    assert_eq!(state.saved().theme_id(), "harbor");
}

#[test]
fn a_theme_deleted_elsewhere_is_refused_by_name() {
    let account = Account::new();
    let harbor = add_harbor(&account.paths);
    let mut state = account.open();
    appearance::library::delete_theme(&account.paths, "harbor", &harbor.version()).unwrap();
    assert!(choose(&mut state, "harbor"));
    account.settle(&mut state);
    assert_eq!(state.error.as_deref(), Some("Harbor was not applied. Theme not found."));
    assert_eq!(shown(&state), "nullkeel-dark");
}

#[test]
fn each_theme_comes_back_with_the_picture_last_chosen_for_it() {
    let account = Account::new();
    let mut state = account.open();
    for (id, name) in [
        ("nullkeel-light", "quiet-signal.png"),
        ("nullkeel-dark", "nightwatch.png"),
    ] {
        assert!(choose(&mut state, id));
        let names = &state.theme().unwrap().backgrounds;
        let index = names.iter().position(|b| b == name).unwrap();
        assert!(choose_nth(&mut state, index));
        account.settle(&mut state);
        assert_eq!(state.selected_background().as_deref(), Some(name));
    }
    assert!(choose(&mut state, "nullkeel-light"));
    assert_eq!(state.selected_background().as_deref(), Some("quiet-signal.png"));
    account.settle(&mut state);
    assert_eq!(state.selected_background().as_deref(), Some("quiet-signal.png"));
}

#[test]
fn a_kept_picture_stays_through_themes_until_a_wallpaper_of_the_theme_is_chosen() {
    let account = Account::new();
    add_harbor(&account.paths);
    let sky = account.add("@added/sky.png", 14);
    account.apply_theme("harbor", "harbor-west.png");
    let mut state = account.open();
    assert!(pick(&mut state, &sky) && !pick(&mut state, &sky));
    state.adjust(keep(true));
    let copy = state.listed(&sky).unwrap().picture.clone();
    assert_eq!(state.picture_file(), Some(&copy));
    account.settle(&mut state);
    assert!(state.saved().wallpaper_pinned());
    assert_ne!(state.picture_file(), Some(&copy), "the desktop keeps its own pixels");
    assert_eq!(state.listed_file_on(WallpaperTarget::Desktop), Some(&copy));
    assert_eq!(state.selected_background(), None);

    assert!(choose(&mut state, "nullkeel-light"));
    account.settle(&mut state);
    assert_eq!(state.saved().theme_id(), "nullkeel-light");
    assert_eq!(state.wallpaper(), Some(Choice::Picture(sky)));

    assert!(choose_nth(&mut state, 1));
    let sent = state.next().unwrap();
    assert!(choose(&mut state, "harbor"));
    assert!(!state.setup().keep);
    assert_eq!(state.selected_background().as_deref(), Some("harbor-west.png"));
    account.write(&mut state, sent);
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(state.selected_background().as_deref(), Some("harbor-west.png"));
    assert!(!state.follow_theme("harbor"));
}

#[test]
fn following_the_theme_returns_to_its_own_wallpaper() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    account.pin();
    let mut state = account.open();
    assert!(state.setup().keep && state.follow_theme("nullkeel-dark"));
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
}

#[test]
fn a_change_made_elsewhere_is_shown_and_kept_by_the_next_choice_here() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    account.set(PreferenceEdits {
        text_size: TextSize::new(18),
        ..motion(true)
    });
    state.edit(|preferences| preferences.visuals.density = Density::Compact);
    account.settle(&mut state);
    let wanted = AppearancePreferences {
        visuals: StyleSettings {
            density: Density::Compact,
            ..Default::default()
        },
        text_size: TextSize::new(18).unwrap(),
        reduced_motion: false,
        ..Default::default()
    };
    assert_eq!(*state.saved().preferences(), wanted);
    account.apply_theme("nord", "quiet-signal.png");
    account.read(&mut state);
    assert_eq!(shown(&state), "nord");
    assert_eq!(state.preferences(), wanted);
}

#[test]
fn an_edited_theme_reaches_the_desktop_only_when_it_is_chosen_again() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    let mut state = account.open();
    assert!(!state.edited_since_applied());
    let mut theme = appearance::library::open_theme(&account.paths, "nullkeel-dark").unwrap();
    let accent = crowbar_theme::color::Rgb::from_color(0xff8c42);
    theme
        .change_color(appearance::library::ColorChange::Set {
            role: crowbar_theme::editing::Role::Accent,
            value: accent,
        })
        .unwrap();
    appearance::library::save_theme(&account.paths, &theme).unwrap();
    account.read(&mut state);
    assert!(state.edited_since_applied());
    assert_ne!(state.colors().colors.accent, accent.rgb());
    assert_eq!(origin(&state.entry_on_show().unwrap().listed), "Shipped, edited");
    assert!(choose(&mut state, "nullkeel-dark"));
    assert_eq!(state.colors().colors.accent, accent.rgb());
    assert!(!state.edited_since_applied());
    account.settle(&mut state);
    assert_eq!(state.saved().colors().accent, accent.rgb());
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
    assert!(!state.edited_since_applied());
    assert!(!choose(&mut state, "nullkeel-dark"));
}

#[test]
fn a_deleted_theme_on_the_desktop_keeps_its_name_and_wallpapers() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let version = account
        .paths
        .theme_store()
        .get_theme("nullkeel-light")
        .unwrap()
        .version();
    appearance::library::delete_theme(&account.paths, "nullkeel-light", &version).unwrap();
    appearance::undo(&account.paths, None).unwrap();
    let mut state = account.open();
    assert_eq!(state.saved().theme_id(), "nullkeel-light");
    let entry = state.entry_on_show().unwrap();
    assert!(entry.listed.hidden && entry.pictures.iter().all(Option::is_some));
    assert_eq!(state.title(), "Nullkeel Light");
    assert!(!state.edited_since_applied());
    assert!(!choose(&mut state, "nullkeel-light"));
    assert!(choose_nth(&mut state, 2));
    account.settle(&mut state);
    assert_eq!(state.error, None);
    assert_eq!(state.saved().theme_id(), "nullkeel-light");
}

#[test]
fn a_damaged_record_blocks_choices_until_it_is_reset() {
    for (record, kept) in [("partial", true), ("{\"schema_version\":99}", true)] {
        let account = Account::new();
        account.apply_theme("nord", "signal-feather.png");
        let path = account.paths.theme_store().active_path();
        fs::write(&path, record).unwrap();
        let mut state = account.open();
        let problem = state.unreadable().unwrap().clone();
        assert!(problem.resets && !problem.message.is_empty(), "{problem:?}");
        assert!(state.ready() && !state.editable() && !state.offers_undo());
        assert!(!choose(&mut state, "nullkeel-light") && !state.undo());
        let step = state.reset().unwrap();
        assert!(state.reset().is_none());
        account.write(&mut state, step);
        assert_eq!((state.unreadable(), &state.error), (None, &None));
        assert_eq!(shown(&state), "nullkeel-dark");
        assert!(choose(&mut state, "nullkeel-light"));
        account.settle(&mut state);
        assert_eq!(state.saved().theme_id(), "nullkeel-light");
        let copy = path.with_file_name("active.unreadable.json");
        assert_eq!(fs::read_to_string(copy).is_ok_and(|text| text == record), kept);
    }
}

#[test]
fn a_record_that_reads_again_needs_no_reset() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    let record = account.paths.theme_store().active_path();
    let healthy = fs::read(&record).unwrap();
    fs::write(&record, b"partial").unwrap();
    account.read(&mut state);
    assert!(state.unreadable().is_some());
    assert_eq!(shown(&state), "nord", "the last look stays");
    fs::write(&record, healthy).unwrap();
    assert!(state.reload() && !state.reload());
    account.read(&mut state);
    assert!(state.unreadable().is_none() && state.editable());
}

#[test]
fn an_app_file_warning_stays_until_the_next_change() {
    let account = Account::new();
    let blocked = account.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::create_dir_all(&blocked).unwrap();
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    account.settle(&mut state);
    let warning = state.error.clone();
    assert!(warning.as_ref().unwrap().starts_with("Appearance saved. "));
    account.read(&mut state);
    assert_eq!(state.error, warning);
    fs::remove_dir(blocked).unwrap();
    assert!(choose(&mut state, "warm-paper"));
    account.settle(&mut state);
    assert_eq!(state.error, None);
}

#[test]
fn repaired_colors_are_shown_and_the_authored_ones_kept() {
    let account = Account::new();
    let mut colors = crowbar_theme::builtin::nullkeel_dark().colors;
    colors.muted = colors.canvas;
    let faint = colors.muted;
    account
        .paths
        .theme_store()
        .save_custom_theme("Faint", colors, crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    let mut state = account.open();
    assert!(choose(&mut state, "faint"));
    assert_eq!(state.colors().contrast, ContrastMode::Adjusted);
    assert_ne!(state.colors().colors.muted, faint);
    account.settle(&mut state);
    assert_eq!(state.colors().contrast, ContrastMode::Adjusted);
    assert_eq!(state.saved().colors().muted, faint);
}

#[test]
fn themes_that_share_a_name_are_told_apart() {
    let account = Account::new();
    let store = account.paths.theme_store();
    let mut twin = crowbar_theme::builtin::nord();
    twin.id = "nord-copy".into();
    twin.backgrounds.clear();
    let folder = store.user_themes_dir().join(&twin.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&twin).unwrap()).unwrap();
    let mut state = account.open();
    assert!(choose(&mut state, "nord"));
    assert_eq!(state.title(), "Nord (Shipped · nord)");
    assert!(choose(&mut state, "nord-copy"));
    assert_eq!(state.title(), "Nord (Personal · nord-copy)");
    assert_eq!(state.selected_background(), None);
}

#[test]
fn a_picture_replaced_in_place_is_read_again_even_with_its_old_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sky.png");
    fs::write(&path, [1; 64]).unwrap();
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let before = PictureFile::read(path.clone());
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(&path, [2; 64]).unwrap();
    fs::File::open(&path).unwrap().set_modified(time).unwrap();
    assert_ne!(PictureFile::read(path), before);
}
