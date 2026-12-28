// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

fn read(home: &TempHome, args: &[&str]) -> Value {
    let output = home.run(&[args, &["--json"]].concat(), None);
    assert!(output.status.success(), "{args:?} {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn lines(home: &TempHome, args: &[&str]) -> Vec<String> {
    let output = home.run(args, None);
    assert!(output.status.success(), "{args:?} {output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines().map(str::to_owned).collect()
}

#[test]
fn flags_and_json_set_the_same_lock_screen() {
    let flags = TempHome::new("lock-flags");
    let set = [
        "appearance",
        "set",
        "--theme",
        "nord",
        "--lock-layout=split",
        "--lock-card-timeout=1m",
        "--lock-card-reveal",
        "keyboard",
        "--lock-clock-dim",
        "40%",
        "--lock-hide-clock=true",
        "--lock-wallpaper",
        "nullkeel-black/black.png",
        "--lock-fit",
        "center",
        "--lock-dim",
        "20%",
        "--lock-tint=on",
    ];
    let shown = read(&flags, &set)["lock_screen"].clone();
    assert_eq!(
        (
            &shown["layout"],
            &shown["wallpaper_choice"],
            &shown["wallpaper_adjustments"]
        ),
        (
            &json!("split"),
            &json!("nullkeel-black/black.png"),
            &json!({"fit": "center", "dim": 20, "tint": true})
        )
    );
    assert_eq!(shown["card_timeout"], "1m");
    assert_eq!(shown["card_reveal"], "keyboard");
    assert_eq!(shown["clock_dim"], 40);
    assert_eq!(shown["hide_clock"], true);
    let input = TempHome::new("lock-json");
    let change = json!({
        "theme": "nord", "lock_layout": "split", "lock_wallpaper": "nullkeel-black/black.png",
        "lock_card_timeout": "1m", "lock_card_reveal": "keyboard", "lock_clock_dim": 40, "lock_hide_clock": true,
        "lock_adjustments": {"fit": "center", "dim": 20, "tint": true}
    });
    let mut other = read(&input, &["appearance", "set", "--input", &change.to_string()])["lock_screen"].clone();
    assert_ne!(other["wallpaper_revision"], shown["wallpaper_revision"]);
    other["wallpaper_revision"] = shown["wallpaper_revision"].clone();
    assert_eq!(other, shown);
    let followed = read(&flags, &["appearance", "set", "--lock-wallpaper", "@desktop"]);
    assert_eq!(followed["lock_screen"]["follows_desktop"], true);
    for key in ["card_timeout", "card_reveal", "clock_dim", "hide_clock"] {
        assert_eq!(followed["lock_screen"][key], shown[key]);
    }
    let kept = read(&flags, &["appearance", "set", "--lock-hide-clock", "false"]);
    assert_eq!(kept["lock_screen"]["hide_clock"], false);
    assert_eq!(kept["lock_screen"]["clock_dim"], 40);
}

#[test]
fn the_lock_flag_moves_a_wallpaper_command_to_the_lock_screen_and_says_so() {
    let home = TempHome::new("lock-target");
    read(&home, &["theme", "apply", "nord"]);
    let store = home.appearance_paths().theme_store();
    let black = store.get_theme("nullkeel-black").unwrap();
    let photo = home.root.join("portrait.png");
    fs::copy(
        store.resolve_background_path(&black, Some("black.png")).unwrap(),
        &photo,
    )
    .unwrap();
    let photo = photo.to_str().unwrap();
    let before = lines(&home, &["appearance", "get"]);
    for line in ["lock-layout: centered", "lock-follows-desktop: true"] {
        assert!(before.iter().any(|shown| shown == line), "{line}");
    }
    let own = "The lock screen has its own wallpaper now.";
    let changed = "The lock screen wallpaper was changed.";
    let adjusted = "The lock screen wallpaper is shown with other adjustments.";
    for (args, shown, change) in [
        (
            vec!["wallpaper", "adjust", "--lock", "--keep", "on"],
            "lock-dim: 0%",
            own,
        ),
        (
            vec!["wallpaper", "adjust", "--dim", "30", "--lock"],
            "lock-dim: 30%",
            adjusted,
        ),
        (
            vec!["wallpaper", "set", "@solid", "--lock"],
            "lock-wallpaper-choice: @solid",
            changed,
        ),
        (
            vec!["wallpaper", "set", "--lock", "nullkeel-black/black.png"],
            "lock-wallpaper-choice: nullkeel-black/black.png",
            changed,
        ),
        (
            vec!["wallpaper", "pin", photo, "--lock"],
            "lock-wallpaper-origin: personal",
            changed,
        ),
        (
            vec!["wallpaper", "follow", "--lock"],
            "lock-follows-desktop: true",
            "The lock screen follows the desktop wallpaper again.",
        ),
        (
            vec!["wallpaper", "pin", "--lock", "--", photo],
            "lock-follows-desktop: false",
            own,
        ),
        (
            vec!["appearance", "undo"],
            "lock-follows-desktop: true",
            "The lock screen follows the desktop wallpaper again.",
        ),
    ] {
        let after = lines(&home, &args);
        for line in [shown, change] {
            assert!(after.iter().any(|said| said == line), "{args:?} {line} {after:?}");
        }
        let desktop = |lines: &[String]| {
            let of_desktop = |line: &&String| line.starts_with("wallpaper") || line.starts_with("theme");
            lines.iter().filter(of_desktop).cloned().collect::<Vec<_>>()
        };
        assert_eq!(desktop(&after), desktop(&before), "{args:?}");
    }
    read(&home, &["wallpaper", "set", "--lock", "@gradient"]);
    let listed = lines(&home, &["wallpaper", "list"]);
    assert!(listed.contains(&"  @gradient  (lock screen)".to_owned()), "{listed:?}");
}

#[test]
fn a_lock_screen_flag_with_a_bad_value_shows_what_it_takes() {
    let home = TempHome::new("lock-refused");
    for (args, reason) in [
        (
            vec!["appearance", "set", "--lock-layout", "right"],
            "`centered`, `left`, `split`, `minimal`",
        ),
        (
            vec!["appearance", "set", "--lock-layout", "left", "--lock-layout", "split"],
            "only once",
        ),
        (
            vec!["appearance", "set", "--lock-clock-dim", "dark"],
            "--lock-clock-dim <0-50>",
        ),
        (
            vec!["appearance", "set", "--lock-hide-clock", "maybe"],
            "Expected 'true' or 'false'",
        ),
        (vec!["appearance", "set", "--lock-dim", "dark"], "--lock-dim <0-80>"),
        (vec!["appearance", "set", "--lock-tint", "true"], "--lock-tint on|off"),
        (
            vec!["appearance", "set", "--lock-wallpaper", "@desktop", "--lock-dim", "5"],
            "Leave out",
        ),
        (vec!["wallpaper", "adjust", "--lock"], "[--lock]"),
        (
            vec!["wallpaper", "adjust", "--lock", "--lock", "--dim", "5"],
            "[--lock]",
        ),
        (
            vec!["wallpaper", "adjust", "--lock", "--keep", "off"],
            "wallpaper follow",
        ),
        (vec!["wallpaper", "set", "--lock"], "[--lock]"),
        (vec!["wallpaper", "follow", "--desktop"], "[--lock]"),
        (vec!["wallpaper", "pin", "--lock"], "[--lock]"),
        (vec!["wallpaper", "next", "--lock"], "Unexpected argument"),
    ] {
        let output = home.run(&args, None);
        assert!(!output.status.success(), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(reason), "{args:?} {error}");
    }
    assert!(
        home.appearance_paths()
            .theme_store()
            .saved_appearance()
            .unwrap()
            .is_none()
    );
}
