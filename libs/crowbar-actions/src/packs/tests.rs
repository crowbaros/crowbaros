// SPDX-License-Identifier: MIT

use super::{
    catalog::{Archive, Download, Take, font_family},
    store::Piece,
    *,
};
use crate::{ErrorKind, apps::IconFolders, test_scripts::write_script};
use crowbar_theme::{fontconfig, icons::PackName, typography::FontName};
use proptest::prelude::*;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::symlink,
    process::Command,
};
use tempfile::TempDir;

struct Account {
    dir: TempDir,
    packs: Packs,
}

fn script(folder: &Path, name: &str, text: &str) -> String {
    let path = folder.join(name);
    write_script(&path, &format!("#!/bin/sh\n{text}"));
    path.display().to_string()
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        Self {
            packs: Packs::in_home(dir.path().join("home")),
            dir,
        }
    }

    fn path(&self, file: &str) -> PathBuf {
        let path = self.dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn write(&self, file: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.path(file), bytes).unwrap();
    }

    fn packed(&self, folder: &str, flag: &str) -> Vec<u8> {
        let output = Command::new("tar")
            .args(["--create", flag, "--directory"])
            .arg(self.dir.path().join(folder))
            .arg(".")
            .args(["--transform", "s,^\\./,,"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    }

    fn curl(&self, body: &[u8], after: &str) -> String {
        self.write("body", body);
        let body = self.dir.path().join("body");
        let text = format!(
            "echo \"$@\" >> '{}/asked'\ncat '{}'\n{after}",
            self.dir.path().display(),
            body.display()
        );
        script(self.dir.path(), "curl", &text)
    }

    fn inside(&self, folder: &str) -> Vec<String> {
        let entries = fs::read_dir(self.dir.path().join(folder)).into_iter().flatten();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn install(&self, program: &str, pack: &'static Pack) -> Result<Installed, ActionError> {
        let progress = Progress {
            downloaded: &|_| (),
            cancelled: &|| false,
        };
        self.packs.install_with(program, pack, &progress)
    }
}

const FONTS: &str = "home/.local/share/fonts";
const ICONS: &str = "home/.local/share/icons";
const OK: &str = "printf 200\n";

fn pack(id: &'static str, kind: Kind, bytes: &[u8], take: Take) -> &'static Pack {
    let download = Download {
        url: "https://example.org/release",
        sha256: leak(format!("{:x}", Sha256::digest(bytes))),
        bytes: bytes.len() as u64,
        take,
    };
    Box::leak(Box::new(Pack {
        id,
        kind,
        name: "Sample Mono",
        family: "Sample Mono",
        license: "OFL-1.1",
        site: "example.org",
        downloads: Box::leak(Box::new([download])),
    }))
}

fn font_archive(account: &Account) -> (Vec<u8>, &'static Pack) {
    for (file, text) in [
        ("A.ttf", "a"),
        ("B.ttf", "b"),
        ("OFL.txt", "terms"),
        ("install.sh", "exit 1"),
    ] {
        account.write(&format!("release/{file}"), text);
    }
    let bytes = account.packed("release", "--xz");
    let take = Take::Files(Archive::TarXz, &["A.ttf", "OFL.txt"]);
    let pack = pack("sample", Kind::MonospaceFont, &bytes, take);
    (bytes, pack)
}

#[test]
fn the_catalog_names_fixed_public_releases_that_can_be_told_apart() {
    let ids: BTreeSet<_> = PACKS.iter().map(|pack| pack.id).collect();
    assert_eq!(ids.len(), PACKS.len());
    for pack in PACKS {
        let mut names = Vec::new();
        assert!(!pack.downloads.is_empty());
        assert!(["OFL-1.1", "GPL-3.0"].contains(&pack.license));
        for download in pack.downloads {
            assert!(download.url.starts_with("https://"), "{}", pack.id);
            let owner = pack.site.trim_start_matches("github.com/");
            assert!(download.url.contains(owner), "{}: {}", pack.id, download.url);
            assert!(
                !["latest", "/main/", "/master/"]
                    .iter()
                    .any(|moving| download.url.contains(moving))
            );
            assert!(download.sha256.len() == 64 && download.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            match download.take {
                Take::File(name) => names.push(name),
                Take::Files(_, files) => names.extend(files),
                Take::Icons { .. } => assert_eq!(pack.kind, Kind::Icons),
            }
        }
        if pack.is_font() {
            assert_eq!(FontName::new(pack.family).unwrap().as_str(), pack.family);
            assert_eq!(font_title(pack.family), pack.name);
            assert_eq!(font_family(&pack.name.to_lowercase()), pack.family);
            assert!(
                names
                    .iter()
                    .any(|name| ["OFL.txt", "LICENSE", "LICENSE.txt"].contains(name)),
                "{}",
                pack.id
            );
            assert!(
                names
                    .iter()
                    .filter(|name| name.ends_with(".ttf") || name.ends_with(".otf"))
                    .count()
                    >= 3
            );
            assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len());
        } else {
            assert!(Packs::icons_of(pack).is_some());
        }
    }
}

#[test]
fn an_install_keeps_the_named_files_and_a_second_one_downloads_nothing() {
    let account = Account::new();
    let (bytes, pack) = font_archive(&account);
    let program = account.curl(&bytes, OK);
    assert!(!account.packs.has(pack));
    assert_eq!(account.install(&program, pack).unwrap(), Installed::Now);
    assert_eq!(
        account.inside(&format!("{FONTS}/crowbaros-sample")),
        ["A.ttf", "OFL.txt", store::RECEIPT]
    );
    assert_eq!(account.inside(FONTS), ["crowbaros-sample"]);
    assert!(account.packs.has(pack));
    assert_eq!(account.install("/nonexistent", pack).unwrap(), Installed::Already);

    fs::remove_file(account.path(&format!("{FONTS}/crowbaros-sample/A.ttf"))).unwrap();
    assert!(!account.packs.has(pack));
    assert_eq!(account.install(&program, pack).unwrap(), Installed::Now);
    assert_eq!(
        account.inside(&format!("{FONTS}/crowbaros-sample")),
        ["A.ttf", "OFL.txt", store::RECEIPT]
    );
    assert_eq!(account.inside(FONTS), ["crowbaros-sample"]);

    account.write(&format!("{FONTS}/Mine/Mine.ttf"), "mine");
    assert!(account.packs.remove(pack).unwrap());
    assert!(!account.packs.remove(pack).unwrap());
    assert_eq!(account.inside(FONTS), ["Mine"]);
}

#[test]
fn a_download_that_is_not_the_release_leaves_nothing_behind() {
    let account = Account::new();
    let (bytes, pack) = font_archive(&account);
    let mut altered = bytes.clone();
    altered[bytes.len() / 2] ^= 1;
    let longer = [&bytes[..], b"x"].concat();
    for (body, after, kind) in [
        (&altered, OK, ErrorKind::Conflict),
        (&longer, OK, ErrorKind::Conflict),
        (&bytes[..bytes.len() / 2].to_vec(), OK, ErrorKind::Conflict),
        (
            &bytes[..bytes.len() / 2].to_vec(),
            "printf 200\nexit 18\n",
            ErrorKind::Unavailable,
        ),
        (&Vec::new(), "printf 000\nexit 6\n", ErrorKind::Unavailable),
        (&Vec::new(), "printf 404\nexit 22\n", ErrorKind::Unavailable),
    ] {
        let program = account.curl(body, after);
        let error = account.install(&program, pack).unwrap_err();
        assert_eq!(error.kind, kind, "{after}: {error}");
        assert!(error.message.contains("Sample Mono"), "{error}");
        assert_eq!(account.inside(FONTS), Vec::<String>::new());
    }
    assert_eq!(
        account.install("/nonexistent", pack).unwrap_err().kind,
        ErrorKind::Unavailable
    );
    let asked = fs::read_to_string(account.path("asked")).unwrap();
    assert!(
        asked
            .lines()
            .all(|line| line.contains("--proto =https") && line.ends_with("-- https://example.org/release"))
    );
}

#[test]
fn a_stopped_install_ends_soon_and_leaves_nothing_behind() {
    let account = Account::new();
    let (bytes, pack) = font_archive(&account);
    let program = account.curl(&bytes[..100], "sleep 30\n");
    let seen = Cell::new(0);
    let began = std::time::Instant::now();
    let progress = Progress {
        downloaded: &|bytes| seen.set(bytes),
        cancelled: &|| seen.get() > 0,
    };
    let error = account.packs.install_with(&program, pack, &progress).unwrap_err();
    assert_eq!((error.kind, seen.get()), (ErrorKind::Conflict, 100));
    assert!(began.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(account.inside(FONTS), Vec::<String>::new());
}

#[test]
fn a_full_disk_and_a_folder_that_cannot_be_written_are_told_apart() {
    use std::io::ErrorKind as Io;
    for (kind, expected, words) in [
        (Io::StorageFull, ErrorKind::IoError, "free space"),
        (Io::QuotaExceeded, ErrorKind::IoError, "free space"),
        (Io::PermissionDenied, ErrorKind::PermissionDenied, "Cannot write"),
        (Io::Other, ErrorKind::IoError, "Nothing was installed"),
    ] {
        let error = store::failure(&kind.into());
        assert_eq!(error.kind, expected);
        assert!(error.message.contains(words) && error.message.contains("Nothing was installed"));
    }
}

const RED: &str =
    "<svg xmlns='http://www.w3.org/2000/svg' width='48' height='48'><rect width='48' height='48' fill='red'/></svg>";

fn icon_archive(account: &Account) -> (Vec<u8>, &'static Pack) {
    account.write("release/theme-1/COPYING", "terms");
    account.write("release/theme-1/install.sh", "exit 1");
    account.write("release/theme-1/src/apps/browser.svg", RED);
    account.write("release/theme-1/src/apps/readme.txt", "words");
    account.write("release/theme-1/src/apps/.hidden.svg", RED);
    let links = account.path("release/theme-1/links/apps/chromium.svg");
    symlink("browser.svg", links).unwrap();
    for (name, target) in [
        ("out.svg", "/etc/passwd"),
        ("up.svg", "../../../x.svg"),
        ("text.svg", "readme.txt"),
    ] {
        symlink(target, account.path(&format!("release/theme-1/links/apps/{name}"))).unwrap();
    }
    let bytes = account.packed("release", "--gzip");
    let take = Take::Icons {
        folders: &["theme-1/src/apps", "theme-1/links/apps"],
        license: "theme-1/COPYING",
    };
    let pack = pack("sample-icons", Kind::Icons, &bytes, take);
    (bytes, pack)
}

fn folders(account: &Account) -> IconFolders {
    let system = account.dir.path().join("system");
    IconFolders::in_places(
        account.packs.home.clone(),
        vec![system],
        account.dir.path().join("pixmaps"),
    )
}

#[test]
fn an_icon_pack_keeps_its_drawings_and_the_links_among_them_alone() {
    let account = Account::new();
    let (bytes, pack) = icon_archive(&account);
    assert_eq!(
        account.install(&account.curl(&bytes, OK), pack).unwrap(),
        Installed::Now
    );
    let folder = format!("{ICONS}/crowbaros-sample-icons");
    assert_eq!(
        account.inside(&folder),
        ["LICENSE.txt", "apps", store::RECEIPT, "index.theme"]
    );
    assert_eq!(
        account.inside(&format!("{folder}/apps")),
        ["browser.svg", "chromium.svg"]
    );
    let choice = Packs::icons_of(pack).unwrap();
    let found = folders(&account).theme(choice).unwrap();
    assert_eq!((found.theme.name.as_str(), found.theme.hidden), ("Sample Mono", false));
    assert_eq!(found.theme.folders, [PathBuf::from("apps")]);
    assert!(account.packs.remove(pack).unwrap());
    assert!(folders(&account).theme(choice).is_none());
}

#[cfg(feature = "icons")]
#[test]
fn a_chosen_pack_comes_before_an_apps_own_icon_and_the_own_one_fills_its_gaps() {
    let account = Account::new();
    let (bytes, pack) = icon_archive(&account);
    account.install(&account.curl(&bytes, OK), pack).unwrap();
    for name in ["chromium", "mpv"] {
        account.write(
            &format!("system/hicolor/scalable/apps/{name}.svg"),
            RED.replace("red", "blue"),
        );
    }
    let blue = |pixels: Option<Vec<u8>>| pixels.map(|pixels| pixels[2] == 255);
    let own = folders(&account);
    let packed = own.clone().with_pack(Packs::icons_of(pack));
    assert_eq!([blue(own.draw("chromium")), blue(own.draw("mpv"))], [Some(true); 2]);
    assert_eq!(
        [blue(packed.draw("chromium")), blue(packed.draw("mpv"))],
        [Some(false), Some(true)]
    );
    let gone = own.with_pack(PackName::new("gone").ok());
    assert_eq!(blue(gone.draw("chromium")), Some(true));
}

#[test]
fn only_themes_with_a_set_of_app_icons_are_offered_as_packs() {
    let account = Account::new();
    let index = |name: &str, extra: &str| {
        format!("[Icon Theme]\nName={name}\n{extra}Directories=48/apps\n\n[48/apps]\nSize=48\nContext=Applications\n")
    };
    for (folder, name, extra, icons) in [
        ("Tela", "Tela", "", 24),
        ("Few", "Few", "", 23),
        ("Secret", "Secret", "Hidden=true\n", 24),
        ("hicolor", "Hicolor", "", 24),
        ("Bad\u{1b}[name", "Bad", "", 24),
    ] {
        account.write(&format!("system/{folder}/index.theme"), index(name, extra));
        for icon in 0..icons {
            account.write(&format!("system/{folder}/48/apps/{icon}.svg"), RED);
        }
    }
    account.write("system/Cursors/index.theme", "[Icon Theme]\nName=Cursors\n");
    let found = account.packs.icon_packs_in(&folders(&account));
    assert_eq!(
        found
            .iter()
            .map(|pack| (pack.id.as_str(), &pack.pack))
            .collect::<Vec<_>>(),
        [("Tela", &None)]
    );
}

proptest! {
    #[test]
    fn whatever_an_index_says_a_pack_never_looks_outside_its_folder(
        listed in prop::collection::vec("[a-z@./]{0,12}|\\.\\./[a-z]{1,4}|/[a-z]{1,4}", 0..6),
        parents in "[A-Za-z./,]{0,24}",
    ) {
        let account = Account::new();
        let mut text = format!("[Icon Theme]\nName=x\nInherits={parents}\nDirectories={}\n", listed.join(","));
        for folder in &listed {
            for part in ["[", folder, "]\nSize=48\nContext=Applications\n"] {
                text.push_str(part);
            }
        }
        account.write("system/Pack/index.theme", text);
        let folders = folders(&account).with_pack(PackName::new("Pack").ok());
        let roots = [account.dir.path().join("system"), account.packs.home.clone()];
        for (folder, relative, _) in folders.candidates("app") {
            let path = folder.join(relative);
            prop_assert!(path.components().all(|part| part != std::path::Component::ParentDir));
            prop_assert!(roots.iter().any(|root| path.starts_with(root)) || path.starts_with(account.dir.path().join("pixmaps")));
        }
    }
}

const LISTED: &str = "Zilla Slab\t0\t80\t0\tFalse\t/usr/share/fonts/z.ttf
inter tight\t0\t80\t0\tFalse\t/usr/share/fonts/it.ttf
DejaVu Sans Mono\t100\t80\t0\tFalse\t/usr/share/fonts/d.ttf
Mixed\t100\t80\t0\tFalse\t/usr/share/fonts/m1.ttf
Mixed\t0\t200\t0\tFalse\t/usr/share/fonts/m2.ttf
";

#[test]
fn the_font_lists_put_the_bundled_ones_first_and_say_what_can_be_removed() {
    let account = Account::new();
    let home = account.packs.home.display().to_string();
    let fira = PACKS.iter().find(|pack| pack.id == "fira-code").unwrap();
    let pieces: Vec<&str> = fira
        .downloads
        .iter()
        .flat_map(|download| match download.take {
            Take::Files(_, names) => names.to_vec(),
            Take::File(name) => vec![name],
            Take::Icons { .. } => Vec::new(),
        })
        .collect();
    let first = pieces[0];
    let pieces: Vec<_> = pieces.iter().map(|name| Piece::new(*name, b"font".to_vec())).collect();
    let store = account.packs.store().unwrap();
    store.publish(fira.id, &pieces, &account.packs.folder(fira)).unwrap();
    let added = [Piece::new("mine.ttf", b"mine".to_vec())];
    store
        .publish("added", &added, &account.path(&format!("{FONTS}/crowbaros-added")))
        .unwrap();
    drop(store);
    account.write(&format!("{FONTS}/crowbaros-added/by-hand.ttf"), "by hand");
    account.write(&format!("{FONTS}/crowbaros-geist/geist.ttf"), "by hand");
    let fira_file = format!("crowbaros-fira-code/{first}");
    let own = [
        ("FiraCode Nerd Font", "100", fira_file.as_str()),
        ("Mine", "0", "crowbaros-added/mine.ttf"),
        ("By Hand", "0", "crowbaros-added/by-hand.ttf"),
        ("Geist", "0", "crowbaros-geist/geist.ttf"),
        ("Theirs", "0", "Theirs/theirs.ttf"),
        ("Odd", "0", "crowbaros-unknown/odd.ttf"),
    ]
    .map(|(name, spacing, file)| format!("{name}\t{spacing}\t80\t0\tFalse\t{home}/.local/share/fonts/{file}\n"))
    .concat();
    let list = script(
        account.dir.path(),
        "fc-list",
        &format!("cat <<'END'\n{LISTED}{own}END\n"),
    );
    let [interface, monospace] = account.packs.fonts_with(&list).unwrap();
    let shown = |fonts: &[FontFamily]| {
        fonts
            .iter()
            .map(|font| (font.name.to_string(), font.symbols, font.source.removable()))
            .collect::<Vec<_>>()
    };
    let row = |name: &str, symbols, removable| (name.to_owned(), symbols, removable);
    assert_eq!(
        shown(&interface),
        [
            row("Manrope", false, false),
            row("By Hand", false, false),
            row("Geist", false, false),
            row("inter tight", false, false),
            row("Mine", false, true),
            row("Mixed", false, false),
            row("Odd", false, false),
            row("Theirs", false, false),
            row("Zilla Slab", false, false),
        ]
    );
    assert_eq!(
        shown(&monospace),
        [
            row("IBM Plex Mono", false, false),
            row("DejaVu Sans Mono", false, false),
            row("FiraCode Nerd Font", true, true),
        ]
    );
    assert_eq!(monospace[2].source, FontSource::Pack("fira-code".into()));
    let silent = script(account.dir.path(), "silent", "exit 1\n");
    assert_eq!(
        account.packs.fonts_with(&silent).unwrap_err().kind,
        ErrorKind::Unavailable
    );
}

const SCAN: &str = "font=$(cat)
case $font in *broken*) exit 0;; esac
for family in ${font#????}; do printf '%s\\t0\\t80\\t0\\tFalse\\t/dev/stdin\\n' \"${family%%-*}\"; done
";

fn font(families: &str) -> Vec<u8> {
    format!("true{families}").into_bytes()
}

fn names(names: &[&str]) -> Vec<FontName> {
    names.iter().map(|name| FontName::new(name).unwrap()).collect()
}

#[test]
fn a_persons_own_files_are_copied_once_and_go_to_the_trash() {
    let account = Account::new();
    let scan = script(account.dir.path(), "fc-scan", SCAN);
    account.write("in/My Font (1).TTF", font("Mine-one"));
    account.write("in/other/My Font (1).TTF", font("Mine-two Second"));
    account.write("in/broken.otf", b"OTTObroken");
    account.write("in/notes.txt", font("Mine-one"));
    account.write("in/fake.ttf", b"words");
    let at = |file: &str| account.dir.path().join("in").join(file);
    let add = |files: &[&str]| {
        let files: Vec<_> = files.iter().map(|file| at(file)).collect();
        account.packs.add_fonts_with(&scan, &files)
    };
    let added = add(&[
        "My Font (1).TTF",
        "other/My Font (1).TTF",
        "broken.otf",
        "notes.txt",
        "fake.ttf",
        "gone.ttf",
    ]);
    let added = added.unwrap();
    assert_eq!((added.names, added.changed), (names(&["Mine", "Second"]), true));
    assert_eq!(added.refused, ["broken.otf", "notes.txt", "fake.ttf"]);
    assert_eq!(added.unread, ["gone.ttf"]);
    let folder = format!("{FONTS}/crowbaros-added");
    let both = ["My-Font--1-2.ttf", "My-Font--1.ttf", store::RECEIPT];
    assert_eq!(account.inside(&folder), both);
    assert!(!add(&["My Font (1).TTF"]).unwrap().changed);
    assert_eq!(account.inside(&folder), both);
    assert_eq!(fs::read(at("My Font (1).TTF")).unwrap(), font("Mine-one"));
    let refused = add(&["fake.ttf"]).unwrap_err();
    assert_eq!(
        (refused.kind, refused.message.contains("fake.ttf")),
        (ErrorKind::InvalidInput, true)
    );
    for (files, words) in [
        (vec!["gone.ttf"], "Could not read gone.ttf."),
        (vec!["gone.ttf", "away.otf"], "Could not read any of these files."),
        (vec!["gone.ttf", "fake.ttf"], "None of these files is a font."),
    ] {
        let error = add(&files).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.starts_with(words), "{error}");
    }
    assert_eq!(
        account.packs.add_fonts_with(&scan, &[]).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(account.packs.remove_font("Other").unwrap(), None);
    let removed = account.packs.remove_font("Second").unwrap().unwrap();
    assert_eq!((removed.names, removed.trashed), (names(&["Mine", "Second"]), true));
    assert_eq!(account.inside(&folder), ["My-Font--1.ttf", store::RECEIPT]);
    assert!(account.packs.remove_font("Mine").unwrap().is_some());
    assert_eq!(account.inside(FONTS), Vec::<String>::new());
    assert_eq!(account.inside("home/.local/share/Trash/files").len(), 2);
    assert_eq!(account.packs.remove_font("Mine").unwrap(), None);
}

#[test]
fn an_addition_that_stops_partway_takes_back_what_it_had_placed() {
    let account = Account::new();
    let scan = script(account.dir.path(), "fc-scan", SCAN);
    account.write("a.ttf", font("First"));
    let add = |file: &str| account.packs.add_fonts_with(&scan, &[account.dir.path().join(file)]);
    add("a.ttf").unwrap();
    let folder = account.packs.home.join(".local/share/fonts/crowbaros-added");
    let receipt = store::Receipt::read(&folder, "added").unwrap();
    let pieces = [Piece::new("b.ttf", font("Second")), Piece::new("a.ttf", font("Third"))];
    let store = account.packs.store().unwrap();
    let error = store.extend(&receipt, &pieces, &folder).unwrap_err();
    assert!(error.message.contains("Nothing was installed"));
    assert_eq!(
        account.inside(&format!("{FONTS}/crowbaros-added")),
        ["a.ttf", store::RECEIPT]
    );
    assert_eq!(store::Receipt::read(&folder, "added"), Some(receipt));
    assert_eq!(fs::read(folder.join("a.ttf")).unwrap(), font("First"));
}

#[test]
fn an_action_refuses_a_font_or_a_pack_that_is_not_installed_and_takes_any_capitals() {
    use crowbar_theme::{icons::AppIcons, typography::FontEdits};
    let account = Account::new();
    let installed = "CaskaydiaMono Nerd Font\t100\t80\t0\tFalse\t/usr/share/fonts/c.ttf\n";
    let list = script(
        account.dir.path(),
        "fc-list",
        &format!("cat <<'END'\n{LISTED}{installed}END\n"),
    );
    let choose = |interface: &str, icons: Option<AppIcons>| {
        let mut fonts = FontEdits {
            interface: Some(FontName::new(interface).unwrap()),
            monospace: None,
        };
        let checked = account.packs.check_choices_with(&list, &mut fonts, icons);
        checked.map(|()| fonts.interface.unwrap().to_string())
    };
    assert_eq!(choose("Inter Tight", None).unwrap(), "inter tight");
    for known in ["Cascadia Mono Nerd Font", "caskaydiamono nerd font"] {
        assert_eq!(choose(known, None).unwrap(), "CaskaydiaMono Nerd Font");
    }
    assert_eq!(choose("Manrope", Some(AppIcons::Own)).unwrap(), "Manrope");
    assert!(
        choose("Nowhere Sans", None)
            .unwrap_err()
            .message
            .contains("Nowhere Sans")
    );
    let gone = AppIcons::Pack(PackName::new("crowbaros-gone").unwrap());
    assert!(
        choose("Manrope", Some(gone))
            .unwrap_err()
            .message
            .contains("crowbaros-gone")
    );
}

#[test]
fn a_font_pattern_asks_for_one_family_alone() {
    let args = fontconfig::family_args(FontName::new("Fira Code-Retina").unwrap());
    assert_eq!(args[2], ":family=Fira Code\\-Retina");
}

#[test]
fn a_name_removes_what_the_list_shows_under_it_and_no_other_font_of_that_name() {
    let account = Account::new();
    let scan = script(account.dir.path(), "fc-scan", SCAN);
    let inter = PACKS.iter().find(|pack| pack.id == "inter").unwrap();
    let files = inter.downloads.iter().map(|download| match download.take {
        Take::File(name) => Piece::new(name, font("Inter")),
        _ => unreachable!(),
    });
    let files: Vec<_> = files.collect();
    let folder = account.packs.folder(inter);
    account
        .packs
        .store()
        .unwrap()
        .publish(inter.id, &files, &folder)
        .unwrap();
    account.write("mine.ttf", font("Inter-mine"));
    let mine = [account.dir.path().join("mine.ttf")];
    account.packs.add_fonts_with(&scan, &mine).unwrap();
    let source = || {
        let line = |file: PathBuf| format!("Inter\t0\t80\t0\tFalse\t{}\n", file.display());
        let added = account.packs.home.join(".local/share/fonts/crowbaros-added/mine.ttf");
        let faces = fontconfig::read_faces(&(line(folder.join("Inter-Regular.otf")) + &line(added)));
        let [interface, _] = account.packs.families(&faces);
        interface
            .into_iter()
            .find(|family| family.name.as_str() == "Inter")
            .unwrap()
            .source
    };
    assert_eq!(source(), FontSource::Added);
    let removed = account.packs.remove_font("Inter").unwrap().unwrap();
    assert_eq!((removed.names, removed.trashed), (names(&["Inter"]), true));
    assert!(account.packs.has(inter));
    assert_eq!(source(), FontSource::Pack("inter".into()));

    account.packs.add_fonts_with(&scan, &mine).unwrap();
    assert!(!account.packs.remove_font("inter").unwrap().unwrap().trashed);
    assert!(!account.packs.has(inter));
    assert_eq!(source(), FontSource::Added);
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Free,
    Empty,
    File,
    Link,
    Foreign,
    Whole,
    Joined,
    Altered,
    Swapped,
    Partial,
    Emptied,
    Another,
}

fn place() -> impl Strategy<Value = Place> {
    use Place::{Altered, Another, Emptied, Empty, File, Foreign, Free, Joined, Link, Partial, Swapped, Whole};
    prop::sample::select(vec![
        Free, Empty, File, Link, Foreign, Whole, Joined, Altered, Swapped, Partial, Emptied, Another,
    ])
}

fn everything(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_symlink() {
                found.insert(
                    path.clone(),
                    fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes(),
                );
            } else {
                found.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    found
}

impl Account {
    fn arrange(&self, folder: &Path, id: &str, place: Place, pieces: &[Piece]) {
        let foreign = |path: PathBuf| fs::write(&path, format!("foreign {}", path.display())).unwrap();
        fs::create_dir_all(folder.parent().unwrap()).unwrap();
        match place {
            Place::Free => return,
            Place::Empty => return fs::create_dir(folder).unwrap(),
            Place::File => return foreign(folder.to_owned()),
            Place::Link => {
                let elsewhere = self
                    .dir
                    .path()
                    .join(format!("elsewhere-{}", folder.file_name().unwrap().display()));
                self.arrange(&elsewhere, id, Place::Whole, pieces);
                return symlink(elsewhere, folder).unwrap();
            }
            Place::Foreign => {
                fs::create_dir(folder).unwrap();
                for piece in pieces {
                    fs::create_dir_all(folder.join(&piece.path).parent().unwrap()).unwrap();
                    foreign(folder.join(&piece.path));
                }
                return;
            }
            _ => {}
        }
        fs::create_dir(folder).unwrap();
        let id = if matches!(place, Place::Another) { "another" } else { id };
        let receipt = store::Receipt::new(id, pieces.iter().map(Piece::entry).collect());
        receipt.write(folder).unwrap();
        for piece in pieces {
            fs::create_dir_all(folder.join(&piece.path).parent().unwrap()).unwrap();
            piece.place(folder, false).unwrap();
        }
        let first = folder.join(&pieces[0].path);
        match place {
            Place::Joined => {
                foreign(folder.join("notes.txt"));
                fs::create_dir_all(folder.join("apps")).unwrap();
                foreign(folder.join("apps/mine.svg"));
                fs::create_dir(folder.join("deep")).unwrap();
                foreign(folder.join("deep/mine.svg"));
            }
            Place::Altered => {
                let mut bytes = fs::read(&first).unwrap();
                bytes[0] ^= 1;
                fs::write(&first, bytes).unwrap();
            }
            Place::Swapped => {
                fs::remove_file(&first).unwrap();
                symlink(self.dir.path().join("elsewhere"), &first).unwrap();
            }
            Place::Partial => fs::remove_file(&first).unwrap(),
            Place::Emptied => fs::write(&first, "").unwrap(),
            _ => {}
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn whatever_is_in_the_way_no_byte_that_is_not_ours_is_lost(
        places in prop::array::uniform4(place()),
        acts in prop::collection::vec(0..6usize, 1..7),
    ) {
        let account = Account::new();
        let (bytes, font_pack) = font_archive(&account);
        let curl = account.curl(&bytes, OK);
        let scan = script(account.dir.path(), "fc-scan", SCAN);
        account.write("mine.ttf", font("Mine-new"));
        account.write("elsewhere", "elsewhere");
        let icon_pack = pack("sample-icons", Kind::Icons, b"", Take::Icons { folders: &[], license: "" });
        let added_folder = account.packs.added_folder();
        let staging = account.packs.home.join(".local/share/crowbaros/packs/unfinished-old");
        let fonts = || vec![Piece::new("A.ttf", b"a".to_vec()), Piece::new("OFL.txt", b"terms".to_vec())];
        let icons = || {
            let mut link = Piece::new("apps/b.svg", Vec::new());
            link.content = store::Content::Link("a.svg".into());
            vec![Piece::new("index.theme", b"index".to_vec()), Piece::new("apps/a.svg", b"icon".to_vec()), link]
        };
        let mine = || vec![Piece { fonts: names(&["Mine"]), ..Piece::new("mine.ttf", font("Mine-old")) }];
        let folders = [
            (account.packs.folder(font_pack), font_pack.id, fonts()),
            (account.packs.folder(icon_pack), icon_pack.id, icons()),
            (added_folder, "added", mine()),
            (staging, "sample", fonts()),
        ];
        let mut ours = BTreeSet::new();
        for ((folder, id, pieces), place) in folders.iter().zip(places) {
            account.arrange(folder, id, place, pieces);
            let is_leftover = folder.starts_with(account.packs.home.join(".local/share/crowbaros"));
            if matches!(place, Place::Whole | Place::Joined | Place::Altered | Place::Swapped | Place::Partial | Place::Emptied) || is_leftover && matches!(place, Place::Another) {
                ours.insert(folder.join(store::RECEIPT));
                ours.extend(pieces.iter().filter(|piece| piece.entry().is_ours(folder)).map(|piece| folder.join(&piece.path)));
            }
        }
        let mut foreign = everything(account.dir.path());
        foreign.retain(|path, _| !ours.contains(path) && !path.ends_with("asked"));
        for act in acts {
            let progress = Progress { downloaded: &|_| (), cancelled: &|| false };
            let _ = match act {
                0 => account.packs.install_with(&curl, font_pack, &progress).map(drop),
                1 => account.packs.remove(font_pack).map(drop),
                2 => account.packs.remove(icon_pack).map(drop),
                3 => account.packs.add_fonts_with(&scan, &[account.dir.path().join("mine.ttf")]).map(drop),
                4 => account.packs.remove_font("Mine").map(drop),
                _ => account.packs.store().map(drop).map_err(|error| store::failure(&error)),
            };
            let now = everything(account.dir.path());
            for (path, bytes) in &foreign {
                prop_assert_eq!(now.get(path), Some(bytes), "{:?} after act {}", path, act);
            }
        }
        prop_assert!(!account.packs.has(font_pack) || fs::read(account.packs.folder(font_pack).join("A.ttf")).unwrap() == b"a");
    }
}

#[test]
fn what_is_in_a_packs_place_is_named_before_anything_is_downloaded() {
    let pieces = || {
        [
            Piece::new("A.ttf", b"a".to_vec()),
            Piece::new("OFL.txt", b"terms".to_vec()),
        ]
    };
    for (place, words) in [
        (Place::File, "is another file"),
        (Place::Link, "is another file"),
        (Place::Foreign, "was not made by CrowbarOS"),
        (Place::Another, "was not made by CrowbarOS"),
        (Place::Joined, "holds files that CrowbarOS did not put there"),
        (Place::Altered, "holds files that CrowbarOS did not put there"),
        (Place::Swapped, "holds files that CrowbarOS did not put there"),
    ] {
        let account = Account::new();
        let (bytes, pack) = font_archive(&account);
        account.arrange(&account.packs.folder(pack), pack.id, place, &pieces());
        assert_eq!(account.packs.has(pack), matches!(place, Place::Joined), "{place:?}");
        if account.packs.has(pack) {
            fs::remove_file(account.packs.folder(pack).join("A.ttf")).unwrap();
        }
        let error = account.install(&account.curl(&bytes, OK), pack).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(
            error.message.starts_with("~/.local/share/fonts/crowbaros-sample "),
            "{error}"
        );
        assert!(error.message.contains(words), "{place:?}: {error}");
        assert!(!account.dir.path().join("asked").exists());
    }
    for place in [Place::Free, Place::Empty, Place::Partial, Place::Emptied] {
        let account = Account::new();
        let (bytes, pack) = font_archive(&account);
        account.arrange(&account.packs.folder(pack), pack.id, place, &pieces());
        assert_eq!(
            account.install(&account.curl(&bytes, OK), pack).unwrap(),
            Installed::Now,
            "{place:?}"
        );
        assert!(account.packs.has(pack));
    }
}

#[test]
fn removing_a_pack_leaves_the_files_that_joined_it() {
    let account = Account::new();
    let (bytes, pack) = font_archive(&account);
    account.install(&account.curl(&bytes, OK), pack).unwrap();
    let folder = format!("{FONTS}/crowbaros-sample");
    account.write(&format!("{folder}/Mine.ttf"), "mine");
    assert!(account.packs.remove(pack).unwrap());
    assert_eq!(account.inside(&folder), ["Mine.ttf"]);
    let error = account.packs.remove(pack).unwrap_err();
    assert!(error.message.contains("was not made by CrowbarOS"), "{error}");
}

#[test]
fn what_a_cut_short_install_left_goes_with_the_next_one_and_an_unmarked_folder_stays() {
    let account = Account::new();
    let (bytes, pack) = font_archive(&account);
    let staging = account.packs.home.join(".local/share/crowbaros/packs");
    let pieces = [
        Piece::new("A.ttf", b"a".to_vec()),
        Piece::new("OFL.txt", b"terms".to_vec()),
    ];
    for (name, place) in [
        ("left", Place::Partial),
        ("whole", Place::Whole),
        ("unmarked", Place::Foreign),
    ] {
        account.arrange(&staging.join(format!("unfinished-{name}")), "sample", place, &pieces);
    }
    account.install(&account.curl(&bytes, OK), pack).unwrap();
    assert_eq!(
        account.inside("home/.local/share/crowbaros/packs"),
        ["unfinished-unmarked"]
    );
    assert_eq!(
        account.inside("home/.local/share/crowbaros/packs/unfinished-unmarked"),
        ["A.ttf", "OFL.txt"]
    );
}

const REAL_FONT: &[u8] = include_bytes!("../../../crowbar-ui/fonts/Manrope-Regular.ttf");
const EVEN_FONT: &[u8] = include_bytes!("../../../crowbar-ui/fonts/IBMPlexMono-Regular.ttf");

impl Account {
    fn fontconfig(&self) -> Option<[String; 2]> {
        let [fonts, cache] = [FONTS, "cache"].map(|folder| self.dir.path().join(folder).display().to_string());
        self.write(
            "fonts.conf",
            format!("<fontconfig><dir>{fonts}</dir><cachedir>{cache}</cachedir></fontconfig>"),
        );
        let conf = self.dir.path().join("fonts.conf");
        let real = |name: &str, program: &str| {
            Path::new(program).exists().then(|| {
                let text = format!("FONTCONFIG_FILE='{}' exec {program} \"$@\"\n", conf.display());
                script(self.dir.path(), name, &text)
            })
        };
        real("fc-list", fontconfig::LIST_PATH)
            .zip(real("fc-scan", fontconfig::SCAN_PATH))
            .map(|(list, scan)| [list, scan])
    }
}

#[test]
fn fontconfig_names_a_font_the_moment_it_is_added_or_installed_and_no_longer_once_it_is_removed() {
    let account = Account::new();
    let Some([list, scan]) = account.fontconfig() else {
        return;
    };
    let source = |name: &str| {
        let lists = account.packs.fonts_with(&list).ok()?;
        let font = lists.into_iter().flatten().find(|font| font.name.as_str() == name)?;
        Some(font.source)
    };
    account.write("In/Even.ttf", EVEN_FONT);
    account.write("In/Plain.ttf", REAL_FONT);
    account
        .packs
        .add_fonts_with(&scan, &[account.dir.path().join("In/Even.ttf")])
        .unwrap();
    let plain = [account.dir.path().join("In/Plain.ttf")];
    let faces = |name: &str| {
        let output = Command::new(&list)
            .args(fontconfig::family_args(FontName::new(name).unwrap()))
            .output()
            .unwrap();
        fontconfig::read_faces(&String::from_utf8(output.stdout).unwrap()).len()
    };
    assert_eq!((faces("IBM Plex Mono"), faces("Manrope")), (1, 0));
    for round in 0..4 {
        account.packs.add_fonts_with(&scan, &plain).unwrap();
        assert_eq!(faces("Manrope"), 1, "round {round}");
        assert!(account.packs.remove_font("Manrope").unwrap().is_some());
        assert_eq!(faces("Manrope"), 0, "round {round}");
    }
    assert!(account.packs.remove_font("IBM Plex Mono").unwrap().is_some());
    for round in 0..6 {
        let name = NAMES[round % 2];
        account.write(&format!("In/{name}.ttf"), called(name));
        let file = [account.dir.path().join(format!("In/{name}.ttf"))];
        account.packs.add_fonts_with(&scan, &file).unwrap();
        let listed = NAMES.map(faces);
        assert_eq!(listed, NAMES.map(|known| usize::from(known == name)), "round {round}");
        assert!(account.packs.remove_font(name).unwrap().is_some());
    }
    account.write("release/A.ttf", REAL_FONT);
    account.write("release/OFL.txt", "terms");
    let bytes = account.packed("release", "--xz");
    let take = Take::Files(Archive::TarXz, &["A.ttf", "OFL.txt"]);
    let pack = pack("sample", Kind::MonospaceFont, &bytes, take);
    let curl = account.curl(&bytes, OK);
    for round in 0..3 {
        account.install(&curl, pack).unwrap();
        assert_eq!(faces("Manrope"), 1, "round {round}");
        assert!(account.packs.remove(pack).unwrap());
        assert_eq!(faces("Manrope"), 0, "round {round}");
    }
    assert_eq!(source("DejaVu Sans"), None);
}

const NAMES: [&str; 3] = ["Mankind", "Mantled", "Maroons"];

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

fn called(name: &str) -> Vec<u8> {
    let (from, to) = (wide("Manrope"), wide(name));
    assert_eq!(from.len(), to.len());
    let mut font = REAL_FONT.to_vec();
    while let Some(at) = font.windows(from.len()).position(|part| part == from) {
        font[at..at + to.len()].copy_from_slice(&to);
    }
    font
}

fn also_called_manrope(name: &str) -> Vec<u8> {
    const RECORD: usize = 12;
    const VERSION: usize = 5;
    const SPARE: usize = 25;
    let mut font = called(name);
    let number = |font: &[u8], at: usize| usize::from(u16::from_be_bytes([font[at], font[at + 1]]));
    let entry = font.windows(4).position(|tag| tag == b"name").unwrap();
    let table = u32::from_be_bytes(font[entry + 8..entry + 12].try_into().unwrap()) as usize;
    let of = |kind: usize| {
        (0..number(&font, table + 2))
            .map(|at| table + 6 + RECORD * at)
            .find(|record| number(&font, record + 6) == kind)
            .unwrap()
    };
    let (version, spare) = (of(VERSION), of(SPARE));
    let second = wide("Manrope");
    let place = number(&font, version + 10);
    let text = table + number(&font, table + 4) + place;
    assert!(number(&font, version + 8) >= second.len());
    font[text..text + second.len()].copy_from_slice(&second);
    for (field, value) in [(4, 0x407), (6, 1), (8, second.len()), (10, place)] {
        font[spare + field..spare + field + 2].copy_from_slice(&(value as u16).to_be_bytes());
    }
    font
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Add(usize),
    Remove(usize),
    Install,
    Uninstall,
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn fontconfig_lists_the_fonts_that_are_there_after_every_change_however_fast(
        changes in prop::collection::vec(prop_oneof![
            4 => (0..NAMES.len()).prop_map(Change::Add),
            4 => (0..NAMES.len()).prop_map(Change::Remove),
            1 => Just(Change::Install),
            1 => Just(Change::Uninstall),
        ], 1..10),
    ) {
        let account = Account::new();
        let Some([list, scan]) = account.fontconfig() else { return Ok(()) };
        let files = NAMES.map(|name| {
            account.write(&format!("in/{name}.ttf"), called(name));
            account.dir.path().join(format!("in/{name}.ttf"))
        });
        let pack = pack("sample", Kind::MonospaceFont, b"", Take::File("Even.ttf"));
        let mut there = BTreeSet::new();
        for change in changes {
            match change {
                Change::Add(at) => {
                    account.packs.add_fonts_with(&scan, &files[at..=at]).unwrap();
                    there.insert(NAMES[at]);
                }
                Change::Remove(at) => {
                    account.packs.remove_font(NAMES[at]).unwrap();
                    there.remove(NAMES[at]);
                }
                Change::Install => {
                    let even = [Piece::new("Even.ttf", EVEN_FONT.to_vec())];
                    account.packs.store().unwrap().publish(pack.id, &even, &account.packs.folder(pack)).unwrap();
                    there.insert("IBM Plex Mono");
                }
                Change::Uninstall => {
                    account.packs.remove(pack).unwrap();
                    there.remove("IBM Plex Mono");
                }
            }
            let faces = account.packs.faces_listed(&list, fontconfig::list_args()).unwrap();
            let listed: BTreeSet<_> = faces.iter().map(|face| face.family.as_str()).collect();
            prop_assert_eq!(&listed, &there, "after {:?}", change);
        }
    }
}

#[test]
fn a_font_that_also_goes_by_the_name_of_a_bundled_one_is_not_handed_over() {
    for (font, handed) in [(called("Mankind"), true), (also_called_manrope("Mankind"), false)] {
        let account = Account::new();
        let Some([list, scan]) = account.fontconfig() else {
            break;
        };
        account.write(&format!("{FONTS}/mine.ttf"), &font);
        let files = drawn::files_of_font(&account.packs, &list, &scan, names(&["Mankind"])[0]);
        let expected = if handed {
            Ok(vec![font])
        } else {
            Err(FontRefusal::NotTheFont)
        };
        assert!(files == expected, "{handed}: {:?}", files.err());
    }
    for (printed, names_it) in [
        ("Mankind\t0\t80\t0\tFalse\t/f\nMankind,Manrope\n", true),
        ("Mankind\t0\t80\t0\tFalse\t/f\nMankind, ibm plex mono \n", true),
        ("Bad\"\t0\t80\t0\tFalse\t/f\nBad\",IBM Plex Mono\n", true),
        ("Mankind\t0\t80\t0\tFalse\t/Manrope\nMankind,Manrope Wide\n", false),
    ] {
        assert_eq!(fontconfig::names_a_bundled_font(printed), names_it, "{printed}");
    }
}

#[test]
fn only_whole_files_of_the_asked_family_within_the_bounds_are_handed_over() {
    let account = Account::new();
    let scan = script(account.dir.path(), "fc-scan", SCAN);
    let faces: String = (1..=9)
        .map(|weight| {
            account.write(&format!("fonts/{weight}.ttf"), font(&format!("Mine-{weight}")));
            let file = account.dir.path().join(format!("fonts/{weight}.ttf"));
            format!("Mine\t0\t{}\t0\tFalse\t{}\n", weight * 40, file.display())
        })
        .collect();
    let list = |faces: &str| script(account.dir.path(), "fc-list", &format!("cat <<'END'\n{faces}END\n"));
    let files = |list: String| drawn::files_of_font(&account.packs, &list, &scan, names(&["Mine"])[0]);
    let picked = ["Mine-2", "Mine-4", "Mine-5"].map(font);
    assert_eq!(files(list(&faces)).unwrap(), picked);
    assert_eq!(files(list("")), Err(FontRefusal::Missing));
    account.write("fonts/4.ttf", font("Other"));
    assert_eq!(files(list(&faces)), Err(FontRefusal::NotTheFont));
    account.write("fonts/4.ttf", font("Mine Manrope"));
    assert_eq!(files(list(&faces)), Err(FontRefusal::NotTheFont));
    account.write("fonts/4.ttf", "Mine");
    assert_eq!(files(list(&faces)), Err(FontRefusal::NotTheFont));
    let long = fs::File::create(account.path("fonts/4.ttf")).unwrap();
    long.set_len(crowbar_protocol::launcher::MAX_FONT_BYTES).unwrap();
    assert_eq!(files(list(&faces)), Err(FontRefusal::TooLarge));
}

#[test]
fn without_a_connection_curl_itself_leads_to_words_about_the_connection() {
    if !Path::new(curl::PROGRAM_PATH).exists() {
        return;
    }
    let account = Account::new();
    let download = Download {
        url: "https://127.0.0.1:9/release",
        sha256: "",
        bytes: 1,
        take: Take::File("A.ttf"),
    };
    let known = pack("sample", Kind::MonospaceFont, b"", Take::File("A.ttf"));
    let pack = Box::leak(Box::new(Pack {
        downloads: Box::leak(Box::new([download])),
        ..*known
    }));
    let error = account.install(curl::PROGRAM_PATH, pack).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert!(error.message.contains("Check the connection"), "{error}");
    assert_eq!(account.inside(FONTS), Vec::<String>::new());
}
