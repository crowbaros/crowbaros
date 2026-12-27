// SPDX-License-Identifier: MIT

use crate::model::act::{Act, Route};
use crate::model::item::ItemId;
use crate::model::job::{Doing, How, JobView, view};
use crate::model::page::{Panel, Sign, page};
use crate::model::shelf::{Loaded, Reading};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{AppResult, Job, JobState};
use crowbar_actions::root_helper::{batch_failure, refusal_of_an_install};
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_actions::vendor_apps::{ROOT_PART_IS_DONE, SETUP_IS_LEFT};
use serde_json::json;

fn job(changes: &serde_json::Value) -> Job<AppResult> {
    let mut job = json!({
        "id": "1-1", "request": {"do": "remove", "name": "first", "trash": false}, "title": "First",
        "boot": super::this_boot(), "started_at": 1, "can_stop": false, "seen": false, "steps": [], "result": null
    });
    for (key, value) in changes.as_object().unwrap() {
        job[key] = value.clone();
    }
    serde_json::from_value(job).unwrap()
}

fn ended(outcome: &str, error: Option<ActionError>, log: &str) -> JobView {
    let result = json!({"finished_at": 2, "outcome": outcome, "error": error});
    view(&job(&json!({"result": result})), JobState::Finished, log).unwrap()
}

fn result(shown: &JobView) -> Option<Panel> {
    let mut shelf = super::SMALL.1.clone();
    let mut item = shelf.item(&super::app("obsidian")).unwrap();
    item.id = shown.item.clone();
    shelf.catalog.push(item.clone());
    shelf.take(Reading::Job {
        app: Some(shown.clone()),
        updating: None,
    });
    page(&item, &Loaded::Loading, &shelf).panels.into_iter().next()
}

#[test]
fn a_download_says_how_far_it_is_and_can_be_called_off() {
    let steps = json!([
        {"step": "look", "state": "done"},
        {"step": "download", "state": "running", "done": 62, "total": 100},
        {"step": "ask", "state": "waiting"}
    ]);
    let request = json!({"do": "install", "name": "spotify", "revision": "0"});
    let changes = json!({"title": "Spotify", "request": request, "can_stop": true, "steps": steps});
    let shown = view(&job(&changes), JobState::Running, "").unwrap();
    assert_eq!(
        (shown.doing, shown.stage, shown.percent),
        (Doing::Install, "Downloading", Some(62))
    );
    assert_eq!(shown.title(), "Installing Spotify");
    assert_eq!(shown.item, ItemId::App("spotify".into()));
    assert!(shown.can_stop);
    assert_eq!(result(&shown), None);
}

#[test]
fn a_job_that_is_done_tells_only_of_another_app_that_lost_a_package() {
    let done = ended("done", None, "Removed first.\ncrowbar vendor-apps: something else\n");
    assert_eq!(result(&done), None);
    let line = "crowbar vendor-apps: Second needs shared, which went with first. Install Second again to have it back.";
    let told = result(&ended("done", None, &format!("Removed first.\n{line}\n"))).unwrap();
    assert_eq!(told.title, "First is removed");
    assert_eq!(told.words, line.trim_start_matches("crowbar vendor-apps: "));
    assert_eq!(told.sign, Sign::Alert);
}

