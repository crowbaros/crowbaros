// SPDX-License-Identifier: MIT
use crowbar_actions::appearance::AppearancePaths;
use crowbar_theme::{ActiveTheme, Appearance, ThemeStore, extract, images};
use std::path::PathBuf;

fn appearance_paths(store: &ThemeStore) -> AppearancePaths {
    AppearancePaths::in_dir(store.config_dir().to_path_buf(), store.system_dir().to_path_buf())
        .with_xdg_config_dir(store.xdg_config_dir().to_path_buf())
}

/// Applies the theme `id` of `store` with one of its backgrounds or, with none
/// named, the one it already shows or its first, through the appearance
/// actions' library (ADR 0049).
pub fn apply_theme(store: &ThemeStore, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
    crowbar_actions::appearance::apply_theme(&appearance_paths(store), id, background)
}

/// Moves the active theme of `store` on to its next background, through the
/// appearance actions' library (ADR 0049).
pub fn cycle_background(store: &ThemeStore) -> Result<ActiveTheme, String> {
    crowbar_actions::appearance::cycle_background(&appearance_paths(store))
}

/// Headless commands use the same store and bounded image pipeline as the UI.
pub fn command(args: &[String], store: &ThemeStore) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("--list-themes") if args.len() == 1 => serde_json::to_string_pretty(&store.list_themes()).map_err(|e| e.to_string()),
        Some("--apply-theme") if (2..=3).contains(&args.len()) => {
            let active = apply_theme(store, &args[1], args.get(2).map(String::as_str))?;
            Ok(format!("Applied {}", active.theme_name))
        }
        Some("--cycle-background") if args.len() == 1 => {
            Ok(format!("Background: {}", cycle_background(store)?.background.unwrap_or_default()))
        }
        Some("--extract") if args.len() >= 4 => {
            let appearance = match args[3].as_str() { "dark" => Appearance::Dark, "light" => Appearance::Light,
                _ => return Err("Choose dark or light.".into()) };
            let pixels = images::load(&PathBuf::from(&args[1]))?;
            let candidates = extract::dominant_colors(pixels.as_raw())?;
            let backgrounds: Vec<_> = std::iter::once(&args[1]).chain(args[4..].iter()).map(PathBuf::from).collect();
            for path in &backgrounds { images::load(path)?; }
            let theme = store.save_custom_theme(&args[2], extract::palette_from_accent(candidates[0], appearance), appearance, &backgrounds)?;
            Ok(format!("Saved {}", theme.id))
        }
        _ => Err("Usage: --list-themes | --apply-theme ID [BACKGROUND] | --cycle-background | --extract IMAGE NAME dark|light [BACKGROUND ...]".into()),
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

    #[test]
    fn the_appearance_actions_work_on_the_store_theme_studio_was_given() {
        let root = PathBuf::from("/nonexistent/crowbaros-test");
        let system = root.join("system");
        let mut stores = vec![
            ThemeStore::new(root.join("xdg/crowbaros"), system.clone()),
            ThemeStore::new(root.join("xdg/crowbaros/"), system.clone()),
            ThemeStore::new(root.join("not-named-for-the-desktop"), system.clone()),
            ThemeStore::new(root.join("xdg/crowbaros"), system.clone()).with_xdg_config_dir(root.join("elsewhere")),
            ThemeStore::new(root.join("plain"), system.clone()).with_xdg_config_dir(root.join("xdg")),
            ThemeStore::new(PathBuf::from("/crowbaros"), system.clone()),
            ThemeStore::new(PathBuf::from("crowbaros"), system),
        ];
        stores.extend(ThemeStore::for_user().ok());
        for (at, store) in stores.iter().enumerate() {
            let through = appearance_paths(store).theme_store();
            assert!(
                through.config_dir() == store.config_dir()
                    && through.system_dir() == store.system_dir()
                    && through.xdg_config_dir() == store.xdg_config_dir()
                    && format!("{through:?}") == format!("{store:?}"),
                "store {at} reaches the actions with other directories"
            );
        }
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
            text.replace(&format!("{}/", self.root.display()), "HOME/")
        }

        fn files(&self) -> BTreeMap<String, Vec<u8>> {
            fn walk(folder: &Path, home: &Home, files: &mut BTreeMap<String, Vec<u8>>) {
                for entry in std::fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        walk(&path, home, files);
                        continue;
                    }
                    let bytes = std::fs::read(&path).unwrap();
                    let bytes = if path.file_name().unwrap() == crowbar_theme::wallpaper::FILE_NAME {
                        let (info, pixels) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
                        [format!("{}x{} ", info.width, info.height).as_bytes(), pixels].concat()
                    } else {
                        match String::from_utf8(bytes) {
                            Ok(text) => home.without_its_own_path(&text).into_bytes(),
                            Err(binary) => binary.into_bytes(),
                        }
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
            self.store
                .config_dir()
                .join(crowbar_theme::wallpaper::FILE_NAME)
                .is_file()
        }

        fn told(&self, result: Result<ActiveTheme, String>) -> Result<String, String> {
            result.map(|active| self.without_its_own_path(&serde_json::to_string(&active).unwrap()))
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

    fn each_step(xdg_apart: bool, mut check: impl FnMut(Step, &Home, &Home) -> Result<(), String>) {
        let (asked, reference) = (Home::new(xdg_apart), Home::new(xdg_apart));
        assert_eq!(asked.differs_from(&reference), [""; 0]);
        for (step, after) in STEPS {
            if let Step::RemoveFromDisk(id) = step {
                for home in [&asked, &reference] {
                    std::fs::remove_dir_all(home.store.user_themes_dir().join(id)).unwrap();
                }
                continue;
            }
            let before = asked.files();
            let result = check(*step, &asked, &reference);
            assert_eq!(asked.differs_from(&reference), [""; 0], "{step:?}");
            match after {
                Ok(background) => {
                    assert_eq!(result, Ok(()), "{step:?}");
                    assert_eq!(asked.store.load_active().background.as_deref(), *background, "{step:?}");
                    assert_eq!(asked.publishes_a_wallpaper(), background.is_some(), "{step:?}");
                }
                Err(refusal) => {
                    assert_eq!(result, Err(refusal.to_string()), "{step:?}");
                    assert!(asked.files() == before, "{step:?} changed a file");
                }
            }
        }
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "compares Theme Studio with what crowbar-theme does on its own"
    )]
    fn the_commands_apply_and_cycle_through_the_actions_as_crowbar_theme_does_itself() {
        for xdg_apart in [false, true] {
            each_step(xdg_apart, |step, asked, reference| {
                let (args, expected) = match step {
                    Step::Apply(id, background) => (
                        std::iter::once("--apply-theme")
                            .chain([id])
                            .chain(background)
                            .map(str::to_owned)
                            .collect::<Vec<_>>(),
                        images::apply(&reference.store, id, background)
                            .map(|active| format!("Applied {}", active.theme_name)),
                    ),
                    Step::Cycle => (
                        vec!["--cycle-background".to_owned()],
                        images::cycle(&reference.store)
                            .map(|active| format!("Background: {}", active.background.unwrap_or_default())),
                    ),
                    Step::RemoveFromDisk(_) => unreachable!(),
                };
                let said = command(&args, &asked.store);
                assert_eq!(said, expected, "{step:?}");
                said.map(drop)
            });
        }
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "compares Theme Studio with what crowbar-theme does on its own"
    )]
    fn the_window_applies_through_the_actions_as_crowbar_theme_does_itself() {
        for xdg_apart in [false, true] {
            each_step(xdg_apart, |step, asked, reference| {
                let (got, expected) = match step {
                    Step::Apply(id, background) => (
                        apply_theme(&asked.store, id, background),
                        images::apply(&reference.store, id, background),
                    ),
                    Step::Cycle => (cycle_background(&asked.store), images::cycle(&reference.store)),
                    Step::RemoveFromDisk(_) => unreachable!(),
                };
                let (got, expected) = (asked.told(got), reference.told(expected));
                assert_eq!(got, expected, "{step:?}");
                got.map(drop)
            });
        }
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "compares Theme Studio with what crowbar-theme does on its own"
    )]
    fn the_window_deletes_the_theme_in_use_and_saves_a_new_one_as_it_did_with_crowbar_theme() {
        type Apply = fn(&ThemeStore, &str, Option<&str>) -> Result<ActiveTheme, String>;
        let (asked, reference) = (Home::new(false), Home::new(false));
        let homes: [(&Home, Apply); 2] = [(&asked, apply_theme), (&reference, images::apply)];
        let colors = crowbar_theme::builtin::nord().colors;

        for (home, apply) in homes {
            apply(&home.store, "fixture", None).unwrap();
            assert_eq!(home.store.load_active().theme_id, "fixture");
        }
        assert_eq!(asked.differs_from(&reference), [""; 0]);

        let [through_actions, through_crowbar_theme] =
            homes.map(|(home, apply)| home.told(apply(&home.store, "nullkeel-dark", None)));
        assert!(through_actions.is_ok());
        assert_eq!(through_actions, through_crowbar_theme);
        assert_eq!(asked.differs_from(&reference), [""; 0]);

        for (home, apply) in homes {
            home.store.delete_custom_theme("fixture").unwrap();
            let background = home.image("third.bmp", [1, 2, 3]);
            let theme = home
                .store
                .save_custom_theme("Saved Here", colors.clone(), Appearance::Light, &[background])
                .unwrap();
            let active = apply(&home.store, &theme.id, None).unwrap();
            assert_eq!(active.theme_name, "Saved Here");
            assert_eq!(active.background.as_deref(), Some("third.bmp"));
        }
        assert_eq!(asked.differs_from(&reference), [""; 0]);
        assert!(asked.publishes_a_wallpaper());
        assert!(!asked.files().keys().any(|name| name.contains("themes/fixture/")));
    }
}
