// SPDX-License-Identifier: MIT

use super::*;

const MOVED: &str = "The wallpaper was not applied. The desktop changed a moment ago, so choose it again.";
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
    let mut state = account.open();
    pick(&mut state, account.picture());
    let sent = state.next().unwrap();
    assert!(background(&mut state, "nightwatch.png"));
    assert!(choose(&mut state, "nullkeel-light"));
    assert!(!state.pinned());
    account.write(&mut state, sent);
    assert!(!state.pinned());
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
    assert!(state.close_once_saved());
    refuse(&mut state);
    assert_eq!(account.settle(&mut state), 1);
    assert!(!state.saved().preferences().reduced_motion);
    assert!(!state.closes());
    assert!(
        state
            .error
            .as_ref()
            .unwrap()
            .starts_with("Nullkeel Light was not applied.")
    );
    assert!(state.calls_back(), "the page with the reason comes to the front");
    assert!(!state.close_once_saved(), "it closes the next time");
}

#[test]
fn the_window_waits_for_a_picture_that_is_still_being_opened() {
    let account = Account::new();
    account.apply_theme("nord", "signal-feather.png");
    let mut state = account.open();
    assert!(choose(&mut state, "nullkeel-light"));
    let sent = state.next().unwrap();
    let opening = state.open_picture();
    assert!(state.close_once_saved());
    account.write(&mut state, sent);
    assert!(state.next().is_none() && !state.closes());
    state.picture_opened(opening, Ok(account.picture()));
    account.settle(&mut state);
    assert!(state.saved().wallpaper_pinned() && state.closes());

    let opening = state.open_picture();
    assert!(state.close_once_saved());
    state.picture_opened(opening, Err(ActionError::invalid_input("This image is damaged.")));
    assert!(!state.closes());
    assert_eq!(state.error.as_deref(), Some("This image is damaged."));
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
    let mut state = account.open();
    for own in [false, true] {
        if own {
            pick(&mut state, account.picture());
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
            assert!(state.close_once_saved() && state.calls_back());
        }
        assert!(!state.close_once_saved() && !state.calls_back());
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
    let mut state = account.open();
    let own = account.picture();
    pick(&mut state, own.clone());
    account.settle(&mut state);
    let revision = state.saved().revision();
    pick(&mut state, own);
    let sent = state.next().unwrap();
    assert!(state.undo());
    account.write(&mut state, sent);
    assert_eq!(account.settle(&mut state), 0);
    assert_eq!((state.saved().revision(), state.error.as_deref()), (revision, None));
    assert!(state.pinned() && state.undo());
    account.settle(&mut state);
    assert!(!state.pinned());
}

#[test]
fn a_theme_chosen_after_letting_a_picture_go_keeps_the_one_another_program_pinned() {
    fn pinned_elsewhere(account: &Account) -> SavedAppearance {
        let theirs = account.dir.path().join("theirs.png");
        image::RgbaImage::from_pixel(3, 1, image::Rgba([200, 32, 68, 255]))
            .save(&theirs)
            .unwrap();
        account.apply(AppearanceChange {
            wallpaper: Some(WallpaperChange::Personal(PersonalPicture::read(&theirs).unwrap())),
            ..Default::default()
        });
        account.paths.theme_store().display_appearance().unwrap()
    }
    fn light(pinned: bool) -> (Account, AppearanceState) {
        let account = Account::new();
        account.apply_theme("nullkeel-light", "hoarfrost.png");
        if pinned {
            account.pin();
        }
        let state = account.open();
        (account, state)
    }
    fn let_go_and_choose_nord(state: &mut AppearanceState) {
        assert!(choose_nth(state, 0));
        assert!(choose(state, "nord"));
    }
    fn keeps(account: &Account, state: &mut AppearanceState, theirs: &SavedAppearance, case: &str) {
        account.settle(state);
        let saved = account.paths.theme_store().display_appearance().unwrap();
        assert_eq!(saved.theme_id(), "nord", "{case}");
        assert_eq!(saved.wallpaper_info(), theirs.wallpaper_info(), "{case}");
        assert!(state.pinned(), "{case}");
    }

    let (account, mut state) = light(false);
    let theirs = pinned_elsewhere(&account);
    pick(&mut state, account.picture());
    let sent = state.next().unwrap();
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, sent);
    assert!(state.error.as_ref().unwrap().contains(MOVED));
    keeps(&account, &mut state, &theirs, "a picture that came too late");

    let (account, mut state) = light(false);
    pick(&mut state, account.picture());
    assert!(state.next().is_some());
    let_go_and_choose_nord(&mut state);
    refuse(&mut state);
    let theirs = pinned_elsewhere(&account);
    keeps(&account, &mut state, &theirs, "a picture that could not be written");

    let (account, mut state) = light(true);
    let theirs = pinned_elsewhere(&account);
    state.edit(|preferences| preferences.reduced_motion ^= true);
    let sent = state.next().unwrap();
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, sent);
    assert_eq!(state.error.as_deref(), Some(MOVED));
    keeps(&account, &mut state, &theirs, "a picture nobody had seen");

    let (account, mut state) = light(true);
    assert!(choose_nth(&mut state, 0));
    account.settle(&mut state);
    let theirs = pinned_elsewhere(&account);
    assert!(state.undo());
    let undo = state.next().unwrap();
    assert!(state.pinned());
    let_go_and_choose_nord(&mut state);
    account.write(&mut state, undo);
    keeps(&account, &mut state, &theirs, "an Undo that came too late");
}

