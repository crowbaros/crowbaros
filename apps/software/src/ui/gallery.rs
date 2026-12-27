// SPDX-License-Identifier: MIT
//! The scenes of the design's pictures, and the states beside them, for drawing
//! them with no real machine behind the window. Built only with `--features gallery`.

mod setup;

use super::Software;
use super::updates::{Calls, Updates};
use chrono::{Local, NaiveTime};
use crowbar_actions::job::Jobs;
use crowbar_actions::software::updates::ReadyUpdates;
use crowbar_actions::vendor_apps::recipe::Group;
use crowbar_ui::crowbar_theme::{builtin_themes, typography::TextSize};
use crowbar_ui::{UiPalette, sync_component_theme};
use crowbar_vendor_apps::{LookedUp, Website};
use crowbaros_software::model::act::{Act, FormAct, Listed, Route, Tab};
use crowbaros_software::model::agent::{Asked, Went};
use crowbaros_software::model::failure;
use crowbaros_software::model::item::{ItemId, Mine, State};
use crowbaros_software::model::job::{Doing, Ended, How, JobView, Underway};
use crowbaros_software::model::links::Opening;
use crowbaros_software::model::page::Details;
use crowbaros_software::model::shelf::{Loaded, Part, Reading};
use crowbaros_software::sample::{self, scripted::Scripted, updates};
use gpui::{AppContext, Context, Window};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CALENDAR: &str = "calendar.google.com";
const NOT_ENCRYPTED: &str = "http://example.org";
const DISCORD: &str = "discord.com/app";
const PRINTER: &str = "printer.home.arpa";
const DISK_IS_FULL: &str = "ERROR: Transaction aborted due to insufficient disk space (need 214KB, got 96KB free).";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) scene: String,
    pub(crate) is_light: bool,
    pub(crate) text: Option<TextSize>,
    pub(crate) icons: PathBuf,
}

pub(crate) const SCENES: [&str; 60] = [
    "discover",
    "search",
    "no-match",
    "own-recipe",
    "found-by-agent",
    "shared-site",
    "changed-recipe",
    "moved-release",
    "agent-not-ready",
    "agent-asked",
    "app-page",
    "installing",
    "updates",
    "updating",
    "update-result",
    "update-stopped",
    "up-to-date",
    "app-updated-alone",
    "held-app",
    "updates-and-held-app",
    "installed",
    "remove",
    "system-packages",
    "offline",
    "install-failed",
    "failure-details",
    "removing",
    "nothing-installed",
    "void-away",
    "package",
    "all-of-void",
    "update-under-way",
    "packages-away",
    "failed-and-offline",
    "discover-chat",
    "web-app",
    "own-website",
    "remove-web-app",
    "search-named",
    "named-package",
    "collection",
    "added-collection",
    "added-collection-found",
    "remove-named",
    "installed-named",
    "web-apps",
    "own-web-apps",
    "add-website",
    "website-empty",
    "website-typed",
    "website-looking",
    "website-refused",
    "website-known",
    "website-unread",
    "website-adding",
    "website-failed",
    "website-offered",
    "goes-back",
    "goes-back-app",
    "goes-back-remove",
];

impl Picture {
    pub(crate) fn read(args: &[String]) -> Result<Self, String> {
        let mut args = args.iter();
        let scenes = SCENES.iter().chain(&setup::SCENES).copied();
        let scene = args
            .next()
            .filter(|scene| scenes.clone().any(|known| known == scene.as_str()));
        let mut picture = Self {
            scene: scene
                .ok_or_else(|| format!("name one of: {}", Vec::from_iter(scenes).join(", ")))?
                .clone(),
            is_light: false,
            text: None,
            icons: PathBuf::new(),
        };
        while let Some(arg) = args.next() {
            match (arg.as_str(), arg.as_str() == "--light") {
                (_, true) => picture.is_light = true,
                ("--text", _) => {
                    let px = args.next().and_then(|px| px.parse().ok()).and_then(TextSize::new);
                    picture.text = Some(px.ok_or("--text takes a text size, 11 to 20")?);
                }
                ("--icons", _) => picture.icons = args.next().ok_or("--icons takes a folder")?.into(),
                _ => return Err(format!("unknown argument {arg}")),
            }
        }
        Ok(picture)
    }

