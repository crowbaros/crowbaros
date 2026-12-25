use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n";
const TAIL: &str = "</dict>\n</plist>\n";

fn versions(packages: &[(&str, &str)]) -> HashMap<String, String> {
    packages
        .iter()
        .map(|(name, version)| (name.to_string(), version.to_string()))
        .collect()
}

fn database_of(packages: &[(&str, &str)]) -> String {
    let entries: String = packages
        .iter()
        .map(|(name, version)| {
            format!(
                "\t<key>{name}</key>\n\t<dict>\n\t\t<key>installed_size</key>\n\t\t<integer>10</integer>\n\t\t<key>pkgver</key>\n\t\t<string>{name}-{version}</string>\n\t</dict>\n"
            )
        })
        .collect();
    format!("{HEAD}{entries}{TAIL}")
}

fn installed_in(db: &str) -> HashMap<String, String> {
    let mut lines = db.lines();
    let mut installed = HashMap::new();
    while let Some(line) = lines.next() {
        if line == "\t\t<key>pkgver</key>" {
            let id = lines
                .next()
                .and_then(|line| line.trim().strip_prefix("<string>")?.strip_suffix("</string>"))
                .unwrap();
            let (name, version) = split_preview_package_identifier(id).unwrap();
            installed.insert(name.to_string(), version.to_string());
        }
    }
    installed
}

struct StandInXbps {
    repository: &'static str,
    asked: RefCell<Vec<Vec<String>>>,
}

impl StandInXbps {
    fn new(repository: &'static str) -> Self {
        Self {
            repository,
            asked: RefCell::default(),
        }
    }

    fn updates(&self, database: &str) -> Result<String, ActionError> {
        let installed = installed_in(database);
        let xbps_first = installed.get("xbps").is_some_and(|version| version == "1.0_1");
        let wanted = if xbps_first { "xbps" } else { "rest" };
        let rows: String = self
            .repository
            .lines()
            .filter_map(|line| line.split_once(" : "))
            .filter(|(with, row)| {
                let (name, version) = split_preview_package_identifier(row.split_whitespace().next().unwrap()).unwrap();
                let changes = match installed.get(name) {
                    Some(now) => now != version || row.ends_with(" remove"),
                    None => row.ends_with(" install"),
                };
                changes && *with == wanted
            })
            .map(|(_, row)| format!("{row} noarch https://example.org 12 5\n"))
            .collect();
        if !xbps_first && installed.contains_key("pinned") && rows.contains("libxbps-2.0_1") {
            return Err(ActionError::unavailable(
                "libxbps-2.0_1 in transaction breaks installed pkg `pinned-1.0_1'",
            ));
        }
        Ok(rows)
    }

    fn run(&self, system: &Path, tool: &str, args: &[&str]) -> Result<String, ActionError> {
        self.asked
            .borrow_mut()
            .push(args.iter().map(ToString::to_string).collect());
        match (tool, args) {
            ("/usr/bin/xbps-install", ["-M", "-u", "-n"]) => self.updates(&fs::read_to_string(system).unwrap()),
            ("/usr/bin/xbps-install", ["-S", "-r", root]) => {
                for folder in ["etc/xbps.d", "usr/share/xbps.d", "var/db/xbps/keys"] {
                    assert_eq!(
                        fs::read_link(Path::new(root).join(folder)).unwrap(),
                        Path::new("/").join(folder)
                    );
                }
                Ok(String::new())
            }
            ("/usr/bin/xbps-query", ["-r", _, "-R", "-S", "--", id]) => Ok(format!(
                "pkgver: {id}\nrun_depends:\n\tneeded-by-{id}>=1.0_1\nshort_desc: Stand-in\n"
            )),
            ("/usr/bin/xbps-install", ["-u", "-n", "-r", root]) => {
                self.updates(&fs::read_to_string(Path::new(root).join("var/db/xbps/pkgdb-0.38.plist")).unwrap())
            }
            _ => panic!("unexpected {tool} {args:?}"),
        }
    }
}

fn pending(xbps: &StandInXbps, packages: &[(&str, &str)], folder: &Path) -> Result<Vec<PendingPackage>, ActionError> {
    let database = folder.join("pkgdb.plist");
    fs::write(&database, database_of(packages)).unwrap();
    let rows = update_rows(&database, folder, |(tool, args)| xbps.run(&database, tool, &args))?;
    pending_from(&rows, &versions(packages))
}

fn names(rows: &str) -> BTreeSet<&str> {
    rows.lines().map(|row| row.split_whitespace().next().unwrap()).collect()
}

