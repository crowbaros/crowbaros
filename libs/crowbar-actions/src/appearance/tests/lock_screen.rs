// SPDX-License-Identifier: MIT

use super::*;
use crowbar_theme::wallpaper::{Dim, SetupEdits, Source};

fn own(choice: &str) -> AppearanceChange {
    AppearanceChange {
        lock_wallpaper: Some(LockWallpaperChange::from(choice.to_owned())),
        ..Default::default()
    }
}

fn dimmed(percent: u8) -> SetupEdits {
    SetupEdits {
        dim: Dim::new(percent),
        ..Default::default()
    }
}

impl Fixture {
    fn lock_pixels(&self) -> Option<Vec<u8>> {
        let store = self.paths.theme_store();
        let bytes = store
            .display_appearance()
            .unwrap()
            .lock_wallpaper_bytes(&store)
            .unwrap()?;
        Some(crowbar_theme::wallpaper::decode(&bytes).unwrap().1.to_vec())
    }

    fn lock_screen(&self) -> LockScreenAppearance {
        get(&self.paths).unwrap().lock_screen
    }

    fn added(&self, name: &str, image: &[u8]) -> String {
        let args = WallpaperAddArgs {
            path: self.picture(name, image),
            generated: false,
        };
        add_wallpaper(&self.paths, &args).unwrap().to_string()
    }
}

fn desktop(shown: &Appearance) -> LockScreenAppearance {
    LockScreenAppearance {
        layout: shown.lock_screen.layout,
        card_timeout: shown.lock_screen.card_timeout,
        card_reveal: shown.lock_screen.card_reveal,
        clock_dim: shown.lock_screen.clock_dim,
        hide_clock: shown.lock_screen.hide_clock,
        follows_desktop: true,
        wallpaper: shown.wallpaper,
        wallpaper_origin: shown.wallpaper_origin,
        wallpaper_revision: shown.wallpaper_revision.clone(),
        wallpaper_choice: shown.wallpaper_choice.clone(),
        wallpaper_adjustments: shown.wallpaper_adjustments,
    }
}

fn settings(shown: Appearance) -> Appearance {
    Appearance {
        revision: 0,
        can_undo: false,
        changed_by_agent: false,
        automation_paused: false,
        ..shown
    }
}

#[test]
fn one_change_sets_the_desktop_and_the_lock_screen_and_one_undo_takes_both_back() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let before = settings(apply(&fx.paths, &theme("nord")).unwrap().appearance);
    let set = fx
        .run(
            "appearance",
            "set",
            json!({
                "theme": "fixture", "wallpaper": "second.png", "lock_layout": "split",
                "lock_wallpaper": "first.png", "lock_adjustments": {"fit": "center", "dim": 25, "tint": true}
            }),
        )
        .unwrap();
    let revision = set["lock_screen"]["wallpaper_revision"].clone();
    assert_eq!(
        set["lock_screen"],
        json!({
            "layout": "split", "card_timeout": "30s", "card_reveal": "both", "clock_dim": 0, "hide_clock": false,
            "follows_desktop": false, "wallpaper": "signal-feather",
            "wallpaper_origin": "bundled", "wallpaper_revision": revision,
            "wallpaper_choice": "fixture/first.png",
            "wallpaper_adjustments": {"fit": "center", "dim": 25, "tint": true}
        }),
        "a filename names a background of the theme this change applies"
    );
    assert_eq!(
        (
            &set["revision"],
            &set["wallpaper_choice"],
            &set["wallpaper_adjustments"]
        ),
        (
            &json!(2),
            &json!("fixture/second.png"),
            &json!({"fit": "fill", "dim": 0, "tint": false})
        )
    );
    assert_eq!(
        set["lock_screen_change"],
        "The lock screen has its own wallpaper now. The lock screen layout is Split now."
    );
    assert_eq!(
        (fx.pixels().unwrap(), fx.lock_pixels().unwrap()),
        (ORANGE.into(), BLUE.into())
    );

    let undone = undo(&fx.paths, Some(2)).unwrap();
    assert_eq!(settings(undone.appearance), before);
    assert_eq!(
        undone.lock_screen_change.unwrap(),
        "The lock screen follows the desktop wallpaper again. The lock screen layout is Centered now."
    );
    undo(&fx.paths, None).unwrap();
    assert_eq!(fx.lock_screen().wallpaper_choice.unwrap(), "fixture/first.png");
    let reset = fx.run("appearance", "reset", json!({})).unwrap();
    assert_eq!(
        (
            &reset["lock_screen"]["layout"],
            &reset["lock_screen"]["follows_desktop"]
        ),
        (&json!("centered"), &json!(true))
    );
    assert_eq!(
        reset["lock_screen_change"],
        "The lock screen follows the desktop wallpaper again. The lock screen layout is Centered now."
    );
}

