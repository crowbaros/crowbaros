use std::path::{Path, PathBuf};

use crowbar_ipc::root_helper::{RootAct, RootReply, RootRequest};
use sha2::{Digest, Sha256};

use super::vendor_apps_actions::spawn_fake_root_helper;
use super::vendor_apps_deb::{Person, REDIRECT, ar, architecture, hex, png, tar};

const SPOTIFY: &str = include_str!("../../../recipes/spotify.toml");
const SLACK: &str = include_str!("../../../recipes/slack.toml");
const ZED: &str = include_str!("../../../recipes/zed.toml");
const OLLAMA: &str = include_str!("../../../recipes/ollama.toml");
const VSCODE: &str = include_str!("../../../recipes/vscode.toml");
const INDICATORS: [&str; 2] = ["libayatana-appindicator", "libayatana-indicator"];

fn ship(person: &Person, name: &str, recipe: &str, changes: &[(&str, &str)]) {
    let here = format!("{} = \"{}\"", std::env::consts::ARCH, architecture());
    let mut text = recipe.to_string();
    if !text.contains(&here) {
        text = text.replace("x86_64 = \"amd64\"", &here);
    }
    for (from, to) in changes {
        assert!(text.contains(from), "{from}");
        text = text.replace(from, to);
    }
    std::fs::write(person.root.join(format!("shipped/{name}.toml")), text).unwrap();
}

fn route(person: &Person, path: &str, body: impl Into<Vec<u8>>) {
    let mut routes = person.stand_in.routes.lock().unwrap();
    routes.insert(path.to_string(), body.into());
}

fn package(name: &str, version: &str, file: &str, files: &[(&str, u32, &[u8])]) -> (Vec<u8>, String) {
    let package = ar(&[("debian-binary", b"2.0\n"), ("data.tar", &tar(files))]);
    let entry = format!(
        "Package: {name}\nVersion: {version}\nArchitecture: {}\nFilename: {file}\nSHA256: {}\n",
        architecture(),
        hex(&Sha256::digest(&package))
    );
    (package, entry)
}

fn publish_spotify(person: &Person, version: &str) {
    let program = format!("#!/bin/sh\necho 'Spotify version {version}, Copyright (c) 2026, Spotify Ltd'\n");
    let entry = b"[Desktop Entry]\nType=Application\nName=Spotify\nIcon=spotify-client\nTryExec=spotify\n\
                  Exec=spotify %U\nStartupWMClass=spotify\n";
    let (small, large) = (png(16), png(512));
    let file = format!(
        "pool/non-free/s/spotify-client/spotify-client_{version}_{}.deb",
        architecture()
    );
    let (package, index) = package(
        "spotify-client",
        &format!("1:{version}"),
        &file,
        &[
            ("usr/bin/spotify", 0, b"../share/spotify/spotify"),
            ("usr/share/spotify/spotify", 0o555, program.as_bytes()),
            ("usr/share/spotify/spotify.desktop", 0o644, entry),
            ("usr/share/spotify/icons/spotify-linux-16.png", 0o644, &small),
            ("usr/share/spotify/icons/spotify-linux-512.png", 0o644, &large),
        ],
    );
    let index_path = format!("/spotify/dists/stable/non-free/binary-{}/Packages", architecture());
    route(person, &index_path, index);
    route(person, &format!("/spotify/{file}"), package);
}

fn xbps(person: &Person, installed: Option<&[&str]>) -> PathBuf {
    use std::fmt::Write as _;
    use std::os::unix::fs::PermissionsExt;
    let mut script = "#!/bin/sh\n[ \"$1\" = -l ] || exit 2\n".to_string();
    match installed {
        Some(names) => {
            for name in names {
                let _ = writeln!(script, "echo 'ii {name}-0.6.1_1  A library'");
            }
        }
        None => script.push_str("echo 'ERROR: the package database is locked' >&2; exit 1\n"),
    }
    let folder = person.root.join("void");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("xbps-query");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    PathBuf::from(format!("{}:/usr/bin:/bin", folder.display()))
}

