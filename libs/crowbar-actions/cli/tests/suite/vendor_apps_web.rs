use super::vendor_apps_actions::TempDir;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const CROWBAR: &str = env!("CARGO_BIN_EXE_crowbar");
const ENTRIES: &str = ".local/share/applications";
const RECIPES: &str = ".config/crowbaros/recipes";
const ICONS: &str = ".local/share/icons/hicolor/256x256/apps";
const FIGMA: &str = "https://127.0.0.1/files";

struct Person {
    dir: TempDir,
    shipped: PathBuf,
}

impl Person {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        fs::create_dir_all(dir.0.join("home/.local/bin")).unwrap();
        fs::create_dir_all(dir.0.join("home/.config")).unwrap();
        fs::create_dir_all(dir.0.join("empty")).unwrap();
        fs::write(dir.0.join("cgroup"), "0::/person\n").unwrap();
        Self {
            dir,
            shipped: Path::new(env!("CARGO_MANIFEST_DIR")).join("../recipes"),
        }
    }

    fn with_figma_on_this_machine(name: &str) -> Self {
        let mut person = Self::new(name);
        let shipped = person.dir.0.join("shipped");
        fs::create_dir_all(&shipped).unwrap();
        let recipe = fs::read_to_string(person.shipped.join("figma.toml")).unwrap();
        let moved = recipe.replace("https://www.figma.com/files", FIGMA);
        assert_ne!(moved, recipe);
        fs::write(shipped.join("figma.toml"), moved).unwrap();
        fs::copy(person.shipped.join("figma.svg"), shipped.join("figma.svg")).unwrap();
        person.shipped = shipped;
        person
    }

    fn home(&self, path: &str) -> PathBuf {
        self.dir.0.join("home").join(path)
    }

    fn crowbar(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(CROWBAR);
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home(""))
            .env("PATH", self.home(".local/bin"))
            .env("XDG_DATA_DIRS", self.dir.0.join("empty"))
            .env("CROWBAR_TEST_CGROUP", self.dir.0.join("cgroup"))
            .env("CROWBAR_TEST_SYSTEM", self.dir.0.join("system"))
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", &self.shipped);
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.crowbar(&[args, &["--json"]].concat());
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn refused(&self, args: &[&str]) -> String {
        let out = self.crowbar(args);
        assert!(!out.status.success(), "{args:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    fn listed(&self, name: &str) -> Value {
        let list = self.json(&["vendor-apps", "list"]);
        let apps = list["apps"].as_array().unwrap();
        apps.iter().find(|app| app["name"] == name).cloned().unwrap_or_default()
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.home("")];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(folder).unwrap() {
                let path = file.unwrap().path();
                match fs::symlink_metadata(&path).unwrap().is_dir() {
                    true => folders.push(path),
                    false
                        if path.ends_with(".lock")
                            || super::vendor_apps_actions::is_launcher_cache(&self.home(""), &path) => {}
                    false => {
                        files.insert(path.clone(), fs::read(path).unwrap_or_default());
                    }
                }
            }
        }
        files
    }

    fn browser(&self, program: &str) {
        let script = format!("#!/bin/sh\nprintf '%s\\n' {program} \"$@\" > \"$HOME/opened\"\n");
        let at = self.home(".local/bin").join(program);
        fs::write(&at, script).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(self.home(ENTRIES)).unwrap();
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName={program}\nExec={program} %U\nMimeType=x-scheme-handler/https;\n"
        );
        fs::write(self.home(ENTRIES).join(format!("{program}.desktop")), entry).unwrap();
    }

    fn default_browser(&self, program: &str) {
        let text = format!("[Default Applications]\nx-scheme-handler/https={program}.desktop\n");
        fs::write(self.home(".config/mimeapps.list"), text).unwrap();
    }

    fn opened(&self, entry: &str) -> String {
        let text = fs::read_to_string(self.home(ENTRIES).join(entry)).unwrap();
        let exec = text.lines().find_map(|line| line.strip_prefix("Exec=")).unwrap();
        let (command, address) = exec.split_once(" \"").unwrap();
        assert_eq!(command, "/usr/local/bin/crowbar web-app");
        let address = address.strip_suffix('"').unwrap().replace("%%", "%");
        let out = self.crowbar(&["web-app", &address]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        fs::read_to_string(self.home("opened")).unwrap()
    }

    fn picture(&self) -> String {
        let path = self.dir.0.join("picture.svg");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><mask id="m"><rect width="8" height="8" fill="white"/></mask><rect width="8" height="8" fill="red" mask="url(#m)"/></svg>"#;
        fs::write(&path, svg).unwrap();
        path.to_str().unwrap().to_string()
    }
}

