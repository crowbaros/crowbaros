use super::*;
use crate::ui::Software;
use crate::ui::tests::window;
use crowbar_actions::job::{AppResult, Job, JobRequest, NewJob, PastUpdate, UpdateNotes, Writer};
use crowbar_actions::snapshots::{RESTORE_WAITS, Snapshot};
use crowbar_actions::software::PendingPackage;
use crowbar_actions::software::links::SOFTWARE_UPDATES_LINK;
use crowbar_actions::software::updates::{CleanedUp, NotUpdated, RestartReason, Updated, UpdatedKind};
use crowbar_actions::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus, VendorAppUpdateItem};
use crowbar_protocol::settings::ControlRequest;
use crowbar_ui::{assert_window_omits, assert_window_tree};
use crowbaros_software::model::act::Route;
use crowbaros_software::model::job::{Doing, Ended, How, JobView};
use crowbaros_software::model::shelf::Reading;
use crowbaros_software::sample;
use gpui::{Entity, TestAppContext, VisualTestContext, size};

const LABEL: &str = "update-20261225-150500";

const STAND_INS: Calls = Calls {
    check: |jobs| {
        note(jobs, "checked");
        Err(ActionError::unavailable("no network"))
    },
    start: |jobs, without_snapshot| {
        note(jobs, if without_snapshot { "started-without" } else { "started" });
        let writer = begun(jobs);
        writer.begin_step(StepName::Ask);
        writer.log("the new output");
        std::mem::forget(writer);
        UpdateReport::read(jobs)
    },
    cancel: |_, _| Err(ActionError::conflict("It had already begun.")),
    snapshots: || Ok(stored(&[], None)),
    go_back: |_| Ok(()),
    restart: || Err(ActionError::permission_denied("Refused at Fulcrum's ask.")),
};

fn stored(labels: &[&str], pending: Option<&str>) -> Option<SnapshotInventory> {
    Some(SnapshotInventory {
        snapshots: labels
            .iter()
            .map(|label| Snapshot {
                label: label.to_string(),
                created: String::new(),
                exclusive_bytes: None,
            })
            .collect(),
        pending: pending.map(str::to_string),
    })
}

fn note(jobs: &Jobs, what: &str) {
    let folder = jobs.folder();
    std::fs::write(folder.join(what), "").unwrap();
}

fn begun(jobs: &Jobs) -> Writer<UpdateResult> {
    let new = NewJob {
        request: JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        title: "Update everything".into(),
        steps: vec![StepName::Look, StepName::Ask, StepName::Snapshot],
        update: None,
    };
    jobs.hold().unwrap().begin(JobKind::Update, new).unwrap()
}

fn step(step: StepName, state: StepState) -> Step {
    Step {
        step,
        state,
        at: None,
        done: None,
        total: None,
        now: None,
    }
}

fn job(result: Option<UpdateResult>) -> Job<UpdateResult> {
    Job {
        id: "1798211100-7".into(),
        boot: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .unwrap()
            .trim()
            .into(),
        started_at: 1_798_211_100,
        thread: None,
        request: JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        title: "Update everything".into(),
        steps: Vec::new(),
        can_stop: false,
        result,
        seen: false,
        update: Some(UpdateNotes {
            snapshot: Some(LABEL.into()),
            ..UpdateNotes::default()
        }),
        app: None,
    }
}

fn result(outcome: UpdateOutcome) -> UpdateResult {
    UpdateResult {
        finished_at: 1_798_211_400,
        outcome,
        message: None,
        no_snapshot: None,
        updated: Vec::new(),
        failed: Vec::new(),
        alone: Vec::new(),
        reopen: Vec::new(),
        restart: Vec::new(),
        cleaned: None,
    }
}

struct Screen<'a> {
    app: Entity<Software>,
    page: Entity<Updates>,
    win: &'a mut VisualTestContext,
    folder: tempfile::TempDir,
}

impl<'a> Screen<'a> {
    fn open(cx: &'a mut TestAppContext) -> Self {
        let (app, win) = window(cx);
        let folder = tempfile::tempdir().unwrap();
        let page = win.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.route = Route::Updates;
                cx.notify();
                app.updates.clone()
            })
        });
        let jobs = Jobs::at(folder.path().to_path_buf());
        let mut screen = Self { app, page, win, folder };
        screen.set(|page, _| {
            page.calls = STAND_INS;
            page.jobs = Some(jobs);
        });
        screen
    }

    fn set(&mut self, set: impl FnOnce(&mut Updates, &mut Context<Updates>)) {
        self.win.update(|_, cx| {
            self.page.update(cx, |page, cx| {
                set(page, cx);
                cx.notify();
            });
        });
        self.win.run_until_parked();
    }

    fn turn_to(&mut self, to: Route) {
        self.win.update(|_, cx| {
            self.app.update(cx, |app, cx| {
                app.route = to;
                cx.notify();
            });
        });
        self.win.run_until_parked();
    }

    fn shows(&mut self, state: JobState, job: Job<UpdateResult>) {
        self.set(|app, _| app.report = UpdateReport { state, job: Some(job) });
    }

    fn click(&mut self, name: &str) {
        assert_window_tree(self.win)
            .assert_visible(Role::Button, name)
            .click(self.win);
        self.win.run_until_parked();
    }

    fn did(&self, what: &str) -> bool {
        self.folder.path().join(what).exists()
    }
}

fn ready() -> ReadyUpdates {
    ReadyUpdates {
        checked_at: 1_798_211_000,
        complete_at: 0,
        settled_at: 0,
        behind_since: None,
        packages: vec![PendingPackage {
            name: "mesa".into(),
            action: "update".into(),
            from: Some("26.2.8_1".into()),
            to: Some("26.2.8_2".into()),
            download: 41_000_000,
            size: 90_000_000,
        }],
        apps: vec![VendorAppCheckItem {
            name: "ghostty".into(),
            label: "Ghostty".into(),
            status: VendorAppCheckStatus::Available,
            release: Some("v1.4".into()),
            version: Some("1.3".into()),
            message: None,
            running: Vec::new(),
            download: Some(9_000_000),
        }],
        held: Vec::new(),
    }
}

#[gpui::test]
fn what_is_ready_is_listed_apps_first_under_one_button(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.ready = ready());
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updates");
    let state = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.starts_with("2 ready · 50 MB to download · Checked"));
    assert!(state.is_some());
    tree.assert_visible(Role::Group, "Ghostty · 1.3 → 1.4");
    tree.assert_visible(Role::Group, "mesa · 26.2.8_1 → 26.2.8_2");
    page.click("Update everything");
    assert!(page.did("started"));
    let asking = assert_window_tree(page.win);
    asking.assert_visible(Role::Status, "Waiting for your yes…");
    asking.assert_visible(Role::Button, "Cancel");
    assert!(asking.find(Role::Button, "Update everything").is_none());
}

#[gpui::test]
fn updates_found_after_a_result_are_listed_once_it_has_nothing_left_to_tell(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let done = || result(UpdateOutcome::Updated);
    let kernel = || UpdateResult {
        restart: vec![RestartReason::Kernel],
        ..done()
    };
    let reopen = || UpdateResult {
        reopen: vec!["Zoom".into()],
        ..done()
    };
    let without = |kind| UpdateResult {
        failed: vec![NotUpdated {
            kind,
            name: "zoom".into(),
            label: Some("Zoom".into()),
            version: None,
            message: "The file does not match.".into(),
        }],
        ..done()
    };
    let no_snapshot = || UpdateResult {
        no_snapshot: Some(NoSnapshot {
            reason: NoSnapshotReason::Failed,
            message: "No snapshot.".into(),
            free: None,
            needed: None,
        }),
        ..result(UpdateOutcome::NoSnapshot)
    };
    for (what, last, found_later, of_another_boot, listed) in [
        ("older look", done(), false, false, false),
        ("nothing to tell", done(), true, false, true),
        ("restart", kernel(), true, false, false),
        ("restarted since", kernel(), true, true, true),
        ("reopen", reopen(), true, false, false),
        ("reopened since", reopen(), true, true, true),
        ("failed app", without(FailedKind::App), true, false, false),
        ("failed app before", without(FailedKind::App), true, true, false),
        ("an app no update takes", without(FailedKind::Held), true, false, true),
        ("failed", result(UpdateOutcome::Failed), true, false, false),
        ("no snapshot", no_snapshot(), true, true, false),
    ] {
        let finished_at = last.finished_at;
        let mut last = job(Some(last));
        if of_another_boot {
            last.boot = "before".into();
        }
        let ready = ReadyUpdates {
            checked_at: if found_later { finished_at + 1 } else { finished_at - 1 },
            ..ready()
        };
        let mut page = Screen::open(cx);
        let write = |file: &str, bytes: Vec<u8>| std::fs::write(page.folder.path().join(file), bytes).unwrap();
        write("update.json", serde_json::to_vec(&last).unwrap());
        write("ready.json", serde_json::to_vec(&ready).unwrap());
        page.set(|app, cx| {
            app.open(cx);
            assert_eq!(app.said, None);
            assert_eq!(app.title() == "Updates", listed, "{what}");
            assert_eq!(app.report.job.as_ref().unwrap().seen, listed, "{what}");
        });
        let tree = assert_window_tree(page.win);
        assert_eq!(tree.find(Role::Heading, "Updates").is_some(), listed, "{what}");
        let lists_mesa = tree.find(Role::Group, "mesa · 26.2.8_1 → 26.2.8_2").is_some();
        assert_eq!(lists_mesa, listed, "{what}");
    }
}