#[test]
fn card_and_clock_settings_leave_the_wallpaper_alone_and_undo_together() {
    for wallpaper in ["@desktop", "@solid"] {
        let fx = Fixture::new();
        apply(&fx.paths, &own(wallpaper)).unwrap();
        let before = fx.lock_screen();
        let args = json!({
            "lock_card_timeout": "10s", "lock_card_reveal": "mouse", "lock_clock_dim": 50, "lock_hide_clock": true
        });
        let answer = fx.run("appearance", "set", args.clone()).unwrap();
        let mut expected = serde_json::to_value(&before).unwrap();
        expected["card_timeout"] = json!("10s");
        expected["card_reveal"] = json!("mouse");
        expected["clock_dim"] = json!(50);
        expected["hide_clock"] = json!(true);
        assert_eq!(answer["lock_screen"], expected);
        assert_eq!(serde_json::to_value(fx.lock_screen()).unwrap(), expected);
        let change = answer["lock_screen_change"].as_str().unwrap();
        for phrase in ["10 seconds", "mouse", "50%", "clock and date hide"] {
            assert!(change.contains(phrase), "{change}");
        }
        let repeated = fx.run("appearance", "set", args).unwrap();
        assert!(repeated.get("lock_screen_change").is_none());
        assert_eq!(undo(&fx.paths, None).unwrap().appearance.lock_screen, before);
    }
}

#[test]
fn every_wallpaper_action_reaches_the_lock_screen_alone() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &themed("fixture", "first.png")).unwrap();
    let desktop_before = |fx: &Fixture| {
        let shown = get(&fx.paths).unwrap();
        (desktop(&shown), shown.wallpaper_pinned, fx.pixels())
    };
    let unchanged = desktop_before(&fx);
    let photo = fx.picture("photo.png", &ONE_ORANGE_PIXEL_PNG);
    let added = fx.added("Dune.png", &ONE_BLUE_PIXEL_PNG);
    let steps = [
        (
            "adjust",
            json!({"target": "lock", "keep": true}),
            "fixture/first.png",
            "has its own wallpaper now",
        ),
        (
            "adjust",
            json!({"target": "lock", "dim": 40}),
            "fixture/first.png",
            "other adjustments",
        ),
        (
            "set",
            json!({"target": "lock", "background": "second.png"}),
            "fixture/second.png",
            "was changed",
        ),
        (
            "set",
            json!({"target": "lock", "background": "nord/quiet-signal.png"}),
            "nord/quiet-signal.png",
            "was changed",
        ),
        (
            "set",
            json!({"target": "lock", "background": added}),
            "@added/Dune.png",
            "was changed",
        ),
        (
            "set",
            json!({"target": "lock", "background": "@gradient"}),
            "@gradient",
            "was changed",
        ),
        ("pin", json!({"target": "lock", "path": photo}), "", "was changed"),
    ];
    for (act, args, choice, change) in steps {
        let answer = fx.run("wallpaper", act, args.clone()).unwrap();
        let shown = &answer["lock_screen"];
        assert_eq!(shown["follows_desktop"], false, "{args}");
        assert_eq!(shown["wallpaper_choice"].as_str().unwrap_or_default(), choice, "{args}");
        let dim = if args["keep"] == true { 0 } else { 40 };
        assert_eq!(shown["wallpaper_adjustments"]["dim"], dim, "{args}");
        assert!(
            answer["lock_screen_change"].as_str().unwrap().contains(change),
            "{args}"
        );
        assert!(!answer.to_string().contains(fx.root.to_str().unwrap()));
        assert_eq!(desktop_before(&fx), unchanged, "{args}");
    }
    assert_eq!(fx.lock_pixels().unwrap(), ORANGE);
    let pinned = fx.lock_screen();
    assert_eq!(pinned.wallpaper_origin, WallpaperKind::Personal);

    let next = fx.run("wallpaper", "next", json!({})).unwrap();
    assert_eq!(next["wallpaper_choice"], "fixture/second.png");
    assert!(next.get("lock_screen_change").is_none());
    assert_eq!(fx.lock_screen(), pinned);
    let followed = fx.run("wallpaper", "follow", json!({"target": "lock"})).unwrap();
    assert_eq!(followed["lock_screen"]["wallpaper_choice"], "fixture/second.png");
    let again = fx.run("wallpaper", "follow", json!({"target": "lock"})).unwrap();
    assert_eq!(again["revision"], followed["revision"], "it follows already");
    let next = fx.run("wallpaper", "next", json!({"target": "lock"}));
    assert_eq!(next.unwrap_err().kind, ErrorKind::InvalidInput);
    fx.run("wallpaper", "next", json!({})).unwrap();
    let shown = get(&fx.paths).unwrap();
    assert_eq!(shown.lock_screen, desktop(&shown));
    assert_eq!(shown.lock_screen.wallpaper_choice.unwrap(), "fixture/first.png");
}