#[test]
fn a_web_app_of_the_catalog_is_installed_opens_in_the_browser_of_that_moment_and_goes_whole() {
    let person = Person::with_figma_on_this_machine("web-catalog");
    person.browser("chromium");
    person.browser("google-chrome");
    person.browser("firefox");
    let before = person.files();
    let app = person.listed("figma");
    assert_eq!(app["kind"], "web");
    assert_eq!(app["address"], FIGMA);
    assert_eq!(app["origin"], "127.0.0.1");
    assert_eq!(app["entry"], "figma.desktop");
    assert_eq!(app["format"], Value::Null);
    assert_eq!(app["installed"], false);

    let done = person.json(&["vendor-apps", "install", "figma"]);
    assert_eq!(done["origin"], FIGMA);
    assert_eq!(done["release"], Value::Null);
    let entry = person.home(ENTRIES).join("figma.desktop");
    assert_eq!(done["desktop_entries"], json!([entry]));
    let text = fs::read_to_string(&entry).unwrap();
    for line in [
        "Name=Figma",
        "Comment=Interface design in the browser",
        "Icon=figma",
        "StartupWMClass=chrome-127.0.0.1__files-Default",
    ] {
        assert!(text.lines().any(|said| said == line), "{line}, in:\n{text}");
    }
    assert!(
        fs::read(person.home(ICONS).join("figma.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    let app = person.listed("figma");
    assert_eq!(
        [&app["installed"], &app["version"], &app["version_error"]],
        [&json!(true), &Value::Null, &Value::Null]
    );
    let shown = person.json(&["vendor-apps", "show", "figma", "--release"]);
    assert_eq!(shown["address"], FIGMA);
    assert_eq!(shown["latest"], Value::Null);
    assert!(shown["latest_error"].as_str().unwrap().contains("web app"));

    let page = format!("--app={FIGMA}\n");
    assert_eq!(person.opened("figma.desktop"), format!("chromium\n{page}"));
    for (default, opens_in) in [
        ("google-chrome", "google-chrome"),
        ("firefox", "chromium"),
        ("chromium", "chromium"),
    ] {
        person.default_browser(default);
        assert_eq!(person.opened("figma.desktop"), format!("{opens_in}\n{page}"));
    }
    fs::remove_file(person.home("opened")).unwrap();
    fs::remove_file(person.home(".config/mimeapps.list")).unwrap();

    for act in ["update", "check"] {
        assert_eq!(person.json(&["vendor-apps", act])["results"], json!([]));
        let out = person.crowbar(&["vendor-apps", act]);
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "No vendor apps that get updates are installed.\n"
        );
        let looked = person.json(&["vendor-apps", act, "figma"]);
        assert_eq!(looked["results"][0]["status"], "nothing_to_update", "{looked}");
        let said = String::from_utf8(person.crowbar(&["vendor-apps", act, "figma"]).stdout).unwrap();
        assert_eq!(said, "figma is a website, so there is nothing to update.\n");
    }
    person.json(&["vendor-apps", "install", "figma"]);

    let gone = person.json(&["vendor-apps", "remove", "figma"]);
    assert_eq!(gone["removed_desktop_files"], 2);
    assert_eq!(gone["removed_recipe"], Value::Null);
    assert_eq!(gone["kept"], json!([]));
    assert_eq!(person.files(), before);
}

#[test]
fn a_website_is_added_with_its_name_and_icon_and_removing_it_leaves_nothing_of_it() {
    let person = Person::new("web-added");
    let before = person.files();
    let picture = person.picture();
    let done = person.json(&[
        "vendor-apps",
        "add-website",
        "https://Notes.example.org/my notes/?a=%20b&c='d'#$1",
        "--name",
        " My Notes ",
        "--icon",
        &picture,
    ]);
    assert_eq!(done["name"], "website-notes.example.org");
    let address = "https://notes.example.org/my%20notes/?a=%20b&c=%27d%27#%241";
    assert_eq!(done["origin"], address);
    let app = person.listed("website-notes.example.org");
    assert_eq!(app["title"], "My Notes");
    assert_eq!(app["description"], "Website at notes.example.org");
    assert_eq!(app["source"], "person");
    assert_eq!(app["installed"], true);
    assert!(person.home(RECIPES).join("website-notes.example.org.png").is_file());
    assert!(person.home(ICONS).join("website-notes.example.org.png").is_file());
    person.browser("chromium");
    assert_eq!(
        person.opened("website-notes.example.org.desktop"),
        format!("chromium\n--app={address}\n")
    );
    for added in [
        "opened",
        ".local/bin/chromium",
        ".local/share/applications/chromium.desktop",
    ] {
        fs::remove_file(person.home(added)).unwrap();
    }

    let out = person.crowbar(&["vendor-apps", "remove", "website-notes.example.org"]);
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(
        said.contains("Your browser keeps notes.example.org's data and your sign-in there."),
        "{said}"
    );
    assert_eq!(person.files(), before);
}

#[test]
fn an_added_website_never_takes_the_place_of_an_installed_app_whatever_its_host_is_called() {
    let person = Person::new("web-names");
    let picture = person.picture();
    let system = person.dir.0.join("empty/applications");
    fs::create_dir_all(&system).unwrap();
    for app in ["chromium", "org.example.editor"] {
        let entry = format!("[Desktop Entry]\nType=Application\nName=The {app}\nExec=/bin/true\n");
        fs::write(system.join(format!("{app}.desktop")), entry).unwrap();
        let address = format!("https://{app}/");
        let done = person.json(&[
            "vendor-apps",
            "add-website",
            &address,
            "--name",
            "Mine",
            "--icon",
            &picture,
        ]);
        assert_eq!(done["name"], format!("website-{app}"));
        assert!(!person.home(ICONS).join(format!("{app}.png")).exists());
        let list = person.json(&["apps", "list"]);
        let apps = list["apps"].as_array().unwrap();
        let named = |id: String| apps.iter().find(|listed| listed["id"] == id).unwrap()["name"].clone();
        assert_eq!(named(format!("{app}.desktop")), format!("The {app}"));
        assert_eq!(named(format!("website-{app}.desktop")), "Mine");
    }
}

#[cfg(feature = "test-support")]
#[test]
fn a_website_whose_adding_was_killed_leaves_no_recipe_and_is_added_the_next_time() {
    let person = Person::new("web-killed");
    let picture = person.picture();
    let args = [
        "vendor-apps",
        "add-website",
        "notes.example.org",
        "--name",
        "Notes",
        "--icon",
        &picture,
    ];
    let before = person.files();
    let out = person
        .command(&args)
        .env("CROWBAR_INSTALL_TEST_STOP_AT", "before-record")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(137));
    let recipe = person.home(RECIPES).join("website-notes.example.org.toml");
    assert!(recipe.is_file());
    person.json(&["vendor-apps", "list"]);
    assert_eq!(person.files(), before);

    person
        .command(&args)
        .env("CROWBAR_INSTALL_TEST_STOP_AT", "before-record")
        .output()
        .unwrap();
    assert!(recipe.is_file());
    person.json(&args);
    assert_eq!(person.listed("website-notes.example.org")["installed"], true);
}

#[test]
fn an_address_on_a_private_network_is_never_read_and_can_still_be_an_app() {
    let person = Person::new("web-private");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let out = person.crowbar(&["vendor-apps", "add-website", &format!("https://127.0.0.1:{port}/")]);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{said}");
    assert!(said.contains("private network"), "{said}");
    assert!(listener.accept().is_err());
    let app = person.listed("website-127.0.0.1");
    assert_eq!(app["title"], "127.0.0.1");
    let entry = fs::read_to_string(person.home(ENTRIES).join("website-127.0.0.1.desktop")).unwrap();
    assert!(entry.contains("\nIcon=applications-internet\n"), "{entry}");
}

#[test]
fn two_apps_of_one_host_are_told_apart_by_their_pages_and_one_page_is_added_once() {
    let person = Person::new("web-twice");
    let picture = person.picture();
    let add = |address: &str, name: &str| -> Vec<String> {
        let words = [
            "vendor-apps",
            "add-website",
            address,
            "--name",
            name,
            "--icon",
            &picture,
        ];
        words.map(String::from).to_vec()
    };
    let words = |args: &[String]| args.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
    let run = |args: Vec<String>| {
        let args = words(&args);
        person.json(&args.split('\n').collect::<Vec<_>>())
    };
    let refused = |args: Vec<String>| {
        let args = words(&args);
        person.refused(&args.split('\n').collect::<Vec<_>>())
    };
    assert_eq!(
        run(add("docs.example.org/sheets", "Sheets"))["name"],
        "website-docs.example.org"
    );
    assert_eq!(
        run(add("docs.example.org/slides", "Slides"))["name"],
        "website-docs.example.org-2"
    );
    let before = person.files();
    let twice = refused(add("https://docs.example.org/sheets?hl=en#top", "Other"));
    assert!(
        twice.contains("Sheets (website-docs.example.org) is this website already"),
        "{twice}"
    );
    let shipped = refused(add("discord.com/app", "Chat"));
    assert!(
        shipped.contains("Discord is this website already. Install it with `crowbar vendor-apps install discord`."),
        "{shipped}"
    );
    for (address, name, why) in [
        ("http://docs.example.org", "Docs", "https://"),
        ("notes.example.org", "No\u{202e}tes", "`app.name`"),
        ("notes.example.org", "", "`app.name`"),
    ] {
        let error = refused(add(address, name));
        assert!(error.contains(why), "{error}");
    }
    let error = person.refused(&[
        "vendor-apps",
        "add-website",
        "notes.example.org",
        "--name",
        "Notes",
        "--icon",
        "/dev/null",
    ]);
    assert!(error.contains("can't be the icon"), "{error}");
    assert_eq!(person.files(), before);
    person.json(&["vendor-apps", "remove", "website-docs.example.org"]);
    assert_eq!(person.listed("website-docs.example.org-2")["installed"], true);
}

#[test]
fn a_website_that_could_not_be_put_in_place_leaves_no_recipe_and_nothing_of_another_app_s() {
    let person = Person::new("web-failed");
    let picture = person.picture();
    let add = |address: &str| {
        let args = [
            "vendor-apps",
            "add-website",
            address,
            "--name",
            "Notes",
            "--icon",
            &picture,
        ];
        person.crowbar(&args)
    };
    fs::create_dir_all(person.home(".local/share")).unwrap();
    fs::create_dir_all(person.dir.0.join("elsewhere")).unwrap();
    symlink(person.dir.0.join("elsewhere"), person.home(".local/share/icons")).unwrap();
    let before = person.files();
    let out = add("notes.example.org");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("symbolic link"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(person.files(), before);
    fs::remove_file(person.home(".local/share/icons")).unwrap();

    fs::create_dir_all(person.home(ENTRIES)).unwrap();
    fs::write(person.home(ENTRIES).join("website-notes.example.org.desktop"), "mine").unwrap();
    let out = add("notes.example.org");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(person.listed("website-notes.example.org-2")["installed"], true);
    let mine = fs::read_to_string(person.home(ENTRIES).join("website-notes.example.org.desktop")).unwrap();
    assert_eq!(mine, "mine");
}

#[test]
fn a_web_app_with_no_browser_for_it_or_an_address_that_is_none_says_so_and_starts_nothing() {
    let person = Person::new("web-no-browser");
    person.browser("firefox");
    let error = person.refused(&["web-app", "https://example.org/"]);
    assert!(error.contains("Install Chromium from Software."), "{error}");
    person.browser("chromium");
    for args in [
        &["web-app", "--user-data-dir=/tmp/x"][..],
        &["web-app", "example.org"],
        &["web-app", "file:///etc/passwd"],
        &["web-app"],
        &["web-app", "https://example.org/", "--incognito"],
    ] {
        person.refused(args);
    }
    assert!(!person.home("opened").exists());
}

#[test]
fn a_thread_opens_a_web_app_only_in_a_browser_that_gives_it_a_profile_of_its_own() {
    let person = Person::new("web-thread");
    let opened_by = |thread: Option<&str>| {
        let mut command = person.command(&["web-app", "https://example.org/"]);
        command.envs(thread.map(|thread| ("CROWBAR_THREAD_ID", thread)));
        let out = command.output().unwrap();
        let opened = fs::read_to_string(person.home("opened")).ok();
        if opened.is_some() {
            fs::remove_file(person.home("opened")).unwrap();
        }
        assert_eq!(out.status.success(), opened.is_some());
        opened.and_then(|opened| opened.lines().next().map(str::to_string))
    };
    person.browser("vivaldi-stable");
    person.default_browser("vivaldi-stable");
    assert_eq!(opened_by(None).as_deref(), Some("vivaldi-stable"));
    assert_eq!(opened_by(Some("")).as_deref(), Some("vivaldi-stable"));
    assert_eq!(opened_by(Some("t-1")), None);
    person.browser("microsoft-edge");
    assert_eq!(opened_by(None).as_deref(), Some("vivaldi-stable"));
    assert_eq!(opened_by(Some("t-1")).as_deref(), Some("microsoft-edge"));
}

#[test]
fn a_web_app_opens_for_the_thread_whose_control_group_it_is_in_and_never_for_a_caller_that_cannot_be_told() {
    let person = Person::new("web-group");
    person.browser("chromium");
    let script = "#!/bin/sh\nprintf '%s' \"${CROWBAR_THREAD_ID-the person}\" > \"$HOME/opened\"\n";
    fs::write(person.home(".local/bin/chromium"), script).unwrap();
    let group = person.dir.0.join("cgroup");
    let thread = "0::/crowbar-lever/threads/t-1\n";
    for (lines, named, opened_for) in [
        ("0::/person\n", None, Ok("the person")),
        ("0::/person\n", Some("t-1"), Ok("t-1")),
        (thread, None, Ok("t-1")),
        (thread, Some("t-2"), Ok("t-1")),
        ("0::/crowbar-lever/lever\n", Some("t-2"), Ok("t-2")),
        ("0::/crowbar-lever/lever\n", None, Err("which thread")),
        ("0::/crowbar-lever/made-by-a-thread\n", Some("t-2"), Err("which thread")),
        ("0::/person\n", Some("not a name"), Err("which thread")),
        ("0::/crowbar-bus\n", None, Err("session bus started")),
    ] {
        fs::write(&group, lines).unwrap();
        let mut command = person.command(&["web-app", "https://example.org/"]);
        command.envs(named.map(|thread| ("CROWBAR_THREAD_ID", thread)));
        let out = command.output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        let opened = fs::read_to_string(person.home("opened")).ok();
        if opened.is_some() {
            fs::remove_file(person.home("opened")).unwrap();
        }
        assert_eq!(opened.as_deref(), opened_for.ok(), "{lines} {named:?}: {said}");
        assert!(opened_for.err().is_none_or(|why| said.contains(why)), "{said}");
    }
}

#[test]
fn a_file_that_was_there_before_a_website_was_added_is_there_after_it_is_removed() {
    let person = Person::new("web-in-the-way");
    let picture = person.picture();
    let args = [
        "vendor-apps",
        "add-website",
        "notes.example.org",
        "--name",
        "Notes",
        "--icon",
        &picture,
    ];
    for there in [
        format!("{RECIPES}/website-notes.example.org.svg"),
        format!("{ICONS}/website-notes.example.org-2.png"),
    ] {
        let path = person.home(&there);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "mine").unwrap();
    }
    let before = person.files();
    let name = person.json(&args)["name"].as_str().unwrap().to_string();
    assert_eq!(name, "website-notes.example.org-3");
    person.json(&["vendor-apps", "remove", &name]);
    assert_eq!(person.files(), before);
}

#[test]
fn a_recipe_s_address_is_one_a_browser_opens_as_it_is_written() {
    let person = Person::new("web-recipe");
    let save = |address: &str| {
        let recipe = json!({"description": "Notes", "app": {"name": "Notes"}, "web": {"address": address}});
        let input = json!({"name": "notes", "recipe": recipe}).to_string();
        let out = person.crowbar(&["vendor-apps", "save", "--input", &input]);
        (out.status.success(), String::from_utf8(out.stderr).unwrap())
    };
    for (address, why) in [
        ("https://[foo]/", "invalid IPv6 address"),
        ("https://example.org:99999/", "invalid port"),
        ("https://[::]/", "no host"),
        ("https://Example.org", "a browser writes it https://example.org/"),
    ] {
        let (is_saved, said) = save(address);
        assert!(!is_saved && said.contains(why), "{address}: {said}");
    }
    for address in ["https://[2001:db8::1]:8443/a", "https://example.org/"] {
        let (is_saved, said) = save(address);
        assert!(is_saved, "{address}: {said}");
    }
}

#[test]
fn a_website_s_host_is_always_told_by_its_end_and_never_by_what_comes_before_that() {
    let person = Person::new("web-long-host");
    let picture = person.picture();
    let host = format!("accounts.google.com.{}evil.example", "a.".repeat(40));
    let add = [
        "vendor-apps",
        "add-website",
        &host,
        "--name",
        "Google",
        "--icon",
        &picture,
    ];
    let done = person.json(&add);
    let name = done["name"].as_str().unwrap();
    assert!(name.ends_with(".evil.example"), "{name}");
    let said = person.listed(name)["description"].as_str().unwrap().to_string();
    assert!(
        said.starts_with("Website at \u{2026}") && said.ends_with(".evil.example"),
        "{said}"
    );
    assert!(said.chars().count() <= 80);
    assert!(
        person
            .refused(&["vendor-apps", "add-website", "https://[::]/"])
            .contains("isn't a website's address")
    );
}

#[test]
fn an_icon_whose_drawing_breaks_is_refused_and_never_ends_the_command() {
    let person = Person::new("web-broken-icon");
    let picture = person.home("broken.svg");
    let svg =
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1e-30 1e-30"><path stroke="red" d="M0 0L9 9"/></svg>"#;
    fs::write(&picture, svg).unwrap();
    let args = [
        "vendor-apps",
        "add-website",
        "notes.example.org",
        "--name",
        "Notes",
        "--icon",
    ];
    let out = person.crowbar(&[&args[..], &[picture.to_str().unwrap()]].concat());
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success() && said.contains("can't be the icon"), "{said}");
}

