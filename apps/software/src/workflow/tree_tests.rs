// SPDX-License-Identifier: MIT
use super::*;
use crowbar_actions::vendor_apps::recipe::{AppKind, RootCommand};
use crowbar_ui::{assert_window_omits, assert_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext};

pub(crate) fn window(cx: &mut TestAppContext) -> (Entity<Packages>, &mut VisualTestContext) {
    cx.update(init);
    let mut app = None;
    let (_, win) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Packages::empty(w, cx));
        app = Some(view.clone());
        Root::new(view, w, cx)
    });
    win.simulate_resize(size(px(940.), px(660.)));
    win.run_until_parked();
    (app.unwrap(), win)
}

fn show(view: &Entity<Packages>, win: &mut VisualTestContext, page: Page, set: impl FnOnce(&mut Workflow)) {
    win.update(|w, cx| {
        view.update(cx, |app, cx| {
            app.workflow.start(page);
            app.workflow.pending = false;
            set(&mut app.workflow);
            app.focus_search(w, cx);
            app.refilter_vendor_apps(cx);
        });
    });
    win.run_until_parked();
}

#[gpui::test]
fn a_disabled_action_preserves_the_search_shortcut(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    for (page, action, search) in [
        (Page::Installed, "Refresh", "Filter installed packages"),
        (Page::Repository, "Search", "Search repositories"),
    ] {
        win.update(|_, cx| {
            view.update(cx, |app, cx| {
                app.inventory = Inventory::Ready(vec![]);
                app.refilter(cx);
            });
        });
        show(&view, win, page, |_| {});
        win.update(|w, cx| {
            view.update(cx, |app, cx| {
                let button = if matches!(app.workflow.page, Page::Installed) {
                    app.controls.handle(Control::Refresh, cx)
                } else {
                    app.workflow.buttons.handle("search".into(), cx)
                };
                button.focus(w, cx);
            });
        });
        assert!(assert_window_tree(win).assert_visible(Role::Button, action).focused);
        win.update(|_, cx| {
            view.update(cx, |app, cx| {
                app.inventory = Inventory::Loading;
                app.workflow.pending = true;
                cx.notify();
            });
        });
        win.run_until_parked();
        assert!(assert_window_tree(win).assert_visible(Role::Button, action).disabled);
        win.simulate_keystrokes("ctrl-l");
        assert!(
            assert_window_tree(win).assert_visible(Role::TextInput, search).focused,
            "{action}"
        );
    }
}