#[test]
fn an_app_that_still_runs_is_named_once_it_is_updated_or_removed_and_no_process_is() {
    let removed = "Removed ~/.local/share/crowbaros/apps/first.\nfirst's own processes still run:\n  7  first --serve\nTo stop them: kill 7\n";
    let told = result(&ended("done", None, removed)).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        ("First is removed", "First keeps running until you close it or restart.")
    );
    let request = json!({"do": "update", "name": "first"});
    let ended = json!({"finished_at": 2, "outcome": "done"});
    let done = job(&json!({"request": request, "result": ended}));
    let old = "first still runs its old version. Close it and open it again to use the new one.\n";
    let updated = view(&done, JobState::Finished, old).unwrap();
    let told = result(&updated).unwrap();
    assert_eq!(told.sign, Sign::Done);
    let elsewhere = crate::model::elsewhere::elsewhere(&updated, &super::SMALL.1).unwrap();
    assert_eq!((elsewhere.sign, &elsewhere.words), (Sign::Done, &told.words));
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        (
            "First is updated",
            "First is still running its old version. Close it and open it again to use the new one."
        )
    );
    let part = "first has a part in the background that runs its old version until you restart.\n";
    let told = result(&view(&done, JobState::Finished, part).unwrap()).unwrap();
    let words = "First has a part in the background that runs its old version until you restart.";
    assert_eq!(told.words, words);
    assert_eq!(told.sign, Sign::Done);
    for of_another in [
        removed.replace("first's", "second's"),
        format!("  {old}"),
        format!("  {part}"),
    ] {
        assert_eq!(result(&view(&done, JobState::Finished, &of_another).unwrap()), None);
    }
}

#[test]
fn a_removal_refused_after_the_yes_says_that_some_of_what_the_app_needs_is_gone() {
    let words = |message: &str| {
        let message = format!("{message} {ROOT_PART_IS_DONE}");
        let error = ActionError::corrupt_state(message);
        result(&ended("failed", Some(error), "")).unwrap().words
    };
    assert_eq!(
        words(WHOSE),
        "Some of what it needs is gone already. Its settings and data can't go to the Trash. It isn't known whether another app uses them too. Remove it without moving them."
    );
    assert_eq!(
        words("Close First first, so nothing writes to its folder."),
        "Some of what it needs is gone already. Close First first, so nothing writes to its folder."
    );
}

const WHOSE: &str =
    "Whether what First keeps is its alone is not known: the record ~/.local/share/x is not followed: no";

#[test]
fn what_an_app_leaves_is_not_called_its_own_while_nobody_can_say_whose_it_is() {
    let told = result(&ended("done", None, &format!("crowbar vendor-apps: {WHOSE}\n"))).unwrap();
    assert_eq!(told.title, "First is removed");
    assert_eq!(
        told.words,
        "Its settings and data stay in your home folder. It isn't known whether another app uses them too."
    );
    let failed = result(&ended("failed", Some(ActionError::corrupt_state(WHOSE)), "")).unwrap();
    assert_eq!(failed.title, "First wasn't removed");
    assert_eq!(
        failed.words,
        "Its settings and data can't go to the Trash. It isn't known whether another app uses them too. Remove it without moving them."
    );
}

#[test]
fn an_install_refused_for_a_package_that_is_going_says_so_beside_install() {
    let why = "First is being removed, and shared goes with it. Try again when it is done.";
    let mut shown = ended("failed", Some(ActionError::conflict(why)), "");
    shown.doing = Doing::Install;
    let told = result(&shown).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        ("First wasn't installed", why)
    );
}

#[test]
fn a_job_that_failed_says_why_without_an_address() {
    let failed = |message: &str| result(&ended("failed", Some(ActionError::unavailable(message)), "")).unwrap();
    let running = failed("Close First first, so nothing writes to its folder.");
    assert_eq!(running.title, "First wasn't removed");
    assert_eq!(running.words, "Close First first, so nothing writes to its folder.");
    assert_eq!(running.sign, Sign::Alert);
    let away = failed("cannot fetch https://example.org/a: timed out");
    assert_eq!(away.words, "The download could not be reached. Try again in a while.");
    let of_the_engine = ActionError::io("cannot fetch https://example.org/a: timed out");
    let away = result(&ended("failed", Some(of_the_engine), "")).unwrap();
    assert_eq!(away.words, "The download could not be reached. Try again in a while.");
    let refused = failed("https://example.org/a leaves the pinned origin https://example.org/b, so it is refused");
    assert_eq!(refused.words, "It couldn't be done. What went wrong is under Details.");
    let its_data = "First is removed. Its settings and data are where they were: the disk is full.";
    let mut shelf = super::SMALL.1.clone();
    shelf.take(Reading::Job {
        app: Some(ended("failed", Some(ActionError::io(its_data)), "")),
        updating: None,
    });
    let gone = crate::model::page::result(shelf.job.as_ref().unwrap(), &shelf).unwrap();
    assert_eq!(gone.title, "First is removed");
    assert_eq!(
        gone.words,
        "Its settings and data are where they were: the disk is full."
    );
    for raw in ["", "\n"] {
        assert_eq!(failed(raw).words, "It couldn't be done.");
    }
}

