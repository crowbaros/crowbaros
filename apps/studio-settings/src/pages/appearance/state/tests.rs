// SPDX-License-Identifier: MIT

use super::*;
use crate::{
    pages::appearance::load,
    tree_tests::{add_harbor, tests::window_paths},
};
use crowbar_actions::appearance::{self, AppearancePaths, PersonalPicture, WallpaperChange};
use crowbar_theme::{
    accessibility::ContrastMode,
    cursor,
    icons::{FolderColor, IconStyle, Treatment},
    style::{Border, Corners, Density, Shadow, Size, Style, StyleSettings},
    typography::{Font, Interface, Monospace, TextSize, Typography, Weight},
};
use proptest::prelude::*;
use std::fs;

struct Account {
    dir: tempfile::TempDir,
    paths: AppearancePaths,
}

impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = window_paths(&dir, "xdg/crowbaros");
        Self { dir, paths }
    }

    fn open(&self) -> AppearanceState {
        let mut state = AppearanceState::new();
        self.read(&mut state);
        state
    }

    fn read(&self, state: &mut AppearanceState) {
        state.observe(load(&self.paths));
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
        let revision = state.revision();
        let result = match step {
            Step::Apply(change) => appearance::apply(&self.paths, &change),
            Step::Undo => appearance::undo(&self.paths, Some(revision)),
            Step::Reset => appearance::reset(&self.paths),
        };
        state.finish(result.map(|saved| Written {
            picture: PictureFile::read(saved.revision.wallpaper_file(&self.paths)),
            saved,
        }));
    }

    fn settle(&self, state: &mut AppearanceState) -> usize {
        let mut writes = 0;
        while let Some(step) = state.next() {
            self.write(state, step);
            writes += 1;
        }
        writes
    }

    fn picture(&self) -> (PersonalPicture, PictureFile) {
        let path = self.dir.path().join("sky.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([14, 32, 68, 255]))
            .save(&path)
            .unwrap();
        (PersonalPicture::read(&path).unwrap(), PictureFile::read(path))
    }

    fn pin(&self) {
        let (shown, _) = appearance::load_for_edit(&self.paths).unwrap();
        appearance::set_personal_wallpaper(&self.paths, &shown, 1, 1, &[42; 4]).unwrap();
    }
}

fn choose(state: &mut AppearanceState, id: &str) -> bool {
    let index = state.library.iter().position(|entry| entry.theme().id == id).unwrap();
    state.choose_theme(index)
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
            bar_height: Size::Large,
            dock_icons: Size::Small,
            frame_border: Border::Bold,
            corners: Corners::Square,
            shadow: Shadow::Deep,
        },
        typography: Typography {
            interface: Font {
                family: Interface::Inter,
                weight: Weight::Bold,
            },
            monospace: Font {
                family: Monospace::SpaceMono,
                weight: Weight::Semibold,
            },
        },
        text_size: TextSize::new(18).unwrap(),
        icons: IconStyle {
            treatment: Treatment::Duotone,
            folder: FolderColor::Gold,
        },
        cursor: cursor::Cursor {
            family: Treatment::Solid,
            size: cursor::Size::ALL[4],
        },
        reduced_motion: false,
    };
    let all = serde_json::to_value(edits(&saved, &wanted)).unwrap();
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
    assert_eq!(single.len(), 17);
    for from in [saved, wanted] {
        assert!(edits(&from, &from).is_empty());
    }
    for edit in single {
        let edit: PreferenceEdits = serde_json::from_value(edit).unwrap();
        let mut next = saved;
        edit.apply(&mut next);
        assert_ne!(next, saved);
        assert_eq!(edits(&saved, &next), edit);
        let mut back = next;
        edits(&next, &wanted).apply(&mut back);
        assert_eq!(back, wanted);
    }
}

#[test]
fn a_new_account_saves_even_the_theme_on_show_once_it_is_chosen() {
    let account = Account::new();
    let mut state = account.open();
    assert_eq!(shown(&state), "nullkeel-dark");
    assert_eq!(state.selected_background(), Some("signal-feather.png"));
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
    assert!(state.choose_background(2));
    state.edit(|preferences| preferences.reduced_motion = false);
    assert_eq!(shown(&state), "nullkeel-light");
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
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
fn a_waiting_picture_is_given_up_aloud_when_the_record_turns_out_unreadable() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    let (picture, file) = account.picture();
    assert!(state.reload());
    state.choose_picture(picture.clone(), file.clone());
    assert!(state.unsaved() && state.next().is_none());
    fs::write(account.paths.theme_store().active_path(), b"partial").unwrap();
    account.read(&mut state);
    assert!(!state.unsaved());
    assert_eq!(state.error.take().as_deref(), Some(PICTURE_REFUSED));
    state.choose_picture(picture, file);
    assert!(!state.unsaved());
    assert_eq!(state.error.as_deref(), Some(PICTURE_REFUSED));
}

