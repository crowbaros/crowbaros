// SPDX-License-Identifier: MIT
//! Apps from Void's packages: one app for its packages wherever they are, what
//! is left of its setup, and the step that is the person's own.

use super::{app, labels, package, shelf, shelf_of, to_install, told};
use crate::calls::Machine;
use crate::model::act::{Act, Route};
use crate::model::elsewhere::{elsewhere, is_over, step_left_by};
use crate::model::installed;
use crate::model::item::{AppItem, From, ItemId, Mine, State};
use crate::model::job::{Doing, Ended, How, JobView};
use crate::model::page::{
    AppPage, Details, Head, Look, Panel, RowEnd, Sign, package_end, page, remove_package_button, row_end,
};
use crate::model::remove::question;
use crate::model::request;
use crate::model::search::search;
use crate::model::shelf::{InstalledApp, InstalledPackages, Loaded, Part, Reading, Shelf};
use crate::model::step::Step;
use crate::model::system::{SystemRow, Why};
use crate::sample::{self, scripted::Scripted};
use crowbar_actions::job::{JobRequest, NextStep};
use crowbar_actions::software::PendingPackage;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppSetup};
use proptest::prelude::*;
use std::path::Path;

const SAYS: &str = "One step left. Sign in to add this machine to your network.";
const IN_THE_BROWSER: &str = "It goes on in your browser. Come back here once you are done.";

fn row(name: &str) -> SystemRow {
    SystemRow {
        name: name.into(),
        version: "1.106.4_1".into(),
        line: "A package".into(),
        why: Why::Added,
        needed_by: Vec::new(),
        unfinished: None,
        bytes: Some(40_000_000),
    }
}

fn with_packages(shelf: &mut Shelf, rows: Vec<SystemRow>) {
    let there = InstalledPackages {
        rows,
        ..InstalledPackages::default()
    };
    shelf.take(Reading::Packages(Loaded::Ready(there)));
}

fn with_tailscale(change: impl FnOnce(&mut AppItem)) -> Shelf {
    let mut shelf = shelf();
    let mut apps = shelf.catalog.clone();
    let tailscale = apps.iter_mut().find(|item| item.id == app("tailscale")).unwrap();
    tailscale.state = State::Installed;
    change(tailscale);
    let warnings = Vec::new();
    shelf.take(Reading::Catalog { apps, warnings });
    with_packages(&mut shelf, vec![row("tailscale")]);
    shelf
}

fn page_with(shelf: &Shelf, change: impl FnOnce(&mut VendorAppDetails)) -> AppPage {
    let id = app("tailscale");
    let item = shelf.item(&id).unwrap();
    let details = told(&id, |app| {
        app.installed = item.is_installed();
        if app.installed {
            app.missing_packages.clear();
            app.version = Some("1.106.4_1".into());
        }
        change(app);
    });
    page(&item, &details, shelf)
}

/// Has the step of this app be this far, as if nothing had been known of it.
fn at(shelf: &mut Shelf, id: &ItemId, step: Step) {
    let (apps, warnings) = (shelf.catalog.clone(), Vec::new());
    let gone = Vec::new();
    shelf.take(Reading::Catalog { apps: gone, warnings });
    let warnings = Vec::new();
    shelf.take(Reading::Catalog { apps, warnings });
    let is_done = match step {
        Step::NotKnown => return drop(shelf.ask(id)),
        Step::Beginning => return drop(shelf.begin(id)),
        Step::Left => None,
        Step::InTheBrowser => Some(false),
        Step::Done => Some(true),
    };
    if let Some(begun) = shelf.begin(id) {
        shelf.hear(&begun, is_done);
    }
}

fn setup(app: &mut VendorAppDetails) -> &mut VendorAppSetup {
    app.setup.as_mut().unwrap()
}

fn facts(page: &AppPage) -> Vec<(&str, &str)> {
    page.facts
        .iter()
        .map(|fact| (fact.label, fact.value.as_str()))
        .collect()
}

fn said(panels: &[Panel]) -> Vec<(&str, &str)> {
    panels
        .iter()
        .map(|panel| (panel.title.as_str(), panel.words.as_str()))
        .collect()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).into()).collect()
}

fn the_job(doing: Doing, how: How, why: Option<&str>) -> JobView {
    JobView {
        item: app("tailscale"),
        name: "Tailscale".into(),
        doing,
        ended: Some(Ended {
            how,
            why: why.map(Into::into),
            notes: Vec::new(),
            printed: why.map(|why| format!("ERROR: {why}")),
        }),
        ..sample::installing()
    }
}

