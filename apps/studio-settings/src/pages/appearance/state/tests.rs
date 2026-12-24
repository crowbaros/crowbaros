// SPDX-License-Identifier: MIT

use super::{choice::CHOICE_GONE, *};
use crate::{
    pages::appearance::load,
    tree_tests::{add_harbor, tests::window_paths},
};
use crowbar_actions::appearance::{self, AppearancePaths, LiveEdit, PersonalPicture, WallpaperChange};
use crowbar_theme::{
    ActiveTheme,
    accessibility::ContrastMode,
    cursor,
    icons::{FolderColor, IconStyle, Treatment},
    style::{Border, Corners, Density, Shadow, Size, Style, StyleSettings},
    typography::{Font, Interface, Monospace, TextSize, Typography, Weight},
};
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

    fn finish(&self, state: &mut AppearanceState, change: &AppearanceChange) {
        let result = appearance::apply(&self.paths, change);
        state.finish(result, "Saved.", "Changes not saved.");
    }

    fn save(&self, state: &mut AppearanceState) {
        let change = state.begin_save().unwrap();
        self.finish(state, &change);
        assert_eq!(state.error, None);
        assert!(!state.has_unsaved_edits() && !state.busy);
        self.read(state);
        assert!(!state.has_unsaved_edits());
    }

    fn picture(&self) -> PersonalPicture {
        let path = self.dir.path().join("sky.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([14, 32, 68, 255]))
            .save(&path)
            .unwrap();
        PersonalPicture::read(&path).unwrap()
    }

    fn pin(&self) {
        let (shown, _) = appearance::load_for_edit(&self.paths).unwrap();
        appearance::set_personal_wallpaper(&self.paths, &shown, 1, 1, &[42; 4]).unwrap();
    }
}

