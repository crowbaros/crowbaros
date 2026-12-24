// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, resize, says, tree, typed};
use crate::ui::{Action, Page, import};
use crowbar_actions::appearance::library::{self, LibraryTheme, ThemeOrigin, open_theme, save_theme};
use gpui::{Focusable, Role, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn palette(desk: &Desk) -> PathBuf {
    let root = desk.dir.path().join("palette");
    fs::create_dir_all(root.join("backgrounds")).unwrap();
    let file = root.join("colors.toml");
    let text = include_str!("../../../../../libs/crowbar-actions/src/appearance/library/tests/omarchy/colors.toml");
    fs::write(&file, text).unwrap();
    for (name, color) in [("2.png", [45, 180, 201]), ("1.png", [55, 50, 123])] {
        image::RgbImage::from_pixel(10, 6, image::Rgb(color))
            .save(root.join("backgrounds").join(name))
            .unwrap();
    }
    file
}

fn personal(desk: &Desk) -> usize {
    let mine = |entry: &&LibraryTheme| entry.origin == ThemeOrigin::Personal;
    desk.store.library().iter().filter(mine).count()
}

#[track_caller]
fn import_file(cx: &mut VisualTestContext, file: Option<&Path>) {
    if tree(cx).find(Role::Button, "Choose file…").is_none() {
        keys(cx, "ctrl-p");
    }
    click(cx, Role::Button, "Choose file…");
    pick(cx, file);
}

#[gpui::test]
fn an_omarchy_theme_opens_as_a_new_theme_with_its_report_and_leaves_open_work_alone(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = palette(&desk);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    click(cx, Role::Button, "Import");
    import_file(cx, None);
    read(&studio, cx, |s| assert!(matches!(s.page, Some(Page::Import(_)))));
    import_file(cx, Some(&file));
    read(&studio, cx, |s| {
        let theme = s.theme().unwrap();
        assert_eq!((theme.name.as_str(), theme.id()), ("Estuary", None));
        assert_eq!(theme.colors().accent, 0x8edced);
        assert_eq!(theme.pictures().len(), 2);
        assert_eq!(s.kept[0].theme.name, "Bay");
        assert!(s.dirty() && s.page.is_none());
    });
    cx.update(|w, cx| assert!(studio.read(cx).name.read(cx).focus_handle(cx).is_focused(w)));
    click(cx, Role::Button, "What was imported");
    for words in ["Estuary", "Sunrise collective", "splash_accent"] {
        says(cx, words);
    }
    assert_eq!(personal(&desk), 0);
    typed(cx, "");
    keys(cx, "ctrl-s");
    fs::remove_dir_all(file.parent().unwrap()).unwrap();
    choose(&studio, cx, "nord");
    choose(&studio, cx, "estuary");
    read(&studio, cx, |s| {
        assert!(s.session.as_ref().unwrap().report.is_none());
        assert_eq!(s.theme().unwrap().pictures().len(), 2);
    });
    assert!(
        desk.store
            .get_theme("estuary")
            .unwrap()
            .credits
            .unwrap()
            .contains("Sunrise collective")
    );
    desk.untouched();
}

#[gpui::test]
fn every_local_format_opens_and_a_bad_file_says_what_to_choose(cx: &mut TestAppContext) {
    macro_rules! sample {
        ($path:literal) => {
            include_str!(concat!(
                "../../../../../libs/crowbar-actions/src/appearance/library/tests/",
                $path
            ))
        };
    }
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    for (name, text, title) in [
        ("light.YML", sample!("base16/light.yml"), "Linen"),
        ("lagoon.yaml", sample!("base24/lagoon.yaml"), "Blue Lagoon"),
        ("harbor.ghostty", sample!("ghostty/harbor.ghostty"), "Harbor Light"),
    ] {
        let file = desk.dir.path().join(name);
        fs::write(&file, text).unwrap();
        import_file(cx, Some(&file));
        read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, title));
    }
    let bad = desk.dir.path().join("notes.txt");
    fs::write(&bad, "text").unwrap();
    import_file(cx, Some(&bad));
    says(
        cx,
        "Choose a Ghostty theme, an Omarchy colors.toml or a Base16 or Base24 YAML file.",
    );
    let shown = tree(cx);
    assert!(shown.assert_visible(Role::Button, "Choose file…").focused);
    keys(cx, "escape");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Harbor Light"));
    assert_eq!(personal(&desk), 0);
}