#[gpui::test]
fn the_bar_s_icon_leads_to_what_was_found_though_the_window_still_shows_an_older_result(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let last = result(UpdateOutcome::Updated);
    let finished_at = last.finished_at;
    let mut page = Screen::open(cx);
    let folder = page.folder.path().to_path_buf();
    std::fs::write(
        folder.join("update.json"),
        serde_json::to_vec(&job(Some(last))).unwrap(),
    )
    .unwrap();
    page.set(Updates::open);
    assert_window_tree(page.win).assert_visible(Role::Heading, "Nothing was updated");
    let ready = ReadyUpdates {
        checked_at: finished_at + 1,
        ..ready()
    };
    std::fs::write(folder.join("ready.json"), serde_json::to_vec(&ready).unwrap()).unwrap();
    let link = ControlRequest::Navigate {
        target: Some(SOFTWARE_UPDATES_LINK.into()),
    };
    page.app.update_in(page.win, |app, w, cx| app.navigate(link, w, cx));
    page.win.run_until_parked();
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updates");
    tree.assert_visible(Role::Group, "mesa · 26.2.8_1 → 26.2.8_2");
}

#[gpui::test]
fn updates_found_after_an_update_without_a_result_do_not_take_its_restart_offer_away(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (called_off, title) in [(true, "Updates"), (false, "The update stopped partway")] {
        let mut last = job(None);
        last.can_stop = called_off;
        last.update = Some(UpdateNotes {
            restart: vec![RestartReason::Kernel],
            ..UpdateNotes::default()
        });
        let ready = ReadyUpdates {
            checked_at: last.started_at + 1,
            ..ready()
        };
        let mut page = Screen::open(cx);
        let write = |file: &str, bytes: Vec<u8>| std::fs::write(page.folder.path().join(file), bytes).unwrap();
        write("update.json", serde_json::to_vec(&last).unwrap());
        write("ready.json", serde_json::to_vec(&ready).unwrap());
        page.set(|app, cx| {
            app.open(cx);
            assert!(!app.report.job.as_ref().unwrap().seen, "{title}");
        });
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, title);
        tree.assert_visible(Role::Heading, "Restart to finish");
    }
}

#[gpui::test]
fn a_snapshot_is_promised_only_when_the_system_is_updated(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.ready = ready());
    assert_window_tree(page.win).assert_visible(Role::Label, SNAPSHOT_FIRST);
    page.set(|app, _| app.ready.packages.clear());
    let apps_alone = assert_window_tree(page.win);
    apps_alone.assert_visible(Role::Button, "Update everything");
    apps_alone.assert_visible(Role::Label, APPS_ALONE);
    assert!(apps_alone.find(Role::Label, SNAPSHOT_FIRST).is_none());
}

#[gpui::test]
fn open_details_show_the_output_of_the_update_that_runs(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.shows(JobState::Finished, job(Some(without_room())));
    page.set(|app, _| {
        app.details = true;
        app.log = "the old output".into();
    });
    page.click("Try again");
    let log = page.win.update(|_, cx| page.page.read(cx).log.clone());
    assert_eq!(log, "the new output");
}

#[gpui::test]
fn an_update_under_way_says_each_step_and_keeps_raw_output_private(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut running = job(None);
    running.steps = vec![
        step(StepName::Look, StepState::Done),
        step(StepName::Ask, StepState::Done),
        step(StepName::Snapshot, StepState::Done),
        Step {
            done: Some(407_000_000),
            total: Some(758_000_000),
            now: Some("mesa".into()),
            ..step(StepName::Download, StepState::Running)
        },
        step(StepName::System, StepState::Waiting),
        step(StepName::Apps, StepState::Skipped),
        step(StepName::CleanUp, StepState::Waiting),
    ];
    page.shows(JobState::Running, running);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updating");
    tree.assert_visible(Role::Group, "Took a snapshot");
    tree.assert_visible(Role::Status, "Downloading · 407 of 758 MB · mesa");
    tree.assert_visible(Role::ProgressIndicator, "Downloading");
    tree.assert_visible(Role::Group, "Updating the system");
    tree.assert_visible(Role::Group, "Updating apps · Not needed");
    tree.assert_visible(Role::Group, "Cleaning up");
    assert!(tree.find(Role::Button, "Cancel").is_none());
    page.set(|app, _| {
        app.log = "private-command-output".into();
        app.details = true;
    });
    assert_window_omits(page.win, "private-command-output");
}

#[gpui::test]
fn two_parts_under_way_each_have_a_bar_of_their_own(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let half = |name| Step {
        done: Some(1),
        total: Some(2),
        ..step(name, StepState::Running)
    };
    let mut running = job(None);
    running.steps = vec![half(StepName::Download), half(StepName::System)];
    page.shows(JobState::Running, running);
    let tree = assert_window_tree(page.win);
    let bars = ["Downloading", "Updating the system"].map(|name| {
        let bar = tree.assert_visible(Role::ProgressIndicator, name);
        (bar.id, bar.bounds.unwrap().y0)
    });
    assert_ne!(bars[0].0, bars[1].0);
    assert!(bars[0].1 < bars[1].1, "{bars:?}");
}

#[gpui::test]
fn a_result_says_what_was_cleaned_up_and_points_to_what_was_not(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut cleaned = CleanedUp {
        kernels: vec!["6.18.60_1".into()],
        packages: vec!["libmid".into(), "orphan".into()],
        downloads: 28,
        bytes: 1_100_000_000,
        problems: Vec::new(),
    };
    let said = [
        "Cleaned up 1.1 GB · An old kernel, 2 packages nothing used and old downloads",
        "Cleaned up 1.1 GB · An old kernel, 2 packages nothing used and old downloads. What could not be removed is under Details.",
        "Not everything was cleaned up · What could not be removed is under Details.",
    ];
    for words in said {
        let mut done = result(UpdateOutcome::Updated);
        done.cleaned = Some(cleaned.clone());
        page.shows(JobState::Finished, job(Some(done)));
        assert_window_tree(page.win).assert_visible(Role::Group, words);
        if cleaned.problems.is_empty() {
            cleaned
                .problems
                .push("/usr/bin/xbps-remove private-command-output".into());
        } else {
            cleaned = CleanedUp {
                problems: cleaned.problems,
                ..CleanedUp::default()
            };
        }
    }
    assert_window_omits(page.win, "private-command-output");
    let mut done = result(UpdateOutcome::Updated);
    done.cleaned = Some(CleanedUp::default());
    page.shows(JobState::Finished, job(Some(done)));
    assert_window_omits(page.win, "cleaned up");
}