#[test]
fn a_lock_screen_change_that_makes_no_sense_is_refused_and_saves_nothing() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("fixture")).unwrap();
    let saved = fx.revision();
    for (thing, act, args) in [
        ("appearance", "set", json!({"lock_layout": "right"})),
        ("appearance", "set", json!({"lock_layout": null})),
        ("appearance", "set", json!({"lock_card_timeout": "0s"})),
        ("appearance", "set", json!({"lock_card_timeout": null})),
        ("appearance", "set", json!({"lock_card_reveal": "neither"})),
        ("appearance", "set", json!({"lock_card_reveal": null})),
        ("appearance", "set", json!({"lock_clock_dim": 51})),
        ("appearance", "set", json!({"lock_clock_dim": null})),
        ("appearance", "set", json!({"lock_hide_clock": null})),
        ("appearance", "set", json!({"lock_hide_clock": "true"})),
        ("appearance", "set", json!({"lock_wallpaper": "@pattern"})),
        ("appearance", "set", json!({"lock_wallpaper": "none.png"})),
        ("appearance", "set", json!({"lock_wallpaper": "../first.png"})),
        ("appearance", "set", json!({"lock_adjustments": {}})),
        ("appearance", "set", json!({"lock_adjustments": {"dim": 81}})),
        ("appearance", "set", json!({"lock_adjustments": {"keep": true}})),
        (
            "appearance",
            "set",
            json!({"lock_wallpaper": "@desktop", "lock_adjustments": {"dim": 5}}),
        ),
        ("wallpaper", "set", json!({"target": "both", "background": "@solid"})),
        ("wallpaper", "set", json!({"background": "@desktop"})),
        ("wallpaper", "set", json!({"target": "lock", "background": "@desktop"})),
        (
            "wallpaper",
            "set",
            json!({"target": "lock", "background": "@added/none.png"}),
        ),
        (
            "wallpaper",
            "set",
            json!({"target": "lock", "background": "nord/none.png"}),
        ),
        ("wallpaper", "pin", json!({"target": "lock", "path": "photo.png"})),
        ("wallpaper", "follow", json!({"target": "screen"})),
        ("wallpaper", "adjust", json!({"target": "lock"})),
        ("wallpaper", "adjust", json!({"target": "lock", "keep": false})),
        ("wallpaper", "adjust", json!({"target": "lock", "dim": 90})),
    ] {
        let error = fx.run(thing, act, args.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{thing} {act} {args}");
        assert_eq!(fx.revision(), saved, "{thing} {act} {args}");
    }
    let stale = json!({"lock_layout": "left", "expected_revision": saved.choice().revision() - 1});
    assert_eq!(
        fx.run("appearance", "set", stale).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(fx.revision(), saved);
}

#[test]
fn following_the_desktop_and_an_adjustment_in_one_change_are_refused_for_every_caller() {
    let fx = Fixture::new();
    apply(&fx.paths, &own("@solid")).unwrap();
    let saved = fx.revision();
    let follow = |lock_setup| AppearanceChange {
        lock_setup,
        ..own("@desktop")
    };
    let contradiction = SetupEdits {
        keep: Some(true),
        ..dimmed(5)
    };
    for lock_setup in [dimmed(5), contradiction] {
        let error = apply(&fx.paths, &follow(lock_setup)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.contains("follows the desktop"), "{error}");
        assert_eq!(fx.revision(), saved);
    }
    let kept = SetupEdits {
        keep: Some(true),
        ..Default::default()
    };
    apply(&fx.paths, &follow(kept)).unwrap();
    assert!(fx.lock_screen().follows_desktop, "keep has no meaning here");
}

#[test]
fn a_new_source_for_the_same_picture_is_saved_without_a_word_about_another_wallpaper() {
    let fx = Fixture::new();
    let photo = fx.picture("photo.png", &ONE_BLUE_PIXEL_PNG);
    fx.run("wallpaper", "pin", json!({"target": "lock", "path": photo}))
        .unwrap();
    let pinned = fx.revision();
    let added = fx.added("photo.png", &ONE_BLUE_PIXEL_PNG);
    let named = apply(&fx.paths, &own(&added)).unwrap();
    assert_eq!(named.appearance.lock_screen.wallpaper_choice, Some(added));
    assert_eq!((named.changed, named.lock_screen_change), (true, None));
    let pixel = [0, 0, 0, 255];
    let stale = set_personal_lock_wallpaper(&fx.paths, &pinned, (1, 1), 1, 1, &pixel);
    assert_eq!(stale.unwrap_err().kind, ErrorKind::Conflict);
    let changed = Some("The lock screen wallpaper was changed.");
    for other in ["@solid", "@gradient"] {
        assert_eq!(
            apply(&fx.paths, &own(other)).unwrap().lock_screen_change.as_deref(),
            changed
        );
    }
}

#[test]
fn a_view_of_an_older_lock_screen_cannot_replace_a_newer_choice() {
    let fx = Fixture::new();
    let pin = |shown: &AppearanceRevision, pixel: [u8; 4]| {
        set_personal_lock_wallpaper(&fx.paths, shown, (1, 1), 1, 1, &pixel).map_err(|error| error.kind)
    };
    let follow = |shown: &AppearanceRevision| {
        follow_desktop_wallpaper(&fx.paths, shown)
            .map(drop)
            .map_err(|error| error.kind)
    };
    let following = fx.revision();
    apply(&fx.paths, &motion(false)).unwrap();
    pin(&following, BLUE).unwrap();
    assert_eq!((fx.lock_pixels().unwrap(), fx.pixels()), (BLUE.into(), None));
    let first = fx.revision();
    assert_eq!(pin(&following, ORANGE), Err(ErrorKind::Conflict));

    set_personal_wallpaper(&fx.paths, &first, (1, 1), 1, 1, &ORANGE).unwrap();
    pin(&first, ORANGE).unwrap();
    assert_eq!(follow(&first), Err(ErrorKind::Conflict));
    assert_eq!(pin(&first, BLUE), Err(ErrorKind::Conflict));
    let second = fx.revision();
    apply(&fx.paths, &motion(true)).unwrap();
    follow(&second).unwrap();
    assert!(fx.lock_screen().follows_desktop);
    assert_eq!(fx.pixels().unwrap(), ORANGE);
    assert_eq!(pin(&second, BLUE), Err(ErrorKind::Conflict));

    let shown = fx.revision();
    reset(&fx.paths).unwrap();
    assert_eq!(
        pin(&shown, BLUE),
        Err(ErrorKind::Conflict),
        "a reset ends every older view"
    );
}

#[test]
fn removing_a_picture_leaves_it_on_the_lock_screen_and_never_gives_its_name_away() {
    let fx = Fixture::new();
    let dune = fx.added("Dune.png", &[&ONE_BLUE_PIXEL_PNG[..], b"dune"].concat());
    apply(&fx.paths, &own(&dune)).unwrap();
    let listed = list_wallpapers(&fx.paths).unwrap();
    assert_eq!(listed.shown.as_deref(), Some("nullkeel-dark/signal-feather.png"));
    assert_eq!(listed.lock_screen.as_deref(), Some(dune.as_str()));
    let shown = fx.lock_screen();
    fx.run("wallpaper", "remove", json!({"wallpaper": dune})).unwrap();
    assert_eq!(
        (fx.lock_screen(), fx.lock_pixels().unwrap()),
        (shown.clone(), BLUE.into())
    );
    assert_eq!(list_wallpapers(&fx.paths).unwrap().lock_screen, None);
    assert_eq!(apply(&fx.paths, &own(&dune)).unwrap_err().kind, ErrorKind::InvalidInput);
    let adjusted = AppearanceChange {
        lock_setup: dimmed(10),
        ..Default::default()
    };
    assert_eq!(
        apply(&fx.paths, &adjusted)
            .unwrap()
            .appearance
            .lock_screen
            .wallpaper_choice,
        Some(dune)
    );
    assert_eq!(fx.added("Dune.png", &ONE_ORANGE_PIXEL_PNG), "@added/Dune-2.png");
    apply(&fx.paths, &own("@desktop")).unwrap();
    assert_eq!(
        fx.added("Dune.png", &[&ONE_ORANGE_PIXEL_PNG[..], b"\0"].concat()),
        "@added/Dune-3.png",
        "Undo returns to the first one"
    );
    undo(&fx.paths, None).unwrap();
    assert_eq!(fx.lock_pixels().unwrap(), BLUE);
}

#[test]
fn deleting_a_theme_leaves_its_picture_on_the_lock_screen() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("fixture")).unwrap();
    apply(&fx.paths, &own("first.png")).unwrap();
    let shown = fx.lock_screen();
    let version = fx.paths.theme_store().get_theme("fixture").unwrap().version();
    library::delete_theme(&fx.paths, "fixture", &version).unwrap();
    let after = get(&fx.paths).unwrap();
    assert_ne!(after.theme_id, "fixture");
    assert_eq!((after.lock_screen, fx.lock_pixels().unwrap()), (shown, BLUE.into()));
}

