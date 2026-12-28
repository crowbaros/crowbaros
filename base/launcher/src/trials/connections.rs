// SPDX-License-Identifier: MIT

mod live;

use crate::{Account, InFlight, PersonServer, ShellServer, SystemRunner, WriteLocks, tests::Home};
use crowbar_actions::appearance::{
    self, Appearance, AppearanceChange, AppearancePaths, PreferenceEdits, WallpaperChange,
};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{PersonRequest, Request, TrialCommand, TrialLock};
use serde_json::Value;
use std::{
    io::BufReader,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

struct Desktop {
    home: Home,
    person: Arc<PersonServer>,
    shell: Arc<ShellServer>,
}

type Stream = BufReader<UnixStream>;

fn next(stream: &mut Stream) -> Value {
    let line = crowbar_ipc::line::read_buffered_bounded_bytes(stream, 1024 * 1024, false).unwrap();
    serde_json::from_slice(&line).unwrap()
}

fn pair() -> (UnixStream, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    (client, server)
}

fn servers(home: &Path) -> (Arc<PersonServer>, Arc<ShellServer>) {
    let account = Account {
        name: "alex".into(),
        uid: crate::sys::uid(),
        gid: 0,
        dir: home.into(),
        shell: "/bin/sh".into(),
    };
    let writes = Arc::new(WriteLocks::default());
    let shell = Arc::new(ShellServer {
        person: account.clone(),
        shell_uid: account.uid,
        backlight_root: home.into(),
        picker_busy: AtomicBool::new(false),
        appearance_watch: InFlight::new(1),
        spelling_watch: InFlight::new(1),
        time_format_watch: InFlight::new(1),
        entries_watch: InFlight::new(1),
        updates_watch: InFlight::new(1),
        writes: Arc::clone(&writes),
        in_flight: InFlight::new(16),
    });
    let person = Arc::new(PersonServer {
        person: account,
        writes,
        in_flight: InFlight::new(16),
    });
    (person, shell)
}

#[test]
#[ignore = "peer for the saved appearance journey"]
fn appearance_journey_launcher() {
    use std::{io::Write, os::unix::net::UnixListener};
    let (home, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
    let (person, shell) = servers(&home);
    let clients = UnixListener::bind("person").unwrap();
    let desktop = UnixListener::bind("shell").unwrap();
    crate::person_state::recover_applications(&person.person);
    std::thread::spawn(move || {
        let slots = person.in_flight.clone();
        crate::serve_bounded(&clients, &slots, "test-person", move |connection| {
            person.serve_person_connection(connection, &mut crate::tests::FakeRunner::new());
        });
    });
    writeln!(driver, "ready").unwrap();
    let slots = shell.in_flight.clone();
    crate::serve_bounded(&desktop, &slots, "test-shell", move |connection| {
        shell.serve_shell_connection(
            connection,
            Path::new("/no-picker"),
            &mut crate::tests::FakeRunner::new(),
        );
    });
}

#[test]
#[ignore = "peer for the saved appearance journey"]
fn appearance_journey_editor() {
    use std::io::{Read, Write};
    let (_, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
    let owner = appearance::connected_trial(
        &AppearancePaths::for_user().unwrap(),
        &appearance::ThemePreviewArgs {
            id: "nullkeel-light".into(),
            background: None,
        },
    )
    .unwrap();
    writeln!(driver, "{}", serde_json::to_string(owner.info()).unwrap()).unwrap();
    driver.read_exact(&mut [0]).unwrap();
    drop(owner);
}

impl Desktop {
    fn new() -> Self {
        let home = Home::new();
        let (person, shell) = servers(home.path());
        let mut paths = Vec::new();
        for (name, red) in [("east.png", 35), ("west.png", 170)] {
            let path = home.path().join(name);
            image::RgbaImage::from_pixel(2, 1, image::Rgba([red, 30, 60, 255]))
                .save(&path)
                .unwrap();
            paths.push(path);
        }
        home.store()
            .save_custom_theme(
                "Harbor",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &paths,
            )
            .unwrap();
        Self { home, person, shell }
    }

    fn person(&self, request: PersonRequest) -> Stream {
        let (mut client, server) = pair();
        let person = self.person.clone();
        std::thread::spawn(move || person.serve_person_connection(server, &mut SystemRunner));
        write_json_line(&mut client, &request).unwrap();
        BufReader::new(client)
    }

    fn shell(&self, request: Request) -> Stream {
        self.shell_line(serde_json::to_value(request).unwrap())
    }

    fn shell_socket(&self) -> UnixStream {
        let (client, server) = pair();
        let shell = self.shell.clone();
        std::thread::spawn(move || shell.serve_shell_connection(server, Path::new("/no-picker"), &mut SystemRunner));
        client
    }

    fn shell_line(&self, request: Value) -> Stream {
        let mut client = self.shell_socket();
        write_json_line(&mut client, &request).unwrap();
        BufReader::new(client)
    }

    fn command(&self, command: TrialCommand) -> Value {
        next(&mut self.person(PersonRequest::ThemeTrial { command }))
    }

    fn watch(&self) -> Stream {
        let mut watch = self.shell(Request::WatchAppearance {});
        assert_eq!(next(&mut watch)["sequence"], 1);
        write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
        assert_eq!(next(&mut watch)["sequence"], 2);
        watch
    }

    fn browse(&self, file: &str) -> appearance::ConnectedTrial {
        let store = self.home.store();
        let design = store.get_theme("harbor").unwrap();
        let review = crowbar_protocol::launcher::TrialReview {
            base_revision: store.display_appearance().unwrap().revision(),
            design: appearance::catalog_fingerprint(&design).unwrap(),
            digest: Some(
                appearance::preview_background(&self.paths(), &design, file)
                    .unwrap()
                    .digest,
            ),
            wallpaper_only: false,
        };
        appearance::ConnectedTrial::browse_on(self.shell_socket(), &selection(Some(file)), review).unwrap()
    }

    fn snapshot(&self) -> Value {
        next(&mut self.shell(Request::Appearance {}))
    }

    fn paths(&self) -> AppearancePaths {
        AppearancePaths::from(&self.home.store())
    }

    fn revision(&self) -> u64 {
        self.home.store().display_appearance().unwrap().revision()
    }

    fn apply(&self, id: &str, background: Option<&str>) -> Appearance {
        let change = AppearanceChange {
            theme: Some(id.into()),
            wallpaper: background.map(|name| WallpaperChange::Background(name.into())),
            ..Default::default()
        };
        appearance::apply(&self.paths(), &change).unwrap().appearance
    }

    fn set(&self, preferences: PreferenceEdits) -> Appearance {
        let change = AppearanceChange {
            preferences,
            ..Default::default()
        };
        appearance::apply(&self.paths(), &change).unwrap().appearance
    }
}

fn preview(connected: bool) -> TrialCommand {
    TrialCommand::Preview {
        id: "harbor".into(),
        background: Some("west.png".into()),
        connected,
    }
}

#[test]
fn the_shell_hears_of_an_icon_pack_that_comes_or_goes_and_not_of_a_half_made_one() {
    let d = Desktop::new();
    let icons = d.home.path().join(crowbar_actions::apps::PERSONAL_ICONS);
    std::fs::create_dir_all(icons.join("mine")).unwrap();
    let mut watch = d.shell(Request::WatchAppearance {});
    let first = next(&mut watch);
    assert_ne!(first["icon_packs"], 0);
    std::fs::create_dir(icons.join(".crowbaros-unfinished-a")).unwrap();
    write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
    assert_eq!(next(&mut watch)["icon_packs"], first["icon_packs"]);
    std::fs::rename(icons.join(".crowbaros-unfinished-a"), icons.join("crowbaros-tela")).unwrap();
    let with = next(&mut watch);
    assert_ne!(with["icon_packs"], first["icon_packs"]);
    assert_eq!(with["revision"], first["revision"]);
    std::fs::remove_dir(icons.join("crowbaros-tela")).unwrap();
    assert_eq!(next(&mut watch)["icon_packs"], first["icon_packs"]);
}

#[test]
fn shell_and_native_clients_follow_the_preview_and_cancel_reveals_the_latest_save() {
    let d = Desktop::new();
    assert_eq!(d.command(preview(false))["ok"], false);
    let mut watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let opened = d.command(preview(false));
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(opened["base_revision"], 0);
    let id = opened["trial_id"].as_str().unwrap();
    let changed = next(&mut watch);
    assert_eq!(changed["revision"], 0);
    assert_eq!(changed["sequence"], 3);
    let palette = next(&mut native);
    assert_eq!(palette["active"]["theme_id"], "harbor");
    let mut later = d.person(PersonRequest::WatchThemeTrial {});
    assert_eq!(next(&mut later), palette);
    let snapshot = d.snapshot();
    assert_eq!(snapshot["active"]["theme_id"], "harbor");
    assert_eq!(snapshot["trial_sequence"], opened["sequence"]);
    assert!(snapshot.get("requires_receipt").is_none());
    assert_eq!(snapshot["active"]["background"], "west.png");
    assert_eq!(
        snapshot["wallpaper"]["revision"],
        snapshot["active"]["background_revision"]
    );
    assert!(!snapshot.to_string().contains(id));
    assert!(!snapshot.to_string().contains(d.home.path().to_str().unwrap()));
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let image = next(&mut d.shell(Request::WallpaperPixels {
        revision: revision.clone(),
    }));
    assert_eq!(image["ok"], true);
    assert!(!d.home.store().appearance_directory().exists());
    assert!(!d.home.folder().join("ghostty.conf").exists());
    let saved = d.set(PreferenceEdits {
        reduced_motion: Some(false),
        cursor: crowbar_theme::cursor::CursorEdits {
            family: Some(crowbar_theme::cursor::Family::Solid),
            size: Some(crowbar_theme::cursor::Size::try_from(40).unwrap()),
        },
        icons: crowbar_theme::icons::IconEdits {
            treatment: Some(crowbar_theme::icons::Treatment::Duotone),
            folder: Some(crowbar_theme::icons::FolderColor::Blue),
            apps: None,
        },
        typography: crowbar_theme::typography::FontEdits {
            interface: crowbar_theme::typography::FontName::new("Inter").ok(),
            ..Default::default()
        },
        visuals: crowbar_theme::style::StyleEdits {
            style: Some(crowbar_theme::style::Style::Sharp),
            ..Default::default()
        },
        text_size: crowbar_theme::typography::TextSize::new(16),
        lock_layout: Some(crowbar_theme::lock_screen::LockScreenLayout::Split),
        lock_card_timeout: Some(crowbar_theme::lock_screen::CardTimeout::Never),
        lock_hide_clock: Some(true),
        lock_card_reveal: Some(crowbar_theme::lock_screen::CardReveal::Keyboard),
        lock_clock_dim: Some(crowbar_theme::lock_screen::ClockDim::new(45).unwrap()),
    });
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    let shown = d.snapshot();
    assert_eq!(shown["active"]["theme_id"], "harbor");
    assert_eq!(shown["active"]["colors"], palette["active"]["colors"]);
    assert_eq!(shown["preferences"]["reduced_motion"], false);
    let choices = [
        ("visuals", serde_json::json!(saved.visuals)),
        ("typography", serde_json::json!(saved.typography)),
        ("text_size", serde_json::json!(16)),
        (
            "icons",
            serde_json::json!({"treatment":"duotone","folder":"blue","apps":"own"}),
        ),
        ("cursor", serde_json::json!({"family":"solid","size":40})),
    ];
    for (name, value) in [
        ("layout", serde_json::json!("split")),
        ("card_timeout", serde_json::json!("never")),
        ("hide_clock", serde_json::json!(true)),
        ("card_reveal", serde_json::json!("keyboard")),
        ("clock_dim", serde_json::json!(45)),
    ] {
        assert_eq!(shown["preferences"][format!("lock_{name}")], value);
        assert_eq!(shown["active"]["lock_screen"][name], value);
    }
    for (name, value) in &choices {
        assert_eq!(shown["active"][name], *value, "{name}");
        assert_eq!(shown["preferences"][name], *value, "{name}");
    }
    let canceled = d.command(TrialCommand::Cancel {
        trial_id: id.to_owned(),
    });
    assert_eq!(canceled["revision"], saved.revision);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    let after = d.snapshot();
    assert_eq!(after["active"]["theme_id"], saved.theme_id);
    assert_eq!(after["preferences"], shown["preferences"]);
    assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision }))["ok"], false);
    assert_eq!(d.revision(), 1);
    assert_eq!(appearance::get(&d.paths()).unwrap(), saved);
}