#[gpui::test]
fn a_result_puts_the_restart_first_then_what_failed_and_the_way_back(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut done = result(UpdateOutcome::Updated);
    done.updated = vec![Updated {
        kind: UpdatedKind::Package,
        name: "mesa".into(),
        label: None,
        from: Some("1".into()),
        to: "2".into(),
    }];
    done.failed = vec![
        NotUpdated {
            kind: FailedKind::System,
            name: "Void packages".into(),
            label: None,
            version: None,
            message: "/usr/bin/xbps-install (exit status: 2): ERROR: private-command-output".into(),
        },
        NotUpdated {
            kind: FailedKind::App,
            name: "ghostty".into(),
            label: Some("Ghostty (ghostty)".into()),
            version: None,
            message: "cannot fetch https://example.org/private-address".into(),
        },
    ];
    done.reopen = vec!["Zoom".into()];
    done.restart = vec![RestartReason::Kernel, RestartReason::GraphicsDriver];
    page.shows(JobState::Finished, job(Some(done.clone())));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updated");
    tree.assert_visible(Role::Heading, "Restart to finish");
    tree.assert_visible(
        Role::Label,
        "The new Linux kernel and graphics driver start with the next restart. Save your work first.",
    );
    tree.assert_visible(
        Role::Group,
        "Ghostty (ghostty) wasn't updated · It could not be reached. The version you have still works.",
    );
    tree.assert_visible(Role::Button, "Try Ghostty (ghostty) again");
    tree.assert_visible(
        Role::Group,
        "Not every system package was updated · Some are still at their old version. What the system said is under Details. Try again in a while.",
    );
    tree.assert_visible(
        Role::Group,
        "Zoom is still running its old version · Close it and open it again to use the new one.",
    );
    assert_window_omits(page.win, "private-address");
    assert_window_omits(page.win, "private-command-output");
    assert!(
        tree.controls
            .iter()
            .any(|c| c.role == Role::Button && c.name.starts_with("Go back to "))
    );

    page.click("Restart now");
    let refused = assert_window_tree(page.win);
    assert!(refused.controls.iter().all(|control| control.role != Role::Alert));
    assert!(!refused.assert_visible(Role::Button, "Restart now").disabled);
    page.click("Later");
    let list = assert_window_tree(page.win);
    list.assert_visible(Role::Heading, "Updates");
    assert!(list.find(Role::Button, "Restart now").is_none());

    let mut before_the_restart = job(Some(done));
    before_the_restart.boot = "another-boot".into();
    page.shows(JobState::Finished, before_the_restart);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updated");
    assert!(tree.find(Role::Button, "Restart now").is_none());
}

#[gpui::test]
fn a_restart_left_unanswered_stays_on_offer_when_the_next_update_is_called_off(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut called_off = job(None);
    called_off.can_stop = true;
    called_off.update.as_mut().unwrap().restart = vec![
        RestartReason::Kernel,
        RestartReason::GraphicsDriver,
        RestartReason::CoreLibrary,
    ];
    page.shows(JobState::Cancelled, called_off);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updates");
    tree.assert_visible(
        Role::Label,
        "The new Linux kernel, graphics driver and system library start with the next restart. Save your work first.",
    );
    page.click("Later");
    assert!(assert_window_tree(page.win).find(Role::Button, "Restart now").is_none());
}

#[gpui::test]
fn a_restart_left_unanswered_is_offered_wherever_the_next_update_stops(cx: &mut TestAppContext) {
    let kernel = || vec![RestartReason::Kernel];
    let failed = UpdateResult {
        restart: kernel(),
        ..result(UpdateOutcome::Failed)
    };
    let no_snapshot = UpdateResult {
        restart: kernel(),
        ..without_room()
    };
    for (stops, title, main) in [
        (Some(failed), "The update failed", "Update everything"),
        (Some(no_snapshot), "Nothing was updated", "Try again"),
        (None, "The update stopped partway", "Update everything"),
    ] {
        let mut page = Screen::open(cx);
        let jobs = Jobs::at(page.folder.path().to_path_buf());
        let writer = begun(&jobs);
        writer.change(|job| {
            job.can_stop = false;
            job.result = stops;
            job.update.get_or_insert_default().restart = kernel();
        });
        drop(writer);
        while UpdateReport::read(&jobs).unwrap().state.is_under_way() {
            std::thread::sleep(Duration::from_millis(1));
        }
        page.set(Updates::read_again);
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, title);
        tree.assert_visible(Role::Button, main);
        tree.assert_visible(Role::Heading, "Restart to finish");
        tree.assert_visible(
            Role::Label,
            "The new Linux kernel starts with the next restart. Save your work first.",
        );
        tree.assert_visible(Role::Button, "Restart now");
        page.set(|app, _| app.goes_back_to = Some(LABEL.into()));
        assert!(
            assert_window_tree(page.win)
                .find(Role::Heading, "Restart to finish")
                .is_none()
        );
        page.set(|app, _| app.goes_back_to = None);
        assert!(!was_seen(&jobs));
        page.click("Later");
        assert_window_tree(page.win).assert_visible(Role::Heading, "Updates");
        page.win.run_until_parked();
        assert!(was_seen(&jobs));
        assert!(!has_news(&jobs));
    }
}

#[gpui::test]
fn a_result_left_while_an_app_is_tried_again_stays_left_when_that_is_done(cx: &mut TestAppContext) {
    let leaves: [fn(&mut Screen<'_>); 2] = [
        |page| page.click("Later"),
        |page| {
            page.app
                .update_in(page.win, |app, w, cx| app.go(Route::Installed, w, cx));
            page.win.run_until_parked();
            page.turn_to(Route::Updates);
        },
    ];
    for leave in leaves {
        let mut page = Screen::open(cx);
        let jobs = Jobs::at(page.folder.path().to_path_buf());
        let writer = begun(&jobs);
        writer.change(|job| {
            job.can_stop = false;
            let mut done = result(UpdateOutcome::Updated);
            done.restart = vec![RestartReason::Kernel];
            done.failed = vec![NotUpdated {
                kind: FailedKind::App,
                name: "ghostty".into(),
                label: None,
                version: None,
                message: "The vendor hung up.".into(),
            }];
            job.result = Some(done);
        });
        let id = writer.id();
        drop(writer);
        page.set(Updates::read_again);
        let of_the_app = NewJob {
            request: JobRequest::Update { name: "ghostty".into() },
            title: "Ghostty".into(),
            steps: vec![StepName::Install],
            update: None,
        };
        let running = jobs
            .hold()
            .unwrap()
            .begin::<AppResult>(JobKind::App, of_the_app)
            .unwrap();
        assert_window_tree(page.win).assert_visible(Role::Button, "Restart now");
        leave(&mut page);
        assert!(was_seen(&jobs));
        drop(running);
        updates::updated_since(&jobs, Some(&id), &ghostty_updated()).unwrap();
        page.set(Updates::read_again);
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, "Updates");
        assert!(tree.find(Role::Button, "Restart now").is_none());
        let after = UpdateReport::read(&jobs).unwrap();
        assert!(after.result().unwrap().failed.is_empty());
        assert!(!has_news(&jobs), "the next window opens on it");
    }
}

#[gpui::test]
fn an_app_updated_alone_leaves_the_updates_found_since_in_the_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for is_open in [true, false] {
        let mut page = Screen::open(cx);
        let jobs = Jobs::at(page.folder.path().to_path_buf());
        let writer = begun(&jobs);
        let found = ready();
        let last = UpdateResult {
            alone: found.apps.clone(),
            ..result(UpdateOutcome::NothingToDo)
        };
        let found = ReadyUpdates {
            checked_at: last.finished_at + 1,
            ..found
        };
        writer.change(|job| job.result = Some(last));
        let id = writer.id();
        drop(writer);
        std::fs::write(ReadyUpdates::file(&jobs), serde_json::to_vec(&found).unwrap()).unwrap();
        let read = |page: &mut Screen<'_>| {
            let ready = ReadyUpdates::read(&jobs);
            page.set(|app, cx| app.found(ready, cx));
            page.set(Updates::read_again);
        };
        if is_open {
            read(&mut page);
            assert_window_tree(page.win).assert_visible(Role::Heading, "Updates");
        }
        updates::updated_since(&jobs, Some(&id), &ghostty_updated()).unwrap();
        read(&mut page);
        if !is_open {
            page.set(Updates::open);
        }
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, "Updates");
        tree.assert_visible(Role::Group, "mesa · 26.2.8_1 → 26.2.8_2");
    }
}

fn ghostty_updated() -> VendorAppUpdateItem {
    VendorAppUpdateItem {
        name: "ghostty".into(),
        status: "updated".into(),
        release: Some("v1.4".into()),
        version: Some("1.4".into()),
        message: None,
        root_acts_ran: 0,
    }
}

#[gpui::test]
fn a_cancel_that_came_too_late_says_so(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut asking = job(None);
    asking.can_stop = true;
    page.shows(JobState::Asking, asking);
    page.click("Cancel");
    assert_window_tree(page.win).assert_visible(Role::Alert, "It had already begun.");
}