#[test]
fn a_filename_names_the_applied_theme_on_both_even_when_that_theme_was_deleted() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let delete = |id: &str| {
        apply(&fx.paths, &theme(id)).unwrap();
        let version = fx.paths.theme_store().get_theme(id).unwrap().version();
        library::delete_theme(&fx.paths, id, &version).unwrap();
        undo(&fx.paths, None).unwrap();
        assert_eq!(get(&fx.paths).unwrap().theme_id, id);
    };
    let changes = |file: &str| [wallpaper(file), own(file)];

    delete("nord");
    for change in changes("quiet-signal.png") {
        apply(&fx.paths, &change).unwrap();
    }
    let shown = get(&fx.paths).unwrap();
    let choice = Some("nord/quiet-signal.png".to_owned());
    assert_eq!(
        (shown.wallpaper_choice, shown.lock_screen.wallpaper_choice),
        (choice.clone(), choice)
    );
    for change in changes("nord/quiet-signal.png") {
        let change = AppearanceChange {
            wallpaper: change
                .wallpaper
                .map(|_| WallpaperChange::from("nord/quiet-signal.png".to_owned())),
            ..change
        };
        let error = apply(&fx.paths, &change).unwrap_err();
        assert!(error.message.contains("This theme was deleted."), "{error}");
    }

    delete("fixture");
    let saved = fx.revision();
    for change in changes("first.png") {
        let error = apply(&fx.paths, &change).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(error.message.contains("no longer in the library"), "{error}");
    }
    assert_eq!(fx.revision(), saved);
}

