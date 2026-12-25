// SPDX-License-Identifier: MIT

use super::*;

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
    assert_eq!(
        state.error.as_deref(),
        Some("The wallpaper was not applied. The desktop changed a moment ago, so choose it again.")
    );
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
        assert_eq!(
            state.error.as_deref(),
            Some("The wallpaper was not applied. The desktop changed a moment ago, so choose it again.")
        );
        account.read(&mut state);
        assert_eq!(shown(&state), elsewhere.0);
    }
}