fn run_with_root(person: &Person, args: &[&str], xbps: &Path, asks: usize) -> (String, Vec<RootRequest>) {
    let socket = person.root.join("root.sock");
    let _ = std::fs::remove_file(&socket);
    let yes = |_| RootReply::Ok {
        result: serde_json::json!({ "exit_code": 0 }),
    };
    let helper = (asks > 0).then(|| spawn_fake_root_helper(&socket, (0..asks).map(yes).collect()));
    let out = person.run_with(args, &[("PATH", xbps), ("CROWBAR_ROOT_HELPER_SOCKET", &socket)]);
    let said = Person::said(&out);
    assert!(out.status.success(), "{args:?} failed:\n{said}");
    (said, helper.map_or_default(|helper| helper.join().unwrap()))
}

fn install_packages(names: &[&str]) -> RootRequest {
    let names: Vec<String> = names.iter().map(ToString::to_string).collect();
    RootRequest::Act {
        act: RootAct::software_install(&names, Some(true)),
        thread_id: None,
    }
}

#[test]
fn spotify_starts_from_the_entry_beside_its_program_and_an_update_asks_only_for_packages_missing() {
    let person = Person::new();
    let site = format!("http://127.0.0.1:{}/spotify", person.stand_in.port);
    ship(
        &person,
        "spotify",
        SPOTIFY,
        &[("https://repository.spotify.com", &site)],
    );
    publish_spotify(&person, "1.3.4.258.gc60b10b0946a");

    let none = xbps(&person, Some(&["bash"]));
    let (_, asked) = run_with_root(&person, &["vendor-apps", "install", "spotify"], &none, 1);
    assert_eq!(asked, [install_packages(&INDICATORS)]);
    let program = person.at(".local/share/crowbaros/apps/spotify/usr/share/spotify/spotify");
    let entry = std::fs::read_to_string(person.at(".local/share/applications/spotify.desktop")).unwrap();
    assert!(entry.contains(&format!("\nExec={} %U\n", program.display())), "{entry}");
    assert!(entry.contains(&format!("\nTryExec={}\n", program.display())), "{entry}");
    assert!(entry.contains("\nIcon=spotify\n"), "{entry}");
    for edge in [16, 512] {
        let icon = person.at(&format!(".local/share/icons/hicolor/{edge}x{edge}/apps/spotify.png"));
        assert_eq!(std::fs::read(icon).unwrap(), png(edge));
    }

    let update = ["vendor-apps", "update", "spotify"];
    publish_spotify(&person, "1.3.5.1.g0a1b2c3d");
    let both = xbps(&person, Some(&INDICATORS));
    let (said, _) = run_with_root(&person, &update, &both, 0);
    assert!(
        said.contains("Void packages already installed: libayatana-appindicator, libayatana-indicator."),
        "{said}"
    );
    assert!(person.ok(&["vendor-apps", "list"]).contains("1.3.5.1.g0a1b2c3d"));

    publish_spotify(&person, "1.3.6.1.g0a1b2c3d");
    let one = xbps(&person, Some(&INDICATORS[..1]));
    let (_, asked) = run_with_root(&person, &update, &one, 1);
    assert_eq!(asked, [install_packages(&INDICATORS[1..])]);

    publish_spotify(&person, "1.3.7.1.g0a1b2c3d");
    let unknown = xbps(&person, None);
    let (said, asked) = run_with_root(&person, &update, &unknown, 1);
    assert!(
        said.contains("is not known, so all the recipe names are asked for"),
        "{said}"
    );
    assert_eq!(asked, [install_packages(&INDICATORS)]);

    let command = "[[root.install]]\nargv = [\"/usr/bin/true\"]\n\n[signature]";
    let changes = [
        ("https://repository.spotify.com", site.as_str()),
        ("[signature]", command),
    ];
    ship(&person, "spotify", SPOTIFY, &changes);
    publish_spotify(&person, "1.3.8.1.g0a1b2c3d");
    let both = xbps(&person, Some(&INDICATORS));
    let (_, asked) = run_with_root(&person, &update, &both, 1);
    let act = RootAct::Command {
        argv: vec!["/usr/bin/true".into()],
        cwd: "/".into(),
    };
    assert_eq!(asked, [RootRequest::Act { act, thread_id: None }]);

    person.ok(&["vendor-apps", "remove", "spotify"]);
    assert!(person.files_in_local().is_empty());
}

