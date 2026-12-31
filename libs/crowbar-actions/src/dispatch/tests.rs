use super::*;
use crate::describe::describe;
use crate::error::ErrorKind;
use crate::job::{OnProgress, Progress};
use crate::vendor_apps::{ShownWebsite, VendorAppDiscardResult, VendorAppsNextArgs};
use crate::windows::WindowList;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn run_json_in(
    thing: &str,
    act: &str,
    args: Value,
    ctx: &DispatchContext<'_>,
) -> Result<(ActionId, Value), ActionError> {
    run_json_streaming_in(thing, act, args, ctx, |_, _| {})
}

pub(crate) struct NoVendorApps;

impl NoVendorApps {
    fn none<T>() -> Result<T, ActionError> {
        Err(ActionError::unavailable("These tests have no vendor-app engine."))
    }
}

impl VendorAppsPort for NoVendorApps {
    fn plan_updates(
        &self,
        _on: OnProgress<'_>,
    ) -> Result<Box<dyn crate::vendor_apps::PlannedUpdates + '_>, ActionError> {
        Err(ActionError::unavailable("no vendor apps here"))
    }

    fn list(&self) -> Result<crate::vendor_apps::VendorAppList, ActionError> {
        Self::none()
    }

    fn show(&self, _: &VendorAppsShowArgs) -> Result<crate::vendor_apps::VendorAppDetails, ActionError> {
        Self::none()
    }

    fn label(&self, name: &str) -> String {
        name.into()
    }

    fn kind(&self, _: &str) -> Option<crate::vendor_apps::recipe::AppKind> {
        None
    }

    fn is_installed(&self, _: &str) -> bool {
        false
    }

    fn packages_added(&self, _: &str) -> Vec<String> {
        Vec::new()
    }

    fn settle_packages(&self, _: &[String]) -> Result<(), ActionError> {
        Ok(())
    }

    fn discard(&self, _: &str) -> Result<VendorAppDiscardResult, ActionError> {
        Self::none()
    }

    fn save(&self, _args: &VendorAppSaveArgs) -> Result<crate::vendor_apps::VendorAppSaveResult, ActionError> {
        Self::none()
    }

    fn install(
        &self,
        _root_helper_socket: &Path,
        _: &VendorAppsInstallArgs,
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        Self::none()
    }

    fn add_website(
        &self,
        _: &VendorAppsAddWebsiteArgs,
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        Self::none()
    }

    fn add_shown_website(
        &self,
        _: &ShownWebsite<'_>,
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        Self::none()
    }

    fn remove(
        &self,
        _root_helper_socket: &Path,
        _: &VendorAppsRemoveArgs,
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppRemoveResult, ActionError> {
        Self::none()
    }

    fn update(
        &self,
        _root_helper_socket: &Path,
        _names: &[String],
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppUpdateResult, ActionError> {
        Self::none()
    }

    fn next(&self, _: &VendorAppsNextArgs) -> Result<crate::vendor_apps::VendorAppNextResult, ActionError> {
        Self::none()
    }

    fn check(&self, _names: &[String]) -> Result<crate::vendor_apps::VendorAppCheckResult, ActionError> {
        Self::none()
    }
}

#[test]
fn a_window_list_for_a_person_never_writes_a_titles_control_characters() {
    let list = crate::windows::WindowList {
        workspace: 1,
        windows: vec![crate::windows::WindowInfo {
            id: "0x2".into(),
            app_id: "evil\u{1b}]0;x\u{7}".into(),
            title: "two\nlines\u{1b}[2J\u{202e}".into(),
            workspace: 1,
            display: Some("DP-1".into()),
            focused: true,
            minimized: false,
            geometry: None,
        }],
    };
    let out = super::format_window_list(&list);
    assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
    assert_eq!(out.lines().count(), 3, "{out}");
    assert!(out.contains("two\\nlines\\u{1b}[2J\\u{202e}"), "{out}");
    assert!(!out.contains('\u{202e}'), "{out:?}");
}

#[test]
fn a_window_in_an_agents_workspace_is_listed_as_the_agents() {
    let window = |id: &str, workspace| crate::windows::WindowInfo {
        id: id.into(),
        app_id: "foot".into(),
        title: "t".into(),
        workspace,
        display: None,
        focused: false,
        minimized: false,
        geometry: None,
    };
    let list = crate::windows::WindowList {
        workspace: 1,
        windows: vec![window("0x2", 1), window("0x7", 0)],
    };
    let out = super::format_window_list(&list);
    let row = |id: &str| {
        out.lines()
            .find(|l| l.contains(id))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_string()
    };
    assert_eq!(row("0x2"), "1", "{out}");
    assert_eq!(row("0x7"), "agent", "{out}");
}

fn fixture(label: &str) -> (PathBuf, AppearancePaths) {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "cb-actions-dispatch-{label}-{}-{stamp}-{id}",
        std::process::id()
    ));
    let cfg = root.join(".config/crowbaros");
    let sys = root.join("system-themes");
    fs::create_dir_all(&sys).unwrap();
    (root, AppearancePaths::in_dir(cfg, sys))
}