#[test]
fn a_connected_owner_or_the_shell_disconnecting_and_locking_clear_every_trial() {
    let d = Desktop::new();
    let mut watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let mut holder = d.person(PersonRequest::ThemeTrial { command: preview(true) });
    assert_eq!(next(&mut holder)["ok"], true);
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    drop(holder);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], true);
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], false);
    write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
    for _ in 0..10 {
        if d.command(preview(false))["ok"] == true {
            break;
        }
        let _ = next(&mut watch);
    }
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    drop(watch);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], false);
    assert!(!d.home.store().appearance_directory().exists());
}

#[test]
fn binary_wallpaper_records_match_the_preview_and_save_and_refuse_stale_revisions() {
    use std::io::Read;
    let d = Desktop::new();
    let _watch = d.watch();
    let receipt = d.command(preview(false));
    let revision = d.snapshot()["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let read = || {
        let mut stream = d.shell(Request::WallpaperPixels {
            revision: revision.clone(),
        });
        let reply = next(&mut stream);
        assert_eq!(reply["ok"], true);
        assert!(reply.get("data").is_none());
        let mut record = Vec::new();
        stream.read_to_end(&mut record).unwrap();
        assert_eq!(reply["bytes"], record.len());
        assert_eq!(crowbar_theme::wallpaper::decode(&record).unwrap().0.revision, revision);
        record
    };
    let record = read();
    assert_eq!(
        d.command(TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(receipt["trial_id"].as_str().unwrap().to_owned()),
        })["ok"],
        true
    );
    assert_eq!(record, read());
    let mut stale = d.shell(Request::WallpaperPixels {
        revision: "not-current".into(),
    });
    assert_eq!(next(&mut stale)["ok"], false);
    assert_eq!(stale.read(&mut [0]).unwrap(), 0);
}