#[gpui::test]
fn the_snapshot_of_an_update_that_failed_is_not_said_to_be_of_no_use(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.shows(JobState::Finished, job(Some(result(UpdateOutcome::Failed))));
    page.set(|app, cx| {
        app.snapshots = vec![LABEL.into()];
        app.leave_the_result(cx);
    });
    let tree = assert_window_tree(page.win);
    let before = "Before an update that stopped partway · ";
    assert!(tree.controls.iter().any(|c| c.name.starts_with(before)));
}

#[gpui::test]
fn an_update_that_changed_nothing_is_said_in_words(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let away = NotUpdated {
        kind: FailedKind::App,
        name: "zoom".into(),
        label: None,
        version: None,
        message: "The vendor hung up.".into(),
    };
    for (outcome, failed, says) in [
        (UpdateOutcome::NothingToDo, None, "Everything was up to date at "),
        (UpdateOutcome::Updated, None, "The update ended at "),
        (UpdateOutcome::Updated, Some(away), "Tried at "),
    ] {
        let mut done = result(outcome);
        done.restart = vec![RestartReason::Kernel];
        done.failed.extend(failed);
        page.shows(JobState::Finished, job(Some(done)));
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, "Nothing was updated");
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.starts_with(says)),
            "{says}"
        );
        let counts_none = |name: &str| name.split_whitespace().any(|word| word == "0");
        assert!(tree.controls.iter().all(|c| !counts_none(&c.name)), "{says}");
    }
    let mut only_cleaned_up = result(UpdateOutcome::Updated);
    only_cleaned_up.cleaned = Some(CleanedUp {
        downloads: 28,
        bytes: 1_100_000_000,
        ..CleanedUp::default()
    });
    page.shows(JobState::Finished, job(Some(only_cleaned_up)));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Group, "Cleaned up 1.1 GB · Old downloads");
    assert!(
        tree.controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.ends_with(" and brought nothing new"))
    );
    page.set(|app, cx| {
        app.snapshots = vec![LABEL.into()];
        app.leave_the_result(cx);
    });
    let tree = assert_window_tree(page.win);
    let before = "Before an update that brought nothing new · ";
    assert!(tree.controls.iter().any(|c| c.name.starts_with(before)));
}

fn finished(jobs: &Jobs) {
    let writer = begun(jobs);
    writer.change(|job| {
        job.can_stop = false;
        job.result = Some(result(UpdateOutcome::Updated));
        job.result.as_mut().unwrap().restart = vec![RestartReason::Kernel];
    });
}

fn was_seen(jobs: &Jobs) -> bool {
    UpdateReport::read(jobs).unwrap().job.unwrap().seen
}

#[gpui::test]
fn closing_the_window_leaves_a_result_it_shows_and_no_other(cx: &mut TestAppContext) {
    for (told, on, leaves) in [
        (true, Route::Updates, true),
        (false, Route::Updates, false),
        (true, Route::Installed, false),
    ] {
        let mut page = Screen::open(cx);
        page.turn_to(on);
        let jobs = Jobs::at(page.folder.path().to_path_buf());
        finished(&jobs);
        if told {
            page.set(Updates::read_again);
        }
        assert!(!was_seen(&jobs));
        let Screen { app, page, win, folder } = page;
        drop((app, page));
        win.update(|w, _| w.remove_window());
        win.run_until_parked();
        assert_eq!(was_seen(&jobs), leaves);
        assert_eq!(has_news(&jobs), !leaves);
        drop(folder);
    }
}

#[gpui::test]
fn a_result_that_was_never_drawn_is_not_left_by_closing_the_window(cx: &mut TestAppContext) {
    let page = Screen::open(cx);
    let jobs = Jobs::at(page.folder.path().to_path_buf());
    finished(&jobs);
    page.win.update(|_, cx| {
        let unseen = cx.new(|cx| Updates::new(Calls::IDLE, None, cx));
        unseen.update(cx, |app, cx| {
            app.jobs = Some(jobs.clone());
            app.read_again(cx);
            app.window_closed();
        });
    });
    assert!(!was_seen(&jobs));
}

#[gpui::test]
fn what_could_not_be_looked_up_is_no_app_and_is_tried_with_everything(cx: &mut TestAppContext) {
    for (kind, message, says, again) in [
        (
            FailedKind::UncheckedVendors,
            "cannot read https://example.org/private-address",
            "Vendor apps were not checked · Their updates could not be looked up, so none was updated.",
            "Try vendor apps again",
        ),
        (
            FailedKind::UncheckedVoid,
            "/usr/bin/xbps-install (exit status: 2): ERROR: private-command-output",
            "The system's packages were not checked · None was updated. What the system said is under Details. Try again in a while.",
            "Try the system again",
        ),
    ] {
        let mut page = Screen::open(cx);
        let mut done = result(UpdateOutcome::Updated);
        done.failed = vec![NotUpdated {
            kind,
            name: "any name".into(),
            label: None,
            version: None,
            message: message.into(),
        }];
        page.shows(JobState::Finished, job(Some(done)));
        assert_window_tree(page.win).assert_visible(Role::Group, says);
        assert_window_omits(page.win, "private");
        page.click(again);
        assert!(page.did("started"));
    }
}