fn choose(state: &mut AppearanceState, id: &str) -> bool {
    let index = state.library.iter().position(|entry| entry.theme.id == id).unwrap();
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
fn a_new_account_has_nothing_to_save_until_the_person_chooses_even_the_theme_on_show() {
    let account = Account::new();
    let mut state = account.open();
    assert_eq!(shown(&state), "nullkeel-dark");
    assert_eq!(state.selected_background(), Some("signal-feather.png"));
    assert!(!state.has_unsaved_edits() && !state.can_save() && !state.offers_undo());
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(!state.colors().is_dark);
    state.discard();
    assert!(!state.has_unsaved_edits());
    assert!(!account.paths.theme_store().appearance_directory().exists());
    assert!(choose(&mut state, "nullkeel-dark"));
    account.save(&mut state);
    assert_eq!(state.saved().revision(), 1);
    assert!(!choose(&mut state, "nullkeel-dark"));
    assert!(!state.can_save());
}

#[test]
fn save_writes_one_revision_and_the_same_files_as_the_shared_action() {
    let [ui, action] = [Account::new(), Account::new()];
    let mut state = ui.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.choose_background(2));
    state.edit(|preferences| preferences.reduced_motion = false);
    let change = state.begin_save().unwrap();
    assert!(!choose(&mut state, "warm-paper"), "no edits while saving");
    ui.finish(&mut state, &change);
    assert_eq!(state.status, format!("Saved. {REOPEN}"));
    assert_eq!(state.compact_notice(), Some("Saved. Reopen affected apps"));
    assert_eq!(state.saved().revision(), 1);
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
fn a_change_saved_elsewhere_ends_the_desktop_preview_until_the_next_edit() {
    for reset in [false, true] {
        let account = Account::new();
        account.apply_theme("nullkeel-dark", "nightwatch.png");
        let mut state = account.open();
        assert!(choose(&mut state, "nullkeel-light"));
        assert!(state.live_edit().is_some());
        state.preview_shown(true);
        assert_eq!(state.preview_scope(), Some(PreviewScope::Desktop));
        account.read(&mut state);
        assert!(state.live_edit().is_some());
        if reset {
            appearance::reset(&account.paths).unwrap();
        } else {
            account.pin();
        }
        for _ in 0..2 {
            account.read(&mut state);
            assert!(state.live_edit().is_none());
            assert_eq!(state.preview_scope(), Some(PreviewScope::Settings));
            assert_eq!(state.status, PREVIEW_ENDED);
            assert_eq!(shown(&state), "nullkeel-light");
        }
        assert_eq!(state.pinned(), !reset);
        state.edit(|preferences| preferences.reduced_motion ^= true);
        assert!(state.live_edit().is_some());
        state.discard();
        assert!(state.live_edit().is_none());
    }
}

#[test]
fn the_preview_carries_the_theme_its_picture_and_every_unsaved_preference() {
    let account = Account::new();
    let harbor = add_harbor(&account.paths);
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    let mut state = account.open();
    let size = TextSize::new(18).unwrap();
    state.edit(|preferences| preferences.text_size = size);
    let mut active = state.saved().active_without_path();
    active.text_size = size;
    let edit = LiveEdit::settings(state.saved().revision(), active, true);
    assert!(state.live_edit() == Some(edit));

    assert!(choose(&mut state, &harbor.id));
    assert!(state.choose_background(1));
    state.edit(|preferences| preferences.reduced_motion = false);
    let mut active = ActiveTheme::from_theme(&harbor, Some("harbor-west.png"));
    active.text_size = size;
    let edit = LiveEdit::settings(state.saved().revision(), active.clone(), false);
    assert!(state.live_edit() == Some(edit.catalog(&harbor, "harbor-west.png", None)));

    let picture = account.picture();
    state.picked(Some(Ok(picture.clone())));
    active.background = None;
    let edit = LiveEdit::settings(state.saved().revision(), active, false);
    assert!(state.live_edit() == Some(edit.personal(&picture)));
}

#[test]
fn each_theme_comes_back_with_the_picture_last_saved_for_it() {
    let account = Account::new();
    let mut state = account.open();
    for (id, name) in [
        ("nullkeel-light", "quiet-signal.png"),
        ("nullkeel-dark", "nightwatch.png"),
    ] {
        assert!(choose(&mut state, id));
        let index = state
            .theme()
            .unwrap()
            .backgrounds
            .iter()
            .position(|b| b == name)
            .unwrap();
        assert!(state.choose_background(index));
        account.save(&mut state);
        assert_eq!(state.selected_background(), Some(name));
    }
    let revision = state.saved().revision();
    assert!(choose(&mut state, "nullkeel-light"));
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
    assert!(state.choose_background(0));
    assert!(choose(&mut state, "nullkeel-dark"));
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
    assert!(!state.has_unsaved_edits());
    state.edit(|preferences| preferences.reduced_motion ^= true);
    account.save(&mut state);
    assert_eq!(state.saved().revision(), revision + 1);
    assert!(choose(&mut state, "nullkeel-light"));
    account.save(&mut state);
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
}

#[test]
fn a_picture_is_marked_only_while_the_desktop_draws_it() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "nightwatch.png");
    assert_eq!(account.open().selected_background(), Some("nightwatch.png"));
    account.pin();
    let mut state = account.open();
    assert!(state.pinned());
    assert_eq!(state.selected_background(), None);
    assert!(!state.choose_background(0));
    assert_eq!(state.status, "Unpin your picture to choose a theme wallpaper.");
    assert!(!state.has_unsaved_edits());
}

#[test]
fn a_picked_picture_stays_through_theme_choices_until_it_is_unpinned() {
    let account = Account::new();
    add_harbor(&account.paths);
    account.apply_theme("harbor", "harbor-west.png");
    let mut state = account.open();
    state.begin("Choose a picture to use across themes.");
    state.picked(None);
    assert!(!state.has_unsaved_edits() && state.status.is_empty());
    state.begin("Choose a picture to use across themes.");
    state.picked(Some(Err(ActionError::conflict("The desktop changed."))));
    assert_eq!(state.error.as_deref(), Some("The desktop changed."));
    assert!(!state.has_unsaved_edits() && state.editable());

    state.picked(Some(Ok(account.picture())));
    assert!(state.pinned() && state.error.is_none());
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.pinned());
    state.unpin();
    assert_eq!(state.selected_background(), Some("hoarfrost.png"));
    state.picked(Some(Ok(account.picture())));
    account.save(&mut state);
    assert!(state.pinned() && state.saved().wallpaper_pinned());

    state.unpin();
    assert!(state.has_unsaved_edits() && !state.pinned());
    assert!(choose(&mut state, "harbor"));
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
    assert!(state.choose_background(0));
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(!state.pinned(), "unpinning outlives a second theme choice");
    account.save(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(state.selected_background(), Some("hoarfrost.png"));
    state.picked(Some(Ok(account.picture())));
    state.unpin();
    assert!(!state.has_unsaved_edits());
}

