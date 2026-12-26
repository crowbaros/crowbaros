use super::icon_cache::{DRAWN, Known, PROBES};
use super::offers::MAX_OFFERS;
use super::*;
use crate::sys;
use crowbar_actions::apps::{MAX_ICON_SOURCE_EDGE, MAX_SVG_ICON_BYTES};
use crowbar_fs::inotify::{Event, Inotify};
use crowbar_theme::icons::{AppIcons, PackName};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tempfile::TempDir;

const PATH: &str = "/usr/bin:/bin";
const RED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##;

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        for folder in [
            "home/.local/share/applications",
            "system/applications",
            "system/icons",
            "pixmaps",
        ] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        Self { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn places(&self) -> Places {
        Places {
            home: self.home(),
            uid: sys::uid(),
            system_uid: sys::uid(),
            system_applications: vec![
                self.dir.path().join("local/applications"),
                self.dir.path().join("system/applications"),
            ],
            package_applications: self.dir.path().join("system/applications"),
            icons: IconFolders::in_places(
                self.home(),
                vec![self.dir.path().join("system/icons")],
                self.dir.path().join("pixmaps"),
            ),
            recipes: self.dir.path().join("recipes"),
            base_apps: self.dir.path().join("base-apps"),
            system: self.dir.path().join("root"),
            // Long enough that no test but the one about time runs out of it.
            draw_budget: Duration::from_secs(60),
            // Each fixture its own, so one test's late drawings hold up no other's.
            late: Box::leak(Box::new(AtomicUsize::new(0))),
            lstat,
            read: read_owned,
            draw: draw_icon,
        }
    }

    fn write(&self, relative: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let path = self.dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path
    }

    fn entry(&self, name: &str, extra: &str) -> PathBuf {
        self.write(
            &format!("home/.local/share/applications/{name}"),
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n{extra}"),
        )
    }

    fn reply(&self) -> Value {
        reply(&self.places(), PATH)
    }
}

fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
        .write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn pixels(reply: &Value, name: &str) -> Vec<u8> {
    let icon = &reply["icons"][name];
    assert_eq!(
        (icon["width"].as_u64(), icon["height"].as_u64()),
        (Some(48), Some(48)),
        "{name}"
    );
    base64::engine::general_purpose::STANDARD
        .decode(icon["rgba"].as_str().unwrap())
        .unwrap()
}

fn centre(rgba: &[u8]) -> [u8; 4] {
    let at = ((ICON_EDGE / 2) * ICON_EDGE + ICON_EDGE / 2) as usize * 4;
    rgba[at..at + 4].try_into().unwrap()
}

#[test]
fn an_entry_in_the_persons_folder_comes_back_with_its_text_path_and_icon() {
    let home = Fixture::new();
    let entry = home.entry("mine.desktop", "Icon=mine\n");
    home.write(
        "home/.local/share/icons/hicolor/64x64/apps/mine.png",
        png(64, 64, [0, 0, 255, 255]),
    );
    let reply = home.reply();
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["omitted"], 0);
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], "mine.desktop");
    assert_eq!(entries[0]["path"], entry.to_str().unwrap());
    assert_eq!(entries[0]["text"], std::fs::read_to_string(&entry).unwrap());
    assert_eq!(entries[0].get("hidden"), None);
    let rgba = pixels(&reply, "mine");
    assert_eq!(rgba.len(), 48 * 48 * 4);
    assert_eq!(centre(&rgba), [0, 0, 255, 255]);
}

#[test]
fn the_reply_is_this_json() {
    let home = Fixture::new();
    let listed = home.entry("mine.desktop", "Icon=mine\n");
    home.entry("gone.desktop", "Hidden=true\nIcon=gone\n");
    home.entry("kept.desktop", "NoDisplay=true\n");
    home.write(
        "home/.local/share/icons/hicolor/48x48/apps/mine.png",
        png(48, 48, [0, 0, 255, 255]),
    );
    home.write(
        "home/.local/share/icons/hicolor/48x48/apps/gone.png",
        png(48, 48, [0, 255, 0, 255]),
    );
    home.write(
        "system/applications/sys.desktop",
        "[Desktop Entry]\nType=Application\nName=Sys\nExec=true\nIcon=sys\n",
    );
    home.write("system/icons/hicolor/48x48/apps/sys.png", png(48, 48, [255, 0, 0, 255]));
    let square = |rgba: [u8; 4]| base64::engine::general_purpose::STANDARD.encode(rgba.repeat(48 * 48));
    let reply = home.reply();
    assert_eq!(
        reply,
        json!({
            "ok": true,
            "entries": [
                {"id": "gone.desktop", "hidden": true},
                {"id": "kept.desktop", "hidden": true},
                {
                    "id": "mine.desktop",
                    "path": listed.to_str().unwrap(),
                    "text": "[Desktop Entry]\nType=Application\nName=mine.desktop\nExec=true\nIcon=mine\n",
                },
            ],
            "icons": {
                "mine": {"width": 48, "height": 48, "rgba": square([0, 0, 255, 255])},
                "sys": {"width": 48, "height": 48, "rgba": square([255, 0, 0, 255])},
            },
            "offers": [],
            "removable": [],
            "omitted": 0,
            "deferred": 0,
        })
    );
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries[0].as_object().unwrap().len(), 2);
    assert_eq!(entries[2].as_object().unwrap().len(), 3);
}

#[test]
fn no_folder_of_entries_is_no_entries() {
    let home = Fixture::new();
    std::fs::remove_dir(home.home().join(".local/share/applications")).unwrap();
    assert_eq!(
        home.reply(),
        json!({"ok": true, "entries": [], "icons": {}, "offers": [], "removable": [], "omitted": 0, "deferred": 0})
    );
}

#[test]
fn an_svg_is_drawn_into_the_square_keeping_its_shape() {
    let home = Fixture::new();
    home.entry("wide.desktop", "Icon=wide\n");
    home.write(
        "home/.local/share/icons/hicolor/scalable/apps/wide.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="#00ff00"/></svg>"##,
    );
    let rgba = pixels(&home.reply(), "wide");
    assert_eq!(centre(&rgba), [0, 255, 0, 255]);
    assert_eq!(rgba[3], 0);
}

#[test]
fn an_icon_is_found_by_full_path_in_the_systems_folders_and_among_pixmaps() {
    let home = Fixture::new();
    let full = home.write("home/pictures/full.svg", RED_SVG);
    let elsewhere = home.write("elsewhere/outside.svg", RED_SVG);
    home.write(
        "system/icons/hicolor/48x48/apps/system.png",
        png(48, 48, [1, 2, 3, 255]),
    );
    home.write("pixmaps/legacy.png", png(32, 32, [4, 5, 6, 255]));
    home.write("pixmaps/named.svg", RED_SVG);
    home.entry("a.desktop", &format!("Icon={}\n", full.display()));
    home.entry("b.desktop", "Icon=system\n");
    home.entry("c.desktop", "Icon=legacy\n");
    home.entry("d.desktop", "Icon=named.svg\n");
    home.entry("e.desktop", &format!("Icon={}\n", elsewhere.display()));
    let reply = home.reply();
    assert_eq!(centre(&pixels(&reply, full.to_str().unwrap())), [255, 0, 0, 255]);
    assert_eq!(centre(&pixels(&reply, "system")), [1, 2, 3, 255]);
    assert_eq!(centre(&pixels(&reply, "legacy")), [4, 5, 6, 255]);
    assert_eq!(centre(&pixels(&reply, "named.svg")), [255, 0, 0, 255]);
    assert_eq!(reply["icons"].get(elsewhere.to_str().unwrap()), None);
}

#[test]
fn the_persons_icon_comes_before_the_systems_and_scalable_before_png() {
    let home = Fixture::new();
    home.entry("x.desktop", "Icon=x\n");
    home.write("system/icons/hicolor/scalable/apps/x.svg", RED_SVG);
    home.write(
        "home/.local/share/icons/hicolor/128x128/apps/x.png",
        png(128, 128, [9, 9, 9, 255]),
    );
    assert_eq!(centre(&pixels(&home.reply(), "x")), [9, 9, 9, 255]);
    home.write("home/.local/share/icons/hicolor/scalable/apps/x.svg", RED_SVG);
    assert_eq!(centre(&pixels(&home.reply(), "x")), [255, 0, 0, 255]);
}

#[test]
fn an_icon_comes_from_the_chosen_pack_and_from_the_app_where_the_pack_lacks_it() {
    let home = Fixture::new();
    let (own, packed) = ([0, 0, 255, 255], [255, 0, 0, 255]);
    for name in ["drawn", "lacked"] {
        home.entry(&format!("{name}.desktop"), &format!("Icon={name}\n"));
        home.write(&format!("system/icons/hicolor/48x48/apps/{name}.png"), png(48, 48, own));
    }
    home.write(
        "home/.local/share/icons/pack/index.theme",
        "[Icon Theme]\nName=Pack\nDirectories=apps\n[apps]\nSize=48\nType=Scalable\nContext=Applications\n",
    );
    home.write("home/.local/share/icons/pack/apps/drawn.svg", RED_SVG);
    let shown = |pack: Option<&str>| {
        let mut places = home.places();
        places.icons = places.icons.with_pack(pack.map(|name| PackName::new(name).unwrap()));
        let reply = reply(&places, PATH);
        ["drawn", "lacked"].map(|name| centre(&pixels(&reply, name)))
    };
    assert_eq!(shown(None), [own, own]);
    assert_eq!(shown(Some("pack")), [packed, own]);
    assert_eq!(shown(Some("removed")), [own, own]);
    assert_eq!(shown(None), [own, own]);
}