#[gpui::test]
fn an_app_that_no_update_takes_leads_to_its_page_and_not_to_another_try(cx: &mut TestAppContext) {
    for why in OF_HELD_APPS {
        let mut page = Screen::open(cx);
        let mut done = result(UpdateOutcome::Updated);
        done.failed = vec![NotUpdated {
            kind: FailedKind::Held,
            name: "localsend".into(),
            label: Some("LocalSend (localsend)".into()),
            version: None,
            message: why.into(),
        }];
        page.shows(JobState::Finished, job(Some(done)));
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hears = heard.clone();
        page.win.update(|_, cx| {
            cx.subscribe(&page.page, move |_, event: &UpdatesEvent, _| {
                hears.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let says = format!("LocalSend (localsend) wasn't updated · {}", first_line(why));
        assert_window_tree(page.win).assert_visible(Role::Group, &says);
        page.click("Look over LocalSend (localsend)");
        assert_eq!(*heard.borrow(), [UpdatesEvent::ShowApp("localsend".into())]);
    }
}

#[gpui::test]
fn a_result_says_what_its_buttons_wait_for_only_where_it_has_one_that_updates(cx: &mut TestAppContext) {
    let waits = "Spotify is being installed. One at a time.";
    for (kinds, says_so) in [
        (&[FailedKind::Held][..], false),
        (&[FailedKind::App], true),
        (&[FailedKind::Held, FailedKind::System], true),
    ] {
        let mut page = Screen::open(cx);
        let mut done = result(UpdateOutcome::Updated);
        let not_updated = |kind: &FailedKind| NotUpdated {
            kind: *kind,
            name: format!("{kind:?}"),
            label: None,
            version: None,
            message: "It stays as it is.".into(),
        };
        done.failed = kinds.iter().map(not_updated).collect();
        page.shows(JobState::Finished, job(Some(done)));
        page.page
            .update(page.win, |page, cx| page.wait_for(Some(waits.into()), true, cx));
        let tree = assert_window_tree(page.win);
        assert_eq!(tree.find(Role::Status, waits).is_some(), says_so, "{kinds:?}");
    }
}

fn first_line(why: &str) -> &str {
    why.lines().next().unwrap()
}

const OF_HELD_APPS: [&str; 5] = [
    "Its recipe has changed since you installed it, so CrowbarOS leaves it as it is until you install it again.",
    "It was installed before CrowbarOS noted which recipe an app was installed with, so it stays as it is until you install it again.",
    "Its files come from another place than when you installed it, so CrowbarOS leaves it as it is until you install it again.",
    "Its recipe is gone. It still works, and CrowbarOS doesn't update it.",
    "Its recipe can't be used. It still works, and CrowbarOS doesn't update it.\nthe recipe /home/alex/localsend.toml is refused: https://example.org/a is no host",
];

fn localsend(status: VendorAppCheckStatus, message: &str) -> VendorAppCheckItem {
    VendorAppCheckItem {
        name: "localsend".into(),
        label: "LocalSend (localsend)".into(),
        status,
        release: None,
        version: None,
        message: Some(message.into()),
        running: Vec::new(),
        download: None,
    }
}

fn found(app: VendorAppCheckItem) -> UpdatesFound {
    UpdatesFound {
        checked_at: 1_798_211_000,
        packages: Some(Vec::new()),
        apps: vec![app],
        problems: Vec::new(),
    }
}

fn controls(page: &mut Screen<'_>) -> Vec<(Role, String)> {
    let tree = assert_window_tree(page.win);
    tree.controls.iter().map(|c| (c.role, c.name.clone())).collect()
}

#[gpui::test]
fn an_app_that_no_update_takes_has_a_line_until_it_is_installed_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let none_ready = |checked_at| ReadyUpdates {
        checked_at,
        ..ReadyUpdates::default()
    };
    for why in OF_HELD_APPS {
        let mut page = Screen::open(cx);
        let write = |page: &Screen<'_>, file: &str, bytes: Vec<u8>| {
            std::fs::write(page.folder.path().join(file), bytes).unwrap();
        };
        let held = localsend(VendorAppCheckStatus::Held, why);
        let kept = |checked_at| ReadyUpdates {
            held: vec![held.clone()],
            ..none_ready(checked_at)
        };
        write(&page, "ready.json", serde_json::to_vec(&kept(1_798_211_000)).unwrap());
        write(&page, "found.json", serde_json::to_vec(&found(held.clone())).unwrap());
        page.set(|app, _| {
            app.calls.check = |jobs| {
                let found = std::fs::read(jobs.folder().join("found.json")).unwrap();
                Ok(serde_json::from_slice(&found).unwrap())
            };
        });
        page.click("Check again");
        let says = format!("LocalSend (localsend) · {}", first_line(why));
        for checked_at in [1_798_211_000, 1_798_232_600] {
            page.set(|app, cx| app.found(kept(checked_at), cx));
            let tree = assert_window_tree(page.win);
            tree.assert_visible(Role::Group, &says);
            tree.assert_visible(Role::Label, "Everything else is up to date");
            assert!(tree.find(Role::Label, "Everything is up to date").is_none());
            assert!(tree.find(Role::Button, "Update everything").is_none());
            assert!(!tree.controls.iter().any(|c| c.name.starts_with("Not checked")));
        }
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hears = heard.clone();
        page.win.update(|_, cx| {
            cx.subscribe(&page.page, move |_, event: &UpdatesEvent, _| {
                hears.borrow_mut().push(event.clone());
            })
            .detach();
        });
        page.click("Look over LocalSend (localsend)");
        assert_eq!(*heard.borrow(), [UpdatesEvent::ShowApp("localsend".into())]);
        page.turn_to(Route::Updates);
        page.set(|app, cx| app.found(none_ready(1_798_232_600), cx));
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Label, "Everything is up to date");
        assert!(tree.find(Role::Group, &says).is_none());
    }
}

#[gpui::test]
fn an_install_that_waits_for_an_update_has_updates_look_again_and_say_nothing_is_up_to_date_before(
    cx: &mut TestAppContext,
) {
    let up_to_date = "Everything is up to date";
    let mut page = Screen::open(cx);
    let since_1970 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let checked_at = since_1970.unwrap().as_secs();
    let ready = ReadyUpdates {
        checked_at,
        ..ReadyUpdates::default()
    };
    let behind = ReadyUpdates {
        behind_since: Some(checked_at),
        ..ready.clone()
    };
    let keep = |page: &Screen<'_>, ready: &ReadyUpdates| {
        std::fs::write(
            page.folder.path().join("ready.json"),
            serde_json::to_vec(ready).unwrap(),
        )
        .unwrap();
    };
    let go = |page: &mut Screen<'_>, route: Route| {
        page.app.update_in(page.win, |app, w, cx| app.go(route, w, cx));
        page.win.run_until_parked();
    };
    keep(&page, &ready);
    go(&mut page, Route::Updates);
    assert_window_tree(page.win).assert_visible(Role::Label, up_to_date);
    go(&mut page, Route::Installed);
    page.set(|app, _| app.online = false);
    keep(&page, &behind);
    go(&mut page, Route::Updates);
    assert!(assert_window_tree(page.win).find(Role::Label, up_to_date).is_none());
    assert!(!page.did("checked"));
    page.set(|app, _| app.online = true);
    go(&mut page, Route::Updates);
    assert!(page.did("checked"));

    page.set(|app, _| {
        app.said = None;
        app.calls.check = |jobs| {
            note(jobs, "checked-as-it-came");
            Err(ActionError::unavailable("no network"))
        };
    });
    for ready in [ready, behind] {
        assert!(!page.did("checked-as-it-came"));
        page.app.update_in(page.win, |app, w, cx| {
            app.take(crowbaros_software::model::shelf::Reading::Updates(ready), w, cx);
        });
        page.win.run_until_parked();
    }
    assert!(page.did("checked-as-it-came"));
}

#[gpui::test]
fn an_app_that_no_update_takes_changes_nothing_else_on_the_page(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let none_ready = ReadyUpdates {
        checked_at: 1_798_211_000,
        ..ReadyUpdates::default()
    };
    for ready in [ready(), none_ready] {
        page.set(|app, _| app.ready = ready.clone());
        let without = controls(&mut page);
        let held = localsend(VendorAppCheckStatus::Held, OF_HELD_APPS[0]);
        page.set(|app, _| app.ready.held = vec![held]);
        let mut with = controls(&mut page);
        let its_own = [
            (Role::Group, format!("LocalSend (localsend) · {}", OF_HELD_APPS[0])),
            (Role::Button, "Look over LocalSend (localsend)".into()),
        ];
        for own in &its_own {
            let at = with.iter().position(|control| control == own);
            with.remove(at.unwrap_or_else(|| panic!("{own:?} is not there: {with:?}")));
        }
        for (_, name) in &mut with {
            *name = name.replace("Everything else is", "Everything is");
        }
        assert_eq!(with, without);
    }
}

fn vault() -> VendorAppCheckItem {
    VendorAppCheckItem {
        name: "vault".into(),
        label: "Vault".into(),
        status: VendorAppCheckStatus::Available,
        release: Some("2.0".into()),
        version: Some("1.0".into()),
        message: Some("Only root can change its files, so update it on its own.".into()),
        running: Vec::new(),
        download: Some(9_000_000),
    }
}

const OF_THE_VAULT: &str = "Vault · 1.0 → 2.0. Only root can change its files, so update it on its own.";

#[gpui::test]
fn an_app_updated_alone_has_a_line_with_an_update_of_its_own_in_the_list_and_in_the_result(cx: &mut TestAppContext) {
    let mut alone = ReadyUpdates {
        checked_at: 1_798_211_000,
        ..ReadyUpdates::default()
    };
    alone.apps.push(vault());
    let mut with_others = ready();
    with_others.apps.push(vault());
    let mut done = result(UpdateOutcome::Updated);
    done.alone = vec![vault()];
    done.updated = vec![Updated {
        kind: UpdatedKind::App,
        name: "ghostty".into(),
        label: Some("Ghostty".into()),
        from: Some("1.3".into()),
        to: "v1.4".into(),
    }];
    let mut only_alone = result(UpdateOutcome::NothingToDo);
    only_alone.alone = vec![vault()];
    let mut before_a_restart = only_alone.clone();
    before_a_restart.restart = vec![RestartReason::Kernel];
    for (ready, last, says, updates_everything) in [
        (with_others, None, "3 ready · 59 MB to download · Checked", true),
        (alone.clone(), None, "1 ready · 9.0 MB to download · Checked", false),
        (
            alone.clone(),
            Some(only_alone),
            "1 ready · 9.0 MB to download · Checked",
            false,
        ),
        (
            alone.clone(),
            Some(before_a_restart),
            "Everything else was up to date at",
            false,
        ),
        (alone, Some(done), "1 update at", false),
    ] {
        let is_the_list = says.ends_with("Checked");
        let mut page = Screen::open(cx);
        page.set(|app, _| {
            app.ready = ready;
            if let Some(last) = last {
                app.report = UpdateReport {
                    state: JobState::Finished,
                    job: Some(job(Some(last))),
                };
            }
        });
        let tree = assert_window_tree(page.win);
        let state = tree
            .controls
            .iter()
            .find(|c| c.role == Role::Status && c.name.starts_with(says));
        assert!(state.is_some(), "{says}: {:?}", controls(&mut page));
        tree.assert_visible(Role::Group, OF_THE_VAULT);
        assert!(!tree.controls.iter().any(|c| c.name.contains("wasn't updated")));
        assert_eq!(
            tree.find(Role::Button, "Update everything").is_some(),
            updates_everything
        );
        let is_up_to_date = tree.find(Role::Label, "Everything else is up to date").is_some();
        assert_eq!(is_up_to_date, is_the_list && !updates_everything, "{says}");

        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hears = heard.clone();
        page.win.update(|_, cx| {
            cx.subscribe(&page.page, move |_, event: &UpdatesEvent, _| {
                hears.borrow_mut().push(event.clone());
            })
            .detach();
        });
        page.set(|app, cx| app.wait_for(Some("Zoom is being installed.".into()), true, cx));
        let tree = assert_window_tree(page.win);
        assert!(tree.assert_visible(Role::Button, "Update Vault").disabled);
        tree.assert_visible(Role::Status, "Zoom is being installed.");
        page.set(|app, cx| app.wait_for(None, true, cx));
        page.click("Update Vault");
        assert_eq!(*heard.borrow(), [UpdatesEvent::UpdateApp("vault".into())]);
    }
}