    fn palette(&self) -> (UiPalette, Option<u32>) {
        let id = if self.is_light {
            "nullkeel-light"
        } else {
            "nullkeel-dark"
        };
        let theme = builtin_themes().into_iter().find(|theme| theme.id == id);
        let agent = theme.as_ref().map(|theme| theme.colors.agent());
        let palette = theme.map_or_else(UiPalette::default, |theme| UiPalette::from_theme(&theme));
        (palette.with_text_size(self.text.unwrap_or_default()), agent)
    }
}

fn today_at(hour: u32, minute: u32) -> u64 {
    NaiveTime::from_hms_opt(hour, minute, 0)
        .and_then(|time| Local::now().with_time(time).single())
        .and_then(|time| u64::try_from(time.timestamp()).ok())
        .unwrap_or_default()
}

fn ready(scene: &str) -> ReadyUpdates {
    match scene {
        "update-result" => updates::left(today_at(14, 40)),
        "up-to-date" => ReadyUpdates {
            checked_at: today_at(15, 5),
            ..ReadyUpdates::default()
        },
        "app-updated-alone" => {
            let mut ready = updates::ready(today_at(14, 40));
            ready.apps.extend(updates::alone());
            ready
        }
        "held-app" => ReadyUpdates {
            checked_at: today_at(15, 5),
            held: updates::held(),
            ..ReadyUpdates::default()
        },
        "updates-and-held-app" => ReadyUpdates {
            held: updates::held(),
            ..updates::ready(today_at(14, 40))
        },
        _ => updates::ready(today_at(14, 40)),
    }
}

fn machine(scene: &str, icons: &Path) -> Scripted {
    let machine = Scripted::new(icons);
    machine.set(Part::Updates, Reading::Updates(ready(scene)));
    match scene {
        "installing" => machine.set(
            Part::Job,
            Reading::Job {
                app: Some(sample::installing()),
                updating: None,
            },
        ),
        "updating" | "update-under-way" => machine.set(
            Part::Job,
            Reading::Job {
                app: None,
                updating: Some(Underway {
                    stage: "Downloading",
                    percent: Some(53),
                }),
            },
        ),
        "own-recipe" => {
            let mut apps = sample::catalog(icons);
            apps.push(sample::own_recipe());
            for ghostty in apps.iter_mut().filter(|item| item.id == sample::app("ghostty")) {
                ghostty.mine = Mine::Own { replaces_shipped: true };
            }
            machine.set(
                Part::Catalog,
                Reading::Catalog {
                    apps,
                    warnings: Vec::new(),
                },
            );
        }
        "found-by-agent" | "shared-site" | "changed-recipe" | "moved-release" | "held-app" | "updates-and-held-app" => {
            let mut found = sample::found_by_the_agent();
            if scene == "shared-site" {
                machine.say(found.id.clone(), Ok(sample::from_a_shared_site()));
            }
            let held = match scene {
                "changed-recipe" => Some(sample::with_a_changed_recipe()),
                "moved-release" | "held-app" | "updates-and-held-app" => Some(sample::with_a_moved_release()),
                _ => None,
            };
            if let Some(held) = held {
                found.state = State::Installed;
                found.opens = Some("localsend.desktop".into());
                machine.say(found.id.clone(), Ok(held));
            }
            let mut apps = sample::catalog(icons);
            apps.push(found);
            let warnings = Vec::new();
            machine.set(Part::Catalog, Reading::Catalog { apps, warnings });
        }
        "own-website" | "own-web-apps" => {
            let mut apps = sample::catalog(icons);
            apps.push(sample::own_website());
            let warnings = Vec::new();
            machine.set(Part::Catalog, Reading::Catalog { apps, warnings });
        }
        "add-website" | "website-adding" | "website-failed" => {
            let site = sample::website(icons);
            machine.has_site(CALENDAR, vec![Ok(LookedUp::New(site))]);
            if scene != "add-website" {
                let app = Some(job(scene));
                machine.set(Part::Job, Reading::Job { app, updating: None });
            }
        }
        "website-looking" => {
            let mut site = sample::website(icons);
            site.icon = None;
            machine.finds_later(CALENDAR, vec![Ok(LookedUp::Reading(site))]);
        }
        "website-refused" => {
            let why = "A web app needs an address that starts with https://. This one isn't encrypted.";
            machine.has_site(NOT_ENCRYPTED, vec![Err(why.into())]);
        }
        "website-known" => {
            let name = "discord".into();
            machine.has_site(DISCORD, vec![Ok(LookedUp::Known { name })]);
        }
        "website-unread" => {
            let site = Website {
                address: "https://printer.home.arpa/".into(),
                name: "Home Printer".into(),
                icon: None,
                unread: Some("It is on a private network, where CrowbarOS reads no page by itself.".into()),
            };
            machine.has_site(PRINTER, vec![Ok(LookedUp::New(site))]);
        }
        "install-failed" | "failure-details" | "removing" => machine.set(
            Part::Job,
            Reading::Job {
                app: Some(job(scene)),
                updating: None,
            },
        ),
        "nothing-installed" => {
            let mut apps = sample::catalog(icons);
            for app in &mut apps {
                app.state = State::NotInstalled;
            }
            machine.set(
                Part::Catalog,
                Reading::Catalog {
                    apps,
                    warnings: vec!["The recipe zoom cannot be read.".into()],
                },
            );
        }
        "void-away" => machine.set(
            Part::Void,
            Reading::Void(Loaded::Failed("Void's packages can't be searched right now.".into())),
        ),
        "package" => {
            let id = ItemId::Package("mesa".into());
            let before = "26.2.8_1";
            let mut there = sample::packages();
            for row in there.rows.iter_mut().filter(|row| row.name == id.name()) {
                row.version = before.into();
            }
            machine.set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
            if let Some(Details::Package(mut mesa)) = sample::details(&id) {
                mesa.package.version = before.into();
                mesa.package.installed_version = Some(before.into());
                machine.say(id, Ok(Details::Package(mesa)));
            }
        }
        "search-named" => machine.set(
            Part::Catalog,
            Reading::Catalog {
                apps: Vec::new(),
                warnings: Vec::new(),
            },
        ),
        "added-collection" | "added-collection-found" | "remove-named" | "installed-named" => {
            let there = sample::packages_with(&["cups", "krita", "nvidia", "puzzles"], icons);
            machine.set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
        }
        "offline" => machine.set(Part::Network, Reading::Network { online: false }),
        "packages-away" => machine.set(
            Part::Packages,
            Reading::Packages(Loaded::Failed("The installed packages can't be read right now.".into())),
        ),
        "failed-and-offline" => {
            machine.set(Part::Network, Reading::Network { online: false });
            machine.set(
                Part::Job,
                Reading::Job {
                    app: Some(job(scene)),
                    updating: None,
                },
            );
        }
        _ if setup::SCENES.contains(&scene) => setup::pose(scene, &machine, icons),
        _ => {}
    }
    machine
}