#[gpui::test]
fn installed_packages_keep_action_targets_and_selection_through_filtering(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    let loading = assert_window_tree(win);
    assert_eq!(loading.window_title.as_deref(), Some("Packages"));
    loading.assert_visible(Role::Status, "Reading installed packages…");
    assert!(loading.assert_visible(Role::Button, "Refresh").disabled);
    for name in ["Repositories", "Updates", "Vendor apps"] {
        assert!(!loading.assert_visible(Role::Button, name).disabled);
    }
    let packages = crowbar_actions::software::parse_inventory(
        "ii example-1_1 Sample editor\nuu sample-lib-2_1 Tools",
        "example-1_1",
    )
    .unwrap()
    .into_iter()
    .map(Package::from)
    .collect();
    win.update(|_, cx| {
        view.update(cx, |app, cx| {
            app.inventory = Inventory::Ready(packages);
            app.refilter(cx);
        });
    });
    let all = assert_window_tree(win);
    assert!(all.assert_visible(Role::TextInput, "Filter installed packages").focused);
    assert!(!all.assert_visible(Role::Button, "Refresh").disabled);
    all.assert_visible(Role::Status, "Showing 2 of 2 packages");
    all.assert_visible(Role::Group, "example 1_1 · Sample editor · Manual");
    all.assert_visible(Role::Group, "sample-lib 2_1 · Tools · Dependency · Unconfigured");
    for name in ["Remove example…", "Remove sample-lib…"] {
        assert!(!all.assert_visible(Role::Button, name).disabled);
    }
    win.simulate_keystrokes("ctrl-l");
    win.simulate_input("samp");
    let matching = assert_window_tree(win);
    for name in ["Remove example…", "Remove sample-lib…"] {
        assert!(!matching.assert_visible(Role::Button, name).disabled);
    }
    matching.assert_visible(Role::Button, "Manual").click(win);
    let manual = assert_window_tree(win);
    for name in ["All", "Manual", "Dependencies"] {
        assert_eq!(
            manual.assert_visible(Role::Button, name).selected,
            Some(name == "Manual")
        );
    }
    assert!(manual.find(Role::Button, "Remove sample-lib…").is_none());
    win.simulate_keystrokes("ctrl-l ctrl-a");
    win.simulate_input("Tools");
    let empty = assert_window_tree(win);
    assert_eq!(
        empty
            .assert_visible(Role::TextInput, "Filter installed packages")
            .value
            .as_deref(),
        Some("Tools")
    );
    empty.assert_visible(Role::Status, "No matching packages.");
    win.simulate_keystrokes("tab space");
    let filtered = assert_window_tree(win);
    assert_eq!(filtered.assert_visible(Role::Button, "All").selected, Some(true));
    filtered.assert_visible(Role::Button, "Remove sample-lib…");
    win.update(|_, cx| {
        view.update(cx, |app, cx| {
            app.inventory = Inventory::Error("Inventory unavailable.".into());
            app.visible.clear();
            cx.notify();
        });
    });
    let error = assert_window_tree(win);
    error.assert_visible(Role::Alert, "Inventory unavailable.");
    assert!(!error.assert_visible(Role::Button, "Retry").disabled);
}

fn hit() -> SearchHit {
    SearchHit {
        name: "example".into(),
        version: "2_1".into(),
        description: "Sample editor".into(),
        installed: true,
        installed_version: Some("1_1".into()),
        app: None,
        other_apps: Vec::new(),
    }
}

#[gpui::test]
fn repository_search_names_each_version_and_shows_pending_failed_and_ready_details(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    win.update(|_, cx| {
        view.update(cx, |app, _| {
            app.workflow.searched = true;
            app.workflow.results = vec![
                hit(),
                SearchHit {
                    version: "3_1".into(),
                    ..hit()
                },
            ];
        });
    });
    assert_window_tree(win)
        .assert_visible(Role::Button, "Repositories")
        .click(win);
    let tree = assert_window_tree(win);
    assert!(tree.assert_visible(Role::TextInput, "Search repositories").focused);
    tree.assert_visible(Role::Status, "2 packages");
    tree.assert_visible(Role::Group, "example-2_1 · Sample editor · Installed 1_1");
    for version in ["2_1", "3_1"] {
        tree.assert_visible(Role::Button, &format!("Details for example-{version}"));
    }
    show(&view, win, Page::Repository, |flow| {
        flow.results.clear();
        flow.pending = true;
        flow.searched = false;
    });
    let pending = assert_window_tree(win);
    pending.assert_visible(Role::Status, "Searching repositories…");
    assert!(pending.assert_visible(Role::Button, "Search").disabled);
    for page in [
        Page::Repository,
        Page::Details(hit()),
        Page::Preview(Operation::Install("example".into())),
    ] {
        show(&view, win, page, |flow| flow.error = Some("Index unavailable.".into()));
        let failed = assert_window_tree(win);
        failed.assert_visible(Role::Alert, "Index unavailable.");
        assert!(!failed.assert_visible(Role::Button, "Retry").disabled);
    }
    show(&view, win, Page::Details(hit()), |flow| {
        flow.details = Some(SoftwarePackage {
            name: "example".into(),
            version: "2_1".into(),
            description: "Sample editor".into(),
            installed: true,
            installed_version: Some("1_1".into()),
            installed_size: Some("12 KiB".into()),
            license: Some("MIT".into()),
            download_size: None,
            homepage: None,
            repository: None,
            architecture: None,
            app: None,
            other_apps: Vec::new(),
        });
    });
    let ready = assert_window_tree(win);
    ready.assert_visible(Role::Heading, "example");
    for name in [
        "Sample editor",
        "Version 2_1",
        "Installed 1_1",
        "Installed size 12 KiB   ·   License MIT",
    ] {
        ready.assert_visible(Role::Label, name);
    }
    ready.assert_visible(Role::Button, "Preview update");
    ready.assert_visible(Role::Button, "Repositories");
    ready.assert_visible(Role::Button, "Installed").click(win);
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::TextInput, "Filter installed packages")
            .focused
    );
}