#[gpui::test]
fn an_update_that_keeps_the_version_says_that_it_brings_new_files(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| {
        app.ready.checked_at = 1_798_211_000;
        app.ready.apps = vec![VendorAppCheckItem {
            release: Some("v1.0".into()),
            ..vault()
        }];
    });
    assert_window_tree(page.win).assert_visible(
        Role::Group,
        "Vault · New files for 1.0. Only root can change its files, so update it on its own.",
    );
}

#[gpui::test]
fn an_app_updated_alone_waits_while_the_system_goes_back_to_a_snapshot(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.app.update(page.win, |app, _| {
        let is_it = |app: &&mut AppItem| app.id == ItemId::App("slack".into());
        app.shelf.catalog.iter_mut().find(is_it).unwrap().has_root_change_files = true;
    });
    for goes_back in [false, true] {
        page.set(|app, _| {
            app.goes_back_to = goes_back.then(|| "before-work".into());
            app.ready.apps = vec![VendorAppCheckItem {
                name: "slack".into(),
                label: "Slack".into(),
                ..vault()
            }];
        });
        let update = assert_window_tree(page.win)
            .assert_visible(Role::Button, "Update Slack")
            .disabled;
        assert_eq!(update, goes_back);
    }
}

#[gpui::test]
fn an_app_whose_vendor_did_not_answer_is_not_checked(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| {
        use VendorAppCheckStatus::{Failed, Held, Unreachable, UpToDate};
        let missed = |status| not_looked_up(&found(localsend(status, "No answer.")));
        assert_eq!(
            [Unreachable, Failed, Held, UpToDate].map(|status| missed(status).len()),
            [1, 1, 0, 0]
        );
        app.ready.checked_at = 1_798_211_000;
        app.not_looked_up = missed(Unreachable);
    });
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Alert, "Not checked: LocalSend (localsend).");
    assert!(tree.find(Role::Label, "Everything is up to date").is_none());
}

#[gpui::test]
fn trying_one_app_again_keeps_the_restart_and_the_other_failures(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let failed = |name: &str| NotUpdated {
        kind: FailedKind::App,
        name: name.into(),
        label: Some(format!("The {name} app")),
        version: None,
        message: "The vendor hung up.".into(),
    };
    let jobs = Jobs::at(page.folder.path().to_path_buf());
    let writer = begun(&jobs);
    writer.change(|job| {
        let mut done = result(UpdateOutcome::Updated);
        done.failed = vec![failed("ghostty"), failed("zoom")];
        done.restart = vec![RestartReason::Kernel];
        job.result = Some(done);
    });
    drop(writer);
    let report = UpdateReport::read(&jobs).unwrap();
    page.set(|app, _| app.report = report);
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let alone = page.win.update(|w, cx| {
        let alone = cx.new(|cx| Updates::new(Calls::IDLE, None, cx));
        let heard = heard.clone();
        cx.subscribe(&alone, move |_, event: &UpdatesEvent, _| {
            heard.borrow_mut().push(event.clone());
        })
        .detach();
        alone.update(cx, |app, cx| {
            app.jobs = Some(jobs.clone());
            app.report = UpdateReport::read(&jobs).unwrap();
            app.try_again(FailedKind::App, "ghostty", w, cx);
        });
        alone
    });
    page.win.run_until_parked();
    assert_eq!(*heard.borrow(), [UpdatesEvent::UpdateApp("ghostty".into())]);
    assert!(!UpdateReport::read(&jobs).unwrap().job.unwrap().seen);
    drop(alone);
    let id = UpdateReport::read(&jobs).unwrap().job.unwrap().id;
    updates::updated_since(&jobs, Some(&id), &ghostty_updated()).unwrap();
    page.set(Updates::read_again);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Button, "Restart now");
    tree.assert_visible(Role::Button, "Try The zoom app again");
    assert!(tree.find(Role::Button, "Try The ghostty app again").is_none());
}

fn far_down(page: &mut Screen<'_>) {
    page.set(|app, _| {
        app.ready = ready();
        let one = app.ready.packages[0].clone();
        app.ready.packages = (0..40)
            .map(|n| PendingPackage {
                name: format!("package-{n}"),
                ..one.clone()
            })
            .collect();
        app.every_package = true;
        app.snapshots = vec![LABEL.into()];
        app.scroll.scroll_to_bottom();
    });
    page.set(|_, _| {});
    let at = page.win.update(|_, cx| page.page.read(cx).scroll.offset().y);
    assert!(at < px(0.), "{at:?}");
}

fn go_back_button(page: &mut Screen<'_>) -> String {
    assert_window_tree(page.win)
        .controls
        .iter()
        .find(|c| c.role == Role::Button && c.name.starts_with("Go back to "))
        .unwrap()
        .name
        .clone()
}

#[gpui::test]
fn the_answer_to_going_back_is_brought_into_view(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    far_down(&mut page);
    let back = go_back_button(&mut page);
    page.click(&back);
    let tree = assert_window_tree(page.win);
    assert!(tree.assert_visible(Role::Button, "Restart now").focused);
    tree.assert_visible(Role::Heading, "Restart to go back");
    assert!(tree.find(Role::Button, "Update everything").is_none());

    let mut page = Screen::open(cx);
    page.set(|app, _| app.calls.go_back = |_| Err(ActionError::conflict("Another snapshot operation is in progress")));
    far_down(&mut page);
    let back = go_back_button(&mut page);
    page.click(&back);
    assert_window_tree(page.win).assert_visible(Role::Alert, "Another snapshot operation is in progress");
}

#[gpui::test]
fn a_restore_that_waits_is_shown_with_one_primary_action(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, cx| {
        app.calls.snapshots = || Ok(stored(&[LABEL, "before-work"], Some("before-work")));
        app.ready = ready();
        app.read_snapshots(cx);
    });
    let stops = [
        (JobState::None, None),
        (JobState::Interrupted, Some(job(None))),
        (JobState::Finished, Some(job(Some(result(UpdateOutcome::Failed))))),
        (JobState::Finished, Some(job(Some(without_room())))),
    ];
    for (state, job) in stops {
        page.set(|app, _| app.report = UpdateReport { state, job });
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Heading, "Restart to go back");
        tree.assert_visible(
            Role::Status,
            "Your system returns to the snapshot before-work with the next restart. Save your work first.",
        );
        tree.assert_visible(Role::Button, "Restart now");
        for dead_end in ["Update everything", "Try again", "Update without a snapshot"] {
            assert!(tree.find(Role::Button, dead_end).is_none(), "{state:?} {dead_end}");
        }
    }
    let mut waits = without_room();
    waits.no_snapshot = Some(NoSnapshot {
        reason: NoSnapshotReason::RestorePending,
        message: RESTORE_WAITS.into(),
        free: None,
        needed: None,
    });
    page.shows(JobState::Finished, job(Some(waits)));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Restart to go back");
    assert!(tree.find(Role::Heading, "A restart is waiting").is_none());
    tree.assert_visible(Role::Label, STOPPED);
    page.set(|app, _| app.goes_back_to = None);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "A restart is waiting");
    tree.assert_visible(Role::Alert, RESTORE_WAITS);
    tree.assert_visible(Role::Label, STOPPED);
    tree.assert_visible(Role::Button, "Try again");
    assert!(tree.find(Role::Button, "Update without a snapshot").is_none());

    page.set(|app, _| app.report.job.as_mut().unwrap().boot = "an earlier one".into());
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Updates");
    tree.assert_visible(Role::Button, "Update everything");
    assert!(tree.find(Role::Heading, "A restart is waiting").is_none());

    page.set(|app, cx| {
        app.calls.snapshots = || Ok(stored(&[LABEL], None));
        app.report = UpdateReport::of(None);
        app.read_snapshots(cx);
    });
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Button, "Update everything");
    assert!(tree.find(Role::Heading, "Restart to go back").is_none());
}