fn job(scene: &str) -> JobView {
    if scene == "website-adding" {
        return sample::adding();
    }
    if scene == "website-failed" {
        return JobView {
            ended: Some(Ended {
                how: How::Failed,
                why: Some(failure::why("No space left on device", "")),
                notes: Vec::new(),
                printed: Some("No space left on device".into()),
            }),
            ..sample::adding()
        };
    }
    if scene == "removing" {
        return JobView {
            item: sample::app("google-chrome"),
            name: "Google Chrome".into(),
            doing: Doing::Remove,
            stage: "Removing",
            percent: None,
            can_stop: false,
            ..sample::installing()
        };
    }
    JobView {
        ended: Some(Ended {
            how: How::Failed,
            why: Some(failure::why(DISK_IS_FULL, "")),
            notes: Vec::new(),
            printed: Some(format!("Asking for 1 root act...\n{DISK_IS_FULL}")),
        }),
        ..sample::installing()
    }
}

fn typed(scene: &str) -> Option<&'static str> {
    match scene {
        "add-website" | "website-typed" | "website-looking" | "website-adding" | "website-failed" => Some(CALENDAR),
        "website-refused" => Some(NOT_ENCRYPTED),
        "website-known" => Some(DISCORD),
        "website-unread" => Some(PRINTER),
        _ => None,
    }
}

