// SPDX-License-Identifier: MIT
use crowbar_actions::appearance::{AppearanceError, AppearancePaths};
use crowbar_theme::{ActiveTheme, Appearance, ThemeStore, extract, images, review};
use std::fmt::Write as _;
use std::path::PathBuf;

/// Applies the theme `id` of `store` with one of its backgrounds or, with none
/// named, the one it already shows or its first, through the appearance
/// actions' library.
pub fn apply_theme(store: &ThemeStore, id: &str, background: Option<&str>) -> Result<ActiveTheme, AppearanceError> {
    crowbar_actions::appearance::apply_theme(&AppearancePaths::from(store), id, background)
}

/// Moves the active theme of `store` on to its next background, through the
/// appearance actions' library.
pub fn cycle_background(store: &ThemeStore) -> Result<ActiveTheme, AppearanceError> {
    crowbar_actions::appearance::cycle_background(&AppearancePaths::from(store))
}

/// A saved design can need application follow-up even though the edit is complete.
pub fn saved_message<T>(
    result: Result<T, AppearanceError>,
    success: impl FnOnce(T) -> String,
) -> Result<String, String> {
    match result {
        Ok(saved) => Ok(success(saved)),
        Err(error @ AppearanceError::ApplicationSync(_)) => Ok(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// Report contrast gaps for the same synthetic scenes as the window, without opening a theme store.
pub fn review_report() -> String {
    let mut report = format!(
        "Automated contrast checks · {} sample scenes · visual review still required",
        review::SCENES.len()
    );
    for review::Variant { name, colors, .. } in review::variants() {
        let checks = review::checks(&colors);
        let failures = checks.iter().filter(|pair| !pair.passes()).collect::<Vec<_>>();
        let _ = write!(
            report,
            "\n\n{name} · {} of {} pairs below target",
            failures.len(),
            checks.len()
        );
        for pair in failures {
            let _ = write!(report, "\n  {pair}");
        }
    }
    report
}

const USAGE: &str = "Usage: --review-themes | --list-themes | --apply-theme ID [BACKGROUND] | --cycle-background | --extract IMAGE NAME dark|light [BACKGROUND ...]";

/// Run the review without requiring a home directory or opening the catalog.
pub fn review_command(args: &[String]) -> Result<String, String> {
    if args == ["--review-themes"] {
        Ok(review_report())
    } else {
        Err(USAGE.into())
    }
}

/// Headless commands use the same store and bounded image pipeline as the UI.
pub fn command(args: &[String], store: &ThemeStore) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("--review-themes") => review_command(args),
        Some("--list-themes") if args.len() == 1 => {
            serde_json::to_string_pretty(&store.list_themes()).map_err(|e| e.to_string())
        }
        Some("--apply-theme") if (2..=3).contains(&args.len()) => saved_message(
            apply_theme(store, &args[1], args.get(2).map(String::as_str)),
            |active| format!("Applied {}", active.theme_name),
        ),
        Some("--cycle-background") if args.len() == 1 => saved_message(cycle_background(store), |active| {
            format!("Background: {}", active.background.unwrap_or_default())
        }),
        Some("--extract") if args.len() >= 4 => {
            let appearance = match args[3].as_str() {
                "dark" => Appearance::Dark,
                "light" => Appearance::Light,
                _ => return Err("Choose dark or light.".into()),
            };
            let pixels = images::load(&PathBuf::from(&args[1]))?;
            let candidates = extract::dominant_colors(pixels.as_raw())?;
            let backgrounds: Vec<_> = std::iter::once(&args[1])
                .chain(args[4..].iter())
                .map(PathBuf::from)
                .collect();
            let theme = crowbar_actions::appearance::save_custom_theme(
                &AppearancePaths::from(store),
                &args[2],
                extract::palette_from_accent(candidates[0], appearance),
                appearance,
                &backgrounds,
                false,
            )
            .map_err(|e| e.to_string())?;
            Ok(format!("Saved {}", theme.id))
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn invalid_commands_do_not_write_preferences() {
        let store = ThemeStore::new(
            PathBuf::from("/nonexistent/crowbaros-test"),
            PathBuf::from("/nonexistent/themes"),
        );
        for args in [
            vec!["--apply-theme", "../escape"],
            vec!["--extract", "image", "name", "other"],
            vec!["--cycle-background", "extra"],
        ] {
            assert!(command(&args.into_iter().map(str::to_owned).collect::<Vec<_>>(), &store).is_err());
        }
        assert!(
            command(&["--list-themes".into()], &store)
                .unwrap()
                .contains("nullkeel-dark")
        );
    }

    struct Home {
        root: PathBuf,
        store: ThemeStore,
    }

    impl Home {
        fn new(xdg_apart: bool) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let root = std::env::temp_dir().join(format!(
                "crowbaros-theme-studio-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(root.join("images")).unwrap();
            let store = ThemeStore::new(root.join("xdg/crowbaros"), root.join("system"));
            let store = if xdg_apart {
                store.with_xdg_config_dir(root.join("apps"))
            } else {
                store
            };
            let home = Self { root, store };
            let backgrounds: Vec<PathBuf> = [("first.bmp", [10, 100, 200]), ("second.bmp", [200, 100, 10])]
                .into_iter()
                .map(|(name, color)| home.image(name, color))
                .collect();
            let colors = crowbar_theme::builtin::nord().colors;
            for (name, backgrounds) in [("Fixture", &backgrounds[..]), ("Plain", &[]), ("Gone", &[])] {
                home.store
                    .save_custom_theme(name, colors.clone(), Appearance::Dark, backgrounds)
                    .unwrap();
            }
            home
        }

        fn image(&self, name: &str, [red, green, blue]: [u8; 3]) -> PathBuf {
            let mut bitmap = b"BM".to_vec();
            for word in [58_u32, 0, 54, 40, 1, 1] {
                bitmap.extend_from_slice(&word.to_le_bytes());
            }
            bitmap.extend_from_slice(&[1, 0, 24, 0]);
            bitmap.extend_from_slice(&[0; 24]);
            bitmap.extend_from_slice(&[blue, green, red, 0]);
            let path = self.root.join("images").join(name);
            std::fs::write(&path, bitmap).unwrap();
            path
        }

        fn without_its_own_path(&self, text: &str) -> String {
            let text = text.replace(&format!("{}/", self.root.display()), "HOME/");
            crowbar_theme::saved_appearance_fixtures::normalize_revision(self.store.config_dir(), text).unwrap()
        }

        fn files(&self) -> BTreeMap<String, Vec<u8>> {
            fn walk(folder: &Path, home: &Home, files: &mut BTreeMap<String, Vec<u8>>) {
                for entry in std::fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path == home.store.appearance_directory() {
                        let choice = crowbar_theme::saved_appearance_fixtures::normalized_choice(&home.store).unwrap();
                        files.insert("active revision".into(), choice);
                        continue;
                    }
                    if path.is_dir() {
                        walk(&path, home, files);
                        continue;
                    }
                    let bytes = match String::from_utf8(std::fs::read(&path).unwrap()) {
                        Ok(text) => home.without_its_own_path(&text).into_bytes(),
                        Err(binary) => binary.into_bytes(),
                    };
                    let name = path.strip_prefix(&home.root).unwrap().to_str().unwrap().to_owned();
                    files.insert(name, bytes);
                }
            }
            let mut found = BTreeMap::new();
            walk(&self.root, self, &mut found);
            found
        }

        fn differs_from(&self, other: &Home) -> Vec<String> {
            let (mine, theirs) = (self.files(), other.files());
            mine.keys()
                .chain(theirs.keys())
                .filter(|name| mine.get(*name) != theirs.get(*name))
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        }

        fn publishes_a_wallpaper(&self) -> bool {
            self.store.wallpaper_info().unwrap().is_some()
        }

        fn told(&self, result: Result<ActiveTheme, String>) -> Result<String, String> {
            result.map(|active| self.without_its_own_path(&serde_json::to_string(&active).unwrap()))
        }

        fn holds(&self, id: &str, background: Option<&str>) -> ActiveTheme {
            crowbar_theme::saved_appearance_fixtures::expect_selection(&self.store, id, background).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Apply(&'static str, Option<&'static str>),
        Cycle,
        RemoveFromDisk(&'static str),
    }

    const STEPS: &[(Step, Result<Option<&str>, &str>)] = &[
        (Step::Apply("fixture", None), Ok(Some("first.bmp"))),
        (Step::Cycle, Ok(Some("second.bmp"))),
        (Step::Cycle, Ok(Some("first.bmp"))),
        (Step::Apply("fixture", Some("second.bmp")), Ok(Some("second.bmp"))),
        (Step::Apply("fixture", None), Ok(Some("second.bmp"))),
        (
            Step::Apply("fixture", Some("third.bmp")),
            Err("This background does not belong to the theme."),
        ),
        (
            Step::Apply("fixture", Some("../escape.bmp")),
            Err("This background does not belong to the theme."),
        ),
        (
            Step::Apply("fixture", Some("")),
            Err("This background does not belong to the theme."),
        ),
        (Step::Apply("missing", None), Err("Theme not found.")),
        (Step::Apply("../escape", None), Err("Theme not found.")),
        (Step::Apply("", None), Err("Theme not found.")),
        (Step::Apply("-a", None), Err("Theme not found.")),
        (Step::Apply("Fixture", None), Err("Theme not found.")),
        (Step::Apply("../escape", Some("../escape.bmp")), Err("Theme not found.")),
        (Step::Apply("missing", Some("../escape.bmp")), Err("Theme not found.")),
        (Step::Apply("fixture", Some("first.bmp")), Ok(Some("first.bmp"))),
        (Step::Apply("plain", None), Ok(None)),
        (Step::Cycle, Err("This theme has no backgrounds.")),
        (
            Step::Apply("plain", Some("first.bmp")),
            Err("This background does not belong to the theme."),
        ),
        (Step::Apply("gone", None), Ok(None)),
        (Step::RemoveFromDisk("gone"), Ok(None)),
        (Step::Cycle, Err("Active theme is missing.")),
        (Step::Apply("gone", None), Err("Theme not found.")),
        (Step::Apply("fixture", None), Ok(Some("first.bmp"))),
    ];

    type Told = Result<ActiveTheme, String>;

    fn each_step(xdg_apart: bool, mut check: impl FnMut(Step, &Home, &Home, Told)) {
        let (asked, expected) = (Home::new(xdg_apart), Home::new(xdg_apart));
        assert_eq!(asked.differs_from(&expected), [""; 0]);
        for (step, after) in STEPS {
            if let Step::RemoveFromDisk(id) = step {
                for home in [&asked, &expected] {
                    std::fs::remove_dir_all(home.store.user_themes_dir().join(id)).unwrap();
                }
                continue;
            }
            let before = asked.files();
            let told = match (after, step) {
                (Ok(background), Step::Apply(id, _)) => Ok(expected.holds(id, *background)),
                (Ok(background), _) => Ok(expected.holds(&expected.store.load_active().theme_id, *background)),
                (Err(refusal), _) => Err(refusal.to_string()),
            };
            check(*step, &asked, &expected, told);
            assert_eq!(asked.differs_from(&expected), [""; 0], "{step:?}");
            match after {
                Ok(background) => {
                    assert_eq!(asked.store.load_active().background.as_deref(), *background, "{step:?}");
                    assert_eq!(asked.publishes_a_wallpaper(), background.is_some(), "{step:?}");
                }
                Err(_) => assert!(asked.files() == before, "{step:?} changed a file"),
            }
        }
    }

    #[test]
    fn the_commands_apply_a_theme_and_cycle_its_background_and_say_what_they_did() {
        for xdg_apart in [false, true] {
            each_step(xdg_apart, |step, asked, _, told| {
                let (args, expected) = match step {
                    Step::Apply(id, background) => (
                        std::iter::once("--apply-theme")
                            .chain([id])
                            .chain(background)
                            .map(str::to_owned)
                            .collect::<Vec<_>>(),
                        told.map(|active| format!("Applied {}", active.theme_name)),
                    ),
                    Step::Cycle => (
                        vec!["--cycle-background".to_owned()],
                        told.map(|active| format!("Background: {}", active.background.unwrap_or_default())),
                    ),
                    Step::RemoveFromDisk(_) => unreachable!(),
                };
                assert_eq!(command(&args, &asked.store), expected, "{step:?}");
            });
        }
    }

    #[test]
    fn the_window_applies_a_theme_and_cycles_its_background_and_is_told_the_active_theme() {
        for xdg_apart in [false, true] {
            each_step(xdg_apart, |step, asked, expected, told| {
                let got = match step {
                    Step::Apply(id, background) => apply_theme(&asked.store, id, background),
                    Step::Cycle => cycle_background(&asked.store),
                    Step::RemoveFromDisk(_) => unreachable!(),
                };
                assert_eq!(
                    asked.told(got.map_err(|e| e.to_string())),
                    expected.told(told),
                    "{step:?}"
                );
            });
        }
    }

    #[test]
    fn a_committed_theme_or_picture_reports_the_app_to_retry_as_a_success() {
        let home = Home::new(false);
        std::fs::create_dir_all(home.store.xdg_config_dir().join("foot/theme.ini")).unwrap();
        for (revision, args) in [
            (1, vec!["--apply-theme".into(), "fixture".into()]),
            (2, vec!["--cycle-background".into()]),
        ] {
            let message = command(&args, &home.store).unwrap();
            assert!(message.contains("Foot") && message.contains("appearance sync"));
            assert_eq!(home.store.display_appearance().unwrap().revision(), revision);
        }
        assert!(command(&["--apply-theme".into(), "missing".into()], &home.store).is_err());
    }

    #[test]
    fn the_window_deletes_the_theme_in_use_and_saves_a_new_one() {
        let (asked, expected) = (Home::new(false), Home::new(false));
        let colors = crowbar_theme::builtin::nord().colors;

        apply_theme(&asked.store, "fixture", None).unwrap();
        expected.holds("fixture", Some("first.bmp"));
        assert_eq!(asked.store.load_active().theme_id, "fixture");
        assert_eq!(asked.differs_from(&expected), [""; 0]);

        let through_actions = asked.told(apply_theme(&asked.store, "nullkeel-dark", None).map_err(|e| e.to_string()));
        assert!(through_actions.is_ok());
        assert_eq!(
            through_actions,
            expected.told(Ok(expected.holds("nullkeel-dark", Some("signal-feather.png"))))
        );
        assert_eq!(asked.differs_from(&expected), [""; 0]);

        for home in [&asked, &expected] {
            home.store.delete_custom_theme("fixture").unwrap();
            let background = home.image("third.bmp", [1, 2, 3]);
            let theme = home
                .store
                .save_custom_theme("Saved Here", colors.clone(), Appearance::Light, &[background])
                .unwrap();
            assert_eq!(theme.id, "saved-here");
        }
        let active = apply_theme(&asked.store, "saved-here", None).unwrap();
        assert_eq!(active.theme_name, "Saved Here");
        assert_eq!(active.background.as_deref(), Some("third.bmp"));
        expected.holds("saved-here", Some("third.bmp"));
        assert_eq!(asked.differs_from(&expected), [""; 0]);
        assert!(asked.publishes_a_wallpaper());
        assert!(!asked.files().keys().any(|name| name.contains("themes/fixture/")));
    }
}