#[test]
fn vs_code_s_entry_names_the_app_id_its_windows_have_and_not_the_one_in_its_package() {
    let person = Person::new();
    let site = format!("http://127.0.0.1:{}/code", person.stand_in.port);
    let origin = "https://packages.microsoft.com/repos/code";
    ship(&person, "vscode", VSCODE, &[(origin, &site)]);
    let entry = b"[Desktop Entry]\nName=Visual Studio Code\nExec=/usr/share/code/code %F\nIcon=vscode\n\
                  Type=Application\nStartupWMClass=com.microsoft.VSCode\nActions=new-empty-window;\n\n\
                  [Desktop Action new-empty-window]\nName=New Empty Window\n\
                  Exec=/usr/share/code/code --new-window %F\n";
    let hidden = b"[Desktop Entry]\nName=URL Handler\nExec=/usr/share/code/code --open-url %U\n\
                   Type=Application\nNoDisplay=true\n";
    let icon = png(1024);
    let file = format!("pool/main/c/code/code_1.151.1-1797643246_{}.deb", architecture());
    let (package, index) = package(
        "code",
        "1.151.1-1797643246",
        &file,
        &[
            ("./usr/share/code/bin/code", 0o755, b"#!/bin/sh\necho 1.151.1\n"),
            ("./usr/share/code/code", 0o755, b"\x7fELF"),
            ("./usr/share/applications/com.microsoft.VSCode.desktop", 0o644, entry),
            (
                "./usr/share/applications/com.microsoft.VSCode.UrlHandler.desktop",
                0o644,
                hidden,
            ),
            ("./usr/share/pixmaps/vscode.png", 0o644, &icon),
        ],
    );
    let index_path = format!("/code/dists/stable/main/binary-{}/Packages", architecture());
    route(&person, &index_path, index);
    route(&person, &format!("/code/{file}"), package);

    person.ok(&["vendor-apps", "install", "vscode"]);
    let program = person.at(".local/share/crowbaros/apps/vscode/usr/share/code/bin/code");
    let entry = std::fs::read_to_string(person.at(".local/share/applications/vscode.desktop")).unwrap();
    assert!(entry.contains(&format!("\nExec={} %F\n", program.display())), "{entry}");
    assert!(entry.contains("\nStartupWMClass=code\n"), "{entry}");
    assert!(!entry.contains("com.microsoft.VSCode"), "{entry}");
    let taken = person.at(".local/share/icons/hicolor/1024x1024/apps/vscode.png");
    assert_eq!(std::fs::read(taken).unwrap(), icon);
    person.ok(&["vendor-apps", "remove", "vscode"]);
    assert!(person.files_in_local().is_empty());
}