#[gpui::test]
fn preview_names_the_exact_changes_and_leaves_raw_transaction_output_private(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    for (op, action) in [
        (Operation::Install("example".into()), "Install"),
        (Operation::Remove("example".into()), "Remove"),
    ] {
        show(&view, win, Page::Preview(op), |flow| {
            flow.preview = Some(Preview {
                rows: vec![format!("{action} example-2_1")],
                download: 64,
                disk_change: -10,
            });
        });
        let plan = assert_window_tree(win);
        plan.assert_visible(Role::Label, &format!("{action} example-2_1"));
        plan.assert_visible(
            Role::Label,
            "Remote archives up to 64 bytes   ·   Installed size change -10 bytes",
        );
        assert!(!plan.assert_visible(Role::Button, action).disabled);
    }
    show(
        &view,
        win,
        Page::Preview(Operation::Install("example".into())),
        |flow| {
            flow.preview = Some(Preview {
                rows: vec![],
                download: 0,
                disk_change: 0,
            });
        },
    );
    let empty = assert_window_tree(win);
    empty.assert_visible(Role::Status, "No package changes available.");
    assert!(empty.find(Role::Button, "Install").is_none());
    for page in [
        Page::Executing,
        Page::VendorExecuting(VendorOperation::Update("draw".into())),
    ] {
        show(&view, win, page, |flow| flow.append_output("private-command-output"));
        let running = assert_window_tree(win);
        assert!(running.find(Role::Button, "Installed").is_none());
        assert!(
            running
                .controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.contains("Fulcrum"))
        );
        assert_window_omits(win, "private-command-output");
    }
    show(
        &view,
        win,
        Page::Finished(Operation::Install("example".into())),
        |flow| {
            flow.error = Some("Update failed.\nprivate-command-output".into());
        },
    );
    let failed = assert_window_tree(win);
    failed.assert_visible(Role::Alert, "Update failed.");
    failed.assert_visible(Role::Button, "Review again");
    assert_window_omits(win, "private-command-output");
}

fn vendor(name: &str, title: &str, installed: bool) -> VendorAppSummary {
    VendorAppSummary {
        name: name.into(),
        title: title.into(),
        description: "Drawing tool".into(),
        kind: AppKind::Download,
        address: None,
        group: None,
        maker: None,
        format: Some("Archive".into()),
        updates_itself: Some(false),
        needs_root: false,
        source: "shipped".into(),
        replaces_shipped: false,
        recipe_path: None,
        origin: None,
        entry: None,
        installed,
        version: installed.then(|| "1".into()),
        version_error: None,
    }
}

fn details() -> VendorAppDetails {
    VendorAppDetails {
        name: "draw".into(),
        title: "Fine Draw".into(),
        description: "Drawing tool".into(),
        kind: AppKind::Download,
        address: None,
        group: None,
        maker: None,
        about: None,
        notes: vec![],
        homepage: None,
        format: Some("Archive".into()),
        updates_itself: Some(false),
        needs_root: false,
        source: "shipped".into(),
        replaces_shipped: false,
        recipe_path: None,
        recipe_error: None,
        toml: None,
        origin: Some("https://example.org/download?key=private-origin".into()),
        entry: None,
        installed: true,
        version: Some("1".into()),
        version_error: None,
        installed_path: None,
        links: BTreeMap::new(),
        creates: vec![],
        root_packages: vec![],
        root_install: vec![],
        root_remove: vec![],
        missing_packages: vec![],
        removes_packages: vec![],
        removes_packages_error: None,
        keeps: vec![],
        trash_error: None,
        work: vec![],
        holds: None,
        latest: None,
        latest_error: None,
    }
}