#[test]
fn the_shell_reads_the_lock_screens_own_picture_before_anyone_unlocks_and_during_a_preview() {
    use crowbar_theme::{store::LockEdit, wallpaper::Origin};
    use std::io::Read;
    let d = Desktop::new();
    let store = d.home.store();
    let picture = Origin::Personal.encode(2, 1, [0xcd; 16], &[5; 8]).unwrap();
    let source = crowbar_theme::wallpaper::Source::Added("photo.jpg".into());
    d.home.commit_lock_screen(
        &store,
        LockEdit::Picture {
            source: &source,
            pixels: &picture,
        },
    );
    let read = |revision: &str| {
        let mut stream = d.shell(Request::WallpaperPixels {
            revision: revision.into(),
        });
        assert_eq!(next(&mut stream)["ok"], true);
        let mut record = Vec::new();
        stream.read_to_end(&mut record).unwrap();
        record
    };
    assert_eq!(d.command(preview(false))["ok"], false, "nothing has unlocked yet");
    let locked = d.snapshot();
    assert!(locked["wallpaper"].is_null());
    assert_eq!(locked["lock_wallpaper"]["revision"], "cd".repeat(16));
    assert_eq!(
        locked["active"]["lock_screen"]["wallpaper"]["setup"]["source"],
        "@added/photo.jpg"
    );
    assert!(!locked.to_string().contains(d.home.path().to_str().unwrap()));
    assert_eq!(read(&"cd".repeat(16)), picture);

    let _watch = d.watch();
    assert_eq!(d.command(preview(false))["ok"], true);
    let shown = d.snapshot();
    assert_eq!(shown["active"]["theme_id"], "harbor");
    assert_eq!(shown["lock_wallpaper"], locked["lock_wallpaper"]);
    assert_eq!(shown["active"]["lock_screen"], locked["active"]["lock_screen"]);
    assert_eq!(read(&"cd".repeat(16)), picture);

    d.home.save_wallpaper([0xab; 16]);
    d.home.commit_lock_screen(&store, LockEdit::FollowDesktop);
    d.home.commit_lock_screen(&store, LockEdit::Own);
    let desktop = read(&"ab".repeat(16));
    d.home.commit_wallpaper(crowbar_theme::store::WallpaperEdit::Builtin);
    assert_eq!(d.command(preview(false))["ok"], true);
    assert_eq!(d.snapshot()["active"]["theme_id"], "harbor");
    assert_eq!(read(&"ab".repeat(16)), desktop);
}