#[test]
fn choosing_the_wallpaper_on_show_gives_up_a_picture_being_opened() {
    let account = Account::new();
    account.apply_theme("nullkeel-light", "hoarfrost.png");
    let mut state = account.open();
    let opening = state.open_picture();
    assert!(!choose(&mut state, "nullkeel-light") && state.opening_picture());
    assert!(background(&mut state, "hoarfrost.png"));
    assert!(!state.opening_picture());
    state.picture_opened(opening, Ok(account.picture()));
    assert_eq!(account.settle(&mut state), 0);
    assert!(!state.pinned());

    pick(&mut state, account.picture());
    account.settle(&mut state);
    let opening = state.open_picture();
    assert!(state.follow_theme("nullkeel-light"));
    state.picture_opened(opening, Ok(account.picture()));
    account.settle(&mut state);
    assert!(!state.saved().wallpaper_pinned());
}

#[test]
fn a_picture_being_opened_is_given_up_when_the_desktop_turns_out_to_have_changed() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    for (writing, elsewhere) in [(false, "nord"), (true, "warm-paper")] {
        let opening = state.open_picture();
        account.apply_theme(elsewhere, "signal-feather.png");
        if writing {
            state.edit(|preferences| preferences.reduced_motion ^= true);
            account.settle(&mut state);
        } else {
            account.read(&mut state);
        }
        assert_eq!(state.error.as_deref(), Some(MOVED));
        assert!(!state.opening_picture());
        state.picture_opened(opening, Ok(account.picture()));
        account.settle(&mut state);
        assert!(!state.saved().wallpaper_pinned());
        assert_eq!(on_desktop(&account).0, elsewhere);
    }
}

#[test]
fn a_refusal_names_the_picture_that_went_with_the_theme() {
    let account = Account::new();
    account.apply_theme("nullkeel-dark", "signal-feather.png");
    let mut state = account.open();
    for (edited, lost) in [
        (false, "Nord and your picture were"),
        (true, "Nord, your picture and your other changes were"),
    ] {
        pick(&mut state, account.picture());
        assert!(choose(&mut state, "nord"));
        if edited {
            state.edit(|preferences| preferences.reduced_motion ^= true);
        }
        assert!(state.next().is_some());
        refuse(&mut state);
        let reason = format!("{lost} not applied. No space left on device.");
        assert_eq!(state.error.as_deref(), Some(reason.as_str()));
    }
}
