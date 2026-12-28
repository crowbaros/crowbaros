// SPDX-License-Identifier: MIT

use super::*;

const MOVED: &str = "The wallpaper was not applied. The desktop changed a moment ago, so choose it again.";
const KEEP_MOVED: &str =
    "Keep across theme changes stays as it was. The desktop changed a moment ago, so set it again.";
const NOT_UNDONE: &str = "The desktop changed a moment ago, so nothing was undone.";

fn refuse(state: &mut AppearanceState) {
    state.finish(Err(ActionError::io("No space left on device.")));
}

fn on_desktop(account: &Account) -> (String, Option<String>) {
    let saved = appearance::get(&account.paths).unwrap();
    (saved.theme_id, saved.selected_background)
}

fn background(state: &mut AppearanceState, name: &str) -> bool {
    let names = &state.theme().unwrap().backgrounds;
    let index = names.iter().position(|entry| entry == name).unwrap();
    choose_nth(state, index)
}

fn two_themes() -> (Account, AppearanceState) {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let state = account.open();
    (account, state)
}

#[test]
fn the_theme_an_undo_is_leaving_can_be_chosen_again() {
    let (account, mut state) = two_themes();
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert_eq!(shown(&state), "nord", "the desktop the Undo returns to is on show");
    assert!(choose(&mut state, "nullkeel-light"));
    assert_eq!(shown(&state), "nullkeel-light");
    account.write(&mut state, undo);
    assert_eq!(shown(&state), "nullkeel-light");
    account.settle(&mut state);
    assert_eq!(on_desktop(&account).0, "nullkeel-light");
}

#[test]
fn a_refused_undo_takes_the_one_behind_it_along() {
    let (account, mut state) = two_themes();
    assert!(state.undo());
    assert!(state.next().is_some());
    assert!(state.undo());
    refuse(&mut state);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!(
        state.error.as_deref(),
        Some("Nothing was undone. No space left on device.")
    );
    assert_eq!(on_desktop(&account).0, "nullkeel-light");
}

#[test]
fn wallpapers_chosen_during_an_undo_belong_to_the_theme_it_returns_to() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    let sent = state.next().unwrap();
    account.write(&mut state, sent);
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert_eq!(shown(&state), "nullkeel-dark");
    assert!(background(&mut state, "nightwatch.png"));
    assert!(background(&mut state, "quiet-signal.png"));
    account.write(&mut state, undo);
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(state.error, None);
    let wanted = ("nullkeel-dark".to_owned(), Some("quiet-signal.png".to_owned()));
    assert_eq!(on_desktop(&account), wanted);
}

#[test]
fn a_wallpaper_chosen_as_an_undo_starts_never_reaches_the_theme_it_returns_to() {
    let (account, mut state) = two_themes();
    let before = on_desktop(&account);
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert!(!state.choose_background("nullkeel-light", "nightwatch.png"));
    assert_eq!(state.error.as_deref(), Some(MOVED));
    account.write(&mut state, undo);
    account.settle(&mut state);
    assert_ne!(on_desktop(&account), before);
    assert_eq!(on_desktop(&account).1.as_deref(), Some("signal-feather.png"));
}

#[test]
fn a_picture_let_go_while_it_is_being_written_stays_gone_on_the_next_theme() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let sky = account.add("@added/sky.png", 14);
    let mut state = account.open();
    assert!(pick(&mut state, &sky));
    state.adjust(keep(true));
    let sent = state.next().unwrap();
    assert!(background(&mut state, "nightwatch.png"));
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(!state.setup().keep);
    account.write(&mut state, sent);
    assert!(!state.setup().keep);
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
    assert_eq!(on_desktop(&account).0, "nullkeel-light");
}

#[test]
fn undo_is_offered_back_while_the_very_first_choice_is_written() {
    let account = Account::new();
    let mut state = account.open();
    assert!(choose(&mut state, "nord"));
    let sent = state.next().unwrap();
    assert!(state.undo());
    assert_eq!(shown(&state), "nullkeel-dark");
    assert!(state.offers_undo() && state.undo());
    assert_eq!(shown(&state), "nord");
    account.write(&mut state, sent);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!(on_desktop(&account).0, "nord");
}