#[gpui::test]
fn a_vendor_warning_with_an_origin_is_neither_a_public_url_nor_an_operation_failure(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::VendorApps, |flow| {
        flow.vendor_warnings = vec!["Skipped source https://example.org/recipe".into()];
    });
    assert_window_tree(win).assert_visible(Role::Alert, "Vendor app warning.");
    assert_window_omits(win, "example.org");
}

#[gpui::test]
fn vendor_actions_follow_the_app_and_the_update_decision(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::VendorApps, |flow| {
        flow.vendor_apps = vec![vendor("draw", "Fine Draw", true), vendor("sketch", "Sketch It", false)];
        flow.vendor_checks.insert(
            "draw".into(),
            VendorAppCheckItem {
                name: "draw".into(),
                label: "Fine Draw".into(),
                status: VendorAppCheckStatus::Available,
                release: Some("2".into()),
                version: Some("1".into()),
                message: None,
                running: vec![],
                download: None,
            },
        );
    });
    let tree = assert_window_tree(win);
    assert!(tree.assert_visible(Role::TextInput, "Filter vendor apps").focused);
    tree.assert_visible(
        Role::Group,
        "Fine Draw · Drawing tool · Shipped · 2 available · 1 installed",
    );
    tree.assert_visible(Role::Group, "Sketch It · Drawing tool · Shipped · Available");
    tree.assert_visible(
        Role::Status,
        "1 app with an update available (2 vendor apps, 1 installed)",
    );
    for name in [
        "Refresh",
        "Details for Fine Draw",
        "Details for Sketch It",
        "Update Fine Draw",
        "Remove Fine Draw…",
        "Install Sketch It",
    ] {
        assert!(!tree.assert_visible(Role::Button, name).disabled);
    }
    win.simulate_input("sketch it");
    let filtered = assert_window_tree(win);
    assert_eq!(
        filtered
            .assert_visible(Role::TextInput, "Filter vendor apps")
            .value
            .as_deref(),
        Some("sketch it")
    );
    assert!(filtered.find(Role::Button, "Update Fine Draw").is_none());
    assert!(filtered.find(Role::Button, "Update all").is_none());
    filtered.assert_visible(Role::Button, "Install Sketch It");
    show(&view, win, Page::VendorDetails("draw".into()), |flow| {
        flow.vendor_details = Some(details());
    });
    let details = assert_window_tree(win);
    details.assert_visible(Role::Heading, "Fine Draw");
    details.assert_visible(
        Role::Label,
        "Recipe draw   ·   Format Archive   ·   Source CrowbarOS recipe",
    );
    details.assert_visible(Role::Label, "2 available · 1 installed");
    for name in ["Vendor apps", "Reinstall", "Update", "Remove"] {
        details.assert_visible(Role::Button, name);
    }
    assert_window_omits(win, "private-origin");
    let shown = view.read_with(win, |app, _| app.workflow.vendor_details.clone().unwrap());
    let command: RootCommand = serde_json::from_value(serde_json::json!({ "argv": ["/usr/bin/true"] })).unwrap();
    for (commands, wanted) in [
        (
            vec![],
            "Asks for root once if any of these Void packages are missing:\n  cairo",
        ),
        (
            vec![command],
            "Requires root via Base's root helper behind one Fulcrum ask:\n  Void packages, if missing: cairo\n  \
             Install: /usr/bin/true (in /)",
        ),
    ] {
        show(&view, win, Page::VendorDetails("draw".into()), |flow| {
            flow.vendor_details = Some(VendorAppDetails {
                needs_root: true,
                root_packages: vec!["cairo".into()],
                root_install: commands,
                ..shown.clone()
            });
        });
        assert_window_tree(win).assert_visible(Role::Label, wanted);
    }
    show(&view, win, Page::VendorApps, |flow| flow.pending = true);
    let pending = assert_window_tree(win);
    pending.assert_visible(Role::Status, "Reading vendor apps…");
    for name in ["Refresh", "Install Sketch It"] {
        assert!(pending.assert_visible(Role::Button, name).disabled);
    }
    for page in [Page::VendorApps, Page::VendorDetails("draw".into())] {
        show(&view, win, page, |flow| flow.error = Some("Recipe unavailable.".into()));
        let failed = assert_window_tree(win);
        failed.assert_visible(Role::Alert, "Recipe unavailable.");
        failed.assert_visible(Role::Button, "Retry");
    }
    show(
        &view,
        win,
        Page::VendorExecuting(VendorOperation::Install("sketch".into())),
        |_| {},
    );
    assert_window_tree(win).assert_visible(Role::Heading, "Install Sketch It");
    show(
        &view,
        win,
        Page::VendorFinished(VendorOperation::Update("draw".into())),
        |flow| {
            flow.error = Some("Cannot read https://example.org/releases?key=private-origin".into());
        },
    );
    assert_window_omits(win, "private-origin");
    let done = assert_window_tree(win);
    done.assert_visible(Role::Heading, "Update Fine Draw — output");
    done.assert_visible(Role::Button, "Vendor apps");
}