#[test]
fn the_saved_icon_pack_is_looked_in_and_its_folders_are_not_watched() {
    let home = Fixture::new();
    home.write(
        "home/.local/share/icons/pack/index.theme",
        "[Icon Theme]\nName=Pack\nDirectories=apps\n[apps]\nSize=48\nContext=Applications\n",
    );
    let person = Account {
        name: "alex".into(),
        uid: sys::uid(),
        gid: 0,
        dir: home.home(),
        shell: "/bin/bash".into(),
    };
    let mut lock = theme_store(&person.dir).lock_appearance().unwrap();
    lock.save_preferences(|preferences| preferences.icons.apps = AppIcons::Pack(PackName::new("pack").unwrap()))
        .unwrap();
    let folder = home.home().join(".local/share/icons/pack/apps");
    assert!(Places::for_person(&person).icons.searched().contains(&folder));
    assert!(!Places::without_pack(&person).icons.searched().contains(&folder));
}

#[test]
fn a_system_entrys_icon_comes_back_but_not_the_entry() {
    let home = Fixture::new();
    home.write(
        "system/applications/sub/viewer.desktop",
        "[Desktop Entry]\nType=Application\nName=Viewer\nExec=v\nIcon=viewer\n",
    );
    home.write("system/icons/hicolor/scalable/apps/viewer.svg", RED_SVG);
    let reply = home.reply();
    assert_eq!(reply["entries"], json!([]));
    assert_eq!(centre(&pixels(&reply, "viewer")), [255, 0, 0, 255]);
}

#[test]
fn an_icon_that_is_missing_or_cannot_be_drawn_is_left_out() {
    let home = Fixture::new();
    home.entry("none.desktop", "");
    home.entry("missing.desktop", "Icon=missing\n");
    home.entry("broken.desktop", "Icon=broken\n");
    home.entry("fake.desktop", "Icon=fake\n");
    home.entry("relative.desktop", "Icon=../../etc/passwd.png\n");
    home.entry(
        "text.desktop",
        &format!("Icon={}\n", home.write("notes.txt", "hello").display()),
    );
    home.write("home/.local/share/icons/hicolor/scalable/apps/broken.svg", "<svg");
    home.write("home/.local/share/icons/hicolor/64x64/apps/fake.png", "not a png");
    let reply = home.reply();
    assert_eq!(reply["entries"].as_array().unwrap().len(), 6);
    assert_eq!(reply["icons"], json!({}));
}

#[test]
fn an_svg_draws_no_file_or_image_it_links_to() {
    let home = Fixture::new();
    let red = home.write("red.png", png(16, 16, [255, 0, 0, 255]));
    home.entry("link.desktop", "Icon=link\n");
    home.write(
        "home/.local/share/icons/hicolor/scalable/apps/link.svg",
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="16" height="16"><image width="16" height="16" xlink:href="{}"/></svg>"##,
            red.display()
        ),
    );
    assert_eq!(centre(&pixels(&home.reply(), "link")), [0, 0, 0, 0]);
}

#[test]
fn a_compressed_svg_is_not_unpacked() {
    let home = Fixture::new();
    home.entry("z.desktop", "Icon=z\n");
    home.write(
        "home/.local/share/icons/hicolor/scalable/apps/z.svg",
        [0x1f, 0x8b, 8, 0, 0, 0, 0, 0],
    );
    assert_eq!(home.reply()["icons"], json!({}));
}