#[test]
fn a_reset_says_what_it_did_to_the_lock_screen_even_when_the_desktops_picture_is_damaged() {
    for damaged in [false, true] {
        let fx = Fixture::new();
        fx.save_own_themes();
        fx.pin(ORANGE);
        apply(&fx.paths, &own("@solid")).unwrap();
        if damaged {
            let store = fx.paths.theme_store();
            let picture = store.display_appearance().unwrap().wallpaper_file(&store).unwrap();
            fs::remove_file(&picture).unwrap();
            fs::write(&picture, b"damaged").unwrap();
            assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        }
        let follows = "The lock screen follows the desktop wallpaper again.";
        assert_eq!(reset(&fx.paths).unwrap().lock_screen_change.as_deref(), Some(follows));
        assert_eq!(reset(&fx.paths).unwrap().lock_screen_change, None);
        let owns = "The lock screen has its own wallpaper now.";
        assert_eq!(undo(&fx.paths, None).unwrap().lock_screen_change.as_deref(), Some(owns));
    }
}

#[test]
fn a_desktop_preview_shows_and_keeps_the_lock_screen_as_it_is_saved() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let change = AppearanceChange {
        lock_setup: dimmed(30),
        preferences: PreferenceEdits {
            lock_layout: Some(crowbar_theme::lock_screen::LockScreenLayout::Minimal),
            ..Default::default()
        },
        ..own("nord/quiet-signal.png")
    };
    apply(&fx.paths, &change).unwrap();
    let saved = fx.revision().choice().active_without_path().lock_screen;
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("first.png")).unwrap();
    assert_eq!(trial.active().lock_screen, saved);
    apply(&fx.paths, &own("@solid")).unwrap();
    assert!(
        trial.applies_to(fx.revision().choice()),
        "the lock screen is no part of the preview"
    );
    let kept = trial.apply(&fx.paths, false, || true).unwrap().appearance;
    assert_eq!(kept.theme_id, "fixture");
    assert_eq!(kept.lock_screen.wallpaper_choice.as_deref(), Some("@solid"));
}