fn route(scene: &str) -> Route {
    let app = |name| ItemId::App(String::from(name));
    match scene {
        "app-page" | "installing" | "install-failed" | "failure-details" => Route::Item(app("spotify")),
        "goes-back-app" => Route::Item(app("kdenlive")),
        "goes-back-remove" => Route::Remove(app("signal")),
        "own-recipe" | "found-by-agent" | "shared-site" | "changed-recipe" | "moved-release" => {
            Route::Item(app("localsend"))
        }
        "web-apps" | "own-web-apps" => Route::Discover(Some(Tab::WebApps)),
        "website-empty" => Route::Website,
        "discover-chat" => Route::Discover(Some(Tab::Group(Group::Chat))),
        "web-app" => Route::Item(app("discord")),
        "own-website" => Route::Item(app("website-news.ycombinator.com")),
        "remove" => Route::Remove(app("google-chrome")),
        "remove-web-app" => Route::Remove(app("linear")),
        "installed" | "installed-named" | "removing" | "nothing-installed" | "failed-and-offline" => Route::Installed,
        "packages-away" => Route::Item(ItemId::Package("git".into())),
        "package" => Route::Item(ItemId::Package("mesa".into())),
        "named-package" => Route::Item(ItemId::Package("calibre".into())),
        "collection" | "added-collection" => Route::Item(ItemId::Package("puzzles".into())),
        "remove-named" => Route::Remove(ItemId::Package("nvidia".into())),
        "all-of-void" => Route::System(Listed::AllOfVoid),
        "system-packages" => Route::System(Listed::Installed),
        _ if setup::SCENES.contains(&scene) => setup::route(scene),
        _ => Route::Discover(None),
    }
}

pub(crate) fn window(picture: &Picture, w: &mut Window, cx: &mut Context<Software>) -> Software {
    let scene = picture.scene.as_str();
    let jobs = Jobs::at(std::env::temp_dir().join("crowbaros-software-gallery"));
    let updates = cx.new(|cx| Updates::new(Calls::IDLE, Some(jobs), cx));
    let opening = Opening::At(route(scene));
    let mut software = Software::new(
        Arc::new(machine(scene, &picture.icons)),
        updates.clone(),
        opening,
        w,
        cx,
    );
    software.opened.are_details_open = scene == "failure-details";
    setup::pose_the_window(scene, &mut software);
    let (palette, agent) = picture.palette();
    sync_component_theme(palette, cx);
    software.pen.p = palette;
    software.pen.agent = agent.unwrap_or(software.pen.agent);
    let update = match scene {
        "updates" | "app-updated-alone" | "held-app" | "updates-and-held-app" => Some(None),
        "updating" => Some(Some(updates::Scene::Updating)),
        "update-result" => Some(Some(updates::Scene::Result)),
        "update-stopped" => Some(Some(updates::Scene::Stopped)),
        "up-to-date" => Some(Some(updates::Scene::UpToDate)),
        _ => None,
    };
    if let Some(update) = update {
        software.route = Route::Updates;
        let report = update.map(|scene| updates::report(scene, today_at(15, 5), today_at(15, 9)));
        let snapshots = if scene == "up-to-date" {
            &updates::SNAPSHOTS[..]
        } else {
            &[]
        };
        updates.update(cx, |page, cx| page.pose(report, ready(scene), snapshots, cx));
    }
    if scene.starts_with("goes-back") {
        updates.update(cx, |page, cx| page.pose_a_restore("before-work", cx));
    }
    updates.update(cx, |page, _| page.wear(palette));
    if let Some(address) = typed(scene) {
        software.act(Act::Form(FormAct::Begin(address.into())), w, cx);
        if scene == "website-typed" {
            software.site.update(cx, |site, cx| site.stop(w, cx));
        }
        return software;
    }
    let query = match scene {
        "search" => "notion",
        "void-away" => "spot",
        "no-match" | "agent-not-ready" | "agent-asked" => "localsend",
        "search-named" => "c",
        "added-collection-found" => "black box",
        "website-offered" => CALENDAR,
        _ => return software,
    };
    software.search.update(cx, |field, cx| field.set_value(query, w, cx));
    software.search_for(query.into(), w, cx);
    let asked = |went| Asked {
        is_asking: false,
        went: Some(went),
    };
    if scene == "agent-not-ready" {
        let why = "Lever is offline. Your words are in a draft in the Agent’s surface.";
        software
            .opened
            .asked
            .insert(query.into(), asked(Went::Waits(why.into())));
    }
    if scene == "agent-asked" {
        software.opened.asked.insert(query.into(), asked(Went::Sent));
    }
    software
}