#[test]
fn the_window_stays_open_for_a_refusal_however_later_choices_end() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.next().is_some());
    state.edit(|preferences| preferences.reduced_motion = false);
    assert!(state.close_once_saved(false));
    refuse(&mut state);
    assert_eq!(account.settle(&mut state), 1);
    assert!(!state.saved().preferences().reduced_motion);
    assert!(!state.closes(false));
    assert!(
        state
            .error
            .as_ref()
            .unwrap()
            .starts_with("Nullkeel Light was not applied.")
    );
    assert!(state.calls_back(), "the page with the reason comes to the front");
    assert!(!state.close_once_saved(false), "it closes the next time");
}

#[test]
fn closing_the_window_saves_a_dim_that_is_still_being_set() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    for percent in [5, 10, 15] {
        state.hold_dim(WallpaperTarget::Desktop, Dim::new(percent).unwrap());
        assert!(state.next().is_none(), "steps are not saved one by one");
        assert_eq!(state.setup().adjustments.dim.percent(), percent);
    }
    assert!(state.close_once_saved(false) && !state.closes(false));
    assert_eq!(account.settle(&mut state), 1);
    assert!(state.closes(false));
    assert_eq!(state.saved().wallpaper().adjustments.dim.percent(), 15);
}

#[test]
fn the_window_waits_for_other_work_and_stays_open_when_that_fails() {
    let account = Account::new();
    let mut state = account.open();
    assert!(state.close_once_saved(true));
    assert!(!state.closes(true) && state.closes(false));
    state.refuse("Sea.png was not added.");
    assert!(!state.closes(false) && state.calls_back());
}

#[test]
fn undo_takes_back_the_steps_of_dim_and_nothing_that_is_saved() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let mut state = account.open();
    state.hold_dim(WallpaperTarget::Desktop, Dim::new(40).unwrap());
    assert!(state.undo());
    assert_eq!(state.setup().adjustments.dim.percent(), 0);
    state.release();
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!(on_desktop(&account).0, "nullkeel-light");
}

#[test]
fn a_choice_that_loses_its_theme_to_a_refusal_says_so() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(state.next().is_some());
    assert!(background(&mut state, "nightwatch.png"));
    refuse(&mut state);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!(
        state.error.as_deref(),
        Some("Nullkeel Light was not applied. No space left on device. The wallpaper you chose next was not applied.")
    );
    assert_eq!(on_desktop(&account).0, "nord");
}

#[test]
fn a_wallpaper_never_covers_a_desktop_that_was_not_on_show() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let sky = account.add("@added/sky.png", 14);
    let mut state = account.open();
    for own in [false, true] {
        if own {
            assert!(pick(&mut state, &sky));
        } else {
            assert!(background(&mut state, "nightwatch.png"));
        }
        account.apply_theme(if own { "warm-paper" } else { "nord" }, "signal-feather.png");
        let elsewhere = on_desktop(&account);
        account.settle(&mut state);
        assert_eq!(on_desktop(&account), elsewhere);
        assert_eq!(state.error.as_deref(), Some(MOVED));
        account.read(&mut state);
        assert_eq!(shown(&state), elsewhere.0);
    }
}

#[test]
fn a_reason_that_was_never_drawn_keeps_the_window_open_once() {
    let account = Account::new();
    let mut state = account.open();
    for drawn in [false, true] {
        assert!(choose(&mut state, "nullkeel-light"));
        assert!(state.next().is_some());
        refuse(&mut state);
        if drawn {
            state.drawn();
        } else {
            assert!(state.close_once_saved(false) && state.calls_back());
        }
        assert!(!state.close_once_saved(false) && !state.calls_back());
    }
}

#[test]
fn a_theme_chosen_after_an_undo_that_came_too_late_is_still_applied() {
    let (account, mut state) = two_themes();
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert_eq!(shown(&state), "nord");
    account.apply_theme("warm-paper", "signal-feather.png");
    assert!(choose(&mut state, "nullkeel-light"));
    account.write(&mut state, undo);
    assert_eq!(state.error.as_deref(), Some(NOT_UNDONE));
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(on_desktop(&account).0, "nullkeel-light");
}