#[test]
fn applying_a_trial_publishes_the_transferred_pixels_once_and_rejects_replay() {
    let d = Desktop::new();
    let _watch = d.watch();
    let receipt = d.command(preview(false));
    let id = receipt["trial_id"].as_str().unwrap().to_owned();
    let snapshot = d.snapshot();
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let before = next(&mut d.shell(Request::WallpaperPixels {
        revision: revision.clone(),
    }));
    let apply = TrialCommand::Apply {
        id: "harbor".into(),
        background: None,
        trial_id: Some(id),
    };
    assert_eq!(
        next(&mut d.shell(Request::ThemeTrial { command: apply.clone() }))["ok"],
        false
    );
    let result = d.command(apply.clone());
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["appearance"]["revision"], 1);
    assert_eq!(result["applications"]["revision"], 1);
    assert_eq!(result["appearance"]["selected_background"], "west.png");
    assert!(d.snapshot()["trial_sequence"].is_null());
    assert_eq!(d.command(apply)["ok"], false);
    assert_eq!(d.revision(), 1);
    assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision })), before);
    assert!(d.home.folder().join("ghostty.conf").is_file());
}

#[test]
fn the_switcher_gets_path_free_browsing_hints_and_only_the_reviewed_catalog_art() {
    use base64::Engine;
    use serde_json::json;

    let d = Desktop::new();
    let _watch = d.watch();
    let ask = |request| next(&mut d.shell_line(request));
    let browse = || ask(json!({"op":"browse_themes"}));
    let catalog = browse();
    assert_eq!(catalog["ok"], true, "{catalog}");
    assert_eq!(catalog["revision"], 0);
    assert!(!catalog.to_string().contains(d.home.path().to_str().unwrap()));
    let harbor = |catalog: &Value| {
        catalog["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "harbor")
            .unwrap()
            .clone()
    };
    let mark = harbor(&catalog);
    assert_eq!(mark["favorite"], false);
    assert_eq!(mark["background"], "east.png");
    assert!(mark["recent_rank"].is_null());
    let design = &mark["design"];
    let favorite = |id: &str| ask(json!({"op":"favorite_theme","id":id,"favorite":true}));
    let tile = |expected: &Value, file: &str| {
        ask(json!({
            "op":"theme_thumbnail","id":"harbor","design":expected,"background":file
        }))
    };
    let wrong = json!([0u8; 32].to_vec());
    assert_eq!(favorite("missing")["error"], "Theme not found.");
    assert_eq!(tile(&wrong, "west.png")["ok"], false);
    for name in ["../west.png", "not-listed.png", "/west.png"] {
        assert_eq!(tile(design, name)["ok"], false);
    }
    let picture = tile(design, "west.png");
    assert_eq!(picture["ok"], true, "{picture}");
    assert_eq!(
        (picture["width"].as_u64(), picture["height"].as_u64()),
        (Some(2), Some(1))
    );
    let rgba = base64::engine::general_purpose::STANDARD
        .decode(picture["rgba"].as_str().unwrap())
        .unwrap();
    assert_eq!(rgba, [170, 30, 60, 255, 170, 30, 60, 255]);
    assert_eq!(favorite("harbor")["ok"], true);
    assert_eq!(harbor(&browse())["favorite"], true);
    assert!(!d.home.store().appearance_directory().exists());
    d.apply("harbor", Some("west.png"));
    d.apply("nord", None);
    let later = browse();
    assert_eq!(later["revision"], 2);
    assert_eq!(harbor(&later)["recent_rank"], 2);
    assert_eq!(harbor(&later)["background"], "west.png");
}

#[test]
fn a_live_tile_must_match_the_reviewed_design_picture_and_saved_revision() {
    use serde_json::json;

    let d = Desktop::new();
    let _watch = d.watch();
    let paths = d.paths();
    let harbor = d.home.store().get_theme("harbor").unwrap();
    let design = appearance::catalog_fingerprint(&harbor).unwrap();
    let digest = appearance::preview_background(&paths, &harbor, "west.png")
        .unwrap()
        .digest;
    let request = |revision, design: [u8; 32], digest: [u8; 32], only| {
        json!({"op":"theme_trial", "command":{"action":"browse","id":"harbor","background":"west.png",
            "review":{"base_revision":revision,"design":design,"digest":digest,"wallpaper_only":only}}})
    };
    let mut owner = d.shell_line(request(0, design, digest, false));
    let receipt = next(&mut owner);
    assert_eq!(receipt["ok"], true, "{receipt}");
    let shown = d.snapshot();
    assert_eq!(shown["trial_sequence"], receipt["sequence"]);
    assert_eq!(shown["requires_receipt"], true);
    assert_eq!(shown["active"]["theme_id"], "harbor");
    for invalid in [
        request(1, design, digest, false),
        request(0, [0; 32], digest, false),
        request(0, design, [0; 32], false),
        request(0, design, digest, true),
    ] {
        assert_eq!(next(&mut d.shell_line(invalid))["ok"], false);
        assert_eq!(d.snapshot(), shown);
    }
    assert!(!d.home.store().appearance_directory().exists());
    drop(owner);
    d.apply("harbor", Some("east.png"));
    let mut change = d.shell_line(request(1, design, digest, true));
    let photo = next(&mut change);
    assert_eq!(photo["ok"], true, "{photo}");
    let applied = next(&mut d.shell(Request::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: Some("west.png".into()),
            trial_id: Some(photo["trial_id"].as_str().unwrap().into()),
        },
    }));
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(applied["appearance"]["revision"], 2);
    assert_eq!(applied["appearance"]["selected_background"], "west.png");
    assert_eq!(d.revision(), 2);
}