#[gpui::test]
fn an_app_from_another_recipe_never_passes_for_one_that_is_shipped(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    let from = |name: &str, source: &str, installed: bool| VendorAppSummary {
        source: source.into(),
        ..vendor(name, "Google Chrome", installed)
    };
    show(&view, win, Page::VendorApps, |flow| {
        flow.vendor_apps = vec![
            from("google-chrome", "shipped", false),
            from("fast-web", "person", false),
            from("google.chrome", "refused", true),
        ];
    });
    for width in [940., 440.] {
        win.simulate_resize(size(px(width), px(660.)));
        win.run_until_parked();
        let tree = assert_window_tree(win);
        for name in [
            "Install Google Chrome",
            "Details for Google Chrome",
            "Install Google Chrome (fast-web)",
            "Details for Google Chrome (fast-web)",
            "Remove Google Chrome (google.chrome)…",
        ] {
            assert!(!tree.assert_visible(Role::Button, name).disabled);
        }
        for row in [
            "Google Chrome · Drawing tool · Shipped · Available",
            "Google Chrome (fast-web) · Drawing tool · Custom · Available",
            "Google Chrome (google.chrome) · Drawing tool · Recipe refused · Installed 1",
        ] {
            tree.assert_visible(Role::Group, row);
        }
    }
    for page in [
        Page::VendorDetails("fast-web".into()),
        Page::VendorExecuting(VendorOperation::Install("fast-web".into())),
    ] {
        let heading = match &page {
            Page::VendorDetails(_) => "Google Chrome (fast-web)",
            _ => "Install Google Chrome (fast-web)",
        };
        show(&view, win, page, |_| {});
        assert_window_tree(win).assert_visible(Role::Heading, heading);
    }
}