#[test]
fn a_lock_screen_picture_that_changes_while_it_is_prepared_is_not_saved() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("fixture")).unwrap();
    let store = fx.paths.theme_store();
    let staged = |choice: &str| {
        let change = LockWallpaperChange::from(choice.to_owned());
        selection::Selection::stage(&fx.paths, None, None, false)
            .unwrap()
            .with_lock_screen(&fx.paths, Some(&change))
            .unwrap()
    };
    let is_current = |staged: &selection::Selection| staged.is_current(&fx.paths, &revision::lock(&fx.paths).unwrap());
    let (named, listed) = (staged("first.png"), staged("fixture/first.png"));
    assert!(is_current(&named) && is_current(&listed));
    apply(&fx.paths, &theme("nord")).unwrap();
    assert!(!is_current(&named), "the name belongs to the theme that was applied");
    assert!(is_current(&listed));
    let file = store
        .resolve_background_path(&store.get_theme("fixture").unwrap(), Some("first.png"))
        .unwrap();
    fs::write(file, ONE_ORANGE_PIXEL_PNG).unwrap();
    assert!(!is_current(&listed));
}

#[test]
fn a_picture_of_the_persons_own_that_changes_while_it_is_prepared_is_not_saved() {
    let fx = Fixture::new();
    let folder = fx.paths.pictures_dir().to_owned();
    for generated in [false, true] {
        let args = WallpaperAddArgs {
            path: fx.picture("coast.png", &ONE_ORANGE_PIXEL_PNG),
            generated,
        };
        let source = add_wallpaper(&fx.paths, &args).unwrap();
        let file = if generated {
            folder.join("Generated")
        } else {
            folder.clone()
        }
        .join(source.file());
        let desktop =
            || selection::Selection::stage(&fx.paths, None, Some(&WallpaperChange::Picture(source.clone())), false);
        let lock_screen = || {
            let change = LockWallpaperChange::Picture(source.clone());
            selection::Selection::stage(&fx.paths, None, None, false)?.with_lock_screen(&fx.paths, Some(&change))
        };
        let is_current =
            |staged: &selection::Selection| staged.is_current(&fx.paths, &revision::lock(&fx.paths).unwrap());
        for stage in [
            &desktop as &dyn Fn() -> Result<selection::Selection, ActionError>,
            &lock_screen,
        ] {
            fs::write(&file, ONE_ORANGE_PIXEL_PNG).unwrap();
            let staged = stage().unwrap();
            assert!(is_current(&staged), "{source}");
            fs::write(&file, ONE_BLUE_PIXEL_PNG).unwrap();
            assert!(!is_current(&staged), "{source} is another picture now");
            fs::write(&file, ONE_ORANGE_PIXEL_PNG).unwrap();
            assert!(is_current(&staged), "{source} is the same picture again");
            fs::rename(&file, fx.root.join("moved.png")).unwrap();
            assert!(!is_current(&staged), "{source} is gone");
        }
    }
}

