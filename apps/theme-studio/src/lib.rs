// SPDX-License-Identifier: MIT
use crowbar_actions::ActionError;
use crowbar_actions::appearance::{
    self, AppReport, AppearanceChange, AppearancePaths, WallpaperChange,
    library::{self, PictureUse, WorkingTheme},
};
use crowbar_theme::{Appearance, ThemeStore, review};
use std::fmt::Write as _;

/// What to say about a change of the desktop, with any application that still needs attention.
pub fn changed(success: String, applications: AppReport) -> String {
    match applications.warning() {
        Some(warning) => format!("{success}. {warning}"),
        None => success,
    }
}

/// Report contrast gaps for the same synthetic scenes as the window, without opening a theme store.
pub fn review_report() -> String {
    let mut report = format!(
        "Automated contrast checks · {} sample scenes · visual review still required",
        review::SCENES.len()
    );
    for theme in crowbar_theme::builtin_themes() {
        let checks = review::checks(&theme.colors);
        let failures = checks.iter().filter(|pair| !pair.passes()).collect::<Vec<_>>();
        let _ = write!(
            report,
            "\n\n{} · {} of {} pairs below target",
            theme.name,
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

/// Headless commands use the same actions as the window.
pub fn command(args: &[String], store: &ThemeStore) -> Result<String, String> {
    let paths = AppearancePaths::from(store);
    match args.first().map(String::as_str) {
        Some("--review-themes") => review_command(args),
        Some("--list-themes") if args.len() == 1 => {
            serde_json::to_string_pretty(&store.list_themes()).map_err(|e| e.to_string())
        }
        Some("--apply-theme") if (2..=3).contains(&args.len()) => {
            let change = AppearanceChange {
                theme: Some(args[1].clone()),
                wallpaper: args.get(2).cloned().map(WallpaperChange::Background),
                ..Default::default()
            };
            let saved = appearance::apply(&paths, &change).map_err(|e| e.message)?;
            Ok(changed(
                format!("Applied {}", saved.active_theme.theme_name),
                saved.applications,
            ))
        }
        Some("--cycle-background") if args.len() == 1 => {
            let saved = appearance::cycle_background_result(&paths).map_err(|e| e.message)?;
            let background = saved.active_theme.background.unwrap_or_default();
            Ok(changed(format!("Background: {background}"), saved.applications))
        }
        Some("--extract") if args.len() >= 4 => {
            let appearance = match args[3].as_str() {
                "dark" => Appearance::Dark,
                "light" => Appearance::Light,
                _ => return Err("Choose dark or light.".into()),
            };
            extract(&paths, &args[1], &args[2], appearance, &args[4..]).map_err(|e| e.message)
        }
        _ => Err(USAGE.into()),
    }
}

fn extract(
    paths: &AppearancePaths,
    image: &str,
    name: &str,
    appearance: Appearance,
    backgrounds: &[String],
) -> Result<String, ActionError> {
    let absolute = |path: &str| std::path::absolute(path).map_err(|e| ActionError::invalid_input(e.to_string()));
    let mut theme = WorkingTheme::blank();
    name.clone_into(&mut theme.name);
    theme.appearance = appearance;
    theme.picture(paths, &absolute(image)?, PictureUse::Study)?;
    for path in backgrounds {
        theme.picture(paths, &absolute(path)?, PictureUse::Add)?;
    }
    theme.select(0)?;
    let saved = library::save_theme(paths, &theme)?;
    Ok(format!("Saved {}", saved.id().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::ActiveTheme;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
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
        (
            Step::Cycle,
            Err("The applied theme is no longer in the library. Choose a theme first."),
        ),
        (Step::Apply("gone", None), Err("Theme not found.")),
        (Step::Apply("fixture", None), Ok(Some("first.bmp"))),
    ];

    type Told = Result<ActiveTheme, String>;

    fn each_step(xdg_apart: bool, mut check: impl FnMut(Step, &Home, Told)) {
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
            check(*step, &asked, told);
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
            each_step(xdg_apart, |step, asked, told| {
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
    fn extracting_a_picture_saves_a_new_theme_and_leaves_the_desktop_alone() {
        let home = Home::new(false);
        let picture = |name: &str| home.root.join("images").join(name).to_str().unwrap().to_owned();
        let args = |name: &str| {
            vec![
                "--extract".to_owned(),
                picture("first.bmp"),
                name.to_owned(),
                "light".to_owned(),
                picture("second.bmp"),
            ]
        };
        assert_eq!(command(&args("Ocean"), &home.store), Ok("Saved ocean".into()));
        let theme = home.store.get_theme("ocean").unwrap();
        assert_eq!(theme.backgrounds, ["first.bmp", "second.bmp"]);
        assert_eq!(
            theme.colors,
            crowbar_theme::extract::palette_from_accent(0x0a64c8, Appearance::Light)
        );
        assert!(
            command(&args("Ocean"), &home.store)
                .unwrap_err()
                .contains("already exists")
        );
        assert!(home.store.saved_appearance().unwrap().is_none());
    }
}