#[gpui::test]
fn going_back_to_a_snapshot_has_every_page_say_that_the_restart_comes_first(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.turn_to(Route::Discover(None));
    let firefox = "Install Firefox";
    let tree = assert_window_tree(page.win);
    assert!(!tree.assert_visible(Role::Button, firefox).disabled);
    assert!(tree.find(Role::Status, RESTORE_WAITS).is_none());

    page.turn_to(Route::Updates);
    page.set(|app, _| app.calls.snapshots = || Ok(stored(&[LABEL], Some(LABEL))));
    far_down(&mut page);
    let back = go_back_button(&mut page);
    page.click(&back);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Restart to go back");
    assert!(tree.find(Role::Status, RESTORE_WAITS).is_none());

    page.turn_to(Route::Discover(None));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Status, RESTORE_WAITS);
    assert!(tree.assert_visible(Role::Button, firefox).disabled);
    assert!(!tree.assert_visible(Role::Button, "Install Brave").disabled);
    for (route, button) in [
        (Route::Item(ItemId::App("firefox".into())), firefox),
        (Route::Remove(ItemId::App("signal".into())), "Remove Signal"),
    ] {
        page.turn_to(route);
        let tree = assert_window_tree(page.win);
        assert!(tree.assert_visible(Role::Button, button).disabled);
        let says_it = tree.controls.iter().filter(|control| control.name == RESTORE_WAITS);
        assert_eq!(says_it.count(), 1, "{button}");
    }
    page.click("See updates");
    assert_window_tree(page.win).assert_visible(Role::Heading, "Restart to go back");
}

#[gpui::test]
fn after_going_back_only_an_app_that_is_in_the_home_alone_can_be_tried_again(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut done = result(UpdateOutcome::Updated);
    done.failed = ["spotify", "slack", "kdenlive"]
        .map(|name| NotUpdated {
            kind: FailedKind::App,
            name: name.into(),
            label: None,
            version: None,
            message: "The vendor hung up.".into(),
        })
        .into();
    page.shows(JobState::Finished, job(Some(done)));
    let can_be_tried = |page: &mut Screen<'_>| {
        let tree = assert_window_tree(page.win);
        ["spotify", "slack", "kdenlive"].map(|name| {
            let again = format!("Try {name} again");
            let again = tree.find(Role::Button, &again).unwrap_or_else(|| panic!("{again}"));
            !again.disabled
        })
    };
    assert_eq!(can_be_tried(&mut page), [true; 3]);
    let back = go_back_button(&mut page);
    page.click(&back);
    assert_eq!(can_be_tried(&mut page), [false, true, false]);
}

#[gpui::test]
fn a_restore_asked_for_elsewhere_is_known_once_the_window_is_back(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.turn_to(Route::Discover(None));
    page.set(|app, _| app.calls.snapshots = || Ok(stored(&["before-work"], Some("before-work"))));
    page.win.deactivate_window();
    page.win.run_until_parked();
    assert!(assert_window_tree(page.win).find(Role::Status, RESTORE_WAITS).is_none());
    page.win.update(|w, _| w.activate_window());
    page.win.run_until_parked();
    assert_window_tree(page.win).assert_visible(Role::Status, RESTORE_WAITS);
}

#[gpui::test]
fn a_restore_is_forgotten_only_once_root_says_that_the_store_cannot_be_read(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.turn_to(Route::Discover(None));
    let mut says_so_after = |read: fn() -> Result<Option<SnapshotInventory>, ActionError>| {
        page.set(|app, cx| {
            app.calls.snapshots = read;
            app.read_snapshots(cx);
        });
        page.win.run_until_parked();
        assert_window_tree(page.win).find(Role::Status, RESTORE_WAITS).is_some()
    };
    let waits = || Ok(stored(&["before-work"], Some("before-work")));
    assert!(says_so_after(waits));
    assert!(says_so_after(|| Err(ActionError::unavailable(
        "The root helper is unavailable"
    ))));
    assert!(!says_so_after(|| Ok(None)));
    assert!(says_so_after(waits));
}

#[gpui::test]
fn a_job_refused_for_the_restore_gives_the_reason_only_where_the_page_does_not(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.calls.snapshots = || Ok(stored(&[LABEL], Some(LABEL))));
    page.set(Updates::read_snapshots);
    let signal = ItemId::App("signal".into());
    let refused = JobView {
        item: signal.clone(),
        name: "Signal".into(),
        doing: Doing::Remove,
        ended: Some(Ended {
            how: How::Failed,
            why: Some(RESTORE_WAITS.into()),
            notes: Vec::new(),
            printed: Some("Asking for 1 root removal act...".into()),
        }),
        ..sample::installing()
    };
    page.win.update(|_, cx| {
        page.app.update(cx, |app, _| {
            app.shelf.take(Reading::Job {
                app: Some(refused),
                updating: None,
            })
        })
    });
    let alone = "Signal wasn't removed";
    for (route, words) in [
        (Route::Installed, format!("{alone}.")),
        (Route::Item(signal), format!("{alone}.")),
        (Route::Updates, format!("{alone}. {RESTORE_WAITS}")),
    ] {
        let is_on_updates = route == Route::Updates;
        page.turn_to(route.clone());
        let tree = assert_window_tree(page.win);
        tree.assert_visible(Role::Alert, &words);
        let says_it = tree
            .controls
            .iter()
            .filter(|control| control.name.contains(RESTORE_WAITS));
        assert_eq!(says_it.count(), 1, "{route:?}");
        assert_eq!(
            tree.find(Role::Status, RESTORE_WAITS).is_none(),
            is_on_updates,
            "{route:?}"
        );
    }
}

const STOPPED: &str = "The update stopped before changing anything.";

fn without_room() -> UpdateResult {
    let mut stopped = result(UpdateOutcome::NoSnapshot);
    stopped.no_snapshot = Some(NoSnapshot {
        reason: NoSnapshotReason::DiskAlmostFull,
        message: "full".into(),
        free: Some(1_200_000_000),
        needed: Some(3_000_000_000),
    });
    stopped
}

#[gpui::test]
fn no_snapshot_says_why_and_offers_to_go_on_without_one(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.shows(JobState::Finished, job(Some(without_room())));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Nothing was updated");
    tree.assert_visible(Role::Heading, "The disk is almost full");
    tree.assert_visible(
        Role::Alert,
        "1.2 GB is free. The update needs about 3.0 GB, including the snapshot. Without one, you can't go back if an update breaks something.",
    );
    page.click("Update without a snapshot");
    assert!(page.did("started-without"));
    assert!(!page.did("started"));
}

#[test]
fn a_snapshot_that_failed_says_why_in_a_sentence_and_leaves_raw_output_to_details() {
    for (message, words) in [
        (
            "/usr/bin/btrfs: private-command-output",
            "What the system said is under Details. ",
        ),
        (
            "Another snapshot operation is in progress",
            "Another snapshot operation is in progress. ",
        ),
        (
            "The root helper disconnected during reply.",
            "The root helper disconnected during reply. ",
        ),
    ] {
        let why = NoSnapshot {
            reason: NoSnapshotReason::Failed,
            message: message.into(),
            free: None,
            needed: None,
        };
        let (title, said) = no_snapshot_words(&why);
        assert_eq!(title, "The snapshot failed");
        assert_eq!(
            said,
            format!("{words}Without one, you can't go back if an update breaks something.")
        );
    }
}

#[gpui::test]
fn no_snapshot_offers_to_try_again_with_one(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.shows(JobState::Finished, job(Some(without_room())));
    page.click("Try again");
    assert!(page.did("started"));
    assert!(!page.did("started-without"));
}

#[gpui::test]
fn an_update_cut_short_offers_to_finish_it_and_the_way_back(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.shows(JobState::Interrupted, job(None));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "The update stopped partway");
    tree.assert_visible(Role::Button, "Update everything");
    let back = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Button && c.name.starts_with("Go back to "))
        .unwrap()
        .name
        .clone();
    page.click(&back);
    let staged = assert_window_tree(page.win);
    staged.assert_visible(Role::Heading, "Restart to go back");
    assert!(staged.assert_visible(Role::Button, &back).disabled);
    assert!(staged.find(Role::Button, "Update everything").is_none());
}