const HELPER: &str = "/usr/bin/xbps-install (exit status: 1): ";

#[test]
fn what_xbps_printed_is_told_in_plain_words_and_kept_for_details() {
    let full = "The disk is full. Free some space, then try again.";
    let not_downloaded = "A download from Void failed. Check the network, then try again.";
    let breaks = "It would break another package, so it was stopped. Which one is under Details. Try again later.";
    let unreadable = "Void's list of packages can't be read. Try again in a while.";
    let in_use = "Another program is changing the system's packages. Try again when it is done.";
    let update_first = "The system has to be updated first. Open Updates to do that, then try again.";
    let else_ = "What the system said is under Details. Try again in a while.";
    for (printed, words) in [
        (
            "ERROR: Transaction aborted due to insufficient disk space (need 29MB, got 8792KB free).",
            full,
        ),
        (
            "ERROR: krita-6.0.5.1_1: [unpack] failed to extract file `/usr/bin/krita': No space left on device\nERROR: Transaction failed! see above for errors.",
            full,
        ),
        (
            "ERROR: [trans] failed to download `krita-6.0.5.1_1' package from `https://repo.example.org/current': No space left on device",
            full,
        ),
        (
            "ERROR: [reposync] failed to fetch file `https://repo.example.org/current/x86_64-repodata': Transient resolver failure\nERROR: Package 'krita' not found in repository pool.",
            not_downloaded,
        ),
        (
            "ERROR: [trans] failed to download `krita-6.0.5.1_1' signature from `https://repo.example.org/current': Not Found\nERROR: Transaction failed! see above for errors.",
            not_downloaded,
        ),
        (
            "ERROR: krita-6.0.5.1_1: SHA256 hash is not valid: Result not representable\nERROR: Transaction failed! see above for errors.",
            not_downloaded,
        ),
        (
            "dep-1.0_1 in transaction breaks installed pkg `app-1.0_1'\nERROR: Transaction aborted due to unresolved dependencies.",
            breaks,
        ),
        (
            "shl-1.0_1: broken, unresolvable shlib `libno.so.1'\nERROR: Transaction aborted due to unresolved shlibs.",
            breaks,
        ),
        (
            "CONFLICT: foe-1.0_1 with installed pkg dep-1.0_1 (matched by dep>=0)\nERROR: Transaction aborted due to conflicting packages.",
            breaks,
        ),
        (
            "ERROR: failed to open repodata: /var/db/xbps/x86_64-repodata: Illegal byte sequence\nERROR: Package 'krita' not found in repository pool.",
            unreadable,
        ),
        (
            "ERROR: failed to lock file: /var/db/xbps/lock: Interrupted system call",
            in_use,
        ),
        (
            "ERROR: The 'xbps' package must be updated, please run `xbps-install -u xbps`",
            update_first,
        ),
        (
            "ERROR: The 'xbps' package must be updated, please run `xbps-install -u xbps`\nXBPS has an update and was on hold when this update was asked for, so nothing was updated.",
            else_,
        ),
        ("ERROR: Package 'krita' not found in repository pool.", else_),
        (
            "WARNING: package database locked, waiting...\nERROR: Unexpected error: Invalid argument",
            else_,
        ),
    ] {
        let message = format!("{HELPER}{printed}");
        let log = format!("[*] Verifying package integrity\n{printed}\n");
        for (log, kept) in [
            (log.as_str(), log.trim().to_owned()),
            ("", message.clone()),
            ("[*] Asked", format!("[*] Asked\n{message}")),
        ] {
            let told = result(&ended("failed", Some(ActionError::io(message.clone())), log)).unwrap();
            assert_eq!(told.words, words, "{printed}");
            assert_eq!(told.printed, Some(kept));
        }
        let stays = format!("{message} The Void packages installed for it stay: nss.");
        let told = result(&ended("failed", Some(ActionError::io(stays)), "")).unwrap();
        assert_eq!(told.words, words, "{printed}");
    }
    for ended_early in [
        "/usr/bin/xbps-install exited with exit status: 1",
        "/usr/bin/xbps-install was ended: its caller went (a Stop) before it finished.",
        "xbps-query (exit status: 1): ERROR: no",
    ] {
        let told = result(&ended("failed", Some(ActionError::io(ended_early)), "")).unwrap();
        assert_eq!(
            (told.words.as_str(), told.printed.as_deref()),
            (else_, Some(ended_early))
        );
    }
}