#[test]
fn switcher_arrows_replace_a_connected_preview_and_only_enter_can_commit_it_once() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let east = d.browse("east.png");
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    let west = d.browse("west.png");
    assert_eq!(next(&mut native)["active"]["background"], "west.png");
    assert!(east.info().sequence < west.info().sequence);
    assert!(east.apply_on(d.shell_socket()).is_err());
    drop(east);
    let visible = d.snapshot();
    assert_eq!(visible["trial_sequence"], west.info().sequence);
    assert!(!d.home.store().appearance_directory().exists());
    let saved = west.apply_on(d.shell_socket()).unwrap();
    assert_eq!(saved.appearance.revision, 1);
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("west.png"));
    assert!(next(&mut native)["active"].is_null());
    assert!(west.apply_on(d.shell_socket()).is_err());
    assert_eq!(d.revision(), 1);
    let dismissed = d.browse("east.png");
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    let latest = d.set(PreferenceEdits {
        reduced_motion: Some(false),
        ..Default::default()
    });
    drop(dismissed);
    assert!(next(&mut native)["active"].is_null());
    let restored = d.snapshot();
    assert_eq!(restored["revision"], latest.revision);
    assert_eq!(restored["active"]["background"], "west.png");
    assert_eq!(restored["preferences"]["reduced_motion"], false);
    assert_eq!(d.revision(), 2);
}

#[test]
fn the_switcher_cannot_preview_a_replacement_for_a_pinned_picture() {
    let d = Desktop::new();
    let _watch = d.watch();
    let paths = d.paths();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, (1, 1), 1, 1, &[37; 4]).unwrap();
    let pinned = d.snapshot();
    let mut stale = d.shell(Request::ThemeTrial { command: preview(true) });
    assert_eq!(next(&mut stale)["ok"], false);
    assert_eq!(d.snapshot(), pinned);
    let mut owner = d.shell(Request::ThemeTrial {
        command: TrialCommand::Preview {
            id: "harbor".into(),
            background: None,
            connected: true,
        },
    });
    let shown = next(&mut owner);
    assert_eq!(shown["keeps_photo"], true);
    let visible = d.snapshot();
    assert_eq!(visible["trial_sequence"], shown["sequence"]);
    assert_eq!(visible["wallpaper"], pinned["wallpaper"]);
    assert_eq!(visible["revision"], pinned["revision"]);
}

#[test]
fn direct_switcher_writes_cannot_silently_save_under_another_persons_preview() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut owner = d.person(PersonRequest::ThemeTrial { command: preview(true) });
    let opened = next(&mut owner);
    assert_eq!(opened["ok"], true);
    for request in [
        Request::ApplyTheme {
            id: "harbor".into(),
            background: Some("east.png".into()),
        },
        Request::CycleBackground {},
    ] {
        assert_eq!(next(&mut d.shell(request))["ok"], false);
        assert_eq!(d.snapshot()["trial_sequence"], opened["sequence"]);
        assert!(!d.home.store().appearance_directory().exists());
    }
}

#[test]
fn a_lock_while_two_callers_wait_to_apply_the_same_ticket_prevents_publication() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let d = Desktop::new();
    let mut watch = d.watch();
    let opened = d.command(preview(false));
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    let apply = PersonRequest::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(opened["trial_id"].as_str().unwrap().to_owned()),
        },
    };
    let guard = d.home.store().lock_appearance().unwrap();
    let mut requests = [d.person(apply.clone()), d.person(apply)];
    let mut fds = requests
        .each_ref()
        .map(|stream| PollFd::new(stream.get_ref(), PollFlags::IN));
    assert_eq!(
        poll(&mut fds, Some(&Timespec::try_from(Duration::from_secs(3)).unwrap())).unwrap(),
        1
    );
    let refused = usize::from(fds[0].revents().is_empty());
    assert_eq!(next(&mut requests[refused])["ok"], false);
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    assert!(next(&mut native)["active"].is_null());
    drop(guard);
    assert_eq!(next(&mut requests[1 - refused])["ok"], false);
    assert!(!d.home.store().appearance_directory().exists());
    assert!(!d.home.folder().join("ghostty.conf").exists());
}

#[test]
fn competing_apply_requests_save_a_single_revision() {
    let d = Desktop::new();
    let _watch = d.watch();
    let opened = d.command(preview(false));
    let apply = PersonRequest::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(opened["trial_id"].as_str().unwrap().to_owned()),
        },
    };
    let mut candidates = [d.person(apply.clone()), d.person(apply)];
    let results = candidates.each_mut().map(next);
    assert_eq!(results.iter().filter(|v| v["ok"] == true).count(), 1);
    assert_eq!(d.revision(), 1);
    assert_eq!(d.snapshot()["revision"], 1);
}

impl Desktop {
    fn endpoint(&self, requests: usize) -> (AppearancePaths, std::thread::JoinHandle<()>) {
        let path = self.home.path().join("launcher");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let worker = crate::tests::accept_person_connections(self.person.clone(), listener, requests, || SystemRunner);
        (self.paths().with_launcher_socket(path), worker)
    }
}

fn selection(file: Option<&str>) -> appearance::ThemePreviewArgs {
    appearance::ThemePreviewArgs {
        id: "harbor".into(),
        background: file.map(str::to_owned),
    }
}