#[test]
fn default_apps_dispatch_returns_the_same_six_choices_after_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("home"), dir.path().join("system"));
    let apps = paths.system_themes_dir().join("applications");
    fs::create_dir_all(&apps).unwrap();
    fs::write(
        apps.join("app.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes %F\nMimeType=text/plain;\n",
    )
    .unwrap();
    let run = |act, args| run_json("default-apps", act, args, &paths);
    let (id, before) = run("get", json!({})).unwrap();
    assert_eq!(id, ActionId::DefaultAppsGet);
    assert_eq!(before["categories"].as_array().unwrap().len(), 6);
    assert_eq!(
        before["categories"][3],
        json!({
            "category": "text-editor", "current": null, "varies_by_type": false,
            "candidates": [{"id": "app.desktop", "name": "Notes"}]
        })
    );
    assert!(format_human(id, &before).contains("app.desktop"));
    for (act, input) in [
        ("get", json!(null)),
        ("get", json!({"id": "app.desktop"})),
        ("set", json!({"category": "browser", "id": "app.desktop"})),
        ("set", json!({"category": "unknown", "id": "app.desktop"})),
        (
            "set",
            json!({"category": "text-editor", "id": "app.desktop", "extra": true}),
        ),
    ] {
        assert_eq!(run(act, input).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    assert!(!paths.config_dir().exists());
    let (id, saved) = run("set", json!({"category": "text-editor", "id": "app.desktop"})).unwrap();
    assert_eq!(id, ActionId::DefaultAppsSet);
    assert_eq!(saved["categories"][3]["current"], "app.desktop");
    assert_eq!(run("get", json!({})).unwrap().1, saved);
    assert!(format_human(id, &saved).contains("Text Editor  Notes"));
}

#[test]
fn every_described_action_dispatches_and_unknown_action_is_invalid_input() {
    let (root, paths) = fixture("all");
    let catalog = describe();
    for desc in &catalog.actions {
        assert!(
            ActionId::from_parts(&desc.thing, &desc.act).is_some(),
            "Described action {} {} is not in ActionId",
            desc.thing,
            desc.act
        );
    }

    let (id, out) = run_json("appearance", "get", json!({}), &paths).unwrap();
    assert_eq!(id, ActionId::AppearanceGet);
    assert_eq!(out["theme_id"], "nullkeel-dark");
    assert!(format_human(id, &out).contains("theme: nullkeel-dark (Dark)"));

    let (id, out) = run_json(
        "appearance",
        "set",
        json!({"theme": "warm-paper", "text_size": 15}),
        &paths,
    )
    .unwrap();
    assert_eq!(id, ActionId::AppearanceSet);
    assert_eq!(out["theme_id"], "warm-paper");
    assert_eq!(out["appearance"], "light");
    assert_eq!(out["text_size"], 15);

    let (id, out) = run_json("input", "get", json!({}), &paths).unwrap();
    assert_eq!(id, ActionId::InputGet);
    assert_eq!(out["layout"], "us");
    assert!(format_human(id, &out).contains("layout: us"));

    let (id, out) = run_json(
        "input",
        "set",
        json!({"layout": "gb", "repeat_rate": 50, "pointer_speed": -3, "natural_scroll": true}),
        &paths,
    )
    .unwrap();
    assert_eq!(id, ActionId::InputSet);
    assert_eq!(out["layout"], "gb");
    assert_eq!(out["repeat_rate"], 50);
    assert_eq!(out["pointer_speed"], -3);
    assert_eq!(out["natural_scroll"], true);
    assert!(format_human(id, &out).contains("pointer-speed: -3"));

    let err = run_json("input", "set", json!({"repeat_rate": 500}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    let (_, after_input) = run_json("input", "get", json!({}), &paths).unwrap();
    assert_eq!(after_input["repeat_rate"], 50);

    let one_input = serde_json::to_value(InputSetArgs {
        pointer_speed: Some(4),
        ..Default::default()
    })
    .unwrap();
    let (_, out) = run_json("input", "set", one_input, &paths).unwrap();
    assert_eq!(out["pointer_speed"], 4);

    let (id, out) = run_json("power", "get", json!({}), &paths).unwrap();
    assert_eq!(id, ActionId::PowerGet);
    assert_eq!(out["lock_after_secs"], 300);
    assert!(format_human(id, &out).contains("lock-after: 5 minutes (300s)"));

    let (id, out) = run_json(
        "power",
        "set",
        json!({"lock_after_secs": 900, "suspend_after_secs": 3600}),
        &paths,
    )
    .unwrap();
    assert_eq!(id, ActionId::PowerSet);
    assert_eq!(out["lock_after_secs"], 900);
    assert_eq!(out["suspend_after_secs"], 3600);
    assert!(format_human(id, &out).contains("suspend-after: 1 hour (3600s)"));

    let one_power = serde_json::to_value(PowerSetArgs {
        lock_after_secs: Some(600),
        suspend_after_secs: None,
    })
    .unwrap();
    let (_, out) = run_json("power", "set", one_power, &paths).unwrap();
    assert_eq!(out["lock_after_secs"], 600);
    assert_eq!(out["suspend_after_secs"], 3600);

    let err = run_json("power", "set", json!({"lock_after_secs": 99999}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    let (_, after_power) = run_json("power", "get", json!({}), &paths).unwrap();
    assert_eq!(after_power["lock_after_secs"], 600);

    let err = run_json("power", "lock", json!({}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
    let err = run_json("power", "lock", json!({"locked": false}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(ActionId::from_parts("power", "unlock"), None);

    let (id, out) = run_json("idle-art", "get", json!({}), &paths).unwrap();
    assert_eq!(id, ActionId::IdleArtGet);
    assert_eq!(out["enabled"], false);
    let (id, out) = run_json("idle-art", "set", json!({"profile": "eco", "fixed": true}), &paths).unwrap();
    assert_eq!(id, ActionId::IdleArtSet);
    assert_eq!(out["enabled"], true);
    assert_eq!(out["profile"], "eco");
    assert_eq!(out["fixed"], true);
    let account = IdleArtPaths::in_home(&root);
    let saved = idle_art::load_saved(&account).unwrap().unwrap();
    assert_eq!(saved.profile, idle_art::Profile::Eco);
    assert!(saved.fixed);
    assert!(run_json("idle-art", "set", json!({}), &paths).is_err());
    let (_, out) = run_json("idle-art", "disable", json!({}), &paths).unwrap();
    assert_eq!(out["enabled"], false);
    let manual = idle_art::load_saved(&account).unwrap().unwrap();
    assert!(!manual.enabled && manual.fixed && manual.wake_on_mouse);
    assert_eq!(manual.profile, idle_art::Profile::Eco);
    assert!(format_human(ActionId::IdleArtGet, &out).contains("enabled: false"));

    let err = run_json("appearance", "set", json!({"theme": "neon"}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    let (_, after) = run_json("appearance", "get", json!({}), &paths).unwrap();
    assert_eq!(after["theme_id"], "warm-paper");

    let err = run_json("appearance", "set", json!({"unknown": 1}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);

    let err = run_json("appearance", "bogus", json!({}), &paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(err.message.contains("crowbar --help"), "{}", err.message);

    let _ = fs::remove_dir_all(&root);
}

struct FakeWindows {
    sent: std::cell::RefCell<Vec<windows::WindowOp>>,
    closed: std::cell::RefCell<Vec<String>>,
}

impl WindowsPort for FakeWindows {
    fn list(&self) -> Result<windows::Answer<WindowList>, ActionError> {
        Ok(windows::Answer::Done(WindowList {
            workspace: 1,
            windows: vec![
                windows::WindowInfo {
                    id: "0x2".into(),
                    app_id: "foot".into(),
                    title: "~/src".into(),
                    workspace: 1,
                    display: Some("HDMI-A-1".into()),
                    focused: true,
                    minimized: false,
                    geometry: None,
                },
                windows::WindowInfo {
                    id: "0x1f".into(),
                    app_id: String::new(),
                    title: "Notes".into(),
                    workspace: 4,
                    display: None,
                    focused: false,
                    minimized: true,
                    geometry: None,
                },
            ],
        }))
    }

    fn perform(&self, op: &windows::WindowOp) -> Result<windows::Answer<()>, ActionError> {
        self.sent.borrow_mut().push(op.clone());
        Ok(windows::Answer::Done(()))
    }

    fn close(&self, window: &str) -> Result<windows::Answer<windows::CloseOutcome>, ActionError> {
        self.closed.borrow_mut().push(window.to_string());
        Ok(windows::Answer::Done(windows::CloseOutcome::StillOpen {
            dialog: Some("0x20".into()),
        }))
    }
}

struct FakeVendorApps {
    calls: std::cell::RefCell<Vec<String>>,
}

impl FakeVendorApps {
    fn called(&self, call: String) {
        self.calls.borrow_mut().push(call);
    }
}

impl VendorAppsPort for FakeVendorApps {
    fn plan_updates(
        &self,
        _on: OnProgress<'_>,
    ) -> Result<Box<dyn crate::vendor_apps::PlannedUpdates + '_>, ActionError> {
        Err(ActionError::unavailable("no vendor apps here"))
    }

    fn list(&self) -> Result<crate::vendor_apps::VendorAppList, ActionError> {
        self.called("list".into());
        Ok(crate::vendor_apps::VendorAppList {
            apps: Vec::new(),
            warnings: Vec::new(),
        })
    }

    fn show(&self, args: &VendorAppsShowArgs) -> Result<crate::vendor_apps::VendorAppDetails, ActionError> {
        let VendorAppsShowArgs { name, release } = args;
        self.called(format!("show {name} {release}"));
        Err(ActionError::invalid_input(format!("there is no recipe for {name}")))
    }

    fn label(&self, name: &str) -> String {
        name.into()
    }

    fn kind(&self, _: &str) -> Option<crate::vendor_apps::recipe::AppKind> {
        None
    }

    fn is_installed(&self, _: &str) -> bool {
        false
    }

    fn packages_added(&self, _: &str) -> Vec<String> {
        Vec::new()
    }

    fn settle_packages(&self, _: &[String]) -> Result<(), ActionError> {
        Ok(())
    }

    fn discard(&self, name: &str) -> Result<VendorAppDiscardResult, ActionError> {
        self.called(format!("discard {name}"));
        Ok(VendorAppDiscardResult {
            name: name.into(),
            path: format!("/recipes/{name}.toml"),
        })
    }

    fn save(&self, args: &VendorAppSaveArgs) -> Result<crate::vendor_apps::VendorAppSaveResult, ActionError> {
        self.called(format!("save {} {:?}", args.name, args.toml));
        Err(ActionError::unavailable("no home"))
    }

    fn install(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsInstallArgs,
        on: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        let VendorAppsInstallArgs { name, revision, .. } = args;
        self.called(format!("install {name} {revision:?} {}", root_helper_socket.display()));
        on(Progress::Step(crate::job::StepName::Download));
        on(Progress::Text(OutputStream::Stdout, "Downloading...\n"));
        on(Progress::Text(OutputStream::Stderr, "a warning\n"));
        Ok(crate::vendor_apps::VendorAppInstallResult {
            name: name.into(),
            origin: "github.com/example/tool".into(),
            release: Some("v1".into()),
            asset: Some("tool.tar.gz".into()),
            sha256: Some("00".into()),
            sha512: Some("11".into()),
            installed_path: Some("/home/person/.local/share/crowbaros/apps/tool".into()),
            version: Some("1".into()),
            links: vec!["tool".into()],
            desktop_entries: Vec::new(),
            root_acts_ran: 0,
            next: None,
        })
    }

    fn add_website(
        &self,
        args: &VendorAppsAddWebsiteArgs,
        on: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        let VendorAppsAddWebsiteArgs { address, name, icon } = args;
        self.called(format!("add-website {address} {name:?} {icon:?}"));
        on(Progress::Text(OutputStream::Stdout, "Adding...\n"));
        Ok(crate::vendor_apps::VendorAppInstallResult {
            name: "example.org".into(),
            origin: "https://example.org/".into(),
            release: None,
            asset: None,
            sha256: None,
            sha512: None,
            installed_path: Some("/home/person/.local/share/crowbaros/apps/example.org".into()),
            version: None,
            links: Vec::new(),
            desktop_entries: Vec::new(),
            root_acts_ran: 0,
            next: None,
        })
    }

    fn add_shown_website(
        &self,
        _: &ShownWebsite<'_>,
        _: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppInstallResult, ActionError> {
        unreachable!("only a job adds a website that was shown")
    }

    fn remove(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsRemoveArgs,
        on: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppRemoveResult, ActionError> {
        let VendorAppsRemoveArgs { name, trash } = args;
        self.called(format!("remove {name} {trash} {}", root_helper_socket.display()));
        on(Progress::Text(OutputStream::Stdout, "Removing...\n"));
        Ok(crate::vendor_apps::VendorAppRemoveResult {
            name: name.into(),
            removed_path: Some("/home/person/.local/share/crowbaros/apps/tool".into()),
            removed_links: vec!["tool".into()],
            removed_creates: Vec::new(),
            removed_desktop_files: 0,
            removed_recipe: None,
            root_acts_ran: 0,
            still_running: Vec::new(),
            kept: Vec::new(),
            kept_error: None,
            holds: None,
            work: Vec::new(),
            removed_packages: Vec::new(),
            turned_off: Vec::new(),
            stays: None,
            trashed: Vec::new(),
        })
    }

    fn update(
        &self,
        root_helper_socket: &Path,
        names: &[String],
        on: OnProgress<'_>,
    ) -> Result<crate::vendor_apps::VendorAppUpdateResult, ActionError> {
        self.called(format!("update {names:?} {}", root_helper_socket.display()));
        on(Progress::Text(OutputStream::Stdout, "Checking...\n"));
        Ok(crate::vendor_apps::VendorAppUpdateResult { results: Vec::new() })
    }

    fn next(&self, args: &VendorAppsNextArgs) -> Result<crate::vendor_apps::VendorAppNextResult, ActionError> {
        let VendorAppsNextArgs { name, begin } = args;
        self.called(format!("next {name} {begin}"));
        Ok(crate::vendor_apps::VendorAppNextResult {
            name: name.into(),
            done: false,
            link: begin.then(|| "https://example.org/a".into()),
        })
    }

    fn check(&self, names: &[String]) -> Result<crate::vendor_apps::VendorAppCheckResult, ActionError> {
        use crate::vendor_apps::{VendorAppCheckItem, VendorAppCheckResult, VendorAppCheckStatus};
        self.called(format!("check {names:?}"));
        Ok(VendorAppCheckResult {
            results: vec![VendorAppCheckItem {
                name: "tool".into(),
                label: "Tool".into(),
                status: VendorAppCheckStatus::Available,
                release: Some("v2".into()),
                version: Some("tool 1".into()),
                message: None,
                running: Vec::new(),
                download: None,
            }],
        })
    }
}

#[test]
fn vendor_app_actions_dispatch_through_the_port_with_the_socket_and_the_output_and_refuse_bad_input_before_it() {
    let port = FakeVendorApps {
        calls: Default::default(),
    };
    let fulcrum = SocketFulcrumBridge::disabled();
    let windows = SocketWindows::disabled();
    let socket = PathBuf::from("/nonexistent/root-helper");
    let ctx = DispatchContext {
        cancelled: &|| false,
        appearance_paths: None,
        input_paths: None,
        spelling_paths: None,
        time_format_paths: None,
        default_apps_paths: None,
        zone_suggestions_paths: None,
        power_paths: None,
        windows_paths: None,
        idle_art_paths: None,
        system_copies: None,
        packs: None,
        fulcrum: &fulcrum,
        windows: &windows,
        theme_packages: None,
        vendor_apps: &port,
        passphrase: &network::NoPassphrasePrompt,
        root_helper_socket: &socket,
    };
    let mut output: Vec<(OutputStream, String)> = Vec::new();
    let mut run = |act: &str, args: Value| {
        run_json_streaming_in("vendor-apps", act, args, &ctx, |stream, text| {
            output.push((stream, text.to_string()));
        })
    };

    let (id, out) = run("list", json!({})).unwrap();
    assert_eq!(id, ActionId::VendorAppsList);
    assert_eq!(out, json!({"apps": []}));

    let err = run("show", json!({"name": "tool"})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(err.message, "there is no recipe for tool");

    let err = run("save", json!({"name": "tool", "toml": "format = \"tarball\"\n"})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);

    let (id, out) = run("install", json!({"name": "tool"})).unwrap();
    assert_eq!(id, ActionId::VendorAppsInstall);
    assert_eq!(out["name"], "tool");
    assert_eq!(out["release"], "v1");
    assert_eq!(out["links"], json!(["tool"]));

    let revision = "ab".repeat(32);
    run("install", json!({"name": "tool", "revision": revision})).unwrap();
    run("remove", json!({"name": "tool", "trash": true})).unwrap();
    run("show", json!({"name": "tool", "release": true})).unwrap_err();
    let (id, out) = run("discard", json!({"name": "tool"})).unwrap();
    assert_eq!(id, ActionId::VendorAppsDiscard);
    assert_eq!(out, json!({"name": "tool", "path": "/recipes/tool.toml"}));

    let args = json!({"address": "example.org", "name": "Example", "icon": "/a.png"});
    for (args, link) in [
        (json!({"name": "tool"}), Value::Null),
        (json!({"name": "tool", "begin": true}), json!("https://example.org/a")),
    ] {
        let (id, out) = run("next", args).unwrap();
        assert_eq!(id, ActionId::VendorAppsNext);
        assert_eq!(out, json!({"name": "tool", "done": false, "link": link}));
    }
    let (id, out) = run("add-website", args).unwrap();
    assert_eq!(id, ActionId::VendorAppsAddWebsite);
    assert_eq!(format_human(id, &out), "Installed example.org.");

    let (id, out) = run("remove", json!({"name": "tool"})).unwrap();
    assert_eq!(id, ActionId::VendorAppsRemove);
    assert_eq!(out["removed_links"], json!(["tool"]));

    let (id, out) = run("update", json!({"names": ["tool", "other"]})).unwrap();
    assert_eq!(id, ActionId::VendorAppsUpdate);
    assert_eq!(out, json!({"results": []}));
    let (_, out) = run("update", json!({})).unwrap();
    assert_eq!(out, json!({"results": []}));

    let (id, out) = run("check", json!({"names": ["tool"]})).unwrap();
    assert_eq!(id, ActionId::VendorAppsCheck);
    assert_eq!(
        out,
        json!({"results": [{"name": "tool", "label": "Tool", "status": "available", "release": "v2", "version": "tool 1"}]})
    );

    for (act, args) in [
        ("list", json!({"extra": 1})),
        ("show", json!({})),
        ("save", json!({"toml": "x"})),
        ("install", json!({})),
        ("install", json!({"name": "tool", "extra": true})),
        ("remove", json!({"name": 7})),
        ("discard", json!({})),
        ("update", json!({"names": "tool"})),
        ("check", json!({"names": "tool"})),
        ("check", json!({"extra": true})),
        ("add-website", json!({"name": "Example"})),
        ("next", json!({"begin": true})),
    ] {
        let err = run(act, args.clone()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "vendor-apps {act} {args}");
    }

    assert_eq!(
        *port.calls.borrow(),
        [
            "list",
            "show tool false",
            "save tool Some(\"format = \\\"tarball\\\"\\n\")",
            "install tool None /nonexistent/root-helper",
            &format!("install tool Some({revision:?}) /nonexistent/root-helper"),
            "remove tool true /nonexistent/root-helper",
            "show tool true",
            "discard tool",
            "next tool false",
            "next tool true",
            "add-website example.org Some(\"Example\") Some(\"/a.png\")",
            "remove tool false /nonexistent/root-helper",
            "update [\"tool\", \"other\"] /nonexistent/root-helper",
            "update [] /nonexistent/root-helper",
            "check [\"tool\"]",
        ]
    );
    assert_eq!(
        output,
        [
            (OutputStream::Stdout, "Downloading...\n".to_string()),
            (OutputStream::Stderr, "a warning\n".to_string()),
            (OutputStream::Stdout, "Downloading...\n".to_string()),
            (OutputStream::Stderr, "a warning\n".to_string()),
            (OutputStream::Stdout, "Removing...\n".to_string()),
            (OutputStream::Stdout, "Adding...\n".to_string()),
            (OutputStream::Stdout, "Removing...\n".to_string()),
            (OutputStream::Stdout, "Checking...\n".to_string()),
            (OutputStream::Stdout, "Checking...\n".to_string()),
        ]
    );
}

#[test]
fn actions_on_windows_dispatch_through_the_port_and_refuse_bad_input_before_sending() {
    let port = FakeWindows {
        sent: Default::default(),
        closed: Default::default(),
    };
    let fulcrum = SocketFulcrumBridge::disabled();
    let socket = PathBuf::from("/nonexistent/root-helper");
    let ctx = DispatchContext {
        cancelled: &|| false,
        appearance_paths: None,
        input_paths: None,
        spelling_paths: None,
        time_format_paths: None,
        default_apps_paths: None,
        zone_suggestions_paths: None,
        power_paths: None,
        windows_paths: None,
        idle_art_paths: None,
        system_copies: None,
        packs: None,
        fulcrum: &fulcrum,
        windows: &port,
        theme_packages: None,
        vendor_apps: &NoVendorApps,
        passphrase: &network::NoPassphrasePrompt,
        root_helper_socket: &socket,
    };

    let (id, out) = run_json_in("windows", "list", json!({}), &ctx).unwrap();
    assert_eq!(id, ActionId::WindowsList);
    assert_eq!(
        out,
        json!({
            "workspace": 1,
            "windows": [
                {"id": "0x2", "app_id": "foot", "title": "~/src", "workspace": 1, "display": "HDMI-A-1", "focused": true, "minimized": false},
                {"id": "0x1f", "app_id": "", "title": "Notes", "workspace": 4, "display": null, "focused": false, "minimized": true}
            ]
        })
    );
    let human = format_human(id, &out);
    assert_eq!(
        human,
        "Workspace 1 shows.\n  ID    WORKSPACE  DISPLAY   STATE      APP   TITLE\n* 0x2   1          HDMI-A-1  -          foot  ~/src\n  0x1f  4          -         minimized  -     Notes"
    );

    let (id, out) = run_json_in("workspaces", "show", json!({"workspace": 2}), &ctx).unwrap();
    assert_eq!(out, json!({"workspace": 2, "shown": true}));
    assert_eq!(format_human(id, &out), "Workspace 2 shows.");
    let (id, out) = run_json_in("windows", "move", json!({"window": "0x2", "workspace": 3}), &ctx).unwrap();
    assert_eq!(out, json!({"window": "0x2", "workspace": 3, "moved": true}));
    assert_eq!(format_human(id, &out), "Moved 0x2 to workspace 3.");
    let (id, out) = run_json_in("windows", "focus", json!({"window": "0x2"}), &ctx).unwrap();
    assert_eq!(out, json!({"window": "0x2", "focused": true}));
    assert_eq!(format_human(id, &out), "0x2 has the keyboard.");
    let (id, out) = run_json_in("windows", "minimize", json!({"window": "0x2"}), &ctx).unwrap();
    assert_eq!(out, json!({"window": "0x2", "minimized": true}));
    assert_eq!(format_human(id, &out), "0x2 minimized.");
    let (id, out) = run_json_in("windows", "unminimize", json!({"window": "0x1f"}), &ctx).unwrap();
    assert_eq!(out, json!({"window": "0x1f", "unminimized": true}));
    assert_eq!(format_human(id, &out), "0x1f unminimized.");
    let (id, out) = run_json_in("windows", "close", json!({"window": "0x1f"}), &ctx).unwrap();
    assert_eq!(out, json!({"window": "0x1f", "closed": false, "dialog": "0x20"}));
    assert_eq!(
        format_human(id, &out),
        "0x1f is still open: its app opened 0x20, which may ask something, such as whether to save."
    );
    assert_eq!(
        format_human(id, &json!({"window": "0x1f", "closed": false})),
        "0x1f is still open: its app may be asking something in the window, such as whether to save."
    );
    assert_eq!(
        format_human(id, &json!({"window": "0x1f", "closed": true})),
        "0x1f closed."
    );
    assert_eq!(port.sent.borrow().len(), 5);
    assert_eq!(*port.closed.borrow(), vec!["0x1f".to_string()]);

    for (thing, act, args) in [
        ("windows", "list", json!({"all": true})),
        ("workspaces", "show", json!({})),
        ("workspaces", "show", json!({"workspace": 0})),
        ("workspaces", "show", json!({"workspace": 10})),
        ("workspaces", "show", json!({"workspace": -1})),
        ("workspaces", "show", json!({"workspace": "2"})),
        ("workspaces", "show", json!({"workspace": 2, "extra": 1})),
        ("windows", "move", json!({"window": "0x2"})),
        ("windows", "move", json!({"window": "0x2", "workspace": 12})),
        ("windows", "move", json!({"window": "2", "workspace": 2})),
        ("windows", "focus", json!({"window": "0xABC"})),
        ("windows", "focus", json!({"window": "0x2", "workspace": 1})),
        ("windows", "focus", json!({"window":"0x2","expected":null})),
        (
            "windows",
            "focus",
            json!({"window":"0x2","expected":{"thread":"","workspace":1}}),
        ),
        (
            "windows",
            "focus",
            json!({"window":"0x2","expected":{"thread":"two","workspace":0}}),
        ),
        (
            "windows",
            "focus",
            json!({"window":"0x2","expected":{"thread":"two","workspace":1,"visiting":"two"}}),
        ),
        (
            "windows",
            "move",
            json!({"window":"0x2","workspace":1,"expected":{"thread":"two","workspace":2}}),
        ),
        (
            "workspaces",
            "show",
            json!({"workspace":1,"expected":{"thread":"two","workspace":1,"visiting":"one"}}),
        ),
        ("windows", "minimize", json!({})),
        ("windows", "minimize", json!({"window": "0xABC"})),
        ("windows", "minimize", json!({"window": "0x2", "extra": true})),
        ("windows", "unminimize", json!({})),
        ("windows", "unminimize", json!({"window": "bad"})),
        ("windows", "unminimize", json!({"window": "0x2", "focus": true})),
        ("windows", "close", json!({})),
        ("windows", "close", json!({"window": "0x123456789abcdef01"})),
    ] {
        let err = run_json_in(thing, act, args.clone(), &ctx).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{thing} {act} {args}");
    }
    assert_eq!(port.sent.borrow().len(), 5, "bad input must send nothing");
    assert_eq!(port.closed.borrow().len(), 1, "bad input must close nothing");
}

#[test]
fn post_commit_warnings_appear_in_json_and_human_output() {
    let (root, paths) = fixture("warnings");
    fs::create_dir_all(paths.xdg_config_dir().join("gtk-4.0/colors.css")).unwrap();

    let (id, out) = run_json("appearance", "set", json!({"theme": "nullkeel-light"}), &paths).unwrap();
    assert_eq!(id, ActionId::AppearanceSet);
    assert_eq!(out["theme_id"], "nullkeel-light");
    let warnings = out["warnings"]
        .as_array()
        .expect("warnings array should be present when theme sync fails");
    assert!(!warnings.is_empty());
    let human = format_human(id, &out);
    assert!(human.contains("warning: Appearance saved"), "{human}");

    let version = paths.theme_store().get_theme("nullkeel-light").unwrap().version();
    let args = json!({"id":"nullkeel-light","expected_version":version});
    let (id, out) = run_json("theme", "delete", args, &paths).unwrap();
    assert_eq!(out["desktop_theme"], "nullkeel-paper");
    assert_eq!(out["applications"]["gtk4"], "write-failed");
    assert_eq!(out["warnings"].as_array().unwrap().len(), 1);
    let human = format_human(id, &out);
    assert!(human.contains("warning: Appearance saved"), "{human}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn software_search_and_show_reject_bad_json_inputs_and_format_human_output() {
    let (_root, paths) = fixture("software");
    for (act, args) in [
        ("search", json!({})),
        ("search", json!({"query": "rg", "limit": 0})),
        ("search", json!({"query": "rg", "limit": 501})),
        ("search", json!({"query": "rg", "limit": null})),
        ("search", json!({"query": "rg", "extra": true})),
        ("show", json!({})),
        ("show", json!({"package": "--repository"})),
        ("show", json!({"package": "ripgrep", "extra": 1})),
    ] {
        let err = run_json("software", act, args.clone(), &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "software {act} {args}");
    }

    let empty_human = format_human(
        ActionId::SoftwareSearch,
        &json!({ "query": "no\nsuch", "packages": [], "total": 0, "truncated": false }),
    );
    assert_eq!(empty_human, "No packages matching 'no\\nsuch'.");

    let truncated = format_human(
        ActionId::SoftwareSearch,
        &json!({"query": "tree", "packages": [], "total": 1, "truncated": true, "incomplete": true}),
    );
    assert!(truncated.starts_with("Showing 0 of 1 matches."), "{truncated}");

    let list_human = format_human(
        ActionId::SoftwareSearch,
        &json!({
            "query": "rg",
            "packages": [
                {
                    "name": "ripgrep",
                    "version": "16.0.0_1",
                    "description": "Fast\x1b[2J search",
                    "installed": true,
                    "installed_version": "16.0.0_1"
                },
                {
                    "name": "a-lib",
                    "version": "2_1",
                    "description": "Old installed",
                    "installed": true,
                    "installed_version": "1_1"
                },
                {
                    "name": "tree",
                    "version": "2.3.2_1",
                    "description": "Directory tree",
                    "installed": false,
                    "installed_version": null
                }
            ],
            "total": 10,
            "truncated": true
        }),
    );
    assert!(list_human.contains("ripgrep-16.0.0_1"), "{list_human}");
    assert!(list_human.contains("installed 1_1"), "{list_human}");
    assert!(list_human.contains("available"), "{list_human}");
    assert!(list_human.contains("Fast\\u{1b}[2J search"), "{list_human}");
    assert!(list_human.contains("Showing 3 of 10 matches."), "{list_human}");

    let show_human = format_human(
        ActionId::SoftwareShow,
        &json!({
            "name": "ripgrep",
            "version": "16.0.0_1",
            "description": "Fast search",
            "installed": true,
            "installed_version": "16.0.0_1",
            "installed_size": "5388KB",
            "download_size": "1692KB",
            "license": "MIT",
            "homepage": null,
            "repository": null,
            "architecture": "x86_64"
        }),
    );
    assert!(show_human.contains("name: ripgrep\n"), "{show_human}");
    assert!(show_human.contains("installed: yes (16.0.0_1)\n"), "{show_human}");
    assert!(show_human.contains("installed-size: 5388KB\n"), "{show_human}");
    assert!(!show_human.contains("homepage:"), "{show_human}");
}

#[test]
fn names_in_a_theme_or_warning_cannot_redraw_the_terminal() {
    let (root, paths) = fixture("terminal");
    let (id, mut theme) = run_json("theme", "show", json!({"id":"nord"}), &paths).unwrap();
    theme["name"] = json!("two\nlines\u{1b}[2J");
    theme["author"] = json!("Tide\u{1b}[2J");
    theme["backgrounds"] = json!(["sea\u{1b}[2J.png"]);
    let human = format_human(id, &theme);
    for text in ["two\\nlines\\u{1b}[2J", "Tide\\u{1b}[2J", "0  sea\\u{1b}[2J.png"] {
        assert!(human.contains(text), "{human:?}");
    }
    run_json("appearance", "set", json!({"theme":"nullkeel-light"}), &paths).unwrap();
    let (id, mut undone) = run_json("appearance", "undo", json!({}), &paths).unwrap();
    undone["warnings"] = json!(["sync\nfailed"]);
    let human = format_human(id, &undone);
    assert!(
        human.contains("revision: 2") && human.contains("sync\\nfailed"),
        "{human}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_paired_device_that_did_not_connect_reads_as_not_connected_and_its_name_cannot_redraw_the_terminal() {
    let output = serde_json::json!({
        "adapter": {"name":"Desk","address":"02:00:00:00:00:02","powered":true,"scanning":true},
        "devices": [{
            "address":"02:00:00:00:00:10", "name":"Mouse\u{1b}[2J", "icon":null, "paired":true, "trusted":true,
            "connected":false, "signal_dbm":-50, "battery_percent":90
        }]
    });
    let paired = format_human(ActionId::BluetoothPair, &output);
    assert_eq!(
        paired,
        "Bluetooth on · Desk 02:00:00:00:00:02\nA program is scanning for devices.\nDevices:\n  \
         02:00:00:00:00:10  Mouse\\u{1b}[2J · paired · not connected · -50 dBm · 90% battery"
    );
    let scanned = format_human(ActionId::BluetoothScan, &output);
    assert!(scanned.contains("Another program is still scanning."));
    let none = serde_json::json!({"adapter":null,"devices":[]});
    assert_eq!(
        format_human(ActionId::BluetoothGet, &none),
        "No Bluetooth adapter was found."
    );
}

#[test]
fn a_system_copy_that_is_not_whole_is_shown_with_the_way_to_its_cause() {
    let shown = |list| format_human(ActionId::SystemCopyList, &list);
    let list = shown(json!({"copies": [], "unfinished": ["c-00000000"]}));
    assert!(list.contains("crowbar system-copy discard c-00000000"), "{list}");
    let whole = json!({"id": "c-11111111", "in_use": false});
    let list = shown(json!({"copies": [whole], "unfinished": []}));
    assert!(!list.contains("not whole"), "{list}");
    assert!(!list.contains("delegated"), "{list}");
    let delegated = json!({"id":"c-22222222", "in_use":true, "delegated":true, "thread":"child"});
    let list = shown(json!({"copies":[delegated]}));
    assert!(list.contains("thread child  delegated experiment  in use"), "{list}");
}