#[gpui::test]
fn a_github_address_is_checked_and_a_wrong_one_stays_for_correction(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "From GitHub");
    assert!(tree(cx).assert_visible(Role::Button, "Import").disabled);
    cx.update(|w, cx| {
        let Some(Page::Import(page)) = &studio.read(cx).page else {
            panic!()
        };
        page.repository.read(cx).focus_handle(cx).focus(w, cx);
    });
    typed(cx, "https://example.org/owner/theme");
    keys(cx, "enter");
    says(cx, "github.com");
    let field = tree(cx).assert_visible(Role::TextInput, "Repository address").clone();
    assert!(field.focused && field.value.as_deref() == Some("https://example.org/owner/theme"));
    keys(cx, "backspace");
    read(&studio, cx, |s| assert!(!s.error));
    keys(cx, "escape");
    read(&studio, cx, |s| assert!(s.page.is_none()));
    desk.untouched();
}

#[gpui::test]
fn a_download_opens_its_theme_and_a_cancelled_one_never_does(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = palette(&desk);
    let (studio, cx) = desk.open(cx);
    for cancel in [true, false] {
        keys(cx, "ctrl-p");
        let source = file.clone();
        let (tx, rx) = async_channel::bounded(1);
        cx.update(|w, cx| {
            studio.update(cx, |s, cx| {
                let read = move |_: &str, cancelled: &dyn Fn() -> bool| {
                    tx.try_send(cancelled()).unwrap();
                    library::import_palette(&source, None)
                };
                import::fetch(s, read, w, cx);
                if cancel {
                    s.execute(Action::Back, w, cx);
                }
            });
        });
        cx.run_until_parked();
        assert_eq!(rx.try_recv().unwrap(), cancel);
        read(&studio, cx, |s| {
            assert!(s.page.is_none());
            assert_eq!(s.theme().unwrap().name == "Estuary", !cancel);
        });
    }
    assert_eq!(personal(&desk), 0);
}

#[gpui::test]
fn export_shows_what_it_writes_and_waits_for_a_second_choice(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let picture = desk.picture("private.png", [18, 120, 112]);
    desk.save("Fjord", &[picture]);
    let target = desk.dir.path().join("Shared");
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "fjord");
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Export…");
    for wrong in ["", "studio@example.org", "/private/photo"] {
        keys(cx, "ctrl-a");
        typed(cx, wrong);
        keys(cx, "enter");
        assert!(!cx.did_prompt_for_new_path(), "{wrong}");
        assert!(
            tree(cx).controls.iter().any(
                |item| item.role == Role::Status && item.name.contains("credit") || item.name.contains("addresses")
            )
        );
    }
    keys(cx, "ctrl-a");
    typed(cx, "Bay");
    click(cx, Role::RadioButton, "CC0 1.0");
    click(cx, Role::Button, "Choose folder…");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    says(cx, "Export “Fjord”");
    says(cx, &target.display().to_string());
    says(cx, "Stays private");
    assert!(!target.exists());
    keys(cx, "escape");
    keys(cx, "enter");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    click(cx, Role::Button, "Export");
    says(cx, "Exported “Fjord”");
    let text = fs::read_to_string(target.join("theme.json")).unwrap();
    assert!(!text.contains("private"));
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&saved["author"], &saved["license"]),
        (&"Bay".into(), &"CC0-1.0".into())
    );
    assert!(!target.join("wallpapers").exists());
    keys(cx, "escape");
    read(&studio, cx, |s| assert!(s.page.is_none() && !s.dirty()));
    desk.untouched();
}

#[gpui::test]
fn export_waits_for_a_save_a_public_name_and_the_latest_version(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Harbor: Night", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "harbor-night");
    keys(cx, "ctrl-shift-e");
    says(cx, "Remove “:” to export.");
    typed(cx, "Bay");
    press(&studio, cx, Key::More);
    assert!(tree(cx).assert_visible(Role::MenuItem, "Export…").disabled);
    keys(cx, "escape ctrl-shift-e");
    says(cx, "Save the theme before exporting it.");
    keys(cx, "ctrl-s");
    keys(cx, "ctrl-shift-e");
    typed(cx, "Sea");
    keys(cx, "enter");
    let target = desk.dir.path().join("Blue");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    let mut other = open_theme(&desk.paths, "harbor-night").unwrap();
    other.name = "Ocean".into();
    save_theme(&desk.paths, &other).unwrap();
    resize(cx, 360., 300.);
    keys(cx, "enter");
    says(cx, "changed");
    assert!(!target.exists());
}