#[gpui::test]
fn an_app_s_details_name_its_recipe_when_it_changed_since_the_list_was_read(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::VendorDetails("draw".into()), |flow| {
        flow.vendor_apps = vec![vendor("draw", "Fine Draw", true)];
        flow.details_loaded(VendorAppDetails {
            title: "Google Chrome".into(),
            source: "person".into(),
            replaces_shipped: true,
            ..details()
        });
        flow.vendor_checks.insert(
            "draw".into(),
            VendorAppCheckItem {
                name: "draw".into(),
                label: "Fine Draw".into(),
                status: VendorAppCheckStatus::Available,
                release: Some("2".into()),
                version: None,
                message: None,
                running: vec![crowbar_actions::vendor_apps::VendorAppProcess {
                    pid: 7,
                    command: "draw".into(),
                }],
                download: None,
            },
        );
    });
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::Heading, "Google Chrome (draw)");
    tree.assert_visible(
        Role::Alert,
        "Google Chrome (draw) is running now (process 7). Updating replaces its program; restart it afterwards.",
    );
    show(
        &view,
        win,
        Page::VendorExecuting(VendorOperation::Install("draw".into())),
        |_| {},
    );
    assert_window_tree(win).assert_visible(Role::Heading, "Install Google Chrome (draw)");
}

#[gpui::test]
fn a_row_shows_a_recipe_s_file_name_and_says_when_it_replaces_a_shipped_one(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::VendorApps, |flow| {
        flow.vendor_apps = vec![
            VendorAppSummary {
                source: "person".into(),
                replaces_shipped: true,
                ..vendor("google-chrome", "Google Chrome with a very long title", false)
            },
            vendor("sketch", "Sketch It", false),
        ];
    });
    for width in [940., 440.] {
        win.simulate_resize(size(px(width), px(660.)));
        win.run_until_parked();
        let file = win.debug_bounds("vendor-file google-chrome").unwrap();
        let row = win.debug_bounds("vendor-name google-chrome").unwrap();
        assert!(file.size.width > px(80.), "{width}: {file:?}");
        assert!(file.left() > row.left() + px(40.), "{width}: {file:?} {row:?}");
        assert!(file.right() <= row.right() + px(1.), "{width}: {file:?} {row:?}");
        assert!(win.debug_bounds("vendor-file sketch").is_none());
        assert_window_tree(win).assert_visible(
            Role::Group,
            "Google Chrome with a very long title (google-chrome) · Drawing tool · \
             Custom · Replaces CrowbarOS's recipe · Available",
        );
    }
}

#[gpui::test]
fn a_refused_recipe_is_explained_and_leaves_only_removal(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::VendorDetails("codex".into()), |flow| {
        flow.vendor_details = Some(VendorAppDetails {
            name: "codex".into(),
            title: "Codex".into(),
            source: "refused".into(),
            recipe_path: Some("/recipes/codex.toml".into()),
            recipe_error: Some("the recipe /recipes/codex.toml is refused: unknown variant `tarbal`".into()),
            format: None,
            updates_itself: None,
            ..details()
        });
    });
    let tree = assert_window_tree(win);
    tree.assert_visible(
        Role::Alert,
        "Until its recipe is corrected, this app can only be removed: \
         the recipe /recipes/codex.toml is refused: unknown variant `tarbal`",
    );
    tree.assert_visible(Role::Label, "Recipe codex   ·   Source Recipe refused");
    tree.assert_visible(Role::Button, "Remove");
    for name in ["Reinstall", "Update"] {
        assert!(tree.find(Role::Button, name).is_none());
    }
}

#[gpui::test]
fn an_update_of_everything_ends_what_the_vendors_were_last_found_to_have(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    show(&view, win, Page::Installed, |workflow| {
        workflow.vendor_checking = true;
        workflow.vendor_checks_stale = false;
        workflow.vendor_checks.insert(
            "ghostty".into(),
            VendorAppCheckItem {
                name: "ghostty".into(),
                label: "Ghostty".into(),
                status: VendorAppCheckStatus::Available,
                release: Some("v1.4".into()),
                version: Some("1.3".into()),
                message: None,
                running: Vec::new(),
                download: None,
            },
        );
    });
    win.update(|w, cx| {
        view.update(cx, |app, cx| {
            app.heard_from_updates(&UpdatesEvent::SoftwareChanged, w, cx);
            assert!(app.workflow.vendor_checks.is_empty());
            assert!(app.workflow.vendor_checks_stale && !app.workflow.vendor_checking);
        });
    });
}