#[test]
fn an_undo_of_a_choice_another_program_made_first_says_nothing_was_undone() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let mut state = account.open();
    account.apply_theme("nord", "signal-feather.png");
    assert!(choose(&mut state, "nord"));
    let sent = state.next().unwrap();
    assert!(state.undo());
    assert_eq!(shown(&state), "nullkeel-light");
    account.write(&mut state, sent);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!(shown(&state), "nord");
    assert_eq!(state.error.as_deref(), Some(NOT_UNDONE));
}

#[test]
fn an_undo_of_a_picture_that_was_already_there_says_nothing() {
    let account = Account::new();
    let sky = account.add("@added/sky.png", 14);
    let mut state = account.open();
    let before = state.wallpaper();
    assert!(pick(&mut state, &sky));
    account.settle(&mut state);
    let revision = state.saved().revision();
    assert!(pick(&mut state, &sky));
    let sent = state.next().unwrap();
    assert!(state.undo());
    account.write(&mut state, sent);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!((state.saved().revision(), state.error.as_deref()), (revision, None));
    assert!(state.undo());
    account.settle(&mut state);
    assert_eq!(state.wallpaper(), before);
}

fn kept_elsewhere(account: &Account) -> Source {
    let theirs = account.add("@added/theirs.png", 200);
    account.apply(AppearanceChange {
        wallpaper: Some(WallpaperChange::Picture(theirs.clone())),
        setup: keep(true),
        ..Default::default()
    });
    theirs
}

fn light(kept: bool) -> (Account, AppearanceState) {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    if kept {
        account.pin();
    }
    let state = account.open();
    (account, state)
}

#[test]
fn a_theme_chosen_after_letting_a_picture_go_keeps_the_one_another_program_kept() {
    fn let_go_and_choose_nord(state: &mut AppearanceState) {
        assert!(choose_nth(state, 0));
        assert!(choose(state, "nord"));
    }
    fn keeps(account: &Account, state: &mut AppearanceState, theirs: Source, case: &str) {
        account.settle(state);
        assert_eq!(state.saved().theme_id(), "nord", "{case}");
        assert_eq!(state.wallpaper(), Some(Choice::Picture(theirs)), "{case}");
        assert!(state.setup().keep, "{case}");
    }

    let (account, mut state) = light(false);
    let sky = account.add("@added/sky.png", 14);
    let theirs = kept_elsewhere(&account);
    assert!(pick(&mut state, &sky));
    let sent = state.next().unwrap();
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, sent);
    assert!(
        state
            .error
            .as_ref()
            .unwrap()
            .starts_with("The wallpaper was not applied.")
    );
    keeps(&account, &mut state, theirs, "a picture that came too late");

    let (account, mut state) = light(false);
    let sky = account.add("@added/sky.png", 14);
    assert!(pick(&mut state, &sky));
    assert!(state.next().is_some());
    let_go_and_choose_nord(&mut state);
    refuse(&mut state);
    let theirs = kept_elsewhere(&account);
    keeps(&account, &mut state, theirs, "a picture that could not be written");

    let (account, mut state) = light(true);
    let theirs = kept_elsewhere(&account);
    state.edit(|preferences| preferences.reduced_motion ^= true);
    let sent = state.next().unwrap();
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, sent);
    assert_eq!(state.error.as_deref(), Some(MOVED));
    keeps(&account, &mut state, theirs, "a picture nobody had seen");

    let (account, mut state) = light(true);
    assert!(choose_nth(&mut state, 0));
    account.settle(&mut state);
    let theirs = kept_elsewhere(&account);
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert!(state.setup().keep);
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, undo);
    keeps(&account, &mut state, theirs, "an Undo that came too late");
}

#[test]
fn a_theme_leaves_a_picture_kept_elsewhere_and_a_wallpaper_beside_it_is_given_up_aloud() {
    for case in ["the theme alone", "sent with a picture", "waiting with a picture"] {
        let (account, mut state) = light(false);
        let [sky, sea] = [("@added/sky.png", 14), ("@added/sea.png", 90)].map(|(name, shade)| account.add(name, shade));
        assert!(pick(&mut state, &sky));
        account.settle(&mut state);
        let theirs = kept_elsewhere(&account);
        let first = (case == "waiting with a picture").then(|| {
            state.edit(|preferences| preferences.reduced_motion ^= true);
            state.next().unwrap()
        });
        assert!(choose(&mut state, "nord"));
        if case != "the theme alone" {
            assert!(pick(&mut state, &sea));
        }
        if let Some(first) = first {
            account.write(&mut state, first);
        }
        account.settle(&mut state);
        account.read(&mut state);
        assert_eq!(state.wallpaper(), Some(Choice::Picture(theirs)), "{case}");
        assert!(state.setup().keep, "{case}");
        let (theme, reason) = match case {
            "the theme alone" => ("nord", None),
            "sent with a picture" => (
                "nullkeel-light",
                Some("Nord and the wallpaper were not applied. The desktop changed a moment ago, so choose it again."),
            ),
            _ => ("nord", Some(MOVED)),
        };
        assert_eq!(
            (state.saved().theme_id(), state.error.as_deref()),
            (theme, reason),
            "{case}"
        );
    }
}