#[test]
fn the_page_of_a_void_app_says_what_its_install_adds_turns_on_and_asks_for() {
    const FROM: (&str, &str) = ("From", "Void Linux");
    const VERSION: (&str, &str) = ("Version", "1.106.4");
    let shelf = shelf();
    let shown = page_with(&shelf, |app| app.latest.as_mut().unwrap().release = "1.106.4_1".into());
    assert_eq!((labels(&shown.head), &shown.missing), (vec!["Install"], &None));
    assert_eq!(
        facts(&shown),
        [
            FROM,
            VERSION,
            ("Download", "19 MB"),
            ("Also does", "Turns on the tailscaled service, so it runs from startup"),
            ("Needs", "Your yes once, for the install and the service together"),
        ]
    );
    for (services, commands, adds, also_does, needs) in [
        (
            &[][..],
            false,
            false,
            None,
            "Your yes once, to install a system package",
        ),
        (&[], false, true, None, "Your yes once, to install system packages"),
        (&[], true, true, None, "Your yes once, to install it and set it up"),
        (
            &["one", "two"],
            true,
            true,
            Some("Turns on the one and two services, so they run from startup"),
            "Your yes once, for the install and the services together",
        ),
    ] {
        let shown = page_with(&shelf, |app| {
            setup(app).services = names(services);
            if commands {
                app.root_install = serde_json::from_str(r#"[{"argv": ["/usr/bin/true"]}]"#).unwrap();
            }
            if adds {
                app.missing_packages.push("client".into());
            }
        });
        let fact = |label| {
            facts(&shown)
                .into_iter()
                .find(|fact| fact.0 == label)
                .map(|fact| fact.1.to_owned())
        };
        assert_eq!(fact("Also adds").as_deref(), adds.then_some("1 Void package"));
        assert_eq!(fact("Also does").as_deref(), also_does);
        assert_eq!(fact("Needs").as_deref(), Some(needs));
    }

    let there = with_tailscale(|item| item.next = None);
    let shown = page_with(&there, |_| {});
    assert_eq!(labels(&shown.head), ["Remove…"]);
    let turns_on = ("Also does", "Turns on the tailscaled service, so it runs from startup");
    assert_eq!(facts(&shown), [FROM, VERSION, ("Installed size", "40 MB"), turns_on]);
    let off = page_with(&there, |app| setup(app).services_off = names(&["tailscaled"]));
    assert!(!facts(&off).contains(&turns_on), "it is off");

    let there = with_tailscale(|item| (item.revision, item.next) = (None, None));
    let refused = page_with(&there, |app| setup(app).unfinished = true);
    assert_eq!(
        said(&refused.panels)[0].1,
        "It still works, and it is updated with the system. You can remove it."
    );
    assert_eq!(
        (refused.panels.len(), labels(&refused.head)),
        (1, vec!["Remove…"]),
        "nothing can finish it"
    );
}

#[test]
fn a_void_app_that_something_needs_is_offered_for_removal_nowhere_and_says_what_does() {
    for (why, needed_by, says) in [
        (Why::PartOfCrowbar, &[][..], "Part of CrowbarOS"),
        (Why::NeededByOthers, &["mesh"], "mesh needs it"),
    ] {
        let mut shelf = with_tailscale(|_| {});
        let needed_by = names(needed_by);
        with_packages(
            &mut shelf,
            vec![SystemRow {
                why,
                needed_by: needed_by.clone(),
                ..row("tailscale")
            }],
        );
        let asks = |act: &Act| *act == Act::Go(Route::Remove(app("tailscale")));
        let item = shelf.item(&app("tailscale")).unwrap();
        assert_eq!(crate::model::page::remove_button(&item, &shelf), None);
        assert_eq!(remove_package_button(shelf.package("tailscale").unwrap(), &shelf), None);
        let by = if needed_by.is_empty() {
            names(&["CrowbarOS"])
        } else {
            needed_by
        };
        let unknown = page_with(&shelf, |app| {
            app.removes_packages_error = Some("another recipe cannot be read".into());
        });
        assert!(!labels(&unknown.head).contains(&"Remove…"));
        assert_eq!(facts(&unknown).last(), Some(&("Stays", says)), "the lists know");
        let shown = page_with(&shelf, |app| setup(app).needed_by = by);
        let Head::Buttons(buttons) = &shown.head else {
            panic!("no job runs");
        };
        assert!(!buttons.iter().any(|button| asks(&button.act)));
        assert_eq!(facts(&shown).last(), Some(&("Stays", says)));
    }
    let shelf = with_tailscale(|_| {});
    let shown = page_with(&shelf, |app| setup(app).needed_by = names(&["netbird"]));
    assert_eq!(
        facts(&shown).last(),
        Some(&("Stays", "netbird needs it")),
        "the page knows better than the lists"
    );
    assert!(!labels(&shown.head).contains(&"Remove…"));
}

#[test]
fn a_void_app_with_an_update_waits_for_the_rest_of_the_system() {
    let mut shelf = with_tailscale(|item| item.next = None);
    let mut ready = shelf.updates.clone();
    ready.packages = vec![PendingPackage {
        name: "tailscale".into(),
        action: "update".into(),
        from: Some("1.106.4_1".into()),
        to: Some("1.107.0_1".into()),
        download: 1,
        size: 1,
    }];
    shelf.take(Reading::Updates(ready));
    let shown = page_with(&shelf, |_| {});
    assert_eq!(labels(&shown.head), ["Remove…"], "never one alone");
    assert_eq!(shown.panels[0].title, "An update is ready");
    let version = shown.facts.iter().find(|fact| fact.label == "Version").unwrap();
    assert_eq!(
        (version.value.as_str(), version.small.as_deref()),
        ("1.106.4", Some("1.107.0 is ready."))
    );
}

#[test]
fn an_unfinished_setup_says_what_is_missing_and_finishing_it_is_the_one_thing_to_do() {
    let mut shelf = with_tailscale(|_| {});
    for (off, missing, why) in [
        (&["tailscaled"][..], &["client"][..], "Its service is off."),
        (&["one", "two"], &[], "Its services are off."),
        (&[], &["client"], "It needs client too."),
        (&[], &["client", "server"], "It needs client and server too."),
        (&[], &[], "A setup step didn't finish, or no longer holds."),
    ] {
        for online in [true, false] {
            shelf.take(Reading::Network { online });
            let shown = page_with(&shelf, |app| {
                setup(app).unfinished = true;
                setup(app).services_off = names(off);
                app.missing_packages = names(missing);
            });
            assert_eq!(said(&shown.panels), [("Tailscale isn't fully set up", why)]);
            let Head::Buttons(buttons) = &shown.head else {
                panic!("no job runs");
            };
            assert_eq!(
                labels(&shown.head),
                ["Finish setup", "Remove…"],
                "and no sign-in before it"
            );
            let finish = &buttons[0];
            assert_eq!(
                (finish.name.as_str(), finish.look),
                ("Finish setup of Tailscale", Look::Primary)
            );
            assert_eq!(finish.blocked.is_some(), !online && !missing.is_empty(), "{missing:?}");
            assert_eq!(
                request::of(&finish.act, &shelf),
                Some(JobRequest::Install {
                    name: "tailscale".into(),
                    revision: "0".repeat(64),
                    release: None,
                })
            );
        }
    }
}

#[test]
fn a_setup_names_the_service_that_is_off_where_the_app_has_several() {
    let shelf = with_tailscale(|_| {});
    for (services, off, why) in [
        (&["docker"][..], &["docker"][..], "Its service is off."),
        (&["docker", "containerd"], &["docker"], "Its docker service is off."),
        (
            &["docker", "containerd"],
            &["docker", "containerd"],
            "Its services are off.",
        ),
        (
            &["one", "two", "three"],
            &["one", "three"],
            "Its one and three services are off.",
        ),
    ] {
        let shown = page_with(&shelf, |app| {
            let setup = setup(app);
            (setup.unfinished, setup.services, setup.services_off) = (true, names(services), names(off));
        });
        assert_eq!(shown.panels[0].words, why);
    }
}

#[test]
fn an_app_goes_with_its_own_packages_that_need_it_and_says_which_of_them_stay() {
    use crate::model::system::{InstalledPackage, rows};
    use std::collections::{BTreeMap, BTreeSet};
    let shelf_with = |others: &[(&str, &str)]| {
        let mut shelf = with_tailscale(|item| {
            item.packages = names(&["office-common", "office-writer", "office-fonts"]);
        });
        let installed = [
            ("office-common", ""),
            ("office-writer", "office-common"),
            ("office-fonts", ""),
        ];
        let there = installed.iter().chain(others).map(|(name, needs)| InstalledPackage {
            name: (*name).into(),
            by_hand: true,
            needs: Vec::from_iter((!needs.is_empty()).then(|| (*needs).into())),
            ..InstalledPackage::default()
        });
        let in_use = ["office-writer", "office-fonts"].map(|name| (name.into(), names(&["Tailscale"])));
        with_packages(
            &mut shelf,
            rows(there.collect(), &BTreeSet::new(), &BTreeMap::from(in_use)),
        );
        shelf
    };
    let needed_by = |shelf: &Shelf| shelf.item(&app("tailscale")).unwrap().needed_by;
    let shelf = shelf_with(&[]);
    assert_eq!(needed_by(&shelf), [""; 0], "its own part goes with it");
    assert_eq!(needed_by(&shelf_with(&[("letters", "office-writer")])), ["letters"]);
    assert_eq!(
        needed_by(&shelf_with(&[("office-more", "office-common")])),
        ["office-more"]
    );
    assert_eq!(
        needed_by(&shelf_with(&[("another", "office-fonts")])),
        [""; 0],
        "it stays"
    );

    let asked = |going: &[&str]| {
        let details = told(&app("tailscale"), |app| {
            (app.installed, app.removes_packages) = (true, names(going));
        });
        question(&shelf.item(&app("tailscale")).unwrap(), &details, false, &shelf).notes
    };
    let one = asked(&["office-common", "office-writer"]);
    assert_eq!(
        one[one.len() - 2..],
        [
            "Removes the Void packages office-common and office-writer.",
            "office-fonts stays. It was there before, or something else needs it."
        ]
    );
    let two = asked(&["office-common"]);
    assert!(two.contains(
        &"office-writer and office-fonts stay. They were there before, or something else needs them.".into()
    ));
    let whole = asked(&["office-common", "office-writer", "office-fonts"]);
    assert!(!whole.iter().any(|note| note.contains("there before")));
}

#[test]
fn a_question_is_about_what_it_named_and_nothing_else() {
    use crate::model::remove::no_longer_about;
    let krita = shelf().item(&package("krita")).unwrap();
    let chrome = shelf().item(&app("google-chrome")).unwrap();
    let tailscale = with_tailscale(|_| {}).item(&app("tailscale")).unwrap();
    let is = |state| AppItem {
        state,
        ..chrome.clone()
    };
    let of_void = AppItem {
        from: From::Void,
        ..chrome.clone()
    };
    for (was, now, why) in [
        (&krita, Some(&tailscale), Some("krita is part of Tailscale now.")),
        (
            &chrome,
            Some(&is(State::NotInstalled)),
            Some("Google Chrome isn't installed any more."),
        ),
        (
            &chrome,
            Some(&of_void),
            Some("Google Chrome is another app of that name now. Look at it before you remove it."),
        ),
        (&chrome, None, Some("Google Chrome isn't installed any more.")),
        (
            &is(State::FilesMissing),
            None,
            Some("Google Chrome isn't installed any more."),
        ),
        (&chrome, Some(&is(State::FilesMissing)), None),
        (&chrome, Some(&is(State::NotKnown)), None),
        (&is(State::Installed), Some(&chrome), None),
        (&is(State::NotInstalled), Some(&chrome), None),
        (&is(State::NotInstalled), None, None),
    ] {
        assert_eq!(
            no_longer_about(was, now).as_deref(),
            why,
            "{:?}",
            now.map(|now| now.state)
        );
    }
}

#[test]
fn how_the_last_job_ended_never_hides_what_is_left_of_the_setup() {
    const NO: &str = "The answer was no, so nothing was changed.";
    const CUT_SHORT: &str = "It was cut short before it was done. Try it again.";
    const BROKEN: &str = "The service did not start.";
    let mut shelf = with_tailscale(|item| item.next = None);
    for doing in [Doing::Install, Doing::Remove] {
        for (how, why) in [
            (How::Done, None),
            (How::CalledOff, Some(NO)),
            (How::CalledOff, None),
            (How::Failed, Some(BROKEN)),
            (How::CutShort, Some(CUT_SHORT)),
        ] {
            let app = Some(the_job(doing, how, why));
            shelf.take(Reading::Job { app, updating: None });
            let shown = |unfinished: bool| {
                page_with(&shelf, |app| {
                    setup(app).unfinished = unfinished;
                    setup(app).services_off = names(if unfinished { &["tailscaled"] } else { &[] });
                })
            };
            let page = shown(true);
            assert_eq!(labels(&page.head), ["Finish setup", "Remove…"], "{doing:?} {how:?}");
            let left = ("Tailscale isn't fully set up", "Its service is off.");
            match (doing, why) {
                (_, None) => assert_eq!(said(&page.panels), [left]),
                (Doing::Remove, Some(why)) => {
                    assert_eq!(said(&page.panels), [("Tailscale wasn't removed", why), left]);
                }
                (_, Some(why)) => assert_eq!(said(&page.panels), [(left.0, format!("{why} {}", left.1).as_str())]),
            }
            let printed = page.panels.iter().find_map(|panel| panel.printed.as_ref());
            assert_eq!(printed.is_some(), why.is_some(), "Details stay within reach");
            let whole = shown(false);
            assert_eq!(whole.panels.len(), usize::from(why.is_some()));
            assert_eq!(labels(&whole.head), ["Remove…"]);
        }
    }
    let app = Some(JobView {
        ended: None,
        ..the_job(Doing::Install, How::Done, None)
    });
    shelf.take(Reading::Job { app, updating: None });
    let page = page_with(&shelf, |app| setup(app).unfinished = true);
    assert_eq!(
        (labels(&page.head), page.panels),
        (vec!["job"], vec![]),
        "it is being finished"
    );
}

#[test]
fn a_setup_that_an_older_system_stopped_leads_to_updates_once_from_every_page() {
    let mut shelf = with_tailscale(|_| {});
    let mut ready = shelf.updates.clone();
    ready.packages[0].name = "tailscale".into();
    shelf.take(Reading::Updates(ready));
    let see_updates = |panel: &Panel| {
        let button = panel.button.as_ref();
        button.is_some_and(|button| button.act == Act::Go(Route::Updates))
    };
    let count = |panels: &[Panel]| panels.iter().filter(|panel| see_updates(panel)).count();
    assert_eq!(count(&page_with(&shelf, |_| {}).panels), 1, "its update waits");
    for is_unfinished in [false, true] {
        shelf.take(measured(is_unfinished));
        let why = "The system has to be updated first. Open Updates to do that, then try again.";
        let job = the_job(Doing::Install, How::Failed, Some(why));
        let line = elsewhere(&job, &shelf).unwrap();
        assert!(see_updates(&line), "{line:?}");
        shelf.take(Reading::Job {
            app: Some(job),
            updating: None,
        });
        let page = page_with(&shelf, |app| setup(app).unfinished = is_unfinished);
        assert_eq!(count(&page.panels), 1, "{:?}", page.panels);
    }
}

#[test]
fn a_failed_setup_is_told_once_and_not_by_another_name_than_its_button_has() {
    use crowbar_actions::error::ActionError;
    use crowbar_actions::root_helper::batch_failure;
    use crowbar_actions::vendor_apps::SETUP_IS_LEFT;
    let error = ActionError::io(batch_failure(2, 3, &format!("no answer. {SETUP_IS_LEFT}")));
    let job = serde_json::from_value(serde_json::json!({
        "id": "1-1", "request": {"do": "install", "name": "tailscale", "revision": "0"}, "title": "Tailscale",
        "boot": super::this_boot(), "started_at": 1, "can_stop": false, "seen": false, "steps": [],
        "result": {"finished_at": 1, "outcome": "failed", "error": error}
    }));
    let view = crate::model::job::view(&job.unwrap(), crowbar_actions::job::JobState::Finished, "").unwrap();
    let why = view.ended.unwrap().why;
    assert_eq!(why.as_deref(), Some("Batch failed at act 2 of 3: no answer."));
}

#[test]
fn the_step_that_is_the_persons_own_is_the_one_thing_to_do_until_it_is_done() {
    let id = app("tailscale");
    let mut shelf = with_tailscale(|_| {});
    let running = "Tailscale is installed and running";
    for (step, buttons, panel) in [
        (None, &["Remove…"][..], None),
        (Some(Step::NotKnown), &["Remove…"], None),
        (Some(Step::Left), &["Sign in", "Remove…"], Some((running, SAYS))),
        (Some(Step::Beginning), &["Sign in", "Remove…"], Some((running, SAYS))),
        (
            Some(Step::InTheBrowser),
            &["Sign in", "Remove…"],
            Some((running, IN_THE_BROWSER)),
        ),
        (Some(Step::Done), &["Remove…"], None),
    ] {
        if let Some(step) = step {
            at(&mut shelf, &id, step);
        }
        let shown = page_with(&shelf, |_| {});
        assert_eq!(labels(&shown.head), buttons, "{step:?}");
        assert_eq!(said(&shown.panels), Vec::from_iter(panel), "{step:?}");
        if let (Head::Buttons(buttons), Some(_)) = (&shown.head, panel) {
            assert_eq!(
                (buttons[0].name.as_str(), buttons[0].look),
                ("Sign in, Tailscale", Look::Primary)
            );
            assert_eq!(buttons[0].act, Act::BeginStep(id.clone()));
            assert_eq!(buttons[0].blocked.is_some(), step == Some(Step::Beginning));
            assert_eq!((shown.panels[0].sign, &shown.panels[0].button), (Sign::Done, &None));
        }
    }
    at(&mut shelf, &id, Step::Left);
    let without_a_service = page_with(&shelf, |app| setup(app).services.clear());
    assert_eq!(without_a_service.panels[0].title, "Tailscale is installed");
    let opens = page_with(
        &with_tailscale(|item| item.opens = Some("tailscale.desktop".into())),
        |_| {},
    );
    let Head::Buttons(buttons) = opens.head else {
        panic!("no job runs");
    };
    assert_eq!(
        buttons[0].look,
        Look::Plain,
        "nothing is the first thing to do until the app has answered"
    );
    shelf.take(Reading::Network { online: false });
    let Head::Buttons(buttons) = page_with(&shelf, |_| {}).head else {
        panic!("no job runs");
    };
    assert_eq!(buttons[0].blocked.as_deref(), Some("It waits for the network."));
}

fn measured(setup_unfinished: bool) -> Reading {
    Reading::Installed(Loaded::Ready(vec![InstalledApp {
        name: "tailscale".into(),
        version: Some("1.106.4_1".into()),
        bytes: None,
        setup_unfinished,
    }]))
}

fn that_leaves_a_step(how: How) -> JobView {
    JobView {
        next: Some(NextStep {
            label: "Sign in".into(),
            says: SAYS.into(),
        }),
        ..the_job(Doing::Install, how, None)
    }
}

#[test]
fn an_install_that_leaves_a_step_leads_to_it_from_every_other_page_once_the_app_says_it_is_left() {
    let job = that_leaves_a_step(How::Done);
    let mut shelf = with_tailscale(|_| {});
    at(&mut shelf, &app("tailscale"), Step::Left);
    assert_eq!(elsewhere(&job, &shelf), None, "whether its setup holds is not read");
    at(&mut shelf, &app("tailscale"), Step::NotKnown);
    shelf.take(measured(false));
    for (step, is_led) in [
        (Step::NotKnown, false),
        (Step::Left, true),
        (Step::InTheBrowser, true),
        (Step::Done, false),
    ] {
        at(&mut shelf, &app("tailscale"), step);
        let led = elsewhere(&job, &shelf);
        assert_eq!(led.is_some(), is_led, "{step:?}");
        assert_eq!(is_over(&job, &shelf), step == Step::Done, "{step:?}");
        if let Some(led) = led {
            let says = if step == Step::Left { SAYS } else { IN_THE_BROWSER };
            assert_eq!(said(std::slice::from_ref(&led)), [("Tailscale is installed", says)]);
            let button = led.button.unwrap();
            assert_eq!(
                (button.label.as_str(), button.act),
                ("Sign in", Act::BeginStep(app("tailscale")))
            );
        }
    }
    at(&mut shelf, &app("tailscale"), Step::Left);
    let without = JobView {
        next: None,
        ..job.clone()
    };
    for other in [that_leaves_a_step(How::Failed), without] {
        assert_eq!(elsewhere(&other, &shelf), None);
    }
    assert_eq!(step_left_by(&job, &super::shelf()), None, "it is gone again");
}

#[test]
fn a_setup_that_was_cut_off_leads_to_finishing_it_from_every_other_page_while_it_is_left() {
    const WHY: &str = "The service did not start.";
    for (doing, how, is_left, is_led) in [
        (Doing::Install, How::Failed, true, true),
        (Doing::Install, How::CutShort, true, true),
        (Doing::Install, How::Failed, false, false),
        (Doing::Remove, How::Failed, true, false),
    ] {
        let mut shelf = with_tailscale(|item| item.packages.push("client".into()));
        with_packages(&mut shelf, vec![row("tailscale"), row("client")]);
        shelf.take(measured(is_left));
        shelf.take(Reading::Network { online: false });
        let told = elsewhere(&the_job(doing, how, Some(WHY)), &shelf).unwrap();
        assert_eq!((told.words.as_str(), told.sign), (WHY, Sign::Alert));
        assert!(told.printed.is_some());
        assert_eq!(told.title == "Tailscale isn't fully set up", is_led, "{}", told.title);
        assert_eq!(told.button.is_some(), is_led, "{doing:?} {how:?} {is_left}");
        if let Some(finish) = told.button {
            assert_eq!(
                (finish.label.as_str(), &finish.act, &finish.blocked),
                ("Finish setup", &to_install(&app("tailscale"), None), &None)
            );
            with_packages(&mut shelf, vec![row("tailscale")]);
            let told = elsewhere(&the_job(doing, how, Some(WHY)), &shelf).unwrap();
            assert!(told.button.unwrap().blocked.is_some(), "a package has to be fetched");
        }
    }
    let mut shelf = with_tailscale(|_| {});
    shelf.take(measured(true));
    let no = the_job(Doing::Install, How::CalledOff, Some("The answer was no."));
    assert_eq!(elsewhere(&no, &shelf), None, "the person knows");
    let mut shelf = with_tailscale(|item| item.revision = None);
    shelf.take(measured(true));
    let told = elsewhere(&the_job(Doing::Install, How::Failed, Some(WHY)), &shelf).unwrap();
    assert_eq!(told.button, None, "nothing can finish it");
}

#[test]
fn an_app_that_its_page_was_told_is_gone_has_nothing_left_to_do_anywhere_before_the_lists_know() {
    for (is_unfinished, step) in [
        (true, Step::Left),
        (false, Step::Left),
        (false, Step::Beginning),
        (false, Step::InTheBrowser),
    ] {
        let mut shelf = with_tailscale(|_| {});
        shelf.take(measured(is_unfinished));
        at(&mut shelf, &app("tailscale"), step);
        let job = that_leaves_a_step(How::Done);
        assert!(elsewhere(&job, &shelf).is_some(), "{is_unfinished} {step:?}");
        let shown = page_with(&shelf, |app| {
            app.installed = false;
            setup(app).unfinished = is_unfinished;
        });
        assert_eq!(labels(&shown.head), ["Remove…"], "{is_unfinished} {step:?}");
        assert_eq!(shown.panels, [], "{is_unfinished} {step:?}");
        let Loaded::Ready(Details::App(gone)) = told(&app("tailscale"), |app| app.installed = false) else {
            panic!("Tailscale is an app of the catalog");
        };
        shelf.learn(&gone);
        assert_eq!(elsewhere(&job, &shelf), None, "{is_unfinished} {step:?}");
    }
    let mut shelf = with_tailscale(|item| item.opens = Some("tailscale.desktop".into()));
    shelf.take(measured(false));
    let Head::Buttons(buttons) = page_with(&shelf, |app| app.installed = false).head else {
        panic!("no job runs");
    };
    assert_eq!(
        buttons[0].look,
        Look::Plain,
        "the lists can also be the first to know that it is there"
    );
}

#[test]
fn a_setup_that_is_not_done_is_told_in_the_list_of_installed_apps() {
    let mut shelf = with_tailscale(|_| {});
    for (setup_unfinished, line) in [
        (false, "From Void · 1.106.4"),
        (true, "From Void · 1.106.4 · Not fully set up"),
    ] {
        shelf.take(measured(setup_unfinished));
        let tailscale = shelf.item(&app("tailscale")).unwrap();
        assert_eq!(installed::line_with_setup(&tailscale, &shelf), line);
    }
    let there = shelf.catalog.clone();
    let mut apps = there.clone();
    for app in &mut apps {
        app.state = State::NotInstalled;
    }
    for apps in [apps, there] {
        let warnings = Vec::new();
        shelf.take(Reading::Catalog { apps, warnings });
    }
    let tailscale = shelf.item(&app("tailscale")).unwrap();
    assert_eq!(shelf.has_setup_left(&tailscale), None, "it is another install");
}

#[test]
fn a_void_app_is_listed_at_the_version_of_its_package_whatever_was_measured_before() {
    let mut shelf = with_tailscale(|_| {});
    let line = |shelf: &Shelf| installed::line(&shelf.item(&app("tailscale")).unwrap());
    assert_eq!(line(&shelf), "From Void · 1.106.4", "nothing is measured yet");
    shelf.take(measured(false));
    for version in ["1.108.0_2", "1.107.1_1"] {
        let updated = SystemRow {
            version: version.into(),
            ..row("tailscale")
        };
        with_packages(&mut shelf, vec![updated]);
        let shown = format!("From Void · {}", version.split_once('_').unwrap().0);
        assert_eq!(line(&shelf), shown);
        shelf.take(measured(false));
        assert_eq!(line(&shelf), shown, "what is measured is older");
    }
}

fn engine(is_installed: bool) -> Shelf {
    let mut shelf = shelf();
    let mut apps = shelf.catalog.clone();
    apps.push(AppItem {
        id: app("engine"),
        name: "Engine".into(),
        from: From::Void,
        mine: Mine::No,
        state: if is_installed {
            State::Installed
        } else {
            State::NotInstalled
        },
        packages: names(&["engine", "client"]),
        ..sample::own_recipe()
    });
    let warnings = Vec::new();
    shelf.take(Reading::Catalog { apps, warnings });
    let mut rows = vec![row("client")];
    let mut client = shelf.item(&package("krita")).unwrap();
    client.id = package("client");
    client.name = "Client".into();
    client.opens = Some("client.desktop".into());
    if is_installed {
        rows.push(row("engine"));
    }
    let there = InstalledPackages {
        rows,
        apps: vec![client],
        ..InstalledPackages::default()
    };
    shelf.take(Reading::Packages(Loaded::Ready(there)));
    shelf
}

#[test]
fn an_app_that_is_not_installed_hides_none_of_the_packages_the_person_installed_themselves() {
    let without = engine(false);
    let names = |shelf: &Shelf| -> Vec<String> { installed::apps(shelf).iter().map(|app| app.name.clone()).collect() };
    assert!(names(&without).contains(&"Client".into()));
    let found = search(&without, "client", 9);
    assert!(found.apps.iter().any(|app| app.id == package("client")));
    let remove = remove_package_button(without.package("client").unwrap(), &without).unwrap();
    assert_eq!(remove.act, Act::Go(Route::Remove(package("client"))));
    assert_eq!(without.stand_in(&package("client")), package("client"));
    assert_eq!(
        without.stand_in(&package("engine")),
        app("engine"),
        "its own package is the app"
    );

    let with = engine(true);
    assert!(!names(&with).contains(&"Client".into()) && names(&with).contains(&"Engine".into()));
    assert_eq!(with.stand_in(&package("client")), app("engine"));
}

#[test]
fn the_package_of_a_void_app_is_installed_as_the_app_from_the_list_of_all_packages() {
    let shelf = shelf();
    let RowEnd::Button(install) = package_end("tailscale", &shelf) else {
        panic!("it can be installed");
    };
    assert_eq!(
        (install.name.as_str(), &install.act),
        ("Install Tailscale", &to_install(&app("tailscale"), None))
    );
    let there = with_tailscale(|_| {});
    assert_eq!(package_end("tailscale", &there), RowEnd::Installed);
    assert_eq!(
        row_end(&there.item(&app("tailscale")).unwrap(), &there),
        RowEnd::Installed
    );
}

#[test]
fn a_removal_names_what_needs_an_app_or_a_package_and_only_a_package_says_which_apps_it_has() {
    let machine = Scripted::new(Path::new(""));
    let there = sample::packages_with(&["calibre"], Path::new(""));
    machine.set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    let calibre = shelf_of(&machine);
    for (shelf, id, details, says) in [
        (
            with_tailscale(|_| {}),
            app("tailscale"),
            told(&app("tailscale"), |app| {
                app.installed = true;
                app.removes_packages = names(&["tailscale"]);
            }),
            "Removes the Void package tailscale.",
        ),
        (
            calibre,
            package("calibre"),
            machine.show(&package("calibre"), false).into(),
            "It has Calibre, E-book editor, E-book viewer and LRF viewer.",
        ),
    ] {
        let mut item = shelf.item(&id).unwrap();
        let asked = question(&item, &details, false, &shelf);
        assert!(asked.notes.iter().any(|note| note == says), "{:?}", asked.notes);
        assert_eq!(asked.blocked, None);
        let mut details = details;
        if let Loaded::Ready(Details::App(app)) = &mut details {
            setup(app).needed_by = names(&["mesh"]);
        } else {
            item.needed_by = names(&["mesh"]);
        }
        let asked = question(&item, &details, false, &shelf);
        assert_eq!(
            (asked.blocked.as_deref(), asked.notes),
            (Some("mesh needs it."), vec![]),
            "{id:?}"
        );
        let shown = page(&item, &details, &shelf);
        assert_eq!(facts(&shown).last(), Some(&("Stays", "mesh needs it")), "{id:?}");
        assert!(!labels(&shown.head).contains(&"Remove…"), "{id:?}");
    }
}

fn any_step() -> impl Strategy<Value = Option<Step>> {
    prop::option::of(prop::sample::select(vec![
        Step::NotKnown,
        Step::Left,
        Step::Beginning,
        Step::InTheBrowser,
        Step::Done,
    ]))
}

fn the_one_that_leads(panel: Option<&Panel>, head: &Head) -> [Option<crate::model::page::Button>; 2] {
    let leads = |button: &&crate::model::page::Button| matches!(button.act, Act::Install { .. } | Act::BeginStep(_));
    let Head::Buttons(buttons) = head else {
        panic!("no job of its own runs");
    };
    [
        panel.and_then(|panel| panel.button.clone()),
        buttons.iter().find(leads).cloned(),
    ]
}

proptest! {
    #[test]
    fn every_other_page_leads_on_with_the_button_of_the_app_s_own_page_whatever_changed_since_the_install(
        [is_unfinished, misses_one, online, runs] in any::<[bool; 4]>(),
        step in any_step(),
        how in prop::sample::select(vec![How::Done, How::Failed, How::CutShort]),
    ) {
        let mut shelf = with_tailscale(|item| item.packages.push("client".into()));
        let rows = if misses_one { vec![row("tailscale")] } else { vec![row("tailscale"), row("client")] };
        with_packages(&mut shelf, rows);
        shelf.take(measured(is_unfinished));
        shelf.take(Reading::Network { online });
        let running = runs.then(sample::installing);
        shelf.take(Reading::Job { app: running, updating: None });
        if let Some(step) = step {
            at(&mut shelf, &app("tailscale"), step);
        }
        let job = match how {
            How::Done => that_leaves_a_step(how),
            _ => the_job(Doing::Install, how, Some("No.")),
        };
        let line = elsewhere(&job, &shelf);
        let shown = page_with(&shelf, |app| {
            setup(app).unfinished = is_unfinished;
            app.missing_packages = names(if misses_one { &["client"] } else { &[] });
        });
        let [there, own] = the_one_that_leads(line.as_ref(), &shown.head);
        prop_assert_eq!(&there, &own.filter(|own| own.label == "Finish setup" || how == How::Done));
        if let Some(there) = there {
            prop_assert_eq!(there.label == "Finish setup", is_unfinished);
            prop_assert_eq!(line.unwrap().title.ends_with("fully set up"), is_unfinished);
        }
        prop_assert_eq!(is_over(&job, &shelf), how == How::Done && step == Some(Step::Done) && !is_unfinished);
    }

    #[test]
    fn only_the_answer_to_the_newest_question_about_an_install_is_heard_and_one_status_is_asked_at_a_time(
        acts in prop::collection::vec((0..4_usize, any::<prop::sample::Index>(), any::<Option<bool>>()), 0..40),
    ) {
        let id = app("tailscale");
        let mut shelf = with_tailscale(|_| {});
        let mut asked: Vec<(crate::model::step::Question, bool)> = Vec::new();
        let mut newest = None;
        for (act, which, is_done) in acts {
            match act {
                0 => {
                    let question = shelf.ask(&id);
                    prop_assert_eq!(question.is_some(), newest.is_none());
                    asked.extend(question.map(|question| (question, false)));
                    newest = newest.or(Some(asked.len() - 1));
                }
                1 => {
                    let is_begun = newest.is_some_and(|at: usize| asked[at].1);
                    let question = shelf.begin(&id);
                    prop_assert_eq!(question.is_none(), is_begun);
                    if let Some(question) = question {
                        asked.push((question, true));
                        newest = Some(asked.len() - 1);
                    }
                }
                2 if !asked.is_empty() => {
                    let at = which.index(asked.len());
                    let before = shelf.clone();
                    let heard = shelf.hear(&asked[at].0, is_done);
                    prop_assert_eq!(heard.is_some(), newest == Some(at));
                    if heard.is_some() {
                        newest = None;
                        prop_assert_eq!(shelf.step(&id) == Some(Step::Done), is_done == Some(true));
                    } else {
                        prop_assert!(shelf == before, "a late answer changes nothing");
                    }
                }
                2 => {}
                _ => {
                    let (apps, warnings) = (shelf.catalog.clone(), Vec::new());
                    shelf.take(Reading::Catalog { apps: Vec::new(), warnings: Vec::new() });
                    prop_assert_eq!((shelf.ask(&id), shelf.begin(&id)), (None, None), "it is not there");
                    shelf.take(Reading::Catalog { apps, warnings });
                    prop_assert_eq!(shelf.step(&id), None);
                    newest = None;
                }
            }
            prop_assert_eq!(shelf.waits_for_an_answer(&id), newest.is_some());
        }
    }

    #[test]
    fn an_installed_void_app_has_one_thing_to_do_first_and_says_why(
        [is_unfinished, has_next, opens, has_recipe, online, runs, is_needed] in any::<[bool; 7]>(),
        step in any_step(),
        ended in prop::option::of(prop::sample::select(vec![How::Done, How::CalledOff, How::Failed, How::CutShort])),
        doing in prop::sample::select(vec![Doing::Install, Doing::Remove]),
    ) {
        let mut shelf = with_tailscale(|item| {
            item.opens = opens.then(|| "tailscale.desktop".into());
            item.revision.take_if(|_| !has_recipe);
            item.next.take_if(|_| !has_next);
        });
        shelf.take(Reading::Network { online });
        let app = match ended {
            Some(how) => Some(the_job(doing, how, (how != How::Done).then_some("No."))),
            None => runs.then(sample::installing),
        };
        shelf.take(Reading::Job { app, updating: None });
        if let Some(step) = step {
            at(&mut shelf, &super::app("tailscale"), step);
        }
        let shown = page_with(&shelf, |app| {
            setup(app).unfinished = is_unfinished;
            if is_needed {
                setup(app).needed_by = names(&["mesh"]);
            }
        });
        let Head::Buttons(buttons) = &shown.head else {
            panic!("no job of its own runs");
        };
        let first: Vec<_> = buttons.iter().filter(|button| button.look == Look::Primary).collect();
        prop_assert!(first.len() <= 1);
        prop_assert!(first.iter().all(|first| *first == &buttons[0]));
        prop_assert!(buttons.iter().all(|button| button.name.starts_with(button.label.trim_end_matches('…'))));
        let can_finish = is_unfinished && has_recipe;
        prop_assert_eq!(buttons.iter().any(|button| button.label == "Finish setup"), can_finish);
        prop_assert_eq!(shown.panels.iter().any(|panel| panel.title.ends_with("fully set up")), can_finish);
        let asks = !is_unfinished && has_next && step.is_some_and(|step| !matches!(step, Step::NotKnown | Step::Done));
        prop_assert_eq!(buttons.iter().any(|button| button.label == "Sign in"), asks);
        prop_assert_eq!(shown.panels.iter().any(|panel| panel.sign == Sign::Done), asks);
        prop_assert_eq!(buttons.iter().any(|button| button.label == "Remove…"), !is_needed);
        for button in buttons {
            let is_free = matches!(button.act, Act::Open(_) | Act::BeginStep(_));
            prop_assert!(!shelf.is_busy() || is_free || button.blocked.is_some(), "{:?}", button);
        }
    }

    #[test]
    fn the_buttons_beside_a_name_have_one_order_whatever_the_item_is(
        id in prop::sample::select(vec![app("tailscale"), app("slack"), package("calibre")]),
        state in prop::sample::select(vec![
            State::NotKnown, State::NotInstalled, State::Installed, State::UpdateReady, State::FilesMissing,
        ]),
        step in any_step(),
        [is_unfinished, has_next, opens, is_needed, is_own] in any::<[bool; 5]>(),
    ) {
        let has_no_files = state == State::FilesMissing;
        prop_assume!(!has_no_files || id == app("slack"));
        let machine = Scripted::new(Path::new(""));
        let there = sample::packages_with(&["calibre"], Path::new(""));
        machine.set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
        let mut shelf = shelf_of(&machine);
        let is_there = matches!(state, State::Installed | State::UpdateReady);
        let next = has_next.then(|| NextStep { label: "Sign in".into(), says: SAYS.into() });
        let mut apps = shelf.catalog.clone();
        for app in apps.iter_mut().filter(|app| app.id == id && is_there) {
            (app.state, app.next) = (State::Installed, next.clone());
        }
        shelf.take(Reading::Catalog { apps, warnings: Vec::new() });
        if let Some(step) = step {
            at(&mut shelf, &id, step);
        }
        let is_a_package = matches!(id, ItemId::Package(_));
        let needed_by = names(if is_needed { &["mesh"] } else { &[] });
        let entry = String::from(if is_a_package { "calibre-gui.desktop" } else { "app.desktop" });
        let item = AppItem {
            state,
            needed_by: needed_by.clone(),
            opens: (opens && !is_a_package && !has_no_files).then(|| entry.clone()),
            mine: if is_own && id == app("slack") { Mine::Own { replaces_shipped: false } } else { Mine::No },
            next: next.filter(|_| !is_a_package),
            ..shelf.item(&id).unwrap()
        };
        let details = match machine.show(&id, false) {
            Ok(Details::Package(mut told)) => {
                told.opens.retain(|open| opens && *open == entry);
                Loaded::Ready(Details::Package(told))
            }
            _ => told(&id, |app| {
                app.installed = is_there;
                let setup = app.setup.get_or_insert_default();
                (setup.unfinished, setup.needed_by) = (is_unfinished, needed_by);
            }),
        };
        let is_left = matches!(step, Some(Step::Left | Step::Beginning | Step::InTheBrowser));
        let expected = [
            ("Install", state == State::NotInstalled || has_no_files),
            ("Discard recipe", state == State::NotInstalled && item.mine != Mine::No),
            ("Finish setup", is_there && is_unfinished && !is_a_package),
            ("Sign in", is_there && !is_unfinished && has_next && is_left && !is_a_package),
            ("Update", state == State::UpdateReady && id == app("slack")),
            ("Open", is_there && opens),
            ("Remove…", (is_there || has_no_files) && !is_needed),
        ];
        let expected: Vec<&str> = expected.iter().filter(|(_, is_shown)| *is_shown).map(|(label, _)| *label).collect();
        let shown = page(&item, &details, &shelf);
        prop_assert_eq!(labels(&shown.head), expected);
        let Head::Buttons(buttons) = &shown.head else {
            panic!("no job runs");
        };
        prop_assert!(buttons.iter().skip(1).all(|button| button.look != Look::Primary), "{:?}", buttons);
        let is_not_known = is_there && item.next.is_some() && matches!(step, None | Some(Step::NotKnown));
        let before = page(&item, &Loaded::Loading, &shelf).head;
        for (head, is_read) in [(&shown.head, true), (&before, false)] {
            let Head::Buttons(buttons) = head else {
                panic!("no job runs");
            };
            let has_a_first = buttons.iter().any(|button| button.look == Look::Primary);
            let is_open = is_not_known && !(is_read && is_unfinished);
            prop_assert!(!(is_open && has_a_first), "what is left is not known: {buttons:?}");
        }
    }

    #[test]
    fn a_package_leads_to_the_app_that_is_made_of_it_and_is_itself_beside_a_makers_release(
        apps in prop::collection::vec((prop::collection::vec("[a-d]", 1..4), any::<[bool; 2]>()), 0..5),
        there in prop::collection::btree_set("[a-d]", 0..5),
        asked in "[a-d]",
    ) {
        let mut shelf = Shelf::default();
        with_packages(&mut shelf, there.iter().map(|name| row(name)).collect());
        shelf.catalog = apps
            .into_iter()
            .enumerate()
            .map(|(at, (packages, [is_there, is_of_void]))| AppItem {
                id: app(&format!("app{at}")),
                name: format!("App {at}"),
                from: if is_of_void { From::Void } else { From::Maker("Maker".into()) },
                state: if is_there { State::Installed } else { State::NotInstalled },
                packages,
                ..sample::own_recipe()
            })
            .collect();
        let stands_for = |app: &&AppItem| {
            let of_it = if app.is_installed() { &app.packages[..] } else { &app.packages[..1] };
            of_it.contains(&asked)
        };
        let (made_of_it, releases): (Vec<_>, Vec<_>) =
            shelf.catalog.iter().filter(stands_for).partition(|app| app.from == From::Void);
        let id = package(&asked);
        let leads_to = shelf.stand_in(&id);
        let row_of = shelf.app_of(&asked).map(|app| &app.id);
        if made_of_it.is_empty() {
            prop_assert_eq!(&leads_to, &id);
            prop_assert_eq!(row_of.is_some(), !releases.is_empty());
        } else {
            prop_assert_eq!(row_of, Some(&leads_to));
            let found = shelf.item(&leads_to).unwrap();
            prop_assert!(made_of_it.contains(&&found));
            let is_ones_own = made_of_it.iter().any(|app| app.packages[0] == asked);
            prop_assert!(!is_ones_own || found.packages[0] == asked, "its own app comes first");
        }
        match package_end(&asked, &shelf) {
            RowEnd::Button(install) => {
                prop_assert!(!there.contains(&asked));
                prop_assert_eq!(&install.act, &to_install(&leads_to, None));
                let named = shelf.item(&leads_to).map_or_else(|| asked.clone(), |app| app.label());
                prop_assert_eq!(install.name, format!("Install {named}"));
            }
            end => prop_assert_eq!(end, if there.contains(&asked) { RowEnd::Installed } else { RowEnd::Nothing }),
        }
        let removes = shelf.package(&asked).and_then(|row| remove_package_button(row, &shelf));
        let can_go = there.contains(&asked) && shelf.item(&leads_to).is_some_and(|item| item.is_installed());
        prop_assert_eq!(removes.map(|remove| remove.act), can_go.then_some(Act::Go(Route::Remove(leads_to))));
    }
}