#[test]
fn changes_made_elsewhere_merge_with_the_edits_waiting_here() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    state.edit(|preferences| {
        preferences.visuals.density = Density::Compact;
        preferences.text_size = TextSize::new(18).unwrap();
    });
    account.set(PreferenceEdits {
        text_size: TextSize::new(18),
        icons: IconEdits {
            treatment: Some(Treatment::Solid),
            folder: None,
        },
        ..motion(true)
    });
    account.read(&mut state);
    assert_eq!(state.pending.preferences.text_size, None);
    let wanted = AppearancePreferences {
        visuals: StyleSettings {
            density: Density::Compact,
            ..Default::default()
        },
        text_size: TextSize::new(18).unwrap(),
        icons: IconStyle {
            treatment: Treatment::Solid,
            ..Default::default()
        },
        reduced_motion: false,
        ..Default::default()
    };
    assert_eq!(state.preferences(), wanted);
    let change = state.begin_save().unwrap();
    account.set(motion(false));
    account.finish(&mut state, &change);
    let saved = state.saved();
    assert_eq!(saved.theme_id(), "nullkeel-light");
    assert_eq!(
        *saved.preferences(),
        AppearancePreferences {
            reduced_motion: true,
            ..wanted
        }
    );
}

#[test]
fn an_edit_that_someone_else_already_saved_is_no_longer_an_edit() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.choose_background(2));
    state.edit(|preferences| preferences.reduced_motion = false);
    account.apply_theme("nullkeel-light", "nightwatch.png");
    account.read(&mut state);
    assert!(state.pending.theme.is_none() && state.pending.wallpaper.is_none());
    assert!(state.has_unsaved_edits());
    account.set(motion(true));
    account.read(&mut state);
    assert!(!state.has_unsaved_edits() && !state.can_save());
    assert_eq!(state.error, None);
    state.edit(|preferences| preferences.reduced_motion ^= true);
    state.edit(|preferences| preferences.reduced_motion ^= true);
    assert!(!state.has_unsaved_edits());
}

#[test]
fn a_theme_chosen_here_stays_over_one_applied_elsewhere_and_undo_shows_the_other() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    account.apply_theme("nord", "quiet-signal.png");
    account.read(&mut state);
    assert_eq!(shown(&state), "nullkeel-light");
    assert_eq!(state.saved_name(), "Nord");
    state.discard();
    assert_eq!(shown(&state), "nord");
    assert_eq!(state.selected_background(), Some("quiet-signal.png"));
    assert!(choose(&mut state, "nullkeel-light"));
    account.save(&mut state);
    let saved = appearance::undo(&account.paths, None).unwrap();
    assert_eq!(saved.revision.choice().theme_id(), "nord");
}

#[test]
fn a_choice_that_no_longer_exists_is_dropped_and_named() {
    let account = Account::new();
    add_harbor(&account.paths);
    let version = |id: &str| account.paths.theme_store().get_theme(id).unwrap().version();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(state.choose_background(2));
    account.apply_theme("harbor", "harbor-west.png");
    account.read(&mut state);
    assert!(!state.has_unsaved_edits());
    assert_eq!(state.error.as_deref(), Some(CHOICE_GONE));
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    account.read(&mut state);
    assert_eq!(state.error, None);

    for id in ["harbor", "nullkeel-light"] {
        assert!(choose(&mut state, id));
        state.edit(|preferences| preferences.reduced_motion = false);
        appearance::library::delete_theme(&account.paths, id, &version(id)).unwrap();
        account.read(&mut state);
        assert_eq!(state.error.as_deref(), Some(CHOICE_GONE));
        assert_eq!(shown(&state), "nullkeel-dark");
        assert!(state.library.iter().all(|entry| entry.theme.id != id));
        assert!(state.can_save(), "other edits stay");
        state.discard();
    }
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
    assert!(state.edited_since_applied() && !state.has_unsaved_edits());
    assert_ne!(state.colors().colors.accent, accent.rgb());
    assert_eq!(origin(state.entry_on_show().unwrap()), "Shipped, edited");
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
    assert!(choose(&mut state, "nullkeel-dark"));
    assert_eq!(state.colors().colors.accent, accent.rgb());
    assert_eq!(state.selected_background(), Some("nightwatch.png"));
    account.save(&mut state);
    assert_eq!(state.saved().colors().accent, accent.rgb());
    assert!(!state.edited_since_applied());
    assert!(!choose(&mut state, "nullkeel-dark"));
}