#[test]
fn keep_is_about_the_wallpaper_that_was_on_show() {
    for waits in [false, true] {
        let (account, mut state) = light(false);
        let theirs = account.add("@added/theirs.png", 200);
        account.apply(AppearanceChange {
            wallpaper: Some(WallpaperChange::Picture(theirs.clone())),
            ..Default::default()
        });
        let first = waits.then(|| {
            state.edit(|preferences| preferences.reduced_motion ^= true);
            state.next().unwrap()
        });
        state.adjust(keep(true));
        if let Some(first) = first {
            account.write(&mut state, first);
        }
        account.settle(&mut state);
        let reason = if waits {
            KEEP_MOVED
        } else {
            "Your change was not applied. The desktop changed a moment ago, so choose it again."
        };
        assert_eq!(state.error.as_deref(), Some(reason));
        account.read(&mut state);
        assert_eq!(state.wallpaper(), Some(Choice::Picture(theirs)));
        assert!(!state.setup().keep);
        state.adjust(keep(true));
        account.settle(&mut state);
        assert!(state.saved().wallpaper_pinned() && state.error.is_none());
    }
}

#[test]
fn a_dim_merges_with_a_wallpaper_from_another_program() {
    let (account, mut state) = light(false);
    let theirs = kept_elsewhere(&account);
    state.adjust(SetupEdits {
        dim: Dim::new(40),
        ..SetupEdits::default()
    });
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!(
        (state.wallpaper(), state.error.as_deref()),
        (Some(Choice::Picture(theirs)), None)
    );
    assert_eq!(state.saved().wallpaper().adjustments.dim.percent(), 40);
}

#[test]
fn keep_turned_off_around_a_theme_follows_it_when_the_picture_is_in_the_trash() {
    let (account, mut state) = light(false);
    let sky = account.add("@added/sky.png", 14);
    assert!(pick(&mut state, &sky));
    account.settle(&mut state);
    appearance::remove_wallpaper(&account.paths, &sky).unwrap();
    state.forget_wallpaper(&sky);
    assert_eq!(
        state.wallpaper(),
        Some(Choice::Picture(sky)),
        "the desktop has its pixels"
    );
    state.edit(|preferences| preferences.reduced_motion ^= true);
    let sent = state.next().unwrap();
    state.adjust(keep(true));
    assert!(choose(&mut state, "nord"));
    state.adjust(keep(false));
    let shown = state.wallpaper();
    account.write(&mut state, sent);
    account.settle(&mut state);
    assert_eq!((state.error.as_deref(), state.saved().theme_id()), (None, "nord"));
    assert_eq!(state.wallpaper(), shown);
    assert!(state.shows_own_wallpaper());
}

#[test]
fn a_wallpaper_kept_a_moment_ago_stays_when_the_theme_changes_with_it() {
    for wallpaper in [None, Some("@added/sky.png"), Some("@gradient")] {
        let account = Account::new();
        account.apply_theme("nullkeel-light", "hoarfrost.png");
        let sky = account.add("@added/sky.png", 14);
        let mut state = account.open();
        if let Some(name) = wallpaper {
            let choice = match name {
                "@gradient" => Choice::Plain(Plain::Gradient),
                _ => Choice::Picture(sky),
            };
            assert!(state.choose_wallpaper(&choice));
            account.settle(&mut state);
        }
        let before = (state.wallpaper(), state.setup());
        state.adjust(keep(true));
        assert!(choose(&mut state, "nord"));
        assert_eq!(state.wallpaper(), before.0);
        assert_eq!(account.settle(&mut state), 1);
        assert_eq!(state.wallpaper(), before.0, "{wallpaper:?}");
        let light = crowbar_theme::builtin::nullkeel_light().colors;
        let kept = before.1.plain.map(|plain| plain.kind.ground(&light));
        assert_eq!(state.setup().plain.and_then(|plain| plain.kept), kept);
        assert_eq!(state.saved().theme_id(), "nord");
    }
}