#[test]
fn ten_quick_choices_write_the_first_and_the_last() {
    let account = Account::new();
    let mut state = account.open();
    let ids: Vec<String> = state.library.iter().map(|entry| entry.theme().id.clone()).collect();
    assert!(state.choose_theme(1));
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

#[derive(Clone, Debug)]
enum Act {
    Theme(usize),
    Background(usize),
    Motion,
    Size(u8),
    Undo,
    Write,
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => (0_usize..8).prop_map(Act::Theme),
        2 => (0_usize..4).prop_map(Act::Background),
        1 => Just(Act::Motion),
        1 => proptest::sample::select(vec![11_u8, 13, 16, 20]).prop_map(Act::Size),
        2 => Just(Act::Undo),
        3 => Just(Act::Write),
    ]
}

fn look(state: &AppearanceState) -> (String, Option<String>, AppearancePreferences) {
    let picture = state.selected_background().map(str::to_owned);
    (state.title(), picture, state.preferences())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn writing_never_changes_what_a_choice_already_shows(acts in proptest::collection::vec(act(), 1..14)) {
        let account = Account::new();
        account.apply_theme("nullkeel-dark", "signal-feather.png");
        let mut state = account.open();
        let mut sent = None;
        for act in acts {
            match act {
                Act::Theme(index) => { state.choose_theme(index); }
                Act::Background(index) => { state.choose_background(index); }
                Act::Motion => state.edit(|preferences| preferences.reduced_motion ^= true),
                Act::Size(px) => state.edit(|preferences| preferences.text_size = TextSize::new(px).unwrap()),
                Act::Undo => { state.undo(); }
                Act::Write => {
                    if let Some(step) = sent.take() {
                        let before = look(&state);
                        let undone = step == Step::Undo;
                        account.write(&mut state, step);
                        prop_assert_eq!(&state.error, &None);
                        prop_assert!(undone || look(&state) == before, "{:?} was {before:?}", look(&state));
                    }
                }
            }
            sent = sent.or_else(|| state.next());
        }
        if let Some(step) = sent {
            account.write(&mut state, step);
        }
        account.settle(&mut state);
        prop_assert_eq!(&state.error, &None);
        let stored = account.open();
        prop_assert_eq!(look(&state), look(&stored));
        prop_assert_eq!(state.saved(), stored.saved());
    }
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
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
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
    assert!(state.choose_background(1));
    state.edit(|preferences| preferences.reduced_motion = false);
    account.write(&mut state, sent);
    let message = state.error.clone().unwrap();
    assert!(message.starts_with("Harbor was not applied. "), "{message}");
    assert_eq!(shown(&state), "nullkeel-dark");
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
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
        assert!(state.choose_background(index));
        account.settle(&mut state);
        assert_eq!(state.selected_background(), Some(name));
    }
    assert!(choose(&mut state, "nullkeel-light"));
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
    account.settle(&mut state);
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
}

#[test]
fn a_picked_picture_stays_through_themes_until_a_wallpaper_of_the_theme_is_chosen() {
    let account = Account::new();
    add_harbor(&account.paths);
    account.apply_theme("harbor", "harbor-west.png");
    let mut state = account.open();
    let (picture, file) = account.picture();
    state.choose_picture(picture, file.clone());
    assert!(state.pinned());
    assert_eq!(state.picture_file(), Some(&file));
    account.settle(&mut state);
    assert!(state.saved().wallpaper_pinned() && state.pinned());
    assert_ne!(state.picture_file(), Some(&file), "the desktop keeps its own copy");
    assert_eq!(state.selected_background(), None);

    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.pinned());
    account.settle(&mut state);
    assert!(state.pinned() && state.saved().theme_id() == "nullkeel-light");

    assert!(state.choose_background(1));
    let sent = state.next().unwrap();
    assert!(choose(&mut state, "harbor"));
    assert!(!state.pinned());
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
    account.write(&mut state, sent);
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
    assert!(!state.follow_theme());
}

#[test]
fn following_the_theme_returns_to_its_own_wallpaper() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    account.pin();
    let mut state = account.open();
    assert!(state.pinned() && state.follow_theme());
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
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
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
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
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    appearance::undo(&account.paths, None).unwrap();
    let mut state = account.open();
    assert_eq!(state.saved().theme_id(), "nullkeel-light");
    let entry = state.entry_on_show().unwrap();
    assert!(entry.listed.hidden && entry.pictures.iter().all(Option::is_some));
    assert_eq!(state.title(), "Nullkeel Light");
    assert!(!state.edited_since_applied());
    assert!(!choose(&mut state, "nullkeel-light"));
    assert!(state.choose_background(2));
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