const SITE: &str =
    "description = \"Drawings\"\n[app]\nname = \"Figma\"\n[web]\naddress = \"https://draw.example.org/\"\n";
const DOWNLOAD: &str = r#"description = "Drawings"
format = "appimage"
updates_itself = false

[origin]
github = "example/figma"

[assets]
x86_64 = "figma.AppImage"
aarch64 = "figma.AppImage"

[checksum]
source = "github-digest"

[remove]
keeps = [".config/figma"]
"#;

impl Person {
    fn with_own_recipe(&self, recipe: &str) -> PathBuf {
        fs::create_dir_all(self.home(".config/figma")).unwrap();
        fs::write(self.home(".config/figma/data"), "drawn").unwrap();
        fs::create_dir_all(self.home(RECIPES)).unwrap();
        let path = self.home(RECIPES).join("figma.toml");
        fs::write(&path, recipe).unwrap();
        path
    }
}

#[test]
fn a_download_whose_recipe_is_now_for_a_website_is_shown_and_removed_as_the_download_it_is() {
    let person = Person::new("web-was-download");
    let recipe = person.with_own_recipe(SITE);
    let app = person.home(".local/share/crowbaros/apps/figma");
    fs::create_dir_all(&app).unwrap();
    let record = json!({
        "recipe": "/gone/figma.toml",
        "origin": "github:example/figma",
        "removal": { "keeps": [".config/figma"] },
    });
    fs::write(app.join(".crowbar-install.json"), record.to_string()).unwrap();

    let shown = person.json(&["vendor-apps", "show", "figma"]);
    for told in [&person.listed("figma"), &shown] {
        assert_eq!(told["kind"], "download", "{told}");
        assert_eq!(told["source"], "refused");
        assert_eq!(told["origin"], "github:example/figma");
        assert_eq!(told["address"], Value::Null);
        assert_eq!(told["recipe_path"], recipe.to_str().unwrap());
    }
    let why = shown["recipe_error"].as_str().unwrap();
    assert!(why.contains("is for a website"), "{why}");
    assert_eq!(shown["keeps"], json!([{ "path": ".config/figma", "bytes": 5 }]));
    assert_eq!(shown["trash_error"], Value::Null);

    let looked = person.json(&["vendor-apps", "check", "figma"]);
    assert_eq!(looked["results"][0]["status"], "held", "{looked}");
    assert_eq!(
        looked["results"][0]["message"],
        format!("Its recipe can't be used. It still works, and CrowbarOS doesn't update it.\n{why}")
    );

    let gone = person.json(&["vendor-apps", "remove", "figma", "--trash"]);
    assert_eq!(gone["trashed"].as_array().unwrap().len(), 1, "{gone}");
    assert_eq!(gone["removed_recipe"], Value::Null);
    assert!(!person.home(".config/figma").exists());
    assert!(recipe.is_file());
    let told = person.listed("figma");
    assert_eq!([&told["kind"], &told["installed"]], [&json!("web"), &json!(false)]);
}