#[test]
fn an_install_that_an_older_system_stops_says_to_update_first_and_leads_there() {
    let update_first = "The system has to be updated first. Open Updates to do that, then try again. If nothing waits there, try again later.";
    let replaced = "Void has replaced a file that this needs. Try again later.";
    let breaks = "It would break another package, so it was stopped. Which one is under Details. Try again later.";
    let not_downloaded = "A download from Void failed. Check the network, then try again.";
    let full = "The disk is full. Free some space, then try again.";
    let told = |request: &serde_json::Value, error: &str| {
        let error = ActionError::io(error);
        let ended = json!({"finished_at": 2, "outcome": "failed", "error": error});
        let shown = view(
            &job(&json!({"request": request, "result": ended})),
            JobState::Finished,
            "",
        );
        let told = result(&shown.unwrap()).unwrap();
        (told.words, told.button.map(|button| (button.name, button.act)))
    };
    let installs = [
        json!({"do": "install", "name": "first", "revision": "0"}),
        json!({"do": "update", "name": "first"}),
        json!({"do": "install_packages", "packages": ["first"]}),
    ];
    let removals = [
        json!({"do": "remove", "name": "first", "trash": false}),
        json!({"do": "remove_packages", "packages": ["first"]}),
    ];
    let failed = |request: &serde_json::Value, printed: &str| {
        let mut alone = format!("{HELPER}{printed}");
        if installs.contains(request) {
            alone = refusal_of_an_install(Err(&alone), |_| None).unwrap_or(alone);
        }
        let batch = batch_failure(1, 3, &alone);
        let words = told(request, &alone);
        for error in [batch.clone(), format!("{batch} {SETUP_IS_LEFT}")] {
            assert_eq!(told(request, &error), words, "{error}");
        }
        words
    };
    for (printed, of_an_install, of_a_removal) in [
        (
            "app-1.0_1: broken, unresolvable shlib `libfoo.so.1'\nERROR: Transaction aborted due to unresolved shlibs.",
            update_first,
            breaks,
        ),
        (
            "foo-2.0_1 in transaction breaks installed pkg `app-1.0_1'\nERROR: Transaction aborted due to unresolved dependencies.",
            update_first,
            breaks,
        ),
        (
            "ERROR: [trans] failed to download `new-0.9_1' signature from `https://repo.example.org/current': Not Found\nERROR: Transaction failed! see above for errors.",
            replaced,
            not_downloaded,
        ),
        (
            "ERROR: [trans] failed to download `new-0.9_1' package from `https://repo.example.org/current': Not Found\nERROR: Transaction failed! see above for errors.",
            replaced,
            not_downloaded,
        ),
    ] {
        for request in &installs {
            let see_updates = (of_an_install == update_first).then(|| ("See updates".into(), Act::Go(Route::Updates)));
            assert_eq!(
                failed(request, printed),
                (of_an_install.into(), see_updates),
                "{request} {printed}"
            );
        }
        for request in &removals {
            assert_eq!(
                failed(request, printed),
                (of_a_removal.into(), None),
                "{request} {printed}"
            );
        }
    }
    let refused = |rows| refusal_of_an_install(Ok(rows), |_| None).unwrap();
    let behind = refused("lib-2.0_1 update x86_64 https://repo.example.org 1 1");
    let instead = refused("old-1.0_1 remove x86_64 https://repo.example.org 1 1");
    for request in &installs {
        let see_updates = Some(("See updates".into(), Act::Go(Route::Updates)));
        for error in [behind.clone(), batch_failure(1, 3, &behind)] {
            assert_eq!(
                told(request, &error),
                (update_first.into(), see_updates.clone()),
                "{request}"
            );
        }
        assert_eq!(told(request, &instead), (instead.clone(), None), "{request}");
    }
    let conflict = "CONFLICT: foe-1.0_1 with installed pkg dep-1.0_1 (matched by dep>=0)\nERROR: Transaction aborted due to conflicting packages.";
    let remove_first = "It conflicts with dep, so it was stopped. Remove dep first, then try again.";
    for (requests, words) in [(&installs[..], remove_first), (&removals, breaks)] {
        for request in requests {
            assert_eq!(failed(request, conflict), (words.into(), None), "{request}");
        }
    }
    let with_an_older_one = conflict.replace("dep>=0", "dep<2.0_1");
    let update_or_remove = "The system has to be updated first. Open Updates to do that, then try again. If nothing waits there, remove dep first, then try again.";
    for request in &installs {
        let see_updates = Some(("See updates".into(), Act::Go(Route::Updates)));
        assert_eq!(
            failed(request, &with_an_older_one),
            (update_or_remove.into(), see_updates),
            "{request}"
        );
    }
    for (printed, words) in [
        (
            "ERROR: [trans] failed to download `new-0.9_1' signature from `https://repo.example.org/current': Transient resolver failure\nERROR: Transaction failed! see above for errors.",
            not_downloaded,
        ),
        (
            "ERROR: [reposync] failed to fetch file `https://repo.example.org/current/x86_64-repodata': Not Found",
            not_downloaded,
        ),
        (
            "ERROR: [trans] failed to download `new-0.9_1' signature from `https://repo.example.org/current': Not Found\nERROR: new-0.9_1: [unpack] failed to extract file `/usr/bin/new': No space left on device",
            full,
        ),
    ] {
        for request in installs.iter().chain(&removals) {
            assert_eq!(failed(request, printed), (words.into(), None), "{request} {printed}");
        }
    }
}