#[test]
fn a_look_names_every_package_xbps_holds_back_until_its_own_update() {
    let dir = tempfile::tempdir().unwrap();
    let before = [
        ("base-thing", "1.0_1"),
        ("libxbps", "1.0_1"),
        ("old-name", "1.0_1"),
        ("pinned", "1.0_1"),
        ("renamer", "1.0_1"),
        ("tool", "1.0_1"),
        ("xbps", "1.0_1"),
    ];
    let xbps = StandInXbps::new(
        "xbps : libxbps-2.0_1 update\n\
         xbps : xbps-dep-1.0_1 install\n\
         xbps : xbps-2.0_1 update\n\
         xbps : base-thing-2.0_1 update\n\
         rest : libxbps-2.0_1 update\n\
         rest : base-thing-2.0_1 update\n\
         rest : old-name-1.0_1 remove\n\
         rest : renamer-2.0_1 update\n\
         rest : brand-new-1.0_1 install\n\
         rest : tool-2.0_1 update\n",
    );
    let found = pending(&xbps, &before, dir.path()).unwrap();
    let told: Vec<_> = found
        .iter()
        .map(|row| {
            (
                row.action.as_str(),
                row.name.as_str(),
                row.from.as_deref(),
                row.to.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("update", "libxbps", Some("1.0_1"), Some("2.0_1")),
            ("install", "xbps-dep", None, Some("1.0_1")),
            ("update", "xbps", Some("1.0_1"), Some("2.0_1")),
            ("update", "base-thing", Some("1.0_1"), Some("2.0_1")),
            ("remove", "old-name", Some("1.0_1"), None),
            ("update", "renamer", Some("1.0_1"), Some("2.0_1")),
            ("install", "brand-new", None, Some("1.0_1")),
            ("update", "tool", Some("1.0_1"), Some("2.0_1")),
        ]
    );
    assert_eq!(found.iter().map(|row| row.download).sum::<u64>(), 7 * 5);

    let first = xbps.updates(&database_of(&before)).unwrap();
    let after_first = [
        ("base-thing", "2.0_1"),
        ("libxbps", "2.0_1"),
        ("old-name", "1.0_1"),
        ("pinned", "1.0_1"),
        ("renamer", "1.0_1"),
        ("tool", "1.0_1"),
        ("xbps", "2.0_1"),
        ("xbps-dep", "1.0_1"),
    ];
    let second = xbps.updates(&database_of(&after_first)).unwrap();
    let ids: Vec<String> = found
        .iter()
        .map(|row| format!("{}-{}", row.name, row.to.as_ref().or(row.from.as_ref()).unwrap()))
        .collect();
    assert_eq!(
        &names(&first) | &names(&second),
        ids.iter().map(String::as_str).collect()
    );
    assert_eq!(xbps.asked.borrow().len(), 7);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_package_removed_with_xbps_and_installed_again_by_the_rest_is_one_update() {
    let dir = tempfile::tempdir().unwrap();
    let xbps = StandInXbps::new(
        "xbps : old-1.0_1 remove\n\
         xbps : xbps-2.0_1 update\n\
         rest : old-2.0_1 install\n",
    );
    let found = pending(&xbps, &[("old", "1.0_1"), ("xbps", "1.0_1")], dir.path()).unwrap();
    let old: Vec<_> = found.iter().filter(|row| row.name == "old").collect();
    let [old] = old.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(
        (old.action.as_str(), old.from.as_deref(), old.to.as_deref()),
        ("update", Some("1.0_1"), Some("2.0_1"))
    );
    assert_eq!((old.download, old.size), (5, 12));
}

#[test]
fn a_look_with_xbps_current_asks_once() {
    let dir = tempfile::tempdir().unwrap();
    for (repository, found) in [("rest : tool-2.0_1 update\n", 1), ("", 0)] {
        let xbps = StandInXbps::new(repository);
        let rows = pending(&xbps, &[("tool", "1.0_1"), ("xbps", "2.0_1")], dir.path()).unwrap();
        assert_eq!(rows.len(), found);
        assert_eq!(*xbps.asked.borrow(), [["-M", "-u", "-n"]]);
    }
}

#[test]
fn a_look_with_xbps_on_hold_says_how_to_release_it() {
    let dir = tempfile::tempdir().unwrap();
    let xbps = StandInXbps::new("xbps : base-thing-2.0_1 update\nxbps : xbps-2.0_1 hold\n");
    let refused = pending(&xbps, &[("base-thing", "1.0_1"), ("xbps", "1.0_1")], dir.path()).unwrap_err();
    assert!(
        refused.message.contains("`sudo xbps-pkgdb -m unhold xbps`"),
        "{refused}"
    );
    assert_eq!(*xbps.asked.borrow(), [["-M", "-u", "-n"]]);
}

#[test]
fn a_row_counts_what_it_fetches_and_one_that_changes_no_version_is_left_out() {
    let rows = "[*] Updating repository `https://example.org/x86_64-repodata' ...\n\
        tool-2_1 update x86_64 https://example.org 120 80\n\
        lib-1_1 install noarch /local 12 4\n\
        old-1_1 remove noarch repo 40 8\n\
        held-2_1 hold noarch https://example.org 40 8\n\
        half-1_1 configure noarch https://example.org 40 8\n";
    let found = pending_from(rows, &versions(&[("tool", "1_1"), ("old", "1_1")])).unwrap();
    let told: Vec<_> = found
        .iter()
        .map(|row| (row.name.as_str(), row.download, row.size))
        .collect();
    assert_eq!(told, [("tool", 80, 120), ("lib", 0, 12), ("old", 0, 0)]);
    for row in [
        "malformed",
        "tool-2_1 surprise x86_64 repo 4 1",
        "tool-2_1 update x86_64 repo big 1",
    ] {
        assert!(pending_from(row, &HashMap::new()).is_err(), "{row}");
    }
}

#[test]
fn a_database_after_an_update_has_the_new_lists_and_keeps_the_rest_as_it_was() {
    let alternatives = "\t<key>_XBPS_ALTERNATIVES_</key>\n\t<dict/>\n";
    let tool = "\t<key>tool</key>\n\t<dict>\n\t\t<key>pkgver</key>\n\t\t<string>tool-1_1</string>\n\t\t<key>run_depends</key>\n\t\t<array>\n\t\t\t<string>lib&lt;2_1</string>\n\t\t</array>\n\t</dict>\n";
    let before = format!(
        "{HEAD}{alternatives}\
\t<key>gone</key>\n\t<dict>\n\t\t<key>pkgver</key>\n\t\t<string>gone-1_1</string>\n\t</dict>\n\
\t<key>lib</key>\n\t<dict>\n\t\t<key>automatic-install</key>\n\t\t<true/>\n\t\t<key>pkgver</key>\n\t\t<string>lib-1_1</string>\n\t\t<key>shlib-provides</key>\n\t\t<array>\n\t\t\t<string>lib.so.1</string>\n\t\t</array>\n\t\t<key>state</key>\n\t\t<string>installed</string>\n\t</dict>\n\
{tool}{TAIL}"
    );
    let lib = "shlib-provides:\n\tlib.so.2\nrun_depends:\n\tnew>=1_1\n\tother<3_1\n";
    let after = database_after(
        &before,
        BTreeMap::from([
            ("gone", None),
            ("lib", Some(changed_lines("lib-2_1", lib))),
            ("new", Some(changed_lines("new-1_1", ""))),
        ]),
    )
    .unwrap();
    assert_eq!(
        after,
        format!(
            "{HEAD}{alternatives}\
\t<key>lib</key>\n\t<dict>\n\t\t<key>automatic-install</key>\n\t\t<true/>\n\
\t\t<key>pkgver</key>\n\t\t<string>lib-2_1</string>\n\t\t<key>state</key>\n\t\t<string>installed</string>\n\
\t\t<key>run_depends</key>\n\t\t<array>\n\t\t\t<string>new&gt;=1_1</string>\n\t\t\t<string>other&lt;3_1</string>\n\t\t</array>\n\
\t\t<key>shlib-provides</key>\n\t\t<array>\n\t\t\t<string>lib.so.2</string>\n\t\t</array>\n\t</dict>\n\
{tool}\
\t<key>new</key>\n\t<dict>\n\t\t<key>pkgver</key>\n\t\t<string>new-1_1</string>\n\t\t<key>state</key>\n\t\t<string>installed</string>\n\t</dict>\n\
{TAIL}"
        )
    );
    for bad in [
        "",
        "<plist/>",
        "<plist>\n<dict>\n\t<key>lib</key>\n\t<dict/>\n</dict>\n</plist>\n",
    ] {
        assert!(
            database_after(bad, BTreeMap::from([("lib", Some(String::new()))])).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn a_look_clears_the_folders_abandoned_ones_left_and_no_others() {
    let parent = tempfile::tempdir().unwrap();
    let day_old = std::time::SystemTime::now() - ABANDONED_AFTER - Duration::from_secs(60);
    let kept = tempfile::tempdir().unwrap();
    fs::write(kept.path().join("settings"), "kept").unwrap();
    for (name, old) in [
        ("crowbaros-software-old", true),
        ("crowbaros-software-new", false),
        ("other-old", true),
    ] {
        let folder = parent.path().join(name);
        fs::create_dir(&folder).unwrap();
        symlink(kept.path(), folder.join("link")).unwrap();
        if old {
            fs::File::open(&folder).unwrap().set_modified(day_old).unwrap();
        }
    }
    remove_abandoned_roots(parent.path());
    let left: BTreeSet<_> = fs::read_dir(parent.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        left,
        BTreeSet::from(["crowbaros-software-new".into(), "other-old".into()])
    );
    assert_eq!(fs::read_to_string(kept.path().join("settings")).unwrap(), "kept");
}