#[test]
fn a_website_whose_recipe_is_now_for_a_download_is_shown_and_removed_as_the_website_it_is() {
    let person = Person::with_figma_on_this_machine("web-now-download");
    person.json(&["vendor-apps", "install", "figma"]);
    let recipe = person.with_own_recipe(DOWNLOAD);
    let shown = person.json(&["vendor-apps", "show", "figma"]);
    for told in [&person.listed("figma"), &shown] {
        assert_eq!(told["kind"], "web", "{told}");
        assert_eq!(told["source"], "refused");
        assert_eq!(told["address"], FIGMA);
    }
    let why = shown["recipe_error"].as_str().unwrap();
    assert!(why.contains("is for a download"), "{why}");
    assert_eq!(shown["keeps"], json!([]));

    let gone = person.json(&["vendor-apps", "remove", "figma", "--trash"]);
    assert_eq!([&gone["trashed"], &gone["kept"]], [&json!([]), &json!([])], "{gone}");
    assert_eq!(gone["removed_recipe"], Value::Null);
    assert!(person.home(".config/figma/data").is_file() && recipe.is_file());
}

#[test]
fn an_installed_website_is_shown_at_the_address_it_opens_whatever_its_recipe_says_now() {
    let person = Person::with_figma_on_this_machine("web-moved");
    person.json(&["vendor-apps", "install", "figma"]);
    let recipe = person.with_own_recipe(SITE);
    let shown = person.json(&["vendor-apps", "show", "figma"]);
    for told in [&person.listed("figma"), &shown] {
        assert_eq!(told["address"], FIGMA, "{told}");
        assert_eq!(told["origin"], "127.0.0.1");
        assert_eq!(told["source"], "person");
    }
    assert_eq!(shown["toml"], SITE);
    let gone = person.json(&["vendor-apps", "remove", "figma"]);
    assert_eq!(gone["removed_recipe"], recipe.to_str().unwrap());
}