#[test]
fn keep_turned_on_after_the_theme_keeps_the_wallpaper_of_that_theme() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nord"));
    let shown = state.wallpaper();
    state.adjust(keep(true));
    assert_eq!(state.wallpaper(), shown);
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!((state.wallpaper(), state.setup().keep), (shown, true));
}

#[test]
fn keep_turned_off_after_the_theme_leaves_the_wallpaper_that_is_on_show() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let mut state = account.open();
    let shown = state.wallpaper();
    state.adjust(keep(true));
    assert!(choose(&mut state, "nord"));
    state.adjust(keep(false));
    assert_eq!(state.wallpaper(), shown);
    assert_eq!(account.settle(&mut state), 1);
    assert_eq!((state.wallpaper(), state.setup().keep), (shown, false));
    assert_eq!(on_desktop(&account).0, "nord");
}

#[test]
fn a_kept_wallpaper_is_the_themes_own_again_once_its_theme_is_back() {
    let account = Account::new();
    add_harbor(&account.paths);
    account.apply_theme("harbor", "harbor-west.png");
    let mut state = account.open();
    state.adjust(keep(true));
    account.settle(&mut state);
    assert!(choose(&mut state, "nord"));
    account.settle(&mut state);
    assert!(choose(&mut state, "harbor"));
    state.adjust(SetupEdits {
        tint: Some(true),
        ..SetupEdits::default()
    });
    for _ in 0..2 {
        let harbor = state.entry("harbor").unwrap().theme();
        assert_eq!(state.background_for(harbor), Some("harbor-west.png"));
        assert_eq!(state.selected_background().as_deref(), Some("harbor-west.png"));
        account.settle(&mut state);
    }
    state.adjust(keep(false));
    assert!(state.shows_own_wallpaper());
    account.settle(&mut state);
    assert!(state.shows_own_wallpaper());
    assert_eq!(state.saved().wallpaper().source, None);
}

#[test]
fn a_kept_wallpaper_of_the_theme_chosen_next_is_shown_as_its_own_before_it_is_saved() {
    let account = Account::new();
    add_harbor(&account.paths);
    account.apply_theme("harbor", "harbor-east.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nord"));
    account.settle(&mut state);
    let west = "harbor/harbor-west.png".parse().unwrap();
    assert!(pick(&mut state, &west));
    state.adjust(keep(true));
    account.settle(&mut state);
    assert!(choose(&mut state, "harbor"));
    state.adjust(keep(false));
    for _ in 0..2 {
        let harbor = state.entry("harbor").unwrap().theme();
        assert_eq!(state.background_for(harbor), Some("harbor-west.png"));
        assert!(state.shows_own_wallpaper());
        account.settle(&mut state);
    }
    assert_eq!(state.saved().background(), Some("harbor-west.png"));
}

#[test]
fn a_personal_picture_named_like_the_kept_builtin_stays_selectable() {
    let account = Account::new();
    let nord = crowbar_theme::builtin::nord();
    let store = account.paths.theme_store();
    let file = "signal-feather.png";
    let picture = account.dir.path().join(file);
    draw(&picture, 192);
    store
        .save_custom_theme("Zenith", nord.colors.clone(), nord.appearance, &[])
        .unwrap();
    let harbor = store
        .save_custom_theme("Harbor", nord.colors, nord.appearance, &[picture])
        .unwrap();
    assert_eq!(harbor.backgrounds, [file]);
    assert!(store.shipped_backgrounds(&harbor).is_empty());
    for before_write in [false, true] {
        account.apply_theme("nullkeel-dark", file);
        let mut state = account.open();
        assert!(choose(&mut state, "zenith"));
        let sent = state.next().unwrap();
        state.adjust(keep(true));
        assert!(choose(&mut state, "harbor"));
        assert_eq!(state.selected_background(), None);
        if before_write {
            assert!(background(&mut state, file));
        }
        account.write(&mut state, sent);
        account.settle(&mut state);
        assert_eq!(state.error, None);
        if !before_write {
            assert_eq!(state.selected_background(), None);
            assert_eq!(state.latest().unwrap().selected_background(), None);
            assert!(background(&mut state, file));
            account.settle(&mut state);
        }
        assert_eq!(state.error, None);
        assert_eq!(state.latest().unwrap().selected_background(), Some(file));
        assert!(!state.setup().keep);
    }
}