#[test]
fn only_an_error_of_xbps_is_read_as_one_and_what_was_done_before_it_stays_told() {
    let see_details = "What the system said is under Details. Try again in a while.";
    let printed = "failed to download `x' from `vendor.example.org': Not Found";
    let setup_failed =
        "/usr/bin/vendor-setup (exit status: 1): It did not go well. The Void packages installed for it stay: nss.";
    let off = "Service 'dockerd' is not installed.";
    let told = |error: String| {
        let shown = result(&ended("failed", Some(ActionError::io(error)), "")).unwrap();
        (shown.words, shown.button)
    };
    for (error, words) in [
        (
            format!("/usr/bin/vendor-setup (exit status: 1): {printed}"),
            see_details.to_owned(),
        ),
        (
            batch_failure(1, 2, &format!("/usr/bin/vendor-setup (exit status: 1): {printed}")),
            see_details.to_owned(),
        ),
        (batch_failure(1, 2, off), off.to_owned()),
        (batch_failure(2, 2, setup_failed), batch_failure(2, 2, setup_failed)),
        (batch_failure(2, 3, off), batch_failure(2, 3, off)),
    ] {
        assert_eq!(told(error.clone()), (words, None), "{error}");
    }
    let (words, _) = told(batch_failure(
        2,
        2,
        &format!("/usr/bin/vendor-setup (exit status: 1): {printed}"),
    ));
    assert!(words.contains("act 2 of 2") && !words.contains("Void"), "{words}");
}

