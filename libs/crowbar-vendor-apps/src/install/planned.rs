use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::apply::{Preflight, Readied, preflight_install, refuse_mismatch};
use super::lifecycle::{Lookup, Missed, Newer, look_up, put_if_unchanged, running_now};
use super::side_by_side::side_by_side;
use super::{Context, label, refuse_systems_root, unmet_packages};
use crate::format::appimage::AppImage;
use crate::output::Output;
use crate::store::{AppImageVersion, Record};
use crate::{digest, fetch, journal, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{OnProgress, Progress};
use crowbar_actions::vendor_apps::{
    PlannedApp, PlannedUpdates, PutInPlace, VendorAppCheckItem, VendorAppCheckStatus, VendorAppProcess,
};
use crowbar_ipc::package_use::{PackageFiles, UseSearch};
use crowbar_ipc::process::start_time;
use crowbar_ipc::root_helper::OutputStream;

const FETCHED: &str = ".download-";
const RUNS_A_COMMAND_AS_ROOT: &str = "Its recipe runs a command as root. Update it by itself.";

pub(crate) struct Planned {
    cx: Context,
    apps: Vec<PlannedApp>,
    ready: Vec<Ready>,
    missed: Vec<VendorAppCheckItem>,
    reached_a_vendor: bool,
}

struct Ready {
    newer: Newer,
    record: Record,
    expected: digest::Expected,
}

fn said_to(on: OnProgress<'_>) -> impl FnMut(OutputStream, &str) + '_ {
    move |stream, text| on(Progress::Text(stream, text))
}

pub(crate) fn plan_updates(cx: Context, on: OnProgress<'_>) -> Result<Planned, ActionError> {
    refuse_systems_root()?;
    let installed = {
        let _lock = journal::lock(&cx.home, &mut Output::Captured(&mut said_to(on))).map_err(ActionError::io)?;
        cx.home.installed().map_err(ActionError::io)?
    };
    let mut planned = Planned {
        cx,
        apps: Vec::new(),
        ready: Vec::new(),
        missed: Vec::new(),
        reached_a_vendor: false,
    };
    let looked_up = side_by_side(installed.into_iter().collect(), |(name, record)| {
        planned.clear_fetched(&name);
        let found = look_up(&planned.cx, &name, &record);
        let reached = matches!(found, Ok(Lookup::Newer(_) | Lookup::UpToDate { .. }));
        let mut out = Output::Captured(&mut said_to(on));
        let found = found.and_then(|found| planned.get_ready(&name, record, found, &mut out));
        (name, reached, found)
    });
    for (name, reached, found) in looked_up {
        planned.reached_a_vendor |= reached;
        match found {
            Ok(Some((app, ready))) => {
                planned.apps.push(app);
                planned.ready.push(ready);
            }
            Ok(None) => {}
            Err(missed) => {
                let status = match &missed {
                    Missed::Unreached(_) => VendorAppCheckStatus::Unreachable,
                    Missed::Unusable(_) => VendorAppCheckStatus::Failed,
                };
                planned.missed.push(VendorAppCheckItem {
                    label: label(&planned.cx, &name),
                    name,
                    status,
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

impl Planned {
    fn get_ready(
        &self,
        name: &str,
        record: Record,
        found: Lookup,
        out: &mut Output<'_>,
    ) -> Result<Option<(PlannedApp, Ready)>, Missed> {
        let Lookup::Newer(newer) = found else {
            return Ok(None);
        };
        let recipe = newer.found.entry.download();
        if recipe.root.as_ref().is_some_and(|root| !root.install.is_empty()) {
            return Err(ActionError::unavailable(RUNS_A_COMMAND_AS_ROOT).into());
        }
        let expected = match preflight_install(
            &self.cx,
            &newer.found,
            &newer.release,
            &newer.machine,
            Some(&record),
            out,
        )? {
            Preflight::Proceed(expected) => expected,
            Preflight::Skipped(_) => return Ok(None),
        };
        let app = PlannedApp {
            name: name.to_string(),
            label: label(&self.cx, name),
            from: newer
                .reported
                .as_ref()
                .ok()
                .map(|line| version::number(line).unwrap_or(line).to_string()),
            release: newer.release.tag.clone(),
            download: newer.asset_size(),
            packages: unmet_packages(recipe, out),
        };
        let ready = Ready {
            newer: *newer,
            record,
            expected,
        };
        Ok(Some((app, ready)))
    }

    fn fetched(&self, name: &str) -> PathBuf {
        self.cx.home.apps().join(format!("{FETCHED}{name}"))
    }

    fn clear_fetched(&self, name: &str) {
        let _ = std::fs::remove_file(self.fetched(name));
    }
}

impl Drop for Planned {
    fn drop(&mut self) {
        for app in &self.apps {
            self.clear_fetched(&app.name);
        }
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

    fn fetch(&self, app: usize, on: OnProgress<'_>, given_up: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError> {
        let ready = &self.ready[app];
        let asset = ready.newer.asset().map_err(ActionError::unavailable)?;
        let to = self.fetched(&self.apps[app].name);
        said_to(on)(OutputStream::Stdout, &format!("Downloading {}\n", asset.url));
        let on_bytes = |done, total: Option<u64>| {
            on(Progress::Bytes {
                done,
                total: total.or(asset.size),
            });
        };
        let got = fetch::download(&asset.url, &to, &ready.newer.release.redirects, &on_bytes, given_up)
            .map_err(ActionError::unavailable)?;
        refuse_mismatch(&ready.expected, &got).map_err(|e| {
            self.clear_fetched(&self.apps[app].name);
            ActionError::io(e)
        })
    }

    fn put(&self, app: usize, on: OnProgress<'_>) -> Result<PutInPlace, ActionError> {
        let ready = &self.ready[app];
        let found = &ready.newer.found;
        let ran: Vec<(VendorAppProcess, Option<u64>)> = running_now(&self.cx, found, &ready.record)
            .into_iter()
            .map(|process| {
                let began = start_time(process.pid);
                (process, began)
            })
            .collect();
        let mut said = said_to(on);
        let mut out = Output::Captured(&mut said);
        let fetched = self.fetched(&found.name);
        let readied = Readied {
            expected: Some(ready.expected.clone()),
            fetched: Some(&fetched),
        };
        let item = put_if_unchanged(
            &self.cx,
            found,
            &ready.newer.release,
            &ready.record,
            0,
            readied,
            &mut out,
        )?;
        let still_running = ran
            .into_iter()
            .filter(|(process, began)| began.is_some() && start_time(process.pid) == *began)
            .map(|(process, _)| process)
            .collect();
        Ok(PutInPlace { item, still_running })
    }

    fn uses(&self, packages: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
        in_use(&self.cx, packages)
    }
}

fn in_use(cx: &Context, packages: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
    if packages.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut search = UseSearch::new(packages);
    let mut used = BTreeSet::new();
    for (name, record) in cx.home.installed().map_err(ActionError::io)? {
        let unread = |e: String| ActionError::io(format!("{name}: {e}"));
        let found = cx
            .places
            .find(&name)
            .map_err(unread)?
            .ok_or_else(|| unread("it has no recipe to say which packages it needs".into()))?;
        used.extend(found.entry.download().void_packages().iter().cloned());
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
            AppImageVersion::Release(_) if found.mine => {
                let with_a_library = packages.iter().filter(|(_, files)| files.has_library());
                used.extend(with_a_library.map(|(package, _)| package.clone()));
            }
            AppImageVersion::Release(_) => {}
        }
    }
    used.extend(search.used());
    used.retain(|package| packages.contains_key(package));
    Ok(used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::appimage::tests::{Part, appimage};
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
            let packages = ["nss", "gtk", "tool", "named"].map(|name| {
                let files = match name {
                    "tool" => "/usr/bin/tool".into(),
                    name => format!("/usr/lib/lib{name}.so.3"),
                };
                (name.to_string(), PackageFiles::parse(&files, ""))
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
    fn a_package_an_appimage_uses_is_found_inside_it_and_one_that_cannot_be_read_may_use_any() {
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
        assert_eq!(apps.in_use().unwrap(), ["gtk", "named", "nss"]);
    }

    #[test]
    fn an_app_whose_recipe_or_record_cannot_be_read_leaves_what_it_uses_unknown() {
        let apps = Apps::new();
        apps.install("app", &[("app", b"\x7fELF")], |_| {});
        assert!(apps.in_use().unwrap_err().contains("no recipe"));
        fs::write(apps.cx.places.person.join("app.toml"), "description = 1").unwrap();
        assert!(apps.in_use().unwrap_err().contains("is refused"));
        fs::write(apps.cx.places.person.join("app.toml"), RECIPE).unwrap();
        assert_eq!(apps.in_use().unwrap(), [""; 0]);
        fs::write(apps.cx.home.app("app").join(INSTALL_RECORD), "{").unwrap();
        assert!(apps.in_use().unwrap_err().contains("cannot read"));
    }
}