#[test]
fn returning_to_a_theme_without_its_old_background_cannot_send_a_bare_follow() {
    let account = Account::new();
    let nord = crowbar_theme::builtin::nord();
    let store = account.paths.theme_store();
    add_harbor(&account.paths);
    store
        .save_custom_theme("Zenith", nord.colors, nord.appearance, &[])
        .unwrap();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "zenith"));
    account.settle(&mut state);
    state.adjust(keep(true));
    assert!(choose(&mut state, "harbor"));
    account.settle(&mut state);
    assert!(state.setup().keep);
    assert_eq!(state.selected_background(), None);
    assert!(state.saved().background().is_some());
    let mut theme = appearance::library::open_theme(&account.paths, "harbor").unwrap();
    theme.remove(1).unwrap();
    theme.remove(0).unwrap();
    appearance::library::save_theme(&account.paths, &theme).unwrap();
    account.read(&mut state);
    assert!(state.theme().unwrap().backgrounds.is_empty());
    state.adjust(keep(false));
    let release = state.next().unwrap();
    assert!(choose(&mut state, "nord"));
    assert!(choose(&mut state, "harbor"));
    account.write(&mut state, release);
    account.settle(&mut state);
    assert_eq!(state.error, None);
    assert!(!state.setup().keep);
    assert_eq!(state.saved().theme_id(), "harbor");
    assert_eq!(state.selected_background(), None);
}

#[test]
fn a_wallpaper_kept_on_the_way_through_two_themes_stays_with_the_third() {
    let account = Account::new();
    add_harbor(&account.paths);
    let nord = crowbar_theme::builtin::nord();
    let store = account.paths.theme_store();
    store
        .save_custom_theme("Zenith", nord.colors, nord.appearance, &[])
        .unwrap();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    let kept = state.wallpaper();
    assert!(choose(&mut state, "zenith"));
    let sent = state.next().unwrap();
    assert!(choose(&mut state, "nullkeel-dark"));
    state.adjust(keep(true));
    assert!(choose(&mut state, "harbor"));
    state.adjust(keep(false));
    assert_eq!(state.wallpaper(), kept);
    account.write(&mut state, sent);
    account.settle(&mut state);
    assert_eq!((state.wallpaper(), state.setup().keep), (kept, false));
    assert_eq!(state.saved().theme_id(), "harbor");
}

#[test]
fn a_wallpaper_of_another_theme_goes_with_the_next_theme_unless_it_is_kept() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let sky = account.add("@added/sky.png", 14);
    let mut state = account.open();
    assert!(pick(&mut state, &sky));
    account.settle(&mut state);
    assert!(choose(&mut state, "nord") && choose(&mut state, "nullkeel-light"));
    assert_eq!(state.selected_background().as_deref(), Some("hoarfrost.png"));
    account.settle(&mut state);
    assert_eq!(on_desktop(&account).1.as_deref(), Some("hoarfrost.png"));
}

#[test]
fn a_picture_is_still_needed_until_the_desktop_has_its_pixels() {
    let account = Account::new();
    let [sky, sea] = [("@added/sky.png", 14), ("@added/sea.png", 90)].map(|(name, shade)| account.add(name, shade));
    let mut state = account.open();
    assert!(pick(&mut state, &sky));
    let sent = state.next().unwrap();
    assert!(pick(&mut state, &sea));
    assert!(state.needs(&sky) && state.needs(&sea));
    account.write(&mut state, sent);
    assert!(!state.needs(&sky) && state.needs(&sea));
    account.settle(&mut state);
    assert!(!state.needs(&sea));
}