#[test]
fn slack_comes_through_the_host_its_recipe_names_and_through_no_other() {
    let person = Person::new();
    let port = person.stand_in.port;
    let (site, cdn) = (
        format!("http://127.0.0.1:{port}/slack/debian"),
        format!("localhost:{port}"),
    );
    let origin = "https://packagecloud.io/slacktechnologies/slack/debian";
    let host = "d3fo0g5hm7lbuv.cloudfront.net";
    let file = "pool/jessie/main/s/slack-desktop/slack-desktop_4.53.304.deb";
    let icon = png(512);
    let (package, index) = package(
        "slack-desktop",
        "4.53.304",
        file,
        &[
            ("./usr/lib/slack/slack", 0o755, b"#!/bin/sh\necho 4.53.304\n"),
            ("./usr/bin/slack", 0, b"../lib/slack/slack"),
            (
                "./usr/share/applications/slack.desktop",
                0o644,
                b"[Desktop Entry]\nName=Slack\nStartupWMClass=Slack\nExec=/usr/bin/slack %U\n\
                  Icon=/usr/share/pixmaps/slack.png\nType=Application\n",
            ),
            ("./usr/share/pixmaps/slack.png", 0o644, &icon),
        ],
    );
    let index_file = format!("dists/jessie/main/binary-{}/Packages", architecture());
    for path in [index_file.as_str(), file] {
        let there = format!("/925/1150/debian/{path}?Expires=1&Signature=a~b-c_");
        let to = format!("http://{cdn}{there}");
        route(
            &person,
            &format!("/slack/debian/{path}"),
            [REDIRECT, to.as_bytes()].concat(),
        );
        let body = if path == file {
            package.clone()
        } else {
            index.clone().into_bytes()
        };
        route(&person, &there, body);
    }

    let install = ["vendor-apps", "install", "slack"];
    ship(&person, "slack", SLACK, &[(origin, &site)]);
    let out = person.fails(&install);
    assert!(
        out.contains(&format!(
            "on a host the recipe does not name in `origin.redirects`, {cdn}, so it is refused"
        )),
        "{out}"
    );
    assert!(!out.contains("Signature"), "a signed address is not printed: {out}");
    assert!(person.files_in_local().is_empty());

    ship(&person, "slack", SLACK, &[(origin, &site), (host, &cdn)]);
    person.ok(&install);
    let entry = std::fs::read_to_string(person.at(".local/share/applications/slack.desktop")).unwrap();
    assert!(entry.contains("\nIcon=slack\n"), "{entry}");
    assert_eq!(
        std::fs::read(person.at(".local/share/icons/hicolor/512x512/apps/slack.png")).unwrap(),
        icon
    );
    person.ok(&["vendor-apps", "remove", "slack"]);
    assert!(person.files_in_local().is_empty());

    let sha = hex(&Sha256::digest(&package));
    let path = format!("/925/1150/debian/{index_file}?Expires=1&Signature=a~b-c_");
    route(&person, &path, index.replace(&sha, &"0".repeat(64)));
    let out = person.fails(&install);
    assert!(
        out.contains("does not match its SHA-256"),
        "a named host's file is still checked: {out}"
    );
    route(&person, &path, index.replace(&format!("SHA256: {sha}\n"), ""));
    let out = person.fails(&install);
    assert!(out.contains("lacks a Version, a Filename, or a SHA256"), "{out}");
    assert!(person.files_in_local().is_empty());
}

fn publish_on_github(person: &Person, name: &str, recipe: &str, repository: &str, tag: &str, tarball: &[u8]) {
    let base = format!("http://127.0.0.1:{}", person.stand_in.port);
    let from = format!("github = \"{repository}\"");
    ship(person, name, recipe, &[(&from, &format!("{from}\napi = \"{base}\""))]);
    let asset = crowbar_actions::vendor_apps::recipe::Entry::parse(name, recipe)
        .unwrap()
        .download()
        .unwrap()
        .asset(std::env::consts::ARCH)
        .unwrap()
        .to_string();
    let release = serde_json::json!({ "tag_name": tag, "assets": [{
        "name": asset,
        "browser_download_url": format!("{base}/download/{asset}"),
        "digest": format!("sha256:{}", hex(&Sha256::digest(tarball))),
    }]});
    route(
        person,
        &format!("/repos/{repository}/releases/latest"),
        release.to_string(),
    );
    route(person, &format!("/download/{asset}"), tarball);
}