#[gpui::test]
fn an_update_cut_short_in_its_clean_up_says_that_the_updating_was_done(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut cut_short = job(None);
    cut_short.steps = vec![
        step(StepName::Apps, StepState::Done),
        step(StepName::CleanUp, StepState::Running),
    ];
    cut_short.update.as_mut().unwrap().restart = vec![RestartReason::Kernel];
    page.shows(JobState::Interrupted, cut_short);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "The update stopped partway");
    tree.assert_visible(
        Role::Alert,
        "What could be updated is updated. It stopped while it cleaned up, and the next update of the system cleans up the rest.",
    );
    tree.assert_visible(Role::Heading, "Restart to finish");
    page.set(|app, cx| {
        app.snapshots = vec![LABEL.into()];
        app.leave_the_result(cx);
    });
    let tree = assert_window_tree(page.win);
    let before = "Before an update that stopped partway · ";
    assert!(tree.controls.iter().any(|c| c.name.starts_with(before)));
}

#[gpui::test]
fn the_quiet_state_lists_each_snapshot_with_what_its_update_changed(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut last = job(Some(result(UpdateOutcome::NothingToDo)));
    last.update = Some(UpdateNotes {
        snapshot: None,
        restart: Vec::new(),
        before: vec![
            PastUpdate {
                snapshot: LABEL.into(),
                at: 1,
                changed: Some(39),
            },
            PastUpdate {
                snapshot: "update-20261217-091200".into(),
                at: 1,
                changed: None,
            },
        ],
    });
    page.shows(JobState::Finished, last);
    page.set(|app, _| {
        app.ready = ReadyUpdates {
            checked_at: 1_798_211_000,
            ..ReadyUpdates::default()
        };
        app.snapshots = vec![
            LABEL.into(),
            "update-20261217-091200".into(),
            "update-20261209-184800".into(),
        ];
    });
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Label, "Everything is up to date");
    assert!(tree.find(Role::Button, "Update everything").is_none());
    for title in [
        "Before 39 updates · ",
        "Before an update that stopped partway · ",
        "Before an update · ",
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Group && c.name.starts_with(title)),
            "{title}"
        );
    }
    page.click("Check again");
    assert!(page.did("checked"));
    assert_window_tree(page.win).assert_visible(Role::Alert, "no network");
}

#[gpui::test]
fn the_second_click_on_update_everything_does_not_call_it_off(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.ready = ready());
    let press = |page: &mut Screen<'_>, name: &str, click_count| {
        let scale = page.win.update(|w, _| w.scale_factor());
        let tree = assert_window_tree(page.win);
        let position = tree.assert_visible(Role::Button, name).center_logical(scale).unwrap();
        let (modifiers, button) = (gpui::Modifiers::none(), gpui::MouseButton::Left);
        page.win.simulate_mouse_move(position, None, modifiers);
        page.win.simulate_event(gpui::MouseDownEvent {
            position,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        page.win.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers,
            button,
            click_count,
        });
        page.win.run_until_parked();
    };
    let too_late = |page: &mut Screen<'_>| {
        let tree = assert_window_tree(page.win);
        tree.find(Role::Alert, "It had already begun.").is_some()
    };
    press(&mut page, "Update everything", 1);
    press(&mut page, "Cancel", 2);
    assert!(!too_late(&mut page));
    press(&mut page, "Cancel", 1);
    assert!(too_late(&mut page));
}

#[gpui::test]
fn an_update_has_the_icon_of_its_own_app_whatever_another_is_called(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    let mut own = crowbaros_software::sample::own_recipe();
    own.name = "Zed".into();
    page.set(|app, _| app.apps.insert(0, own));
    page.win.update(|_, cx| {
        let known = |name: &str| page.page.read(cx).known(name).map(|app| app.id.name().to_owned());
        assert_eq!(known("Zed").as_deref(), Some("zed"));
        assert_eq!(known("Zed (localsend)").as_deref(), Some("localsend"));
        assert_eq!(known("localsend").as_deref(), Some("localsend"));
        assert_eq!(known("Nobody"), None);
    });
}

#[gpui::test]
fn the_page_works_from_the_keyboard_and_fits_the_narrowest_window(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.ready = ready());
    page.win.simulate_resize(size(px(440.), px(340.)));
    page.win.run_until_parked();
    page.win.simulate_keystrokes("tab");
    let mut focused = Vec::new();
    for _ in 0..12 {
        let tree = assert_window_tree(page.win);
        focused.extend(tree.controls.iter().find(|c| c.focused).map(|c| c.name.clone()));
        page.win.simulate_keystrokes("tab");
    }
    for name in ["Update everything", "Check again"] {
        assert!(focused.iter().any(|focused| focused == name), "{name}: {focused:?}");
    }
    let tree = assert_window_tree(page.win);
    let [button, whole] = [(Role::Button, "Update everything"), (Role::Main, "Updates")]
        .map(|(role, name)| tree.assert_visible(role, name).bounds.unwrap());
    assert!(whole.x0 < button.x0 && button.x1 < whole.x1, "{button:?} {whole:?}");
}

#[gpui::test]
async fn an_update_already_under_way_is_followed_to_its_end(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut page = Screen::open(cx);
    let jobs = Jobs::at(page.folder.path().join("jobs"));
    let writer = begun(&jobs);
    assert!(has_news(&jobs));
    writer.change(|job| job.can_stop = false);
    page.set(|app, cx| {
        app.jobs = Some(jobs);
        app.follow_updates(cx).unwrap();
    });
    assert_window_tree(page.win).assert_visible(Role::Heading, "Updating");
    writer.change(|job| {
        job.result = Some(result(UpdateOutcome::Updated));
        job.result.as_mut().unwrap().reopen = vec!["zoom".into()];
    });
    drop(writer);
    let jobs = Jobs::at(page.folder.path().join("jobs"));
    assert!(has_news(&jobs));
    for _ in 0..400 {
        page.win.run_until_parked();
        if assert_window_tree(page.win)
            .find(Role::Heading, "Nothing was updated")
            .is_some()
        {
            page.set(Updates::leave_the_result);
            assert_window_tree(page.win).assert_visible(Role::Heading, "Updates");
            assert!(!has_news(&jobs));
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the page never heard of the end");
}

#[test]
fn every_system_package_is_shown_once_and_its_bytes_are_counted_once() {
    let names = [
        "linux6.18",
        "nvidia",
        "linux-firmware",
        "nvidia390",
        "mesa",
        "acl",
        "openssh",
        "zlib",
    ];
    for chosen in 0..1_u32 << names.len() {
        let packages: Vec<PendingPackage> = names
            .iter()
            .enumerate()
            .filter(|(at, _)| chosen >> at & 1 == 1)
            .map(|(at, name)| PendingPackage {
                name: name.to_string(),
                download: 1 << at,
                ..ready().packages[0].clone()
            })
            .collect();
        let mut shown = Vec::new();
        for part in system_parts(&packages) {
            match part {
                SystemPart::Package { under, package, .. } => {
                    let restarts = ["linux6.18", "nvidia", "nvidia390"].contains(&package.name.as_str());
                    assert_eq!(under.ends_with(" · Needs a restart"), restarts, "{under}");
                    shown.push(package);
                }
                SystemPart::Rest { title, packages, .. } => {
                    assert!(title.starts_with(&packages.len().to_string()), "{title}");
                    shown.extend(packages);
                }
            }
        }
        assert_eq!(shown.len(), packages.len());
        let bytes = |packages: Vec<&PendingPackage>| packages.iter().map(|package| package.download).sum::<u64>();
        assert_eq!(bytes(shown), bytes(packages.iter().collect()));
    }
}

#[gpui::test]
fn the_other_system_packages_are_folded_and_an_app_leads_to_its_page(cx: &mut TestAppContext) {
    let mut page = Screen::open(cx);
    page.set(|app, _| app.ready = crowbaros_software::sample::updates::ready(1_798_211_000));
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Group, "Linux kernel · 6.18.70 → 6.18.71 · Needs a restart");
    tree.assert_visible(
        Role::Group,
        "22 more system packages · mesa, pipewire, openssh and 19 others",
    );
    tree.assert_visible(Role::Group, "Google Chrome · Running now. Reopen it afterwards.");
    let one = "mesa · 26.2.8_1 → 26.2.8_2";
    assert!(tree.find(Role::Group, one).is_none());
    page.click("Show the 22 more system packages");
    let open = assert_window_tree(page.win);
    open.assert_visible(Role::Group, one);
    let toggle = open.assert_visible(Role::Button, "Hide the 22 more system packages");
    assert_eq!(toggle.expanded, Some(true));
    open.assert_visible(Role::Link, "Signal").click(page.win);
    page.win.run_until_parked();
    assert_window_tree(page.win).assert_visible(Role::Heading, "Signal");
}