#[test]
fn a_refusal_names_the_wallpaper_that_went_with_the_theme() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let sky = account.add("@added/sky.png", 14);
    let mut state = account.open();
    for (edited, lost) in [
        (false, "Nord and the wallpaper were"),
        (true, "Nord, the wallpaper and your other changes were"),
    ] {
        assert!(choose(&mut state, "nord") && pick(&mut state, &sky));
        if edited {
            state.edit(|preferences| preferences.reduced_motion ^= true);
        }
        assert!(state.next().is_some());
        refuse(&mut state);
        let reason = format!("{lost} not applied. No space left on device.");
        assert_eq!(state.error.as_deref(), Some(reason.as_str()));
    }
}

fn lock_source(state: &AppearanceState) -> Option<String> {
    let own = state.saved().lock_wallpaper()?;
    own.setup.source.map(|source| source.to_string())
}

#[test]
fn a_lock_screen_that_stopped_following_keeps_what_the_desktop_showed_then() {
    let (account, mut state) = two_themes();
    assert!(state.follow_desktop(false) && !state.follow_desktop(false));
    assert!(background(&mut state, "nightwatch.png"));
    assert_eq!(account.settle(&mut state), 2, "each is a step of Undo of its own");
    let hoarfrost = Some("nullkeel-light/hoarfrost.png");
    assert_eq!(lock_source(&state).as_deref(), hoarfrost);
    assert_eq!(state.selected_background().as_deref(), Some("nightwatch.png"));
    assert!(state.undo());
    account.settle(&mut state);
    assert_eq!(lock_source(&state).as_deref(), hoarfrost);
    assert_eq!(state.selected_background().as_deref(), Some("hoarfrost.png"));
}

#[test]
fn following_and_stopping_again_takes_the_desktops_wallpaper_and_not_the_one_from_before() {
    let (account, mut state) = two_themes();
    let sky = account.add("@added/sky.png", 14);
    account.read(&mut state);
    let choice = Choice::Picture(sky.clone());
    assert!(state.choose_wallpaper_on(WallpaperTarget::Lock, &choice));
    assert!(state.needs(&sky));
    account.settle(&mut state);
    assert_eq!(lock_source(&state), Some(sky.to_string()));
    assert!(state.follow_desktop(true) && state.follow_desktop(false));
    account.settle(&mut state);
    assert_eq!(lock_source(&state).as_deref(), Some("nullkeel-light/hoarfrost.png"));

    assert!(state.choose_wallpaper_on(WallpaperTarget::Lock, &choice) && state.follow_desktop(true));
    assert!(state.lock_screen_follows() && state.undo());
    assert!(!state.lock_screen_follows());
    assert_eq!(
        account.settle(&mut state),
        0,
        "choices that waited together are dropped together"
    );
}

#[test]
fn a_refused_wallpaper_takes_the_lock_screens_copy_of_it_along() {
    let (account, mut state) = two_themes();
    assert!(background(&mut state, "nightwatch.png"));
    let _ = state.next().unwrap();
    assert!(state.follow_desktop(false));
    refuse(&mut state);
    assert!(state.lock_screen_follows());
    let told = state.error.clone().unwrap();
    assert!(told.ends_with("The lock screen wallpaper stays as it was."), "{told}");
    assert_eq!(account.settle(&mut state), 0);

    let _ = background(&mut state, "nightwatch.png");
    let _ = state.next().unwrap();
    assert!(state.choose_wallpaper_on(
        WallpaperTarget::Lock,
        &Choice::Plain(crowbar_theme::wallpaper::Plain::Solid)
    ));
    refuse(&mut state);
    assert_eq!(
        account.settle(&mut state),
        1,
        "a color of its own has nothing to do with the refused wallpaper"
    );
    assert!(!state.lock_screen_follows());
}

#[test]
fn a_lock_screen_wallpaper_chosen_over_an_unseen_change_is_refused() {
    let (account, mut state) = two_themes();
    account.apply(AppearanceChange {
        lock_wallpaper: Some(crowbar_actions::appearance::LockWallpaperChange::Own),
        ..Default::default()
    });
    assert!(state.choose_wallpaper_on(
        WallpaperTarget::Lock,
        &Choice::Plain(crowbar_theme::wallpaper::Plain::Solid)
    ));
    account.settle(&mut state);
    assert_eq!(
        state.error.as_deref(),
        Some("The lock screen wallpaper was not applied. The desktop changed a moment ago, so choose it again.")
    );
    account.read(&mut state);
    assert_eq!(lock_source(&state).as_deref(), Some("nullkeel-light/hoarfrost.png"));
}