#[test]
fn zed_s_tarball_brings_its_launcher_entry_its_icons_and_its_windows_app_id() {
    use std::io::Write as _;
    let person = Person::new();
    let entry = b"[Desktop Entry]\nType=Application\nName=Zed\nTryExec=zed\nExec=zed %U\nIcon=zed\n\
                  Actions=NewWorkspace;\n\n[Desktop Action NewWorkspace]\nExec=zed --new %U\nName=Open a new workspace\n";
    let (medium, large) = (png(512), png(1024));
    let files = tar(&[
        ("zed.app/bin/zed", 0o755, b"#!/bin/sh\necho 'Zed 1.33.0 3b41dc2'\n"),
        ("zed.app/libexec/zed-editor", 0o755, b"\x7fELF"),
        ("zed.app/share/applications/dev.zed.Zed.desktop", 0o644, entry),
        ("zed.app/share/icons/hicolor/512x512/apps/zed.png", 0o644, &medium),
        ("zed.app/share/icons/hicolor/1024x1024/apps/zed.png", 0o644, &large),
    ]);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&files).unwrap();
    let tarball = gzip.finish().unwrap();
    publish_on_github(&person, "zed", ZED, "zed-industries/zed", "v1.33.0", &tarball);

    let said = person.ok(&["vendor-apps", "install", "zed"]);
    assert!(said.contains("and 2 icons in"), "{said}");
    let program = person.at(".local/share/crowbaros/apps/zed/zed.app/bin/zed");
    assert_eq!(std::fs::read_link(person.at(".local/bin/zed")).unwrap(), program);
    let entry = std::fs::read_to_string(person.at(".local/share/applications/zed.desktop")).unwrap();
    assert!(entry.contains(&format!("\nExec={} %U\n", program.display())), "{entry}");
    assert!(
        entry.contains(&format!("\nExec={} --new %U\n", program.display())),
        "{entry}"
    );
    assert!(entry.contains("\nStartupWMClass=dev.zed.Zed\n"), "{entry}");
    for (edge, icon) in [(512, medium), (1024, large)] {
        let path = person.at(&format!(".local/share/icons/hicolor/{edge}x{edge}/apps/zed.png"));
        assert_eq!(std::fs::read(path).unwrap(), icon);
    }
    person.ok(&["vendor-apps", "remove", "zed"]);
    assert!(person.files_in_local().is_empty());
}

#[test]
fn ollama_s_tarball_compressed_with_zstd_is_unpacked_and_its_version_is_its_own_whatever_server_answers() {
    let person = Person::new();
    let publish = |version: &str| {
        let program = format!(
            "#!/bin/sh\nserver=$(cat {} 2>/dev/null)\n[ \"${{OLLAMA_HOST:-}}\" != 127.0.0.1:1 ] || server=\n\
             [ -n \"$server\" ] || echo 'Warning: could not connect to a running Ollama instance'\n\
             [ -z \"$server\" ] || echo \"ollama version is $server\"\n\
             [ \"$server\" = {version} ] || echo 'Warning: client version is {version}'\n",
            person.root.join("server").display()
        );
        let files = tar(&[
            ("bin/ollama", 0o755, program.as_bytes()),
            ("lib/ollama/libggml-base.so.1.3.0", 0o755, b"\x7fELF"),
            ("lib/ollama/libggml-base.so.1", 0, b"libggml-base.so.1.3.0"),
        ]);
        let tarball = ruzstd::encoding::compress_to_vec(&files[..], ruzstd::encoding::CompressionLevel::Fastest);
        publish_on_github(
            &person,
            "ollama",
            OLLAMA,
            "ollama/ollama",
            &format!("v{version}"),
            &tarball,
        );
    };
    let server_at = |version: &str| std::fs::write(person.root.join("server"), version).unwrap();
    publish("0.40.26");
    let said = person.ok(&["vendor-apps", "install", "ollama"]);
    assert!(said.contains("Installed ollama (client version is 0.40.26)"), "{said}");
    let library = person.at(".local/share/crowbaros/apps/ollama/lib/ollama/libggml-base.so.1");
    assert_eq!(std::fs::read(library).unwrap(), b"\x7fELF");
    for server in ["0.40.26", "0.41.0"] {
        server_at(server);
        assert!(person.ok(&["vendor-apps", "update"]).contains("ollama is up to date"));
        let said = person.ok(&["vendor-apps", "list"]);
        assert!(said.contains("client version is 0.40.26"), "{said}");
    }
    publish("0.41.0");
    let said = person.ok(&["vendor-apps", "check", "ollama"]);
    assert!(said.contains("v0.41.0 is available"), "{said}");
    server_at("0.40.26");
    let said = person.ok(&["vendor-apps", "update"]);
    assert!(said.contains("Installed ollama"), "{said}");
    let said = person.ok(&["vendor-apps", "list"]);
    assert!(said.contains("client version is 0.41.0"), "{said}");
    person.ok(&["vendor-apps", "remove", "ollama"]);
    assert!(person.files_in_local().is_empty());
}