fn keep(trial: &appearance::TrialInfo) -> appearance::ThemeApplyArgs {
    appearance::ThemeApplyArgs {
        id: trial.theme_id.clone(),
        background: None,
        trial_id: Some(trial.trial_id.clone()),
    }
}

#[test]
fn actions_share_a_live_preview_and_only_the_newest_receipt_can_be_kept() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let (paths, worker) = d.endpoint(9);
    let held = appearance::connected_trial(&paths, &selection(Some("east.png"))).unwrap();
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    assert_eq!(
        appearance::current_trial(&paths).unwrap().unwrap().trial_id,
        held.info().trial_id
    );
    drop(held);
    assert!(next(&mut native)["active"].is_null());
    let first = appearance::preview_theme(&paths, &selection(Some("east.png"))).unwrap();
    let last = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    assert!(last.sequence > first.sequence);
    assert_ne!(first.trial_id, last.trial_id);
    assert!(appearance::apply_named_theme(&paths, &keep(&first)).is_err());
    assert!(
        appearance::cancel_trial(
            &paths,
            &appearance::ThemeCancelArgs {
                trial_id: first.trial_id
            }
        )
        .is_err()
    );
    let selected = d.snapshot();
    assert_eq!(selected["active"]["background"], "west.png");
    assert!(!d.home.store().appearance_directory().exists());
    let applied = appearance::apply_named_theme(&paths, &keep(&last)).unwrap();
    assert_eq!(applied.appearance.revision, 1);
    assert_eq!(applied.applications.revision, 1);
    assert_eq!(applied.appearance.selected_background.as_deref(), Some("west.png"));
    assert_eq!(
        applied.appearance.wallpaper_revision.as_deref(),
        selected["wallpaper"]["revision"].as_str()
    );
    assert!(appearance::current_trial(&paths).unwrap().is_none());
    assert!(appearance::apply_named_theme(&paths, &keep(&last)).is_err());
    worker.join().unwrap();
    assert_eq!(d.revision(), 1);
}

#[test]
fn a_personal_photo_survives_preview_apply_and_an_explicit_wallpaper_can_be_canceled() {
    let d = Desktop::new();
    let _watch = d.watch();
    let (paths, worker) = d.endpoint(4);
    let (start, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &start, (1, 1), 1, 1, &[77, 31, 8, 255]).unwrap();
    let photo = d.snapshot()["wallpaper"].clone();
    assert!(!photo.is_null());
    let trial = appearance::preview_theme(&paths, &selection(None)).unwrap();
    assert_eq!(trial.base_revision, 1);
    assert!(trial.keeps_photo);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    let applied = appearance::apply_named_theme(&paths, &keep(&trial)).unwrap();
    assert_eq!(applied.appearance.revision, 2);
    assert_eq!(applied.appearance.wallpaper_origin, appearance::WallpaperKind::Personal);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    let before = d.home.store().saved_appearance().unwrap();
    let picture = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    assert!(!picture.keeps_photo);
    assert_ne!(d.snapshot()["wallpaper"], photo);
    let canceled = appearance::cancel_trial(
        &paths,
        &appearance::ThemeCancelArgs {
            trial_id: picture.trial_id,
        },
    )
    .unwrap();
    assert_eq!(canceled.revision, 2);
    worker.join().unwrap();
    assert_eq!(d.home.store().saved_appearance().unwrap(), before);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    assert_eq!(appearance::get(&paths).unwrap(), applied.appearance);
}

#[test]
fn implicit_apply_keeps_the_preview_and_a_different_choice_resolves_fresh() {
    let d = Desktop::new();
    let _watch = d.watch();
    let (paths, worker) = d.endpoint(4);
    let trial = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    let shown = d.snapshot()["wallpaper"].clone();
    let mut args = keep(&trial);
    args.trial_id = None;
    let applied = appearance::apply_named_theme(&paths, &args).unwrap();
    assert_eq!(applied.appearance.selected_background.as_deref(), Some("west.png"));
    assert_eq!(d.snapshot()["wallpaper"], shown);
    appearance::preview_theme(&paths, &selection(Some("east.png"))).unwrap();
    let other = d.snapshot()["wallpaper"].clone();
    args.background = Some("west.png".into());
    let replaced = appearance::apply_named_theme(&paths, &args).unwrap();
    worker.join().unwrap();
    assert_eq!(replaced.appearance.revision, 1);
    assert_eq!(replaced.appearance.selected_background.as_deref(), Some("west.png"));
    assert_ne!(d.snapshot()["wallpaper"], other);
    assert!(d.snapshot()["trial_sequence"].is_null());
}