#[test]
fn details_are_there_only_where_something_failed_and_never_hold_more_than_the_end() {
    let long = format!("{}é the end", "é".repeat(20_000));
    let shown = ended("failed", Some(ActionError::io("It failed.")), &long);
    let printed = result(&shown).unwrap().printed.unwrap();
    assert!(
        printed.len() <= 16_384 && printed.ends_with("the end\nIt failed."),
        "{}",
        printed.len()
    );
    let line = "crowbar vendor-apps: Second needs shared, which went with first. Install Second again to have it back.";
    assert_eq!(result(&ended("done", None, line)).unwrap().printed, None);
    let no = ActionError::permission_denied("Refused at Fulcrum's ask.");
    assert_eq!(result(&ended("refused", Some(no), "Asked")).unwrap().printed, None);
    let cut_short = view(&job(&json!({})), JobState::Interrupted, "Downloading\u{1b}\n").unwrap();
    assert_eq!(result(&cut_short).unwrap().printed.as_deref(), Some("Downloading"));
}

#[test]
fn a_no_is_acknowledged_a_cancel_is_not_and_a_job_cut_short_is_a_failure() {
    let no = ended(
        "refused",
        Some(ActionError::permission_denied("Refused at Fulcrum's ask.")),
        "",
    );
    assert_eq!(no.ended.as_ref().unwrap().how, How::CalledOff);
    let told = result(&no).unwrap();
    assert_eq!(
        (told.words.as_str(), told.sign),
        ("The answer was no, so nothing was changed.", Sign::Note)
    );
    let called_off = view(&job(&json!({})), JobState::Cancelled, "").unwrap();
    assert_eq!(result(&called_off), None);
    let cut_short = view(&job(&json!({})), JobState::Interrupted, "").unwrap();
    let told = result(&cut_short).unwrap();
    assert_eq!(
        (told.words.as_str(), told.sign),
        ("It was cut short before it was done. Try it again.", Sign::Alert)
    );
    let without_room = result(&cut_short.for_want_of_room()).unwrap();
    assert_eq!(without_room.title, "First wasn't removed");
    assert_eq!(without_room.words, "The disk is full. Free some space, then try again.");
    assert_eq!(view(&job(&json!({"seen": true})), JobState::Interrupted, ""), None);
}

#[test]
fn after_a_restart_only_a_job_that_was_cut_short_has_something_to_tell() {
    let of = |boot: &str, result: serde_json::Value| job(&json!({"boot": boot, "result": result}));
    let failed = json!({"finished_at": 2, "outcome": "failed", "error": ActionError::conflict(RESTORE_WAITS)});
    let done = json!({"finished_at": 2, "outcome": "done", "next": {"label": "Sign in", "says": "Sign in to it."}});
    let refused = json!({"finished_at": 2, "outcome": "refused"});
    for ended in [failed, done, refused] {
        let now = of(&super::this_boot(), ended.clone());
        assert!(view(&now, JobState::Finished, "").is_some(), "{ended}");
        let before = of("an earlier one", ended.clone());
        assert_eq!(view(&before, JobState::Finished, ""), None, "{ended}");
    }
    let cut_short = of("an earlier one", serde_json::Value::Null);
    let told = result(&view(&cut_short, JobState::Interrupted, "").unwrap()).unwrap();
    assert_eq!(
        (told.title.as_str(), told.words.as_str()),
        (
            "First wasn't removed",
            "It was cut short before it was done. Try it again."
        )
    );
}