#[test]
fn a_symlink_fifo_folder_hard_link_or_another_owners_entry_is_left_out() {
    let home = Fixture::new();
    let folder = home.home().join(".local/share/applications");
    let outside = home.write(
        "outside.desktop",
        "[Desktop Entry]\nType=Application\nName=Out\nExec=x\n",
    );
    std::os::unix::fs::symlink(&outside, folder.join("link.desktop")).unwrap();
    crate::sys::tests::mkfifo(&folder.join("pipe.desktop"));
    std::fs::create_dir(folder.join("dir.desktop")).unwrap();
    let linked = home.entry("linked.desktop", "");
    std::fs::hard_link(&linked, home.dir.path().join("second")).unwrap();
    home.write(
        "home/.local/share/applications/latin1.desktop",
        b"[Desktop Entry]\nName=\xe9\n",
    );
    home.write("home/.local/share/applications/notes.txt", "x");
    home.write("home/.local/share/applications/.hidden.desktop", "x");
    home.entry("good.desktop", "");
    let reply = home.reply();
    let ids: Vec<_> = reply["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].clone())
        .collect();
    assert_eq!(ids, [json!("good.desktop")]);
    let mut places = home.places();
    places.uid += 1;
    assert_eq!(super::reply(&places, PATH)["entries"], json!([]));
}

#[test]
fn a_symlinked_folder_of_entries_or_icons_is_not_followed_and_the_systems_icons_still_come() {
    let home = Fixture::new();
    home.write(
        "system/applications/viewer.desktop",
        "[Desktop Entry]\nType=Application\nName=Viewer\nExec=v\nIcon=viewer\n",
    );
    home.write("system/icons/hicolor/scalable/apps/viewer.svg", RED_SVG);
    let share = home.home().join(".local/share");
    home.write(
        "moved/apps/mine.desktop",
        "[Desktop Entry]\nType=Application\nName=M\nExec=x\nIcon=mine\n",
    );
    std::fs::remove_dir(share.join("applications")).unwrap();
    std::os::unix::fs::symlink(home.dir.path().join("moved/apps"), share.join("applications")).unwrap();
    let reply = home.reply();
    assert_eq!(reply["entries"], json!([]));
    assert_eq!(centre(&pixels(&reply, "viewer")), [255, 0, 0, 255]);
    std::fs::remove_file(share.join("applications")).unwrap();
    home.entry("mine.desktop", "Icon=mine\n");
    home.write("moved/icons/hicolor/scalable/apps/mine.svg", RED_SVG);
    std::os::unix::fs::symlink(home.dir.path().join("moved/icons"), share.join("icons")).unwrap();
    assert_eq!(home.reply()["icons"].get("mine"), None);
    std::fs::remove_file(share.join("icons")).unwrap();
    std::fs::create_dir_all(share.join("icons/hicolor/scalable/apps")).unwrap();
    std::os::unix::fs::symlink(
        home.dir.path().join("moved/icons/hicolor/scalable/apps/mine.svg"),
        share.join("icons/hicolor/scalable/apps/mine.svg"),
    )
    .unwrap();
    assert_eq!(home.reply()["icons"].get("mine"), None);
}

#[test]
fn a_link_in_the_systems_folders_is_followed_to_a_file_of_the_systems() {
    let home = Fixture::new();
    home.write("system/icons/hicolor/scalable/apps/real.svg", RED_SVG);
    let apps = home.dir.path().join("system/icons/hicolor/scalable/apps");
    std::os::unix::fs::symlink("real.svg", apps.join("linked.svg")).unwrap();
    std::os::unix::fs::symlink(apps.join("real.svg"), home.dir.path().join("pixmaps/pix.svg")).unwrap();
    let entry = home.write(
        "system/applications/real.desktop",
        "[Desktop Entry]\nType=Application\nName=R\nExec=r\nIcon=linked\n",
    );
    std::os::unix::fs::symlink(&entry, home.dir.path().join("system/applications/alias.desktop")).unwrap();
    home.write(
        "system/applications/sub/real.desktop",
        "[Desktop Entry]\nType=Application\nName=P\nExec=p\nIcon=pix\n",
    );
    let reply = home.reply();
    assert_eq!(centre(&pixels(&reply, "linked")), [255, 0, 0, 255]);
    assert_eq!(centre(&pixels(&reply, "pix")), [255, 0, 0, 255]);
    let mut places = home.places();
    places.system_uid += 1;
    assert_eq!(reply_icons(&places), json!({}));
}

fn reply_icons(places: &Places) -> Value {
    reply(places, PATH)["icons"].clone()
}

#[test]
fn an_oversized_entry_or_icon_is_left_out() {
    let home = Fixture::new();
    home.entry("big.desktop", &"#".repeat(MAX_ENTRY_BYTES as usize));
    home.entry("small.desktop", "Icon=big\n");
    let mut svg = RED_SVG.to_string();
    svg.insert_str(svg.len() - 6, &" ".repeat(MAX_SVG_ICON_BYTES as usize));
    home.write("home/.local/share/icons/hicolor/scalable/apps/big.svg", svg);
    let reply = home.reply();
    let ids: Vec<_> = reply["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].clone())
        .collect();
    assert_eq!(ids, [json!("small.desktop")]);
    assert_eq!(reply["icons"], json!({}));
    home.write(
        "home/.local/share/icons/hicolor/64x64/apps/huge.png",
        png(MAX_ICON_SOURCE_EDGE + 1, 1, [0; 4]),
    );
    home.entry("huge.desktop", "Icon=huge\n");
    assert_eq!(home.reply()["icons"], json!({}));
}

#[test]
fn the_reply_holds_at_most_its_number_of_entries_and_icons() {
    let home = Fixture::new();
    for n in 0..MAX_ENTRIES + 3 {
        home.entry(&format!("e{n:03}.desktop"), &format!("Icon=i{n:03}\n"));
        home.write(&format!("pixmaps/i{n:03}.svg"), RED_SVG);
    }
    for n in 0..MAX_ICONS {
        home.write(
            &format!("system/applications/s{n:03}.desktop"),
            format!("[Desktop Entry]\nIcon=s{n:03}\n"),
        );
        home.write(&format!("pixmaps/s{n:03}.svg"), RED_SVG);
    }
    let reply = home.reply();
    assert_eq!(reply["entries"].as_array().unwrap().len(), MAX_ENTRIES);
    assert_eq!(reply["omitted"], 3);
    let icons = reply["icons"].as_object().unwrap();
    assert_eq!(icons.len(), MAX_ICONS);
    assert!(icons.contains_key("i063") && !icons.contains_key("i064"));
    assert!(reply.to_string().len() < MAX_ENTRIES_REPLY_BYTES);
}

#[test]
fn the_largest_reply_fits_its_bound() {
    let home = Fixture::new();
    // Each entry as large as may be, of characters JSON spells as six.
    let text = "\u{1}".repeat(MAX_ENTRY_BYTES as usize - 100);
    for n in 0..MAX_ENTRIES {
        home.entry(&format!("e{n:03}.desktop"), &text);
    }
    for n in 0..MAX_ICONS {
        let name = format!("{n:03}{}", "\u{1}".repeat(200));
        home.write(
            &format!("system/applications/s{n:03}.desktop"),
            format!("[Desktop Entry]\nIcon={name}\n"),
        );
        home.write(&format!("pixmaps/{name}.svg"), RED_SVG);
    }
    let reply = home.reply();
    assert!(reply["omitted"].as_u64().unwrap() > 0);
    assert!(!reply["icons"].as_object().unwrap().is_empty());
    assert!(reply.to_string().len() < MAX_ENTRIES_REPLY_BYTES);
}

#[test]
fn an_entry_whose_try_exec_program_is_missing_comes_back_as_hidden() {
    let home = Fixture::new();
    let program = home.write("home/bin/tool", "#!/bin/sh\n");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    home.entry("a.desktop", &format!("TryExec={}\n", program.display()));
    home.entry("b.desktop", "TryExec=tool\n");
    home.entry("c.desktop", "TryExec=no-such-crowbar-tool\n");
    home.entry("d.desktop", "TryExec=bin/tool\n");
    let path = format!("{}:/usr/bin", home.home().join("bin").display());
    let reply = reply(&home.places(), &path);
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries[0]["id"], "a.desktop");
    assert_eq!(entries[1]["id"], "b.desktop");
    assert!(entries[0]["text"].is_string() && entries[1]["text"].is_string());
    assert_eq!(entries[2], json!({"id": "c.desktop", "hidden": true}));
    assert_eq!(entries[3], json!({"id": "d.desktop", "hidden": true}));
}

#[test]
fn only_the_main_groups_keys_count() {
    assert_eq!(
        desktop_keys(
            "[Desktop Entry]\nType=Application\nName=A\nExec=a\nIcon = app \n# Icon=no\nTryExec=run\n\
             NoDisplay=true\nHidden=false\n[Desktop Action x]\nIcon=other\nHidden=true\n"
        ),
        Keys {
            kind: Some("Application"),
            name: Some("A"),
            exec: Some("a"),
            dbus_activatable: false,
            hidden: false,
            no_display: true,
            icon: Some("app"),
            try_exec: Some("run"),
        }
    );
    assert_eq!(desktop_keys("Icon=outside\n[Desktop Entry]\nIcon=\n"), Keys::default());
}

#[test]
fn an_entry_the_launcher_would_not_list_comes_back_as_its_id_alone() {
    let home = Fixture::new();
    for (name, extra) in [
        ("hidden.desktop", "Hidden=true\n"),
        ("nodisplay.desktop", "NoDisplay=true\n"),
        ("link.desktop", "Type=Link\n"),
    ] {
        home.entry(name, extra);
    }
    home.write(
        "home/.local/share/applications/nameless.desktop",
        "[Desktop Entry]\nType=Application\nExec=x\n",
    );
    home.write(
        "home/.local/share/applications/noexec.desktop",
        "[Desktop Entry]\nType=Application\nName=N\n",
    );
    home.write(
        "home/.local/share/applications/dbus.desktop",
        "[Desktop Entry]\nType=Application\nName=D\nDBusActivatable=true\n",
    );
    let reply = home.reply();
    let hidden: Vec<_> = reply["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["hidden"] == true)
        .map(|e| e["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        hidden,
        [
            "hidden.desktop",
            "link.desktop",
            "nameless.desktop",
            "nodisplay.desktop",
            "noexec.desktop"
        ]
    );
    assert_eq!(reply["entries"][0]["id"], "dbus.desktop");
    assert!(reply["entries"][0]["text"].is_string());
}

#[test]
fn hidden_entries_do_not_take_the_places_of_listed_ones() {
    let home = Fixture::new();
    for n in 0..MAX_ENTRIES + 6 {
        home.entry(&format!("a{n:03}.desktop"), "NoDisplay=true\nIcon=nothing\n");
    }
    home.entry("zz-new.desktop", "Icon=new\n");
    home.write("pixmaps/new.svg", RED_SVG);
    let reply = home.reply();
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries.len(), MAX_ENTRIES + 7);
    assert_eq!(entries.last().unwrap()["id"], "zz-new.desktop");
    assert!(entries.last().unwrap()["text"].is_string());
    assert_eq!(reply["omitted"], 0);
    assert_eq!(centre(&pixels(&reply, "new")), [255, 0, 0, 255]);
    assert_eq!(reply["icons"].get("nothing"), None);
}

#[test]
fn at_most_its_number_of_entries_are_read_listed_or_not() {
    let home = Fixture::new();
    for n in 0..MAX_ENTRY_READS {
        home.write(&format!("home/.local/share/applications/a{n:04}.desktop"), b"\xff");
    }
    home.entry("zz.desktop", "");
    let reply = home.reply();
    assert_eq!(reply["entries"], json!([]));
    assert_eq!(reply["omitted"], 1);
}

#[test]
fn a_hidden_system_entrys_icon_is_not_looked_up() {
    let home = Fixture::new();
    for (name, extra) in [
        ("shown", ""),
        ("hidden", "Hidden=true\n"),
        ("nodisplay", "NoDisplay=true\n"),
    ] {
        home.write(
            &format!("system/applications/{name}.desktop"),
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\nIcon={name}\n{extra}"),
        );
        home.write(&format!("pixmaps/{name}.svg"), RED_SVG);
    }
    let icons = home.reply()["icons"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(icons, ["shown"]);
}

#[test]
fn an_icon_is_found_at_every_hicolor_size_and_nearest_the_drawn_size_first() {
    let home = Fixture::new();
    home.entry("big.desktop", "Icon=big\n");
    home.write(
        "home/.local/share/icons/hicolor/1024x1024/apps/big.png",
        png(1024, 1024, [7, 7, 7, 255]),
    );
    assert_eq!(centre(&pixels(&home.reply(), "big")), [7, 7, 7, 255]);
    for (size, shade) in [(16, 1), (192, 2), (64, 3), (48, 4)] {
        home.entry("sized.desktop", "Icon=sized\n");
        home.write(
            &format!("system/icons/hicolor/{size}x{size}/apps/sized.png"),
            png(size, size, [shade, shade, shade, 255]),
        );
        let expected = match size {
            16 => 1,
            192 => 2,
            64 => 3,
            _ => 4,
        };
        assert_eq!(centre(&pixels(&home.reply(), "sized"))[0], expected, "{size}");
    }
    home.entry("bare.desktop", "Icon=bare\n");
    home.write("home/.local/share/icons/bare.png", png(8, 8, [5, 5, 5, 255]));
    assert_eq!(centre(&pixels(&home.reply(), "bare")), [5, 5, 5, 255]);
}

#[test]
fn a_named_icon_is_looked_for_at_the_drawn_size_and_up_and_then_at_each_smaller_size_down() {
    let home = Fixture::new();
    let places = home.places();
    let own = home.home().join(".local/share/icons");
    let system = home.dir.path().join("system/icons");
    let pixmaps = home.dir.path().join("pixmaps");
    let mut expected: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    for (folder, is_system) in [(&own, false), (&system, true)] {
        expected.push((folder.clone(), "hicolor/scalable/apps/x.svg".into(), is_system));
        for size in [48, 64, 72, 96, 128, 192, 256, 512, 1024, 36, 32, 24, 22, 16] {
            expected.push((
                folder.clone(),
                format!("hicolor/{size}x{size}/apps/x.png").into(),
                is_system,
            ));
        }
    }
    for (folder, is_system) in [(&own, false), (&system, true), (&pixmaps, true)] {
        for extension in ["svg", "png"] {
            expected.push((folder.clone(), format!("x.{extension}").into(), is_system));
        }
    }
    assert_eq!(places.icons.candidates("x"), expected);
}

fn probes() -> usize {
    PROBES.with(std::cell::Cell::get)
}

#[test]
fn a_name_in_no_icon_folder_is_looked_for_once_until_the_folders_change() {
    let home = Fixture::new();
    home.entry("m.desktop", "Icon=crowbar-missing-icon\n");
    let before = probes();
    assert_eq!(home.reply()["icons"], json!({}));
    let first = probes() - before;
    assert!(first > 30, "{first}");
    let before = probes();
    assert_eq!(home.reply()["icons"], json!({}));
    assert_eq!(probes() - before, 0);
    home.write(
        "home/.local/share/icons/hicolor/48x48/apps/crowbar-missing-icon.png",
        png(8, 8, [3, 3, 3, 255]),
    );
    assert_eq!(centre(&pixels(&home.reply(), "crowbar-missing-icon")), [3, 3, 3, 255]);
}

#[test]
fn at_most_its_number_of_icon_names_are_looked_up_in_one_request() {
    let home = Fixture::new();
    for n in 0..MAX_ICON_LOOKUPS {
        home.write(
            &format!("system/applications/a{n:04}.desktop"),
            format!("[Desktop Entry]\nIcon=crowbar-absent-{n:04}\n"),
        );
    }
    home.write("system/applications/zz.desktop", "[Desktop Entry]\nIcon=zz-present\n");
    home.write("pixmaps/zz-present.svg", RED_SVG);
    let per_name = home.places().icons.candidates("x").len();
    let before = probes();
    let first = home.reply();
    assert!(probes() - before <= MAX_ICON_LOOKUPS * per_name);
    assert_eq!(first["icons"], json!({}));
    let second = home.reply();
    assert_eq!(centre(&pixels(&second, "zz-present")), [255, 0, 0, 255]);
}

/// How many times `slow` was asked to draw an icon marked slow.
static SLOW_DRAWINGS: AtomicUsize = AtomicUsize::new(0);

static SLOW_OPEN: AtomicBool = AtomicBool::new(false);

fn wait_for(most: Duration, ready: impl Fn() -> bool) -> bool {
    let until = Instant::now() + most;
    while !ready() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Draws as usual, but an icon marked slow only once `SLOW_OPEN` is set.
fn slow(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    if bytes.windows(4).any(|w| w == b"SLOW") {
        SLOW_DRAWINGS.fetch_add(1, Ordering::AcqRel);
        wait_for(Duration::from_secs(60), || SLOW_OPEN.load(Ordering::Acquire));
    }
    draw_icon(bytes, svg)
}

#[test]
fn a_slow_icon_holds_no_reply_past_its_time_and_is_tried_once() {
    let home = Fixture::new();
    home.entry("a.desktop", "Icon=a-slow\n");
    home.entry("b.desktop", "Icon=b-fast\n");
    home.write("pixmaps/a-slow.svg", RED_SVG.replace("<rect", "<!-- SLOW --><rect"));
    home.write("pixmaps/b-fast.svg", RED_SVG);
    let mut places = home.places();
    places.draw_budget = Duration::from_secs(1);
    places.draw = slow;
    let first = reply(&places, PATH);
    assert_eq!(first["icons"], json!({}));
    assert_eq!(first["deferred"], 2);
    let second = reply(&places, PATH);
    assert_eq!(second["icons"].get("a-slow"), None);
    assert_eq!(centre(&pixels(&second, "b-fast")), [255, 0, 0, 255]);
    assert_eq!(second["deferred"], 1);
    let late = || places.late.load(Ordering::Acquire);
    assert_eq!(late(), 1, "a reply waited for the slow drawing");
    assert!(wait_for(Duration::from_secs(20), || {
        SLOW_DRAWINGS.load(Ordering::Acquire) == 1
    }));
    std::thread::sleep(places.draw_budget);
    SLOW_OPEN.store(true, Ordering::Release);
    assert!(
        wait_for(Duration::from_secs(20), || late() == 0),
        "the slow drawing never ended"
    );
    let third = reply(&places, PATH);
    assert_eq!(third["icons"].get("a-slow"), None);
    assert_eq!(centre(&pixels(&third, "b-fast")), [255, 0, 0, 255]);
    assert_eq!(third["deferred"], 0);
    assert_eq!(SLOW_DRAWINGS.load(Ordering::Acquire), 1);
}

static HELD_OPEN: AtomicBool = AtomicBool::new(false);

/// Draws as usual, after as many milliseconds as the icon is marked with, and
/// an icon marked held only once `HELD_OPEN` is set.
fn timed(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(bytes);
    if let Some(ms) = text.split("MS=").nth(1).and_then(|rest| rest.split(' ').next()) {
        std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
    }
    if text.contains("HELD") {
        wait_for(Duration::from_secs(20), || HELD_OPEN.load(Ordering::Acquire));
    }
    draw_icon(bytes, svg)
}

#[test]
fn an_icon_that_misses_one_replys_time_comes_in_a_later_reply() {
    let home = Fixture::new();
    home.entry("a.desktop", "Icon=a-timed\n");
    home.entry("b.desktop", "Icon=b-held\n");
    home.write("pixmaps/a-timed.svg", RED_SVG.replace("<rect", "<!-- MS=1000 --><rect"));
    home.write("pixmaps/b-held.svg", RED_SVG.replace("<rect", "<!-- HELD --><rect"));
    let mut places = home.places();
    places.draw_budget = Duration::from_secs(2);
    places.draw = timed;
    let first = reply(&places, PATH);
    HELD_OPEN.store(true, Ordering::Release);
    assert_eq!(centre(&pixels(&first, "a-timed")), [255, 0, 0, 255]);
    assert_eq!(first["icons"].get("b-held"), None);
    assert_eq!(first["deferred"], 1);
    assert!(
        wait_for(Duration::from_secs(20), || places.late.load(Ordering::Acquire) == 0),
        "the held drawing never ended"
    );
    let second = reply(&places, PATH);
    assert_eq!(centre(&pixels(&second, "a-timed")), [255, 0, 0, 255]);
    assert_eq!(centre(&pixels(&second, "b-held")), [255, 0, 0, 255]);
    assert_eq!(second["deferred"], 0);
}

#[test]
fn an_icon_is_drawn_again_only_when_its_file_changes() {
    let home = Fixture::new();
    home.entry("c.desktop", "Icon=c\n");
    let file = home.write(
        "home/.local/share/icons/hicolor/64x64/apps/c.png",
        png(8, 8, [1, 1, 1, 255]),
    );
    assert_eq!(centre(&pixels(&home.reply(), "c")), [1, 1, 1, 255]);
    std::fs::remove_file(&file).unwrap();
    home.write(
        "home/.local/share/icons/hicolor/64x64/apps/c.png",
        png(8, 8, [2, 2, 2, 255]),
    );
    assert_eq!(centre(&pixels(&home.reply(), "c")), [2, 2, 2, 255]);
}

/// Draws as usual, but panics over an icon marked so.
fn panics(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    assert!(
        !bytes.windows(5).any(|w| w == b"PANIC"),
        "a drawing that panics, for a test"
    );
    draw_icon(bytes, svg)
}

#[test]
fn a_drawing_that_panics_is_recorded_as_one_that_does_not_draw() {
    let home = Fixture::new();
    home.entry("a.desktop", "Icon=breaks\n");
    home.write(
        "home/.local/share/icons/hicolor/scalable/apps/breaks.svg",
        RED_SVG.replace("<rect", "<!-- PANIC --><rect"),
    );
    home.write("pixmaps/breaks.png", png(8, 8, [6, 6, 6, 255]));
    let mut places = home.places();
    places.draw = panics;
    let first = reply(&places, PATH);
    assert_eq!(centre(&pixels(&first, "breaks")), [6, 6, 6, 255]);
    let key = home.home().join(".local/share/icons/hicolor/scalable/apps/breaks.svg");
    let known = DRAWN.lock().unwrap().get_or_insert_default().get(&key).cloned();
    assert!(matches!(known, Some((_, Known::Drawn(None)))), "not recorded as failed");
    let second = reply(&places, PATH);
    assert_eq!(second["deferred"], 0);
    assert_eq!(centre(&pixels(&second, "breaks")), [6, 6, 6, 255]);
}

static STALL_OPEN: AtomicBool = AtomicBool::new(false);

/// Reads as usual, but first stalls until `STALL_OPEN` is set over a file
/// whose name says so, as a read from a mount that hangs would.
fn stalls(file: File, owners: Owners, owner: Owner, max: u64) -> Result<Vec<u8>, String> {
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap_or_default();
    if path.to_string_lossy().contains("stalls") {
        wait_for(Duration::from_secs(60), || STALL_OPEN.load(Ordering::Acquire));
    }
    read_owned(file, owners, owner, max)
}

#[test]
fn an_icon_whose_read_stalls_holds_no_reply_past_its_time() {
    let home = Fixture::new();
    let stalled = home.write("home/mount/stalls.svg", RED_SVG);
    home.entry("a.desktop", &format!("Icon={}\n", stalled.display()));
    home.entry("b.desktop", "Icon=fine\n");
    home.write("pixmaps/fine.svg", RED_SVG);
    let mut places = home.places();
    places.draw_budget = Duration::from_secs(1);
    places.read = stalls;
    let first = reply(&places, PATH);
    assert_eq!(first["icons"], json!({}));
    assert_eq!(first["deferred"], 2);
    let second = reply(&places, PATH);
    assert_eq!(second["icons"].get(stalled.to_str().unwrap()), None);
    assert_eq!(centre(&pixels(&second, "fine")), [255, 0, 0, 255]);
    assert_eq!(second["deferred"], 1);
    assert_eq!(
        places.late.load(Ordering::Acquire),
        1,
        "a reply waited for the stalled read"
    );
    STALL_OPEN.store(true, Ordering::Release);
}

/// How many times `stalled_lstat` was asked to look where a look hangs.
static STALLED_LOOKS: AtomicUsize = AtomicUsize::new(0);

/// Looks as usual, but first stalls for two seconds over a path that says
/// so, as a look at a mount that hangs would.
fn stalled_lstat(path: &Path) -> io::Result<std::fs::Metadata> {
    if path.to_string_lossy().contains("stalls") {
        STALLED_LOOKS.fetch_add(1, Ordering::AcqRel);
        std::thread::sleep(Duration::from_secs(2));
    }
    lstat(path)
}

fn listed_ids(reply: &Value) -> Vec<String> {
    reply["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["text"].is_string())
        .map(|e| e["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_try_exec_program_where_a_look_may_hang_holds_no_reply_and_is_taken_to_be_there() {
    let home = Fixture::new();
    home.entry("mounted.desktop", "TryExec=/mnt/crowbar-stalls/tool\n");
    home.entry("dotdot.desktop", "TryExec=/usr/../mnt/crowbar-stalls/tool\n");
    let inside = home.home().join("bin/../../mnt/crowbar-stalls/tool");
    home.entry("homedotdot.desktop", &format!("TryExec={}\n", inside.display()));
    home.entry(
        "missing.desktop",
        &format!("TryExec={}\n", home.home().join("bin/none").display()),
    );
    let mut places = home.places();
    places.lstat = stalled_lstat;
    for _ in 0..2 {
        let reply = reply(&places, PATH);
        assert_eq!(
            listed_ids(&reply),
            ["dotdot.desktop", "homedotdot.desktop", "mounted.desktop"]
        );
        assert!(
            reply["entries"]
                .as_array()
                .unwrap()
                .contains(&json!({"id": "missing.desktop", "hidden": true}))
        );
    }
    home.entry("bare.desktop", "TryExec=tool\n");
    let reply = reply(&places, "/mnt/crowbar-stalls/bin:/usr/../mnt/crowbar-stalls/bin");
    assert_eq!(reply["entries"][0], json!({"id": "bare.desktop", "hidden": true}));
    assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
}

#[test]
fn a_link_in_the_home_to_where_a_look_may_hang_is_read_not_followed() {
    let home = Fixture::new();
    let bin = home.home().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("/mnt/crowbar-stalls/tool", bin.join("away")).unwrap();
    std::os::unix::fs::symlink("../../../../mnt/crowbar-stalls/tool", bin.join("up")).unwrap();
    let real = home.write("home/apps/tool", "#!/bin/sh\n");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&real, bin.join("here")).unwrap();
    std::os::unix::fs::symlink(home.home().join("apps/gone"), bin.join("gone")).unwrap();
    std::os::unix::fs::symlink(bin.join("away"), bin.join("twice")).unwrap();
    for name in ["away", "up", "here", "gone", "twice"] {
        home.entry(
            &format!("{name}.desktop"),
            &format!("TryExec={}\n", bin.join(name).display()),
        );
    }
    home.entry("bare-away.desktop", "TryExec=away\n");
    home.entry("bare-here.desktop", "TryExec=here\n");
    let mut places = home.places();
    places.lstat = stalled_lstat;
    let reply = reply(&places, &bin.display().to_string());
    assert_eq!(
        listed_ids(&reply),
        [
            "away.desktop",
            "bare-here.desktop",
            "here.desktop",
            "twice.desktop",
            "up.desktop"
        ]
    );
    let hidden: Vec<_> = reply["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["hidden"] == true)
        .map(|e| e["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(hidden, ["bare-away.desktop", "gone.desktop"]);
    assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
}

#[test]
fn a_link_to_a_folder_beside_its_own_is_followed_by_name_and_no_further() {
    let home = Fixture::new();
    let bin = home.home().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = home.write("home/.local/lib/app/app", "#!/bin/sh\n");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("../lib/app/app", bin.join("app")).unwrap();
    std::os::unix::fs::symlink("../lib/app/gone", bin.join("gone")).unwrap();
    let ups = "../".repeat(bin.components().count() - 1);
    std::os::unix::fs::symlink(format!("{ups}mnt/crowbar-stalls/tool"), bin.join("out")).unwrap();
    std::os::unix::fs::symlink("../lib/../lib/app/app", bin.join("twisty")).unwrap();
    std::os::unix::fs::symlink("../lib/app/app/", bin.join("slash")).unwrap();
    std::os::unix::fs::symlink("../lib/app/app/.", bin.join("dot")).unwrap();
    for name in ["app", "gone", "out", "twisty", "slash", "dot"] {
        home.entry(&format!("bare-{name}.desktop"), &format!("TryExec={name}\n"));
    }
    let full =
        |name: &str, try_exec: String| home.entry(&format!("full-{name}.desktop"), &format!("TryExec={try_exec}\n"));
    full("app", bin.join("app").display().to_string());
    full("slash", bin.join("slash").display().to_string());
    full("dot", bin.join("dot").display().to_string());
    full("bin", format!("{}/", bin.display()));
    full("app-slash", format!("{}/", bin.join("app").display()));
    full("out-slash", "/mnt/crowbar-stalls/tool/".to_string());
    let mut places = home.places();
    places.lstat = stalled_lstat;
    let reply = reply(&places, &bin.display().to_string());
    assert_eq!(listed_ids(&reply), ["bare-app.desktop", "full-app.desktop"]);
    assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
}

#[test]
fn cli_and_shell_resolve_the_same_entries_including_symlinks_hardlinks_masking_and_try_exec() {
    let home = Fixture::new();
    let bin = home.home().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = home.write("home/.local/bin/tool", "#!/bin/sh\n");
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

    let sys_apps = home.dir.path().join("system/applications");
    std::fs::create_dir_all(&sys_apps).unwrap();
    for (id, body) in [
        (
            "foot.desktop",
            "[Desktop Entry]\nType=Application\nName=System Foot\nExec=foot\n",
        ),
        (
            "editor.desktop",
            "[Desktop Entry]\nType=Application\nName=System Editor\nExec=editor %F\n",
        ),
        (
            "masked.desktop",
            "[Desktop Entry]\nType=Application\nName=System Masked\nExec=masked\n",
        ),
        (
            "hardlink-target.desktop",
            "[Desktop Entry]\nType=Application\nName=System Hardlink\nExec=hl\n",
        ),
        (
            "try-masked.desktop",
            "[Desktop Entry]\nType=Application\nName=System Try\nExec=try\n",
        ),
        (
            "system-only.desktop",
            "[Desktop Entry]\nType=Application\nName=System Only\nExec=sys\n",
        ),
    ] {
        std::fs::write(sys_apps.join(id), body).unwrap();
    }

    let person_apps = home.home().join(".local/share/applications");
    let outside = home.write(
        "outside-foot.desktop",
        "[Desktop Entry]\nType=Application\nName=Symlink Foot\nExec=fake\n",
    );
    std::os::unix::fs::symlink(&outside, person_apps.join("foot.desktop")).unwrap();
    let hl = person_apps.join("hardlink-target.desktop");
    std::fs::write(
        &hl,
        "[Desktop Entry]\nType=Application\nName=Personal Hardlink\nExec=fake\n",
    )
    .unwrap();
    std::fs::hard_link(&hl, home.dir.path().join("second-link")).unwrap();
    std::fs::write(
        person_apps.join("editor.desktop"),
        "[Desktop Entry]\nType=Application\nName=Personal Editor\nExec=my-editor %F\n",
    )
    .unwrap();
    std::fs::write(
        person_apps.join("masked.desktop"),
        "[Desktop Entry]\nType=Application\nName=Masked\nExec=masked\nHidden=true\n",
    )
    .unwrap();
    std::fs::write(
        person_apps.join("try-masked.desktop"),
        "[Desktop Entry]\nType=Application\nName=Broken Try\nExec=try\nTryExec=no-such-crowbar-tool\n",
    )
    .unwrap();
    std::fs::write(
        person_apps.join("try-relative.desktop"),
        "[Desktop Entry]\nType=Application\nName=Relative Try\nExec=try\nTryExec=bin/tool\n",
    )
    .unwrap();
    std::fs::write(
        person_apps.join("my-tool.desktop"),
        "[Desktop Entry]\nType=Application\nName=My Tool\nExec=tool\nTryExec=tool\n",
    )
    .unwrap();

    let path = format!("{}:/usr/bin", bin.display());
    let places = home.places();
    let launcher_reply = reply(&places, &path);
    let person_entries: Vec<PersonEntry> = serde_json::from_value(launcher_reply["entries"].clone()).unwrap();

    let home_dir = home.home();
    let try_exec = |p: &str| actions_apps::try_exec_runs(p, OsStr::new(&path), Some(&home_dir));
    let shell_system = actions_apps::discover_system_in(std::slice::from_ref(&sys_apps), "en_US", try_exec);
    let shell_catalog = actions_apps::merge_entries(&person_entries, shell_system, "en_US");
    let cli_catalog = actions_apps::discover_personal_and_system(
        Some(&person_apps),
        std::slice::from_ref(&sys_apps),
        "en_US",
        try_exec,
    );

    let project = |entries: &[actions_apps::DesktopEntry]| {
        entries
            .iter()
            .map(|e| (e.id.clone(), e.name.clone(), e.path.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(project(&cli_catalog), project(&shell_catalog));
    let resolved_ids: Vec<&str> = cli_catalog.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        resolved_ids,
        [
            "my-tool.desktop",
            "editor.desktop",
            "foot.desktop",
            "hardlink-target.desktop",
            "system-only.desktop",
        ]
    );
    assert_eq!(
        cli_catalog.iter().find(|e| e.id == "foot.desktop").unwrap().path,
        sys_apps.join("foot.desktop")
    );
    assert_eq!(
        cli_catalog.iter().find(|e| e.id == "editor.desktop").unwrap().path,
        person_apps.join("editor.desktop")
    );
}

const APPLICATION: &str = "[Desktop Entry]\nType=Application\nName=A\nExec=a\n";

struct ListingRules {
    home: Fixture,
    path: String,
}

impl ListingRules {
    fn new() -> Self {
        let home = Fixture::new();
        let tool = home.write("home/bin/tool", "#!/bin/sh\n");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin", home.home().join("bin").display());
        Self { home, path }
    }

    fn launcher_lists(&self, text: &str) -> bool {
        desktop_keys(text).listed(&self.path, &self.home.places())
    }

    fn actions_library_lists(&self, text: &str) -> bool {
        let places = self.home.places();
        actions_apps::parse_desktop_entry_with(
            "a.desktop".into(),
            PathBuf::from("/usr/share/applications/a.desktop"),
            text,
            "en_US",
            |program| executable(program, &self.path, &places),
        )
        .is_some()
    }

    fn both_list(&self, text: &str) -> (bool, bool) {
        (self.launcher_lists(text), self.actions_library_lists(text))
    }
}

const ADDED_KEYS_BOTH_RULES_AGREE_ON: &[(&str, &str, bool)] = &[
    ("Type: an application", "", true),
    ("NoDisplay: true", "NoDisplay=true\n", false),
    ("NoDisplay: false", "NoDisplay=false\n", true),
    ("NoDisplay: another case", "NoDisplay=True\n", true),
    ("NoDisplay: with more after it", "NoDisplay=true # kept out\n", true),
    ("Hidden: true", "Hidden=true\n", false),
    ("Hidden: false", "Hidden=false\n", true),
    ("Hidden: another case", "Hidden=TRUE\n", true),
    ("OnlyShowIn: CrowbarOS alone", "OnlyShowIn=CrowbarOS;\n", true),
    (
        "OnlyShowIn: CrowbarOS among others",
        "OnlyShowIn=GNOME;CrowbarOS;\n",
        true,
    ),
    ("OnlyShowIn: empty", "OnlyShowIn=\n", true),
    ("NotShowIn: another desktop", "NotShowIn=GNOME;\n", true),
    ("NotShowIn: empty", "NotShowIn=\n", true),
    ("TryExec: a program on the PATH", "TryExec=tool\n", true),
    (
        "TryExec: a program that is missing",
        "TryExec=no-such-crowbar-tool\n",
        false,
    ),
    ("TryExec: a relative path", "TryExec=bin/tool\n", false),
    ("TryExec: empty", "TryExec=\n", true),
    (
        "Groups: another group's keys",
        "[Desktop Action new]\nHidden=true\nType=Link\nName=\nExec=\n",
        true,
    ),
    ("Comments: a key in a comment", "#Hidden=true\n# NoDisplay=true\n", true),
    ("Comments: an indented comment", "  # Hidden=true\n", true),
    ("Whitespace: around a key that hides", "  Hidden =  true  \n", false),
    (
        "Repeated keys: a later Type that is no application",
        "Type=Link\n",
        false,
    ),
    ("Repeated keys: a later empty Type", "Type=\n", false),
    ("Repeated keys: a later Hidden", "Hidden=true\nHidden=false\n", true),
    (
        "Repeated keys: a later NoDisplay",
        "NoDisplay=false\nNoDisplay=true\n",
        false,
    ),
    ("Repeated keys: a later empty Name", "Name=\n", false),
    ("Repeated keys: a later empty Exec", "Exec=\n", false),
    (
        "Repeated keys: a later empty TryExec",
        "TryExec=no-such-crowbar-tool\nTryExec=\n",
        true,
    ),
    (
        "Repeated keys: a later TryExec",
        "TryExec=tool\nTryExec=no-such-crowbar-tool\n",
        false,
    ),
    ("Localized keys: a name in another language", "Name[fr]=Un\n", true),
    ("Localized keys: an empty name in another language", "Name[fr]=\n", true),
    (
        "Localized keys: a name in the reader's language too",
        "Name[en_US]=B\nName[en]=C\n",
        true,
    ),
    (
        "Localized keys: a Hidden with a language",
        "Hidden[en_US]=true\nNoDisplay[en]=true\n",
        true,
    ),
];

const ENTRIES_BOTH_RULES_AGREE_ON: &[(&str, &str, bool)] = &[
    ("Type: none", "[Desktop Entry]\nName=A\nExec=a\n", false),
    ("Type: a link", "[Desktop Entry]\nType=Link\nName=A\nExec=a\n", false),
    (
        "Type: another case",
        "[Desktop Entry]\nType=application\nName=A\nExec=a\n",
        false,
    ),
    ("Name: none", "[Desktop Entry]\nType=Application\nExec=a\n", false),
    (
        "Name: empty",
        "[Desktop Entry]\nType=Application\nName=\nExec=a\n",
        false,
    ),
    (
        "Name: an escape alone",
        "[Desktop Entry]\nType=Application\nName=\\s\nExec=a\n",
        true,
    ),
    ("Exec: none", "[Desktop Entry]\nType=Application\nName=A\n", false),
    (
        "Exec: empty",
        "[Desktop Entry]\nType=Application\nName=A\nExec=\n",
        false,
    ),
    (
        "Exec: none, started over D-Bus",
        "[Desktop Entry]\nType=Application\nName=A\nDBusActivatable=true\n",
        true,
    ),
    (
        "Exec: none, not started over D-Bus",
        "[Desktop Entry]\nType=Application\nName=A\nDBusActivatable=false\n",
        false,
    ),
    (
        "Exec: none, D-Bus in another case",
        "[Desktop Entry]\nType=Application\nName=A\nDBusActivatable=True\n",
        false,
    ),
    (
        "Groups: keys before the main group",
        "Type=Application\nName=A\nExec=a\n[Desktop Entry]\n",
        false,
    ),
    (
        "Groups: keys in another group alone",
        "[Desktop Entry]\n[Other]\nType=Application\nName=A\nExec=a\n",
        false,
    ),
    (
        "Groups: no main group",
        "[Other]\nType=Application\nName=A\nExec=a\n",
        false,
    ),
    (
        "Groups: the main group opened again",
        "[Desktop Entry]\nType=Application\n[Other]\nName=B\n[Desktop Entry]\nName=A\nExec=a\n",
        true,
    ),
    (
        "Groups: spaces inside the header",
        "[ Desktop Entry ]\nType=Application\nName=A\nExec=a\n",
        false,
    ),
    (
        "Groups: a header never closed",
        "[Desktop Entry\nType=Application\nName=A\nExec=a\n",
        false,
    ),
    (
        "Groups: text after the header",
        "[Desktop Entry] main\nType=Application\nName=A\nExec=a\n",
        false,
    ),
    (
        "Groups: an unclosed bracket ends the main group",
        "[Desktop Entry]\nType=Application\nName=A\n[oops\nExec=a\n",
        false,
    ),
    (
        "Comments: the only Exec in a comment",
        "[Desktop Entry]\nType=Application\nName=A\n#Exec=a\n",
        false,
    ),
    (
        "Whitespace: around the header, keys, and values",
        "  [Desktop Entry]  \n Type = Application \n\tName\t=\tA\t\n  Exec  =  a  \n",
        true,
    ),
    (
        "Whitespace: blank lines",
        "\n\n[Desktop Entry]\n\nType=Application\n\nName=A\n\nExec=a\n\n",
        true,
    ),
    (
        "Whitespace: CRLF line ends",
        "[Desktop Entry]\r\nType=Application\r\nName=A\r\nExec=a\r\nHidden=true\r\n",
        false,
    ),
    (
        "Repeated keys: the last Type counts",
        "[Desktop Entry]\nType=Link\nType=Application\nName=A\nExec=a\n",
        true,
    ),
    (
        "Repeated keys: a later Name",
        "[Desktop Entry]\nType=Application\nName=\nName=A\nExec=a\n",
        true,
    ),
    (
        "Localized keys: a name in another language alone",
        "[Desktop Entry]\nType=Application\nName[fr]=Un\nExec=a\n",
        false,
    ),
    (
        "Localized keys: keys that take no language",
        "[Desktop Entry]\nType[en_US]=Application\nName=A\nExec[en_US]=a\n",
        false,
    ),
];

const ENTRIES_THE_RULES_DIFFER_ON: &[(&str, &str, bool, bool)] = &[
    (
        "OnlyShowIn: another desktop alone",
        "[Desktop Entry]\nType=Application\nName=A\nExec=a\nOnlyShowIn=GNOME;\n",
        true,
        false,
    ),
    (
        "NotShowIn: CrowbarOS",
        "[Desktop Entry]\nType=Application\nName=A\nExec=a\nNotShowIn=CrowbarOS;\n",
        true,
        false,
    ),
    (
        "An empty name in the reader's locale",
        "[Desktop Entry]\nType=Application\nName=A\nName[en_US]=\nExec=a\n",
        true,
        false,
    ),
    (
        "An empty name in the reader's language",
        "[Desktop Entry]\nType=Application\nName=A\nName[en]=\nExec=a\n",
        true,
        false,
    ),
    (
        "A name in the reader's locale alone",
        "[Desktop Entry]\nType=Application\nName[en_US]=A\nExec=a\n",
        false,
        true,
    ),
    (
        "A name in the reader's language alone",
        "[Desktop Entry]\nType=Application\nName[en]=A\nExec=a\n",
        false,
        true,
    ),
    (
        "A name in the reader's language beside an empty one",
        "[Desktop Entry]\nType=Application\nName=\nName[en]=A\nExec=a\n",
        false,
        true,
    ),
];

#[test]
fn the_launcher_and_the_actions_library_list_the_same_entries_wherever_their_rules_agree() {
    let rules = ListingRules::new();
    for (class, added, listed) in ADDED_KEYS_BOTH_RULES_AGREE_ON {
        let text = format!("{APPLICATION}{added}");
        assert_eq!(rules.both_list(&text), (*listed, *listed), "{class}: {text:?}");
    }
    for (class, text, listed) in ENTRIES_BOTH_RULES_AGREE_ON {
        assert_eq!(rules.both_list(text), (*listed, *listed), "{class}: {text:?}");
    }
    let by_full_path = format!(
        "{APPLICATION}TryExec={}\n",
        rules.home.home().join("bin/tool").display()
    );
    assert_eq!(rules.both_list(&by_full_path), (true, true), "{by_full_path:?}");
}

#[test]
fn the_launcher_and_the_actions_library_differ_on_show_in_keys_and_localized_names_alone() {
    let rules = ListingRules::new();
    for (class, text, launcher, actions_library) in ENTRIES_THE_RULES_DIFFER_ON {
        assert_eq!(
            rules.both_list(text),
            (*launcher, *actions_library),
            "{class}: {text:?}"
        );
    }
}

static SAME_ICON_DRAWS: AtomicUsize = AtomicUsize::new(0);
static SAME_ICON_REPLIED: AtomicUsize = AtomicUsize::new(0);

fn count_slow_draw(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    SAME_ICON_DRAWS.fetch_add(1, Ordering::AcqRel);
    wait_for(Duration::from_secs(20), || {
        SAME_ICON_REPLIED.load(Ordering::Acquire) >= 3
    });
    draw_icon(bytes, svg)
}

#[test]
fn concurrent_requests_draw_the_same_icon_once() {
    SAME_ICON_DRAWS.store(0, Ordering::Release);
    SAME_ICON_REPLIED.store(0, Ordering::Release);
    let home = Fixture::new();
    home.entry("a.desktop", "Icon=shared-once\n");
    home.write("pixmaps/shared-once.svg", RED_SVG);
    let mut places = home.places();
    places.draw = count_slow_draw;
    let barrier = std::sync::Barrier::new(4);
    let replies: Vec<Value> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    let reply = reply(&places, PATH);
                    SAME_ICON_REPLIED.fetch_add(1, Ordering::AcqRel);
                    reply
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(SAME_ICON_DRAWS.load(Ordering::Acquire), 1);
    let drawn_count = replies
        .iter()
        .filter(|r| r["icons"].get("shared-once").is_some())
        .count();
    let deferred_count = replies.iter().filter(|r| r["deferred"] == 1).count();
    assert_eq!(drawn_count, 1);
    assert_eq!(deferred_count, 3);
    let cached = reply(&places, PATH);
    assert_eq!(centre(&pixels(&cached, "shared-once")), [255, 0, 0, 255]);
    assert_eq!(cached["deferred"], 0);
    assert_eq!(SAME_ICON_DRAWS.load(Ordering::Acquire), 1);
}

static CAP_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static CAP_PEAK: AtomicUsize = AtomicUsize::new(0);

fn bounded_slow_draw(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    let now = CAP_ACTIVE.fetch_add(1, Ordering::AcqRel) + 1;
    CAP_PEAK.fetch_max(now, Ordering::AcqRel);
    std::thread::sleep(Duration::from_millis(150));
    CAP_ACTIVE.fetch_sub(1, Ordering::AcqRel);
    draw_icon(bytes, svg)
}

#[test]
fn concurrent_requests_cap_in_flight_icon_workers_at_four() {
    CAP_ACTIVE.store(0, Ordering::Release);
    CAP_PEAK.store(0, Ordering::Release);
    let home = Fixture::new();
    for i in 0..8 {
        home.entry(&format!("cap-{i}.desktop"), &format!("Icon=cap-{i}\n"));
        home.write(&format!("pixmaps/cap-{i}.svg"), RED_SVG);
    }
    let mut places = home.places();
    places.draw_budget = Duration::from_millis(50);
    places.draw = bounded_slow_draw;
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                barrier.wait();
                let _ = reply(&places, PATH);
            });
        }
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while places.late.load(Ordering::Acquire) > 0 {
        assert!(Instant::now() < deadline, "timed out waiting for icon workers");
        std::thread::sleep(Duration::from_millis(5));
    }
    let peak = CAP_PEAK.load(Ordering::Acquire);
    assert!((1..=4).contains(&peak), "peak concurrent icon workers was {peak}");
}

#[test]
fn desktop_action_icons_follow_app_icons_within_the_reply_limit() {
    let home = Fixture::new();
    let action = "Actions=first;\n[Desktop Action first]\nName=First\nIcon=a-action\nExec=viewer --first\n";
    home.entry("viewer.desktop", &format!("Icon=viewer\n{action}"));
    home.write("pixmaps/a-action.svg", RED_SVG);
    home.write("pixmaps/viewer.svg", RED_SVG);
    let reply = home.reply();
    assert_eq!(centre(&pixels(&reply, "a-action")), [255, 0, 0, 255]);
    for n in 1..MAX_ICONS {
        home.write(
            &format!("system/applications/s{n:03}.desktop"),
            format!("[Desktop Entry]\nIcon=z{n:03}\n"),
        );
        home.write(&format!("pixmaps/z{n:03}.svg"), RED_SVG);
    }
    let reply = home.reply();
    let icons = reply["icons"].as_object().unwrap();
    assert_eq!(icons.len(), MAX_ICONS);
    assert!(icons.contains_key("viewer"));
    assert!(!icons.contains_key("a-action"));
}

const DOWNLOAD: &str = r#"
description = "Fast code editor"
format = "appimage"
updates_itself = false

[app]
name = "Harbor Code"
words = ["ide", "programming"]
plate = true

[origin]
github = "example/harbor"

[assets]
x86_64 = "harbor.AppImage"

[checksum]
source = "github-digest"

[links]
harbor = "harbor.AppImage"

[desktop]
entry = "org.example.HarborCode.desktop"
"#;

const WEB: &str = r#"
description = "Notes and docs"

[app]
name = "Lantern"

[web]
address = "https://lantern.example/"
"#;

const RECORD: &str = "home/.local/share/crowbaros/apps/harbor/.crowbar-install.json";

fn listing(app: &str) -> String {
    format!("{{\"desktop\": [\".local/share/applications/{app}.desktop\"]}}")
}

fn catalog() -> Fixture {
    let home = Fixture::new();
    home.write("recipes/harbor.toml", DOWNLOAD);
    home.write("recipes/lantern.toml", WEB);
    home
}

fn offered(home: &Fixture) -> Vec<String> {
    let reply = home.reply();
    let offers = reply["offers"].as_array().unwrap().iter();
    offers
        .map(|offer| offer["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn an_app_of_the_catalog_that_is_not_installed_is_offered_with_its_icon_drawn() {
    let home = catalog();
    home.write("recipes/harbor.svg", RED_SVG);
    let reply = home.reply();
    assert_eq!(
        reply["offers"],
        json!([
            {
                "name": "harbor",
                "title": "Harbor Code",
                "line": "Fast code editor",
                "words": "ide programming",
                "icon": "catalog:harbor",
                "plate": true,
            },
            {
                "name": "lantern",
                "title": "Lantern",
                "line": "Notes and docs",
                "words": "",
                "icon": "applications-internet",
                "plate": false,
            },
        ])
    );
    assert_eq!(centre(&pixels(&reply, "catalog:harbor")), [255, 0, 0, 255]);
    assert_eq!(reply["icons"].as_object().unwrap().len(), 1);
}

#[test]
fn an_app_is_offered_until_it_is_there_however_it_came() {
    let entry = |more: &str| format!("[Desktop Entry]\nType=Application\nExec=true\n{more}");
    for (file, text, is_there) in [
        (RECORD, "{}".into(), true),
        (
            "home/.local/share/applications/harbor.desktop",
            entry("Name=Another\n"),
            true,
        ),
        ("system/applications/harbor.desktop", entry("Name=Another\n"), true),
        (
            "system/applications/org.example.Harbor.desktop",
            entry("Name=harbor code\n"),
            true,
        ),
        (
            "system/applications/kept.desktop",
            entry("Name=Harbor Code\nNoDisplay=true\n"),
            true,
        ),
        (
            "system/applications/gone.desktop",
            entry("Name=Harbor Code\nHidden=true\n"),
            false,
        ),
        (
            "system/applications/lost.desktop",
            entry("Name=Harbor Code\nTryExec=no-such-program\n"),
            false,
        ),
        ("system/applications/other.desktop", entry("Name=Harbor\n"), false),
        (
            "system/applications/org.example.HarborCode.desktop",
            entry("Name=Harbor\n"),
            true,
        ),
        (
            "home/.local/share/crowbaros/apps/harbor/harbor.AppImage",
            "half".into(),
            false,
        ),
        ("home/.config/crowbaros/recipes/harbor.toml", DOWNLOAD.into(), true),
        ("home/.config/crowbaros/recipes/own.toml", DOWNLOAD.into(), false),
    ] {
        let home = catalog();
        home.write(file, &text);
        let expected: &[&str] = if is_there { &["lantern"] } else { &["harbor", "lantern"] };
        assert_eq!(offered(&home), expected, "{file}: {text}");
    }
}

#[test]
fn a_void_app_is_offered_until_its_own_package_is_installed() {
    let home = Fixture::new();
    home.write(
        "recipes/mesh.toml",
        "description = \"A private network\"\n[void]\npackages = [\"mesh\", \"more\"]\nservices = [\"meshd\"]\n",
    );
    assert_eq!(offered(&home), ["mesh"]);
    home.write("root/var/db/xbps/.more-files.plist", "");
    assert_eq!(offered(&home), ["mesh"]);
    home.write("root/var/db/xbps/.mesh-files.plist", "");
    assert_eq!(offered(&home), [""; 0]);
}

#[test]
fn an_app_installed_as_a_download_is_not_offered_when_its_recipe_is_for_a_void_app_now() {
    let home = Fixture::new();
    home.write(
        "recipes/mesh.toml",
        "description = \"A private network\"\n[void]\npackages = [\"mesh\"]\n",
    );
    assert_eq!(offered(&home), ["mesh"]);
    home.write(&RECORD.replace("harbor", "mesh"), "{}");
    assert_eq!(offered(&home), [""; 0]);
}

#[test]
fn an_app_whose_system_files_are_missing_is_shown_and_removed_as_the_person_s_and_not_offered_a_second_time() {
    let home = Fixture::new();
    let system = "[system]\nfiles = \"harbor\"\nfrom = \"opt/Harbor\"\n";
    home.write(
        "recipes/harbor.toml",
        format!(
            "description = \"A harbor\"\nformat = \"deb\"\nupdates_itself = false\nversion = [\"harbor\", \"--version\"]\n\
             [origin]\napt = \"https://harbor.example.org\"\nsuite = \"stable\"\ncomponent = \"main\"\npackage = \"harbor\"\n\
             [assets]\nx86_64 = \"amd64\"\naarch64 = \"arm64\"\n[checksum]\nsource = \"apt\"\n[links]\nharbor = \"harbor\"\n{system}"
        ),
    );
    home.write("base-apps", "");
    assert_eq!(offered(&home), ["harbor"]);
    let record = listing("harbor").replace('{', "{\"system\": \"/opt/crowbar-check-gone\", ");
    home.write(RECORD, record);
    assert_eq!(offered(&home), [""; 0]);
    home.write(
        "home/.local/share/applications/harbor.desktop",
        "[Desktop Entry]\nType=Application\nName=Harbor\nExec=harbor\n",
    );
    assert_eq!(offered(&home), [""; 0]);
    assert_eq!(home.reply()["removable"], json!(["harbor.desktop"]));
}

#[test]
fn every_app_the_image_ships_a_recipe_for_is_offered_and_each_icon_is_drawn() {
    let home = Fixture::new();
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-actions/recipes");
    let mut places = home.places();
    places.recipes.clone_from(&shipped);
    let reply = reply(&places, PATH);
    let is_recipe = |file: &std::fs::DirEntry| file.path().extension().is_some_and(|kind| kind == "toml");
    let recipes = std::fs::read_dir(&shipped).unwrap().flatten().filter(is_recipe).count();
    let offers = reply["offers"].as_array().unwrap();
    assert_eq!(offers.len(), recipes);
    assert!(
        recipes + 10 < MAX_OFFERS,
        "raise MAX_OFFERS, or the last apps of the alphabet are never offered"
    );
    for offer in offers {
        let icon = offer["icon"].as_str().unwrap();
        assert_eq!(icon.starts_with("catalog:"), !reply["icons"][icon].is_null(), "{offer}");
    }
}

#[test]
fn an_offers_icon_takes_no_place_from_an_installed_apps() {
    let home = catalog();
    home.write("recipes/harbor.svg", RED_SVG);
    for n in 0..MAX_ICONS {
        home.write(
            &format!("system/applications/s{n:03}.desktop"),
            format!("[Desktop Entry]\nIcon=s{n:03}\n"),
        );
        home.write(&format!("pixmaps/s{n:03}.svg"), RED_SVG);
    }
    let reply = home.reply();
    let icons = reply["icons"].as_object().unwrap();
    assert_eq!(icons.len(), MAX_ICONS + 1);
    assert!(icons.contains_key("s127") && icons.contains_key("catalog:harbor"));
}

#[test]
fn an_entry_can_be_removed_when_software_installed_it_or_a_package_brought_it_after_the_image() {
    let home = catalog();
    let system = |folder: &str, id: &str| {
        home.write(
            &format!("{folder}/{id}"),
            format!("[Desktop Entry]\nType=Application\nName={id}\nExec=true\n"),
        );
    };
    home.entry("harbor.desktop", "");
    home.entry("made-by-hand.desktop", "");
    home.entry("krita.desktop", "");
    home.write(RECORD, listing("harbor"));
    home.entry("codex.desktop", "");
    home.write(&RECORD.replace("harbor", "codex"), "{}");
    for id in [
        "com.crowbaros.New.desktop",
        "foot.desktop",
        "krita.desktop",
        "kde4/okular.desktop",
        "built.desktop",
    ] {
        system("system/applications", id);
    }
    for id in ["built.desktop", "made.desktop"] {
        system("local/applications", id);
    }
    home.entry("notes.desktop", "NoDisplay=true\n");
    home.write(&RECORD.replace("harbor", "notes"), listing("notes"));
    home.write(
        "system/applications/handler.desktop",
        "[Desktop Entry]\nType=Application\nName=Handler\nExec=true\nNoDisplay=true\n",
    );
    system("system/applications", "put-away.desktop");
    home.entry("put-away.desktop", "NoDisplay=true\n");
    assert_eq!(home.reply()["removable"], json!(["harbor.desktop"]));
    home.write("base-apps", "chromium.desktop\nfoot.desktop\n");
    assert_eq!(
        home.reply()["removable"],
        json!(["harbor.desktop", "kde4-okular.desktop", "krita.desktop"])
    );
}

#[test]
fn the_persons_recipes_are_neither_listed_nor_opened_and_no_link_to_or_in_their_folder_is_followed() {
    let own = "home/.config/crowbaros/recipes";
    let home = catalog();
    let elsewhere = home.write("elsewhere/harbor.toml", DOWNLOAD);
    std::fs::create_dir_all(home.home().join(".config/crowbaros")).unwrap();
    let recipes = home.dir.path().join(own);
    std::os::unix::fs::symlink(elsewhere.parent().unwrap(), &recipes).unwrap();
    assert_eq!(offered(&home), ["harbor", "lantern"]);
    std::fs::remove_file(&recipes).unwrap();
    home.write(&format!("{own}/lantern.toml"), "refused = ");
    home.write(&format!("{own}/mine.toml"), WEB);
    let inotify = Inotify::new().unwrap();
    let looks = || {
        let events = inotify.read(1 << 20).events.into_iter();
        let is_a_look = |event: &Event| event.name.is_some() || event.mask & libc::IN_ACCESS != 0;
        events.filter(is_a_look).count()
    };
    inotify.add_watch(&recipes, libc::IN_OPEN | libc::IN_ACCESS).unwrap();
    assert_eq!(offered(&home), ["harbor"]);
    std::os::unix::fs::symlink("gone.toml", recipes.join("harbor.toml")).unwrap();
    assert_eq!(offered(&home), [""; 0]);
    assert_eq!(looks(), 0);
    std::fs::read(recipes.join("mine.toml")).unwrap();
    std::fs::read_dir(&recipes).unwrap().count();
    assert!(looks() > 1);
}

#[test]
fn an_app_whose_own_entry_a_package_brought_under_another_name_is_not_offered() {
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-actions/recipes");
    let mut tried = 0;
    for file in std::fs::read_dir(&shipped).unwrap().flatten().map(|file| file.path()) {
        let Some(name) = file.file_name().unwrap().to_str().unwrap().strip_suffix(".toml") else {
            continue;
        };
        let text = std::fs::read_to_string(&file).unwrap();
        let Some(entry) = text.lines().find_map(|line| line.strip_prefix("entry = ")) else {
            continue;
        };
        let id = entry.trim_matches('"').rsplit('/').next().unwrap();
        let home = Fixture::new();
        home.write(&format!("recipes/{name}.toml"), &text);
        assert_eq!(offered(&home), [name]);
        home.write(
            &format!("system/applications/{id}"),
            "[Desktop Entry]\nType=Application\nName=Another\nExec=true\n",
        );
        assert_eq!(offered(&home), [""; 0], "{id}");
        tried += 1;
    }
    assert!(tried > 5);
}

#[test]
fn a_website_whose_picture_does_not_come_names_the_browsers_symbol() {
    let home = catalog();
    home.write("recipes/lantern.svg", "not a drawing");
    let reply = home.reply();
    let icons = reply["offers"].as_array().unwrap().iter().map(|offer| &offer["icon"]);
    assert_eq!(icons.collect::<Vec<_>>(), ["", "applications-internet"]);
    assert_eq!(reply["icons"], json!({}));
}

#[test]
fn the_length_of_a_picture_is_what_it_takes_in_the_reply() {
    for bytes in [0, 1, 2, 3, (ICON_EDGE * ICON_EDGE * 4) as usize] {
        let icon = wire_icon(&vec![255; bytes]);
        let written = serde_json::to_string(&BTreeMap::from([("mine", &icon)])).unwrap();
        assert!(icon_length("mine", &icon) >= written.len());
        assert!(icon_length("mine", &icon) <= written.len() + 64);
    }
}