#[test]
fn recovery_refusal_names_the_revision_visible_before_a_later_save() {
    let d = Desktop::new();
    let paths = d.paths();
    appearance::reset(&paths).unwrap();
    let store = d.home.store();
    let lock = store.lock_appearance().unwrap();
    let refusal = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(refusal["ok"], false);
    assert_eq!(refusal["error"]["revision"], 1);
    assert!(
        refusal["error"]["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert!(!refusal.to_string().contains(d.home.path().to_str().unwrap()));
    drop(lock);
    assert_eq!(appearance::reset(&paths).unwrap().appearance.revision, 2);
}

#[test]
fn recovery_refusal_omits_a_boundary_it_cannot_verify() {
    let d = Desktop::new();
    appearance::reset(&d.paths()).unwrap();
    let store = d.home.store();
    let active = store.active_path();
    let _held = store.lock_appearance().unwrap();
    std::fs::write(&active, b"invalid").unwrap();
    let refusal = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(refusal["ok"], false);
    assert!(refusal["error"]["message"].is_string());
    assert!(refusal["error"]["revision"].is_null());
    assert_eq!(std::fs::read(active).unwrap(), b"invalid");
}

#[test]
fn recovery_refresh_reports_the_saved_revision_even_when_the_lock_state_is_unchanged() {
    let d = Desktop::new();
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    let mut watch = d.watch();
    write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
    let update = next(&mut watch);
    assert_eq!(update["sequence"], 3);
    assert_eq!(update["revision"], 1);
}

#[test]
fn a_stale_follow_cannot_release_a_pin_once_the_edited_theme_is_applied() {
    let d = Desktop::new();
    let paths = d.paths();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, (1, 1), 1, 1, &[13, 45, 67, 255]).unwrap();
    let shown = d.snapshot();
    let mut theme = crowbar_theme::builtin::nullkeel_dark();
    theme.colors.accent = 0xff8800;
    let folder = d.home.store().user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(folder.join("backgrounds")).unwrap();
    std::fs::copy(
        d.home.path().join("east.png"),
        folder.join("backgrounds/signal-feather.png"),
    )
    .unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    let changed = d.apply(&theme.id, None);
    assert!(changed.wallpaper_pinned && changed.accent.rgb() == 0xff8800);
    let fresh = d.snapshot();
    assert_ne!(shown["revision"], fresh["revision"]);
    assert_eq!(shown["active"]["theme_id"], fresh["active"]["theme_id"]);
    assert_eq!(shown["wallpaper"], fresh["wallpaper"]);
    let follow = |seen: &Value| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"follow_theme_wallpaper",
            "id":seen["active"]["theme_id"],
            "appearance_revision":seen["revision"],
            "wallpaper_revision":seen["wallpaper"]["revision"]
        })))
    };
    assert_eq!(follow(&shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), changed);
    assert_eq!(follow(&fresh)["revision"], changed.revision + 1);
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.wallpaper_origin, appearance::WallpaperKind::Bundled);
}

#[test]
fn a_stale_switcher_cannot_replace_a_new_pin_or_release_another_picture() {
    let d = Desktop::new();
    let paths = d.paths();
    let choose = |name: &str| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"set_background","id":"harbor","background":name
        })))
    };
    let follow = |id: &str, appearance_revision: u64, revision: &str| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"follow_theme_wallpaper","id":id,"appearance_revision":appearance_revision,"wallpaper_revision":revision
        })))
    };
    let pin = |red| {
        let (expected, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::set_personal_wallpaper(&paths, &expected, (1, 1), 1, 1, &[red, 21, 73, 255]).unwrap();
        appearance::get(&paths).unwrap()
    };
    d.apply("harbor", Some("west.png"));
    let first = pin(23);
    assert_eq!(choose("east.png")["ok"], false);
    assert_eq!(next(&mut d.shell(Request::CycleBackground {}))["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), first);
    let second = pin(28);
    assert_eq!(
        follow("harbor", second.revision, first.wallpaper_revision.as_deref().unwrap())["ok"],
        false
    );
    let shown = second.wallpaper_revision.as_deref().unwrap();
    assert_eq!(follow("nord", second.revision, shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), second);
    assert_eq!(
        follow("harbor", second.revision, shown)["revision"],
        second.revision + 1
    );
    let restored = appearance::get(&paths).unwrap();
    assert_eq!(restored.selected_background.as_deref(), Some("west.png"));
    assert!(!restored.wallpaper_pinned);
    assert_eq!(follow("harbor", second.revision, shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), restored);
    assert_eq!(choose("east.png")["revision"], restored.revision + 1);
}

#[test]
fn recovery_offers_the_backgrounds_of_the_theme_it_applied_and_no_other() {
    let d = Desktop::new();
    let store = d.home.store();
    let choose = || {
        next(&mut d.shell_line(serde_json::json!({
            "op":"set_background","id":"nullkeel-dark","background":"nightwatch.png"
        })))
    };
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    assert_eq!(choose()["revision"], 2);
    assert_eq!(d.snapshot()["active"]["background"], "nightwatch.png");
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 3);
    assert_eq!(d.snapshot()["active_in_catalog"], true);
    let mut theme = crowbar_theme::builtin::nullkeel_dark();
    theme.colors.accent = 0xff8800;
    let folder = store.user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    let before = d.snapshot();
    assert_eq!(before["active_in_catalog"], true);
    assert_eq!(choose()["revision"], 4);
    let after = d.snapshot();
    assert_eq!(after["active"]["background"], "nightwatch.png");
    assert_eq!(after["active"]["colors"], before["active"]["colors"]);
    assert!(appearance::get(&d.paths()).unwrap().theme_changed);
    d.apply("harbor", None);
    let foreign = next(&mut d.shell_line(serde_json::json!({
        "op":"set_background","id":"nullkeel-dark","background":"west.png"
    })));
    assert_eq!(foreign["ok"], false);
    assert_eq!(d.snapshot()["revision"], 5);
}

#[test]
fn recovery_allows_a_new_wallpaper_from_the_shell() {
    let d = Desktop::new();
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    let reply = next(&mut d.shell(Request::CycleBackground {}));
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["revision"], 2);
    let shown = d.snapshot();
    assert_eq!(shown["revision"], 2);
    assert_eq!(shown["active"]["background"], "nightwatch.png");
    assert!(shown["wallpaper"].is_object());
    assert!(appearance::get(&d.paths()).unwrap().automation_paused);
}