#[test]
fn missing_artwork_keeps_the_edits_for_another_try() {
    let account = Account::new();
    let harbor = add_harbor(&account.paths);
    let mut state = account.open();
    assert!(choose(&mut state, &harbor.id));
    assert!(state.choose_background(1));
    let store = account.paths.theme_store();
    let file = store.resolve_background_path(&harbor, Some("harbor-west.png")).unwrap();
    let bytes = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    let change = state.begin_save().unwrap();
    account.finish(&mut state, &change);
    assert!(state.error.is_some() && state.can_save());
    assert_eq!(state.status, "Changes not saved.");
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
    assert!(!store.appearance_directory().exists());
    fs::write(file, bytes).unwrap();
    account.save(&mut state);
    assert_eq!(state.selected_background(), Some("harbor-west.png"));
}

#[test]
fn a_damaged_record_blocks_saving_and_keeps_the_edits_until_it_reads_again() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    state.edit(|preferences| preferences.reduced_motion = false);
    let (colors, wanted) = (state.colors(), state.preferences());
    let record = account.paths.theme_store().active_path();
    let healthy = fs::read(&record).unwrap();
    fs::write(&record, b"partial").unwrap();
    account.read(&mut state);
    let damaged = appearance::load_for_edit(&account.paths).unwrap_err();
    let recovery = "Press Super+Ctrl+Shift+R to reset it.";
    assert_eq!(state.error, Some(format!("{} {recovery}", damaged.message)));
    assert!(!state.readable() && !state.can_save() && state.live_edit().is_none());
    assert_eq!((state.colors(), state.preferences()), (colors, wanted));
    assert!(!choose(&mut state, "nullkeel-dark"));
    fs::write(&record, healthy).unwrap();
    account.read(&mut state);
    assert_eq!(state.error, None);
    assert_eq!(state.preferences(), wanted);
    account.save(&mut state);

    fs::write(&record, b"partial").unwrap();
    let mut opened = account.open();
    assert!(opened.ready() && !opened.readable() && opened.error.is_some());
    assert!(opened.reload());
    fs::write(&record, "{\"schema_version\":2}").unwrap();
    account.read(&mut opened);
    assert!(opened.readable() && opened.error.is_none());
    assert_eq!(opened.status, "Reloaded saved preferences.");
}

#[test]
fn reload_returns_to_the_saved_desktop() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.reload());
    assert!(!state.reload() && !state.can_save());
    account.apply_theme("warm-paper", "signal-feather.png");
    account.read(&mut state);
    assert_eq!(shown(&state), "warm-paper");
    assert!(!state.has_unsaved_edits());
    assert_eq!(state.footer_status(), "Reloaded saved preferences.");
}

#[test]
fn an_app_file_warning_stays_until_the_look_changes() {
    let account = Account::new();
    let blocked = account.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::create_dir_all(&blocked).unwrap();
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    let change = state.begin_save().unwrap();
    account.finish(&mut state, &change);
    let warning = state.error.clone();
    assert!(warning.is_some() && !state.has_unsaved_edits());
    account.read(&mut state);
    assert_eq!(state.error, warning);
    account.set(motion(true));
    account.read(&mut state);
    assert_eq!(state.error, warning);
    fs::remove_dir(blocked).unwrap();
    account.apply_theme("warm-paper", "signal-feather.png");
    account.read(&mut state);
    assert_eq!(state.error, None);
}

#[test]
fn repaired_colors_are_named_and_the_authored_ones_kept() {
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
    assert_eq!(state.compact_notice(), Some("Safer colors"));
    account.save(&mut state);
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
    assert_eq!(state.saved_name(), "Nullkeel Dark");
}