#[test]
fn show_says_which_hosts_a_recipe_may_redirect_to_and_what_its_version_command_runs_with() {
    let person = Person::new();
    for (name, recipe) in [("slack", SLACK), ("ollama", OLLAMA), ("zed", ZED)] {
        ship(&person, name, recipe, &[]);
    }
    let show = |name: &str| person.ok(&["vendor-apps", "show", name]);
    let (slack, ollama, zed) = (show("slack"), show("ollama"), show("zed"));
    assert!(
        slack.contains("\nredirects: d3fo0g5hm7lbuv.cloudfront.net\n"),
        "{slack}"
    );
    assert!(ollama.contains("\nversion-env: OLLAMA_HOST=127.0.0.1:1\n"), "{ollama}");
    for (said, key) in [
        (&slack, "version-env"),
        (&ollama, "redirects"),
        (&zed, "version-env"),
        (&zed, "redirects"),
    ] {
        assert!(!said.contains(key), "{said}");
    }
}

#[test]
fn a_file_that_cannot_be_written_whole_ends_the_install_and_leaves_nothing() {
    let person = Person::new();
    let mut seed = 1u32;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as u8
    })
    .take(3 << 20)
    .collect();
    let zeros = vec![0; 3 << 20];
    for (library, stage) in [(&noise, "cannot write"), (&zeros, "cannot unpack lib/ollama/model")] {
        let files = tar(&[
            ("bin/ollama", 0o755, b"#!/bin/sh\necho 1.0.0\n"),
            ("lib/ollama/model", 0o644, library),
        ]);
        let tarball = ruzstd::encoding::compress_to_vec(&files[..], ruzstd::encoding::CompressionLevel::Fastest);
        publish_on_github(&person, "ollama", OLLAMA, "ollama/ollama", "v1.0.0", &tarball);
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 2000; exec \"$0\" \"$@\""])
            .args([env!("CARGO_BIN_EXE_crowbar"), "vendor-apps", "install", "ollama"])
            .env_clear()
            .env("HOME", &person.home)
            .env("PATH", "/usr/bin:/bin")
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.root.join("shipped"))
            .output()
            .unwrap();
        let said = Person::said(&out);
        assert!(!out.status.success(), "{said}");
        assert!(said.contains(stage) && said.contains("File too large"), "{said}");
        let left: Vec<_> = std::fs::read_dir(person.at(".local/share/crowbaros/apps"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, [".lock"]);
        assert!(person.files_in_local().is_empty());
        person.ok(&["vendor-apps", "install", "ollama"]);
        person.ok(&["vendor-apps", "remove", "ollama"]);
    }
}