fn drawn(person: &Person, file: &Path) -> (Option<i32>, Value) {
    let mut child = person
        .command(&["vendor-apps", "draw-icon"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let path = file.as_os_str().as_bytes();
    child.stdin.take().unwrap().write_all(path).unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        serde_json::from_slice(&out.stdout).unwrap_or_default(),
    )
}

#[test]
fn a_file_is_drawn_for_a_form_in_a_process_that_ends_before_it_takes_all_of_the_memory() {
    let person = Person::new("draws");
    let draw = |name: &str, text: &str| {
        let file = person.dir.0.join(name);
        fs::write(&file, text).unwrap();
        drawn(&person, &file)
    };
    let (code, plain) = draw("mine.svg", &svg(r#"<rect width="8" height="8"/>"#));
    let png: Vec<u8> = serde_json::from_value(plain["drawn"].clone()).unwrap();
    assert!(code == Some(0) && png.starts_with(b"\x89PNG"));
    let (_, refused) = draw("notes.txt", "Buy milk");
    let why = refused["refused"].as_str().unwrap();
    assert!(why.starts_with("“notes.txt” can't be the icon"), "{why}");
    let shape = |fill: &str| format!(r##"<path fill="#fff" d="M0 0h8v8H0z"{fill}/>"##);
    let within = |mask: usize| shape(&format!(r#" mask="url(#m{mask})""#));
    let doubled: String = (1..28)
        .map(|at| format!(r#"<mask id="m{at}">{0}{0}</mask>"#, within(at - 1)))
        .collect();
    let bomb = format!(r#"<mask id="m0">{}</mask>{doubled}{}"#, shape(""), within(27));
    assert_eq!(draw("bomb.svg", &svg(&bomb)), (None, Value::Null));
}

fn svg(shapes: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">{shapes}</svg>"#)
}