#[test]
fn recovery_marks_the_embedded_background_even_when_the_person_edited_dark() {
    let d = Desktop::new();
    let store = d.home.store();
    let mut theme = crowbar_theme::builtin::nullkeel_dark();
    theme.name = "Midnight".into();
    let folder = store.user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert_eq!(store.get_theme(&theme.id).unwrap().name, "Midnight");
    let receipt = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(receipt["ok"], true);
    let saved = appearance::get(&d.paths()).unwrap();
    let snapshot = d.snapshot();
    assert_eq!(snapshot["active"]["theme_name"], "Nullkeel Dark");
    assert_eq!(snapshot["active_in_catalog"], true);
    assert!(saved.theme_changed);
    assert_eq!(saved.selected_background.as_deref(), Some("signal-feather.png"));
    assert_eq!(
        snapshot["shipped_backgrounds"],
        serde_json::json!(["signal-feather.png"])
    );
}

#[test]
fn both_recovery_paths_discard_a_connected_preview_and_disable_its_receipt() {
    for from_shell in [false, true] {
        let d = Desktop::new();
        let mut watch = d.watch();
        let mut native = d.person(PersonRequest::WatchThemeTrial {});
        assert!(next(&mut native)["active"].is_null());
        let mut owner = d.person(PersonRequest::ThemeTrial { command: preview(true) });
        let opened = next(&mut owner);
        let id = opened["trial_id"].as_str().unwrap();
        assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
        assert_eq!(next(&mut watch)["revision"], 0);
        let revision = d.snapshot()["wallpaper"]["revision"].as_str().unwrap().to_owned();
        if from_shell {
            let request = Request::ResetAppearance {};
            let receipt = next(&mut d.shell(request));
            assert_eq!(receipt["ok"], true, "{receipt}");
            assert_eq!(receipt["revision"], 1);
            assert_eq!(receipt["theme_id"], "nullkeel-dark");
            assert!(!receipt.to_string().contains(d.home.path().to_str().unwrap()));
        } else {
            appearance::reset(&d.paths()).unwrap();
            d.set(PreferenceEdits {
                reduced_motion: Some(false),
                ..Default::default()
            });
        }
        assert!(next(&mut native)["active"].is_null());
        let snapshot = d.snapshot();
        assert!(snapshot.get("trial_sequence").is_none());
        assert_eq!(snapshot["active"]["theme_id"], "nullkeel-dark");
        assert!(snapshot["wallpaper"].is_null());
        assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision }))["ok"], false);
        assert_eq!(
            d.command(TrialCommand::Apply {
                id: "harbor".into(),
                background: None,
                trial_id: Some(id.to_owned())
            })["ok"],
            false
        );
        let saved = appearance::get(&d.paths()).unwrap();
        assert!(saved.automation_paused);
        assert_eq!(saved.revision, if from_shell { 1 } else { 2 });
        let fresh = d.command(preview(false));
        assert_eq!(fresh["base_revision"], saved.revision);
        assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    }
}

#[test]
fn an_unreadable_accent_is_repaired_alike_for_the_shell_trial_clients_and_app_files() {
    let d = Desktop::new();
    let store = d.home.store();
    let mut theme = store.get_theme("harbor").unwrap();
    theme.colors.accent = 0xff8c42;
    let folder = theme.root_dir.clone().unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    let guide = next(&mut d.shell(Request::BrowseThemes {}));
    let choices = guide["choices"].as_array().unwrap();
    let harbor = choices.iter().find(|entry| entry["id"] == "harbor").unwrap();
    assert_eq!(
        harbor["design"],
        serde_json::json!(appearance::catalog_fingerprint(&theme).unwrap())
    );
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let trial = d.command(preview(false));
    let shell = d.snapshot();
    let palette = next(&mut native);
    assert_eq!(shell["active"]["colors"]["accent"], "#ff9149");
    assert_eq!(shell["active"]["colors"], palette["active"]["colors"]);
    assert_eq!(d.revision(), 0);
    let applied = d.command(TrialCommand::Apply {
        id: "harbor".into(),
        background: None,
        trial_id: Some(trial["trial_id"].as_str().unwrap().into()),
    });
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(applied["appearance"]["accent"], "#ff9149");
    assert_eq!(applied["appearance"]["contrast_adjusted"], true);
    assert_eq!(store.get_theme("harbor").unwrap(), theme);
    assert_eq!(d.snapshot()["active"]["colors"], shell["active"]["colors"]);
    let ghostty = std::fs::read_to_string(d.home.folder().join("ghostty.conf")).unwrap();
    assert!(ghostty.contains("#ff9149"));
    for gtk in ["gtk-3.0", "gtk-4.0"] {
        let css = std::fs::read_to_string(store.xdg_config_dir().join(gtk).join("colors.css")).unwrap();
        assert!(css.contains("accent_bg_color #ff9149"));
    }
}

#[test]
fn a_text_size_change_leaves_a_trial_of_a_theme_on_screen_and_a_theme_change_ends_it() {
    let d = Desktop::new();
    let _watch = d.watch();
    let opened = d.command(preview(false));
    let sized = next(&mut d.shell(Request::SetTextSize { px: 18 }));
    assert_eq!(sized["revision"], 1, "{sized}");
    let shown = d.snapshot();
    assert_eq!(shown["trial_sequence"], opened["sequence"]);
    assert_eq!(shown["active"]["theme_id"], "harbor");
    assert_eq!(shown["active"]["text_size"], 18);
    d.apply("nord", None);
    let current = d.command(TrialCommand::Current {});
    assert!(current["trial"].is_null(), "{current}");
    assert_eq!(d.snapshot()["active"]["theme_id"], "nord");
}