#[test]
fn a_picture_replaced_while_another_change_is_saved_is_shown_as_it_is_now() {
    let fx = Fixture::new();
    let coast = fx.added("coast.png", &ONE_ORANGE_PIXEL_PNG);
    let file = fx.paths.pictures_dir().join("coast.png");
    let change = AppearanceChange {
        wallpaper: Some(WallpaperChange::from(coast.clone())),
        ..own(&coast)
    };
    let held = revision::lock(&fx.paths).unwrap();
    std::thread::scope(|scope| {
        let choosing = scope.spawn(|| apply(&fx.paths, &change).map(drop));
        std::thread::sleep(std::time::Duration::from_millis(100));
        fs::write(&file, ONE_BLUE_PIXEL_PNG).unwrap();
        drop(held);
        choosing.join().unwrap().unwrap();
    });
    assert_eq!(
        (fx.pixels().unwrap(), fx.lock_pixels().unwrap()),
        (BLUE.into(), BLUE.into())
    );
}

fn any_step() -> impl Strategy<Value = (AppearanceChange, bool)> {
    let pictures = || {
        prop::sample::select(vec![
            "@solid",
            "@gradient",
            "fixture/first.png",
            "fixture/second.png",
            "nord/quiet-signal.png",
        ])
    };
    let desktop = prop_oneof![
        prop::sample::select(vec!["nord", "nullkeel-light", "fixture", "plain"]).prop_map(theme),
        pictures().prop_map(|choice| AppearanceChange {
            wallpaper: Some(WallpaperChange::from(choice.to_owned())),
            ..Default::default()
        }),
        (0_u8..=80, any::<bool>()).prop_map(|(dim, keep)| AppearanceChange {
            setup: SetupEdits {
                keep: Some(keep),
                ..dimmed(dim)
            },
            ..Default::default()
        }),
    ];
    let lock = prop_oneof![
        pictures().prop_map(own),
        Just(own("@desktop")),
        Just(AppearanceChange {
            lock_wallpaper: Some(LockWallpaperChange::Own),
            ..Default::default()
        }),
        (0_u8..=80).prop_map(|dim| AppearanceChange {
            lock_setup: dimmed(dim),
            ..Default::default()
        }),
    ];
    prop_oneof![
        desktop.prop_map(|step| (step, false)),
        lock.prop_map(|step| (step, true))
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn the_desktop_and_its_lock_screen_change_apart_and_undo_together(
        steps in prop::collection::vec(any_step(), 1..8),
    ) {
        let fx = Fixture::new();
        fx.save_own_themes();
        apply(&fx.paths, &theme("nord")).unwrap();
        let look = |fx: &Fixture| (settings(get(&fx.paths).unwrap()), fx.pixels(), fx.lock_pixels());
        for (step, is_lock) in steps {
            let before = look(&fx);
            let changed = apply(&fx.paths, &step).unwrap().changed;
            let after = look(&fx);
            if is_lock {
                let same = Appearance { lock_screen: before.0.lock_screen.clone(), ..after.0.clone() };
                prop_assert_eq!((&same, &after.1), (&before.0, &before.1));
            } else if !before.0.lock_screen.follows_desktop {
                prop_assert_eq!((&after.0.lock_screen, &after.2), (&before.0.lock_screen, &before.2));
            }
            if after.0.lock_screen.follows_desktop {
                prop_assert_eq!(&after.0.lock_screen, &desktop(&after.0));
                prop_assert_eq!(&after.2, &None);
            }
            if step.lock_wallpaper == Some(LockWallpaperChange::Own) && before.0.lock_screen.follows_desktop {
                let shown = LockScreenAppearance { follows_desktop: true, ..after.0.lock_screen.clone() };
                prop_assert_eq!(&shown, &before.0.lock_screen);
                prop_assert_eq!(&after.2, &before.1);
            }
            if changed {
                undo(&fx.paths, None).unwrap();
                prop_assert_eq!(look(&fx), before);
                undo(&fx.paths, None).unwrap();
                prop_assert_eq!(look(&fx), after);
            }
        }
    }
}

#[test]
fn names_of_lock_screen_wallpapers_read_as_wallpaper_set_reads_them() {
    for (name, change) in [
        ("@desktop", LockWallpaperChange::FollowDesktop),
        ("sea.png", LockWallpaperChange::Background("sea.png".into())),
        (
            "@added/sea.png",
            LockWallpaperChange::Picture(Source::Added("sea.png".into())),
        ),
    ] {
        assert_eq!(LockWallpaperChange::from(name.to_owned()), change);
    }
}
