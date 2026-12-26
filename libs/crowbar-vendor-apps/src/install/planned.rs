use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::apply::{Checked, Fetched, Preflight, fetch_checked, preflight_install};
use super::claims::For;
use super::lifecycle::{Lookup, Missed, Newer, look_up, put};
use super::side_by_side::side_by_side;
use super::{AsRoot, Context, installed, label, packages, refuse_systems_root, unmet_packages, void_apps_but};
use crate::format::appimage::AppImage;
use crate::output::Output;
use crate::store::{AppImageVersion, Record};
use crate::{journal, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::OnProgress;
use crowbar_actions::software::installed_versions;
use crowbar_actions::vendor_apps::{PlannedApp, PlannedUpdates, PutInPlace, VendorAppCheckItem, VendorAppCheckStatus};
use crowbar_ipc::package_use::{PackageFiles, UseSearch};

pub(crate) struct Planned {
    cx: Context,
    apps: Vec<PlannedApp>,
    ready: Vec<Ready>,
    alone: Vec<VendorAppCheckItem>,
    missed: Vec<VendorAppCheckItem>,
    reached_a_vendor: bool,
    fetched: Mutex<BTreeMap<usize, Fetched>>,
}

struct Ready {
    newer: Newer,
    record: Record,
    checked: Checked,
}

pub(crate) fn plan_updates(cx: Context, root_helper_socket: &Path, on: OnProgress<'_>) -> Result<Planned, ActionError> {
    refuse_systems_root()?;
    let out = Output::Reported(on);
    let installed = {
        let _lock = journal::lock(&cx.home, &out).map_err(ActionError::io)?;
        cx.home.installed().map_err(ActionError::io)?
    };
    let mut planned = Planned {
        cx,
        apps: Vec::new(),
        ready: Vec::new(),
        alone: Vec::new(),
        missed: Vec::new(),
        reached_a_vendor: false,
        fetched: Mutex::default(),
    };
    let looked_up = side_by_side(installed.into_iter().collect(), |(name, record)| {
        let found = look_up(&planned.cx, root_helper_socket, &name, &record);
        let reached = matches!(found, Ok(Lookup::Newer(_) | Lookup::UpToDate { .. }));
        let found = found.and_then(|found| planned.get_ready(&name, record, found, &out));
        (name, reached, found)
    });
    for (name, reached, found) in looked_up {
        planned.reached_a_vendor |= reached;
        match found {
            Ok(Some(Waits::ForEverything(app, ready))) => {
                planned.apps.push(app);
                planned.ready.push(*ready);
            }
            Ok(Some(Waits::Alone(app))) => planned.alone.push(app),
            Ok(None) => {}
            Err(missed) => {
                planned.missed.push(VendorAppCheckItem {
                    label: label(&planned.cx, &name),
                    name,
                    status: missed.status(),
                    release: None,
                    version: None,
                    message: Some(ActionError::from(missed).message),
                    running: Vec::new(),
                    download: None,
                });
            }
        }
    }
    Ok(planned)
}

enum Waits {
    ForEverything(PlannedApp, Box<Ready>),
    Alone(VendorAppCheckItem),
}

impl Planned {
    fn get_ready(&self, name: &str, record: Record, found: Lookup, out: &Output<'_>) -> Result<Option<Waits>, Missed> {
        let Lookup::Newer(newer) = found else {
            return Ok(None);
        };
        let recipe = newer.found.download().map_err(ActionError::invalid_input)?;
        let from = newer.reported.as_ref().ok();
        let from = from.map(|line| version::number(line).unwrap_or(line).to_string());
        if let Some(why) = newer.why_alone() {
            return Ok(Some(Waits::Alone(VendorAppCheckItem {
                name: name.to_string(),
                label: label(&self.cx, name),
                status: VendorAppCheckStatus::Available,
                version: from,
                message: Some(why.into()),
                running: Vec::new(),
                download: newer.release.size_told(),
                release: Some(newer.release.tag),
            })));
        }
        let checked = match preflight_install(
            &self.cx,
            &newer.found,
            &newer.release,
            &newer.machine,
            Some(&record),
            out,
        )? {
            Preflight::Proceed(checked) => checked,
            Preflight::Skipped(_) => return Ok(None),
        };
        let app = PlannedApp {
            name: name.to_string(),
            label: label(&self.cx, name),
            from,
            release: newer.release.tag.clone(),
            download: newer.release.size_told(),
            packages: unmet_packages(recipe, out),
        };
        let ready = Ready {
            newer: *newer,
            record,
            checked,
        };
        Ok(Some(Waits::ForEverything(app, Box::new(ready))))
    }

    fn fetched(&self) -> MutexGuard<'_, BTreeMap<usize, Fetched>> {
        self.fetched.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl PlannedUpdates for Planned {
    fn apps(&self) -> &[PlannedApp] {
        &self.apps
    }

    fn reached_a_vendor(&self) -> bool {
        self.reached_a_vendor
    }

    fn missed(&self) -> &[VendorAppCheckItem] {
        &self.missed
    }

    fn alone(&self) -> &[VendorAppCheckItem] {
        &self.alone
    }

    fn note_packages(&self, app: usize) -> Result<(), ActionError> {
        let app = &self.apps[app];
        packages::note(&self.cx, &app.name, For::Update, &app.packages)
    }

    fn settle_packages(&self) -> Result<(), ActionError> {
        let apps: Vec<&str> = self.apps.iter().map(|app| app.name.as_str()).collect();
        packages::settle(&self.cx, &apps, &installed_versions()?).map_err(ActionError::io)
    }

    fn fetch(&self, app: usize, on: OnProgress<'_>, given_up: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError> {
        let Ready { newer, checked, .. } = &self.ready[app];
        let out = Output::Reported(on);
        let fetched = fetch_checked(&self.cx, &newer.found, &newer.release, checked.clone(), given_up, &out)?;
        self.fetched().insert(app, fetched);
        Ok(())
    }

    fn put(&self, app: usize, on: OnProgress<'_>) -> Result<PutInPlace, ActionError> {
        let ready = &self.ready[app];
        let fetched = self.fetched().remove(&app);
        let fetched = fetched.ok_or_else(|| ActionError::internal("It was not downloaded."))?;
        put(
            &self.cx,
            &ready.newer.found,
            &ready.newer.release,
            &ready.record,
            &AsRoot::default(),
            &fetched,
            &Output::Reported(on),
        )
    }

    fn uses(&self, packages: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
        in_use(&self.cx, packages)
    }
}

fn in_use(cx: &Context, unneeded: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
    if unneeded.is_empty() {
        return Ok(BTreeSet::new());
    }
    let _lock = journal::lock(&cx.home, &Output::Discard).map_err(ActionError::io)?;
    journal::refuse_while_any_kept(&cx.home).map_err(ActionError::io)?;
    let mut search = UseSearch::new(unneeded);
    let mut used = packages::noted_or_claimed(cx).map_err(ActionError::io)?;
    for (name, record) in cx.home.installed().map_err(ActionError::io)? {
        let unread = |e: String| ActionError::io(format!("{name}: {e}"));
        let found = installed::recipe_of(cx, &name, Some(&record)).ok().flatten();
        let is_of_an_own_recipe = record.recipe.starts_with(&cx.places.person);
        let is_known_by_crowbaros = found.as_ref().is_some_and(|found| !found.mine) && !is_of_an_own_recipe;
        if let Some(recipe) = found.as_ref().and_then(|found| found.entry.download()) {
            used.extend(recipe.void_packages().iter().cloned());
        }
        used.extend(record.packages);
        let made = record.creates.iter().map(|path| cx.home.join(Path::new(path)));
        for path in std::iter::once(cx.home.app(&name)).chain(made) {
            let path = match path.canonicalize() {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                path => path.map_err(|e| unread(e.to_string()))?,
            };
            search
                .tree(Path::new("/"), &path, &[])
                .map_err(|e| unread(e.to_string()))?;
        }
        let Some(image) = &record.appimage else {
            continue;
        };
        match image.version {
            AppImageVersion::Entry(_) => AppImage::open(&cx.home.app(&name).join(&image.file))
                .and_then(|image| image.search(&mut search))
                .map_err(unread)?,
            AppImageVersion::Release(_) if !is_known_by_crowbaros => {
                let named = unneeded.iter().filter(|(_, files)| files.is_used_by_name());
                used.extend(named.map(|(package, _)| package.clone()));
            }
            AppImageVersion::Release(_) => {}
        }
    }
    let void_apps = void_apps_but(cx, None).map_err(ActionError::io)?;
    used.extend(void_apps.iter().flat_map(|found| found.entry.void_packages().to_vec()));
    used.extend(search.used());
    used.retain(|package| unneeded.contains_key(package));
    Ok(used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::appimage::tests::{Part, appimage};
    use crate::install::claims::{self, Claim};
    use crate::store::{AppImageRecord, Home};
    use crowbar_actions::vendor_apps::catalog::INSTALL_RECORD;
    use crowbar_actions::vendor_apps::recipe::Places;
    use std::fs;
    use tempfile::TempDir;

    const RECIPE: &str = "description = \"An app\"\nupdates_itself = false\nformat = \"tarball\"\nversion = [\"app\", \"--version\"]\n\n[origin]\ngithub = \"example/app\"\n\n[assets]\nx86_64 = \"app.tar.gz\"\n\n[checksum]\nsource = \"github-digest\"\n\n[links]\napp = \"app\"\n";
    const APPIMAGE: &str = "description = \"An app\"\nupdates_itself = false\nformat = \"appimage\"\n\n[origin]\ngithub = \"example/app\"\n\n[assets]\nx86_64 = \"app.AppImage\"\n\n[checksum]\nsource = \"github-digest\"\n";
    const DWARFS: &str = "\n[desktop]\nterminal = \"App\"\nicon_file = \"app.png\"\n";

    struct Apps {
        _dir: TempDir,
        cx: Context,
    }

    impl Apps {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = Home::at(dir.path());
            let places = Places {
                person: home.recipes(),
                shipped: dir.path().join("shipped"),
            };
            fs::create_dir_all(&places.person).unwrap();
            fs::create_dir_all(&places.shipped).unwrap();
            let cx = Context {
                home,
                places,
                arch: "x86_64",
                musl: false,
            };
            Self { _dir: dir, cx }
        }

        fn install(&self, name: &str, files: &[(&str, &[u8])], change: impl FnOnce(&mut Record)) {
            let app = self.cx.home.app(name);
            fs::create_dir_all(&app).unwrap();
            for (path, bytes) in files {
                let path = app.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, bytes).unwrap();
            }
            let mut record = crate::journal::tests::record("1");
            change(&mut record);
            fs::write(app.join(INSTALL_RECORD), serde_json::to_string(&record).unwrap()).unwrap();
        }

        fn in_use(&self) -> Result<Vec<String>, String> {
            let packages = ["nss", "gtk", "tool", "named", "old-kernel"].map(|name| {
                let files = match name {
                    "tool" => PackageFiles::parse("/usr/bin/tool", ""),
                    "old-kernel" => PackageFiles::default(),
                    name => PackageFiles::parse(&format!("/usr/lib/lib{name}.so.3"), ""),
                };
                (name.to_string(), files)
            });
            in_use(&self.cx, &packages.into())
                .map(|used| used.into_iter().collect())
                .map_err(|e| e.message)
        }
    }

    #[test]
    fn a_package_is_in_use_by_what_an_app_holds_makes_or_names() {
        let apps = Apps::new();
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        let named = format!("{RECIPE}\n[root]\npackages = [\"named\", \"not-unneeded\"]\n");
        fs::write(apps.cx.places.shipped.join("one.toml"), named).unwrap();
        fs::write(apps.cx.places.shipped.join("two.toml"), RECIPE).unwrap();
        apps.install("one", &[("lib/program", b"\x7fELF libnss.so.3")], |_| {});
        apps.install("two", &[("program", b"\x7fELF")], |record| {
            record.creates = vec![".local/bin/two".into(), ".local/share/two".into(), ".cache/gone".into()];
        });
        assert_eq!(apps.in_use().unwrap(), ["named", "nss"]);

        let elsewhere = apps.cx.home.join(Path::new("elsewhere"));
        fs::write(&elsewhere, "runs tool").unwrap();
        fs::create_dir_all(apps.cx.home.bin()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, apps.cx.home.bin().join("two")).unwrap();
        assert_eq!(apps.in_use().unwrap(), ["named", "nss", "tool"]);
        let versions = apps.cx.home.join(Path::new(".local/share/two/versions"));
        fs::create_dir_all(&versions).unwrap();
        fs::write(versions.join("2"), "libgtk.so.3").unwrap();
        assert_eq!(apps.in_use().unwrap(), ["gtk", "named", "nss", "tool"]);
    }

    #[test]
    fn a_package_an_appimage_uses_is_found_inside_it_and_one_that_cannot_be_read_may_use_any_a_file_can_name() {
        let apps = Apps::new();
        fs::write(apps.cx.places.shipped.join("app.toml"), APPIMAGE).unwrap();
        let program = [&[b'-'; 9000][..], b"libgtk.so.3"].concat();
        let image = appimage(&[
            Part::File("/usr/bin/app", &program),
            Part::Link("/usr/bin/other", "/usr/bin/tool"),
        ]);
        assert!(!image.windows(8).any(|bytes| bytes == b"libgtk.s"), "it is compressed");
        let is_one = |version| {
            move |record: &mut Record| {
                record.appimage = Some(AppImageRecord {
                    file: "app.AppImage".into(),
                    version,
                });
            }
        };
        let entry = || AppImageVersion::Entry("app.desktop".into());
        apps.install("app", &[("app.AppImage", &image)], is_one(entry()));
        assert_eq!(apps.in_use().unwrap(), ["gtk", "tool"]);
        apps.install("app", &[("app.AppImage", b"\x7fELF and no more")], is_one(entry()));
        assert!(apps.in_use().unwrap_err().starts_with("app: "));

        let release = || AppImageVersion::Release("v1".into());
        let dwarfs = format!("{APPIMAGE}{DWARFS}");
        fs::write(apps.cx.places.shipped.join("app.toml"), &dwarfs).unwrap();
        apps.install("app", &[("app.AppImage", b"DWARFS")], is_one(release()));
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        fs::write(apps.cx.places.person.join("app.toml"), &dwarfs).unwrap();
        assert_eq!(apps.in_use().unwrap(), ["gtk", "named", "nss", "tool"]);
        let names_it = dwarfs + "\n[root]\npackages = [\"old-kernel\"]\n";
        fs::write(apps.cx.places.person.join("app.toml"), names_it).unwrap();
        assert_eq!(apps.in_use().unwrap(), ["gtk", "named", "nss", "old-kernel", "tool"]);
    }

    #[test]
    fn an_app_with_no_usable_recipe_uses_what_its_record_names_and_its_files_hold() {
        let apps = Apps::new();
        let own = apps.cx.places.person.join("app.toml");
        let website = "description = \"A site\"\n[web]\naddress = \"https://site.example/\"\n";
        let void_app = "description = \"An app\"\n[void]\npackages = [\"tool\"]\n";
        let release = || AppImageRecord {
            file: "app.AppImage".into(),
            version: AppImageVersion::Release("v1".into()),
        };
        let unusable = [None, Some("description = 1"), Some(website), Some(void_app)];
        for (folder, no_use) in ["shipped", "person"]
            .into_iter()
            .flat_map(|folder| unusable.map(|toml| (folder, toml)))
        {
            let shipped = apps.cx.places.shipped.join("app.toml");
            for (its_folder, recipe) in [("shipped", &shipped), ("person", &own)] {
                match no_use.filter(|_| folder == its_folder) {
                    Some(toml) => fs::write(recipe, toml).unwrap(),
                    None if recipe.exists() => fs::remove_file(recipe).unwrap(),
                    None => {}
                }
            }
            apps.install("app", &[("app", b"\x7fELF libnss.so.3")], |record| {
                record.packages = vec!["old-kernel".into()];
            });
            assert_eq!(apps.in_use().unwrap(), ["nss", "old-kernel"], "{no_use:?}");
            apps.install("app", &[("app.AppImage", b"DWARFS")], |record| {
                record.appimage = Some(release());
            });
            assert_eq!(apps.in_use().unwrap(), ["gtk", "named", "nss", "tool"], "{no_use:?}");
        }
    }

    #[test]
    fn an_appimage_of_the_persons_own_recipe_may_use_any_package_a_file_can_name_once_only_a_shipped_one_is_there() {
        let apps = Apps::new();
        let dwarfs = format!("{APPIMAGE}{DWARFS}");
        fs::write(apps.cx.places.shipped.join("app.toml"), &dwarfs).unwrap();
        for (from, used) in [
            (&apps.cx.places.shipped, &[][..]),
            (&apps.cx.places.person, &["gtk", "named", "nss", "tool"]),
        ] {
            apps.install("app", &[("app.AppImage", b"DWARFS")], |record| {
                record.recipe = from.join("app.toml");
                record.appimage = Some(AppImageRecord {
                    file: "app.AppImage".into(),
                    version: AppImageVersion::Release("v1".into()),
                });
            });
            assert_eq!(apps.in_use().unwrap(), used, "{}", from.display());
        }
    }

    #[test]
    fn an_app_whose_record_cannot_be_read_leaves_what_it_uses_unknown() {
        let apps = Apps::new();
        fs::write(apps.cx.places.person.join("app.toml"), RECIPE).unwrap();
        apps.install("app", &[("app", b"\x7fELF")], |_| {});
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        fs::write(apps.cx.home.app("app").join(INSTALL_RECORD), "{").unwrap();
        assert!(apps.in_use().unwrap_err().contains("cannot read"));
    }

    #[test]
    fn a_web_app_uses_no_package_whatever_its_recipe_is() {
        let apps = Apps::new();
        let recipe = apps.cx.places.shipped.join("site.toml");
        fs::write(
            &recipe,
            "description = \"A site\"\n[web]\naddress = \"https://site.example/\"\n",
        )
        .unwrap();
        apps.install("site", &[], |record| {
            *record = Record {
                web: Some("https://site.example/".into()),
                ..Record::default()
            };
        });
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        fs::write(&recipe, "web = [").unwrap();
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        fs::remove_file(&recipe).unwrap();
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
    }

    #[test]
    fn a_package_that_is_an_app_or_that_one_names_is_in_use_while_the_app_is_there() {
        let mut apps = Apps::new();
        apps.cx.home = apps.cx.home.on_system(&apps.cx.home.join(Path::new("system")));
        let recipe = "description = \"An app\"\n[void]\npackages = [\"tool\", \"named\"]\n";
        fs::write(apps.cx.places.shipped.join("app.toml"), recipe).unwrap();
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        let database = apps.cx.home.join(Path::new("system/var/db/xbps"));
        fs::create_dir_all(&database).unwrap();
        fs::write(database.join(".tool-files.plist"), "").unwrap();
        assert_eq!(apps.in_use().unwrap(), ["named", "tool"]);
        let own = apps.cx.places.person.join("app.toml");
        for replaced in [RECIPE, "broken = "] {
            fs::write(&own, replaced).unwrap();
            assert_eq!(apps.in_use().unwrap(), ["named", "tool"], "{replaced}");
        }
        fs::write(apps.cx.places.shipped.join("app.toml"), "[void]\nbroken = ").unwrap();
        assert!(apps.in_use().unwrap_err().contains("is refused"));
    }

    #[test]
    fn a_package_that_a_record_a_note_or_an_install_under_way_names_is_in_use() {
        let apps = Apps::new();
        fs::write(apps.cx.places.shipped.join("app.toml"), RECIPE).unwrap();
        apps.install("app", &[("app", b"\x7fELF")], |record| {
            record.packages = vec!["gtk".into()];
        });
        assert_eq!(apps.in_use().unwrap(), ["gtk"]);
        apps.cx
            .home
            .change_added_packages(|_, added| {
                added.insert("app".into(), ["nss".to_string()].into());
                Ok(())
            })
            .unwrap();
        assert_eq!(apps.in_use().unwrap(), ["gtk", "nss"]);

        let alone = apps.cx.home.apps_alone().unwrap();
        let claim = Claim {
            app: "other".into(),
            of: For::Install,
            packages: ["tool".to_string()].into(),
        };
        let held = claims::hold(&apps.cx, &alone, &claim).unwrap();
        drop(alone);
        assert_eq!(apps.in_use().unwrap(), ["gtk", "nss", "tool"]);
        drop(held);
        assert_eq!(apps.in_use().unwrap(), ["gtk", "nss"]);
        fs::write(apps.cx.home.apps().join(".packages.json"), "{").unwrap();
        assert!(apps.in_use().unwrap_err().contains(".packages.json"));
    }

    #[test]
    fn an_app_whose_update_was_cut_short_is_put_back_before_what_it_uses_is_told() {
        let apps = Apps::new();
        let named = format!("{RECIPE}\n[root]\npackages = [\"named\"]\n");
        fs::write(apps.cx.places.shipped.join("app.toml"), named).unwrap();
        apps.install("app", &[("app", b"\x7fELF libnss.so.3")], |_| {});
        fs::rename(apps.cx.home.app("app"), apps.cx.home.backup("app")).unwrap();
        assert_eq!(apps.in_use().unwrap(), ["named", "nss"]);
        assert!(apps.cx.home.record("app").unwrap().is_some());
    }

    #[test]
    fn an_app_whose_update_cannot_be_put_back_leaves_what_it_uses_unknown_until_it_can() {
        let apps = Apps::new();
        let home = &apps.cx.home;
        fs::write(apps.cx.places.shipped.join("app.toml"), RECIPE).unwrap();
        apps.install("app", &[("app", b"\x7fELF libnss.so.3")], |_| {});
        fs::rename(home.app("app"), home.backup("app")).unwrap();
        let journal = r#"{"id":"2","entries":[{"path":".local/bin/app","had":false}]}"#;
        fs::write(home.apps().join(".journal-app.json"), journal).unwrap();
        fs::create_dir_all(home.bin().join("app")).unwrap();
        let unknown = apps.in_use().unwrap_err();
        assert!(unknown.starts_with("app: what its last install changed"), "{unknown}");
        assert!(home.backup("app").exists());

        fs::rename(home.bin().join("app"), home.bin().join("mine")).unwrap();
        assert_eq!(apps.in_use().unwrap(), ["nss"]);

        apps.install("app", &[], |record| record.install_id = "3".into());
        let journal = r#"{"id":"3","entries":[{"path":".local/bin/old","had":true}]}"#;
        fs::write(home.apps().join(".journal-app.json"), journal).unwrap();
        fs::create_dir_all(home.bin().join(".old.crowbar-install-backup")).unwrap();
        assert_eq!(
            apps.in_use().unwrap(),
            ["nss"],
            "it is in place, and its old files alone are in the way"
        );
        assert!(home.apps().join(".journal-app.json").exists());
    }
}
