// SPDX-License-Identifier: MIT

use super::{app_entry, commands::devices, opened, test_model, windows};
use crate::{
    catalog::{AppEntry, Catalog},
    events::Event,
    handle_events,
    icons::Icons,
    launcher::{
        Launcher,
        items::{LauncherItem, entries},
        search::{Query, ranked},
        toggle, toggle_applications,
    },
    launcher_client::{ICON_EDGE, LauncherClient, Software},
    model::Model,
};
use crowbar_protocol::launcher::{AppOffer, LauncherUsage, MAX_SHELL_REQUEST_BYTES, SOFTWARE_DESKTOP, usage_token};
use gpui::{App, Entity, Role, TestAppContext, VisualTestContext, Window, px, size};
use serde_json::{Value, json};
use std::{cell::RefCell, os::unix::net::UnixListener, sync::Arc};

const DISK_USAGE: &str = "org.gnome.baobab.desktop";

fn offer(title: &str, line: &str, words: &str) -> AppOffer {
    let name = title.to_lowercase().replace(' ', "-");
    AppOffer {
        icon: format!("catalog:{name}"),
        name,
        title: title.into(),
        line: line.into(),
        words: words.into(),
        plate: false,
    }
}

fn catalog(apps: Vec<AppEntry>) -> Catalog {
    Catalog {
        apps,
        software: Software {
            offers: vec![
                offer("Spotify", "Music and podcasts", "audio songs"),
                offer("Google Chrome", "Google's web browser", "web internet"),
                offer("Zed", "Fast code editor", "ide programming"),
                offer("Cursor", "Code editor with AI", "ide programming"),
                offer(
                    "Visual Studio Code",
                    "Microsoft's code editor",
                    "ide programming vscode",
                ),
                offer("Ghostty", "Fast terminal", "console shell"),
                offer("Éditeur", "Notes", ""),
            ],
            removable: [DISK_USAGE.to_owned()].into(),
        },
        ..Default::default()
    }
}

fn learn(model: &Entity<Model>, catalog: Catalog, win: &mut VisualTestContext) {
    win.cx.update(|cx| {
        if handle_events(model, vec![Event::Apps(catalog)], cx) {
            cx.refresh_windows();
        }
    });
    win.run_until_parked();
}

fn model_of(win: &mut VisualTestContext) -> Entity<Model> {
    win.update(|w, cx| w.root::<Launcher>().unwrap().unwrap().read(cx).model.clone())
}

fn rows(win: &mut VisualTestContext) -> Vec<String> {
    let tree = crowbar_ui::assert_window_tree(win);
    let options = tree
        .controls
        .into_iter()
        .filter(|control| control.role == Role::ListBoxOption);
    options.map(|control| control.name).collect()
}

fn search(win: &mut VisualTestContext, text: &str) -> Vec<String> {
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input(text);
    win.run_until_parked();
    rows(win)
}

fn asks(rows: &[String]) -> bool {
    rows.first().is_some_and(|row| row.starts_with("Ask Agent"))
}

fn apps() -> Vec<AppEntry> {
    vec![
        app_entry("chromium.desktop", "Chromium"),
        app_entry(DISK_USAGE, "Disk Usage"),
    ]
}

#[gpui::test]
fn an_app_that_is_not_installed_is_offered_by_its_name_and_its_words_below_all_that_is(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    assert!(!rows(&mut win).iter().any(|row| row.starts_with("Install")));
    for typed in [
        "spotify",
        "Spotify",
        "spot",
        "install spotify",
        "Install Spotify",
        "install sp",
        "spotfiy",
    ] {
        let rows = search(&mut win, typed);
        assert_eq!(rows.last().unwrap(), "Install Spotify", "{typed}");
        assert_eq!(asks(&rows), typed == "spotfiy", "{typed}: {rows:?}");
    }
    assert_eq!(search(&mut win, "chrom"), ["Chromium", "Install Google Chrome"]);
    assert_eq!(search(&mut win, "chrome"), ["Install Google Chrome"]);
    let rows = search(&mut win, "programming");
    assert!(asks(&rows));
    assert_eq!(
        rows[rows.len() - 3..],
        ["Install Cursor", "Install Visual Studio Code", "Install Zed"]
    );
    for typed in [
        "s",
        "install",
        "install s",
        "podcasts",
        "not installed",
        "@spotify",
        "#spotify",
        ">spotify",
        ":spotify",
    ] {
        let rows = search(&mut win, typed);
        assert!(!rows.iter().any(|row| row.starts_with("Install")), "{typed}: {rows:?}");
    }
}

#[gpui::test]
fn an_offer_by_name_comes_before_matches_too_weak_to_answer_and_after_any_other(cx: &mut TestAppContext) {
    let mut settings = app_entry("com.example.Settings.desktop", "Agents");
    settings.keywords = "claude;gantry".into();
    let long = app_entry("long.desktop", "Fix the settings page so a long label can break");
    let (model, _, mut win) = opened(cx);
    let mut known = catalog(vec![settings, long]);
    known.software.offers.extend([
        offer("Slack", "Team chat", "messages"),
        offer("Claude Desktop", "Chat with Claude", "ai"),
    ]);
    learn(&model, known.clone(), &mut win);
    let (settings, long) = ("Agents", "Fix the settings page so a long label can break");
    assert_eq!(search(&mut win, "slack"), ["Install Slack", long]);
    assert_eq!(search(&mut win, "claude desktop"), ["Install Claude Desktop", settings]);
    let rows = search(&mut win, "gantry");
    assert!(asks(&rows) && rows[1] == settings, "{rows:?}");

    known.apps.push(app_entry("slackware.desktop", "Slackware News"));
    learn(&model, known, &mut win);
    assert_eq!(search(&mut win, "slack"), ["Slackware News", "Install Slack", long]);
}

#[gpui::test]
fn an_offer_says_the_app_is_not_installed_and_marks_the_letters_that_match(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    for (typed, title, marked) in [
        ("spot", "Install Spotify", "Spot"),
        ("install édit", "Install Éditeur", "Édit"),
    ] {
        search(&mut win, typed);
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let (_, row) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some(title))
            .unwrap();
        assert!(row.description().unwrap().starts_with("Not installed · "));
        handle
            .read_with(&win, |view, _| {
                let hit = view.matches.last().unwrap();
                let item = &view.items[hit.index];
                let spans: String = hit.spans.iter().map(|span| &item.title[span.clone()]).collect();
                assert_eq!((item.title.as_str(), spans.as_str()), (title, marked));
            })
            .unwrap();
    }
}

#[gpui::test]
fn an_app_that_is_installed_meanwhile_shows_only_its_own_result(cx: &mut TestAppContext) {
    for navigated in [false, true] {
        let (model, handle, mut win) = opened(cx);
        learn(&model, catalog(apps()), &mut win);
        search(&mut win, "spotify");
        if navigated {
            win.simulate_keystrokes("down");
        }
        let mut now = catalog(vec![app_entry("spotify.desktop", "Spotify")]);
        now.software.offers.remove(0);
        learn(&model, now, &mut win);
        assert_eq!(rows(&mut win), ["Spotify"]);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.find(Role::Status, "App installed").is_some(), navigated);
        let selected = handle.read_with(&win, |view, _| view.selected_item().map(|item| item.title.clone()));
        assert_eq!(selected.unwrap(), (!navigated).then(|| "Spotify".to_owned()));
    }
}

fn shipped_offers() -> Vec<AppOffer> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/crowbar-actions/recipes");
    let recipes = std::fs::read_dir(folder).unwrap().flatten().map(|file| file.path());
    let mut offers: Vec<_> = recipes
        .filter(|file| file.extension().is_some_and(|kind| kind == "toml"))
        .map(|file| {
            let text = std::fs::read_to_string(&file).unwrap();
            let about = text.split_once("\n[app]\n").unwrap().1;
            let value = |key: &str| {
                let mut lines = about.lines().take_while(|line| !line.starts_with('['));
                let found = lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "));
                found.unwrap_or_default().to_owned()
            };
            let words = value("words").replace(['[', ']', '"', ','], " ");
            offer(value("name").trim_matches('"'), "", &words)
        })
        .collect();
    offers.sort_by(|a, b| a.title.cmp(&b.title));
    offers
}

fn shipped_items(cx: &mut TestAppContext) -> Vec<LauncherItem> {
    let model = test_model(Vec::new(), cx);
    model.update(cx, |m, _| m.software.offers = shipped_offers());
    model.read_with(cx, |m, _| entries(apps(), m))
}

fn first(items: &[LauncherItem], typed: &str, usage: &LauncherUsage) -> String {
    let hits = ranked(items, &Query::parse(typed), usage, 100);
    items[hits[0].index].title.clone()
}

fn begins_a_word(title: &str, text: &str) -> bool {
    let title = title.to_lowercase();
    let words: Vec<_> = title.split(|c: char| !c.is_alphanumeric()).collect();
    text.split(' ')
        .all(|term| words.iter().any(|word| word.starts_with(term)))
}

#[gpui::test]
fn enter_opens_the_page_of_an_app_typed_by_its_whole_name_when_nothing_else_has_that_word(cx: &mut TestAppContext) {
    use proptest::{collection::vec, prelude::*, test_runner::TestRunner};

    let names: Vec<_> = shipped_offers().into_iter().map(|offer| offer.title).collect();
    assert!(names.len() >= 26 && names.iter().any(|name| name == "Slack"));
    let items = RefCell::new(shipped_items(cx));
    let chosen = "chosen.desktop";
    let strategy = (
        proptest::sample::select(names),
        vec("[a-z ]{0,3}", 40),
        0..8u32,
        any::<bool>(),
    );
    TestRunner::default()
        .run(&strategy, |(name, fillers, choices, installs)| {
            let folded = name.to_lowercase();
            let letters = folded.chars().zip(&fillers);
            let title: String = letters.flat_map(|(c, filler)| filler.chars().chain([c])).collect();
            prop_assume!(!begins_a_word(&title, &folded));
            let typed = if installs { format!("install {folded}") } else { folded };
            let mut usage = LauncherUsage::default();
            for _ in 0..choices {
                usage.record(chosen, usage_token(&typed).as_deref(), 100).unwrap();
            }
            items
                .borrow_mut()
                .push(LauncherItem::desktop(app_entry(chosen, &title)));
            let first = first(&items.borrow(), &typed, &usage);
            items.borrow_mut().pop();
            prop_assert_eq!(first, format!("Install {}", name), "with {:?}", title);
            Ok(())
        })
        .unwrap();
}

#[gpui::test]
fn an_offer_comes_before_scattered_letters_by_a_whole_word_and_after_a_real_match(cx: &mut TestAppContext) {
    let mut items = shipped_items(cx);
    let mut first_with = |typed: &str, title: &str, words: &str, choices: usize| {
        let mut app = app_entry("other.desktop", title);
        app.name = title.into();
        let mut item = LauncherItem::desktop(app);
        item.aliases = words.into();
        items.push(item);
        let mut usage = LauncherUsage::default();
        for _ in 0..choices {
            usage.record("other.desktop", Some(typed), 100).unwrap();
        }
        let first = first(&items, typed, &usage);
        items.pop();
        first
    };
    for (typed, title, words, app) in [
        ("slack", "Split lab checks", "", "Slack"),
        ("figma", "Fix image margins", "", "Figma"),
        ("codex", "Code review exceptions", "", "Codex"),
        ("zed", "Organized notes", "", "Zed"),
        ("zen", "Frozen shell after resume", "", "Zen"),
        ("zoom", "Fix a zero room error", "", "Zoom"),
        ("notion", "Note the motion of icons", "", "Notion"),
        ("linear", "Lint and clean up imports", "", "Linear"),
        ("cursor", "Current sort order", "", "Cursor"),
        ("spotify", "Stop notify twice", "", "Spotify"),
        ("discord", "Fix disk record", "", "Discord"),
        ("teams", "Test each mask", "", "Microsoft Teams"),
        ("chrome", "Check your home", "", "Google Chrome"),
        ("visual studio", "Verify usual styles duo", "", "Visual Studio Code"),
        ("visual studio", "Set up dio", "visual", "Visual Studio Code"),
    ] {
        let first = first_with(typed, title, words, 0);
        assert_eq!(first, format!("Install {app}"), "{typed}: {title}");
    }
    for (typed, title, words) in [
        ("slack", "Slack bot answers twice", ""),
        ("zed", "Zed keys in the editor", ""),
        ("chrome", "Monochrome icons", ""),
        ("chrome", "Browser", "chrome"),
        ("chrome", "Browser", "chromebook"),
        ("goog", "Good log", ""),
    ] {
        assert_eq!(first_with(typed, title, words, 0), title, "{typed}: {title}");
    }
    for (typed, choices, is_offered) in [("chrome", 0, true), ("chrome", 1, false), ("zoom", 6, true)] {
        let title = "Check your home, a zero room";
        let is_first = first_with(typed, title, "", choices).starts_with("Install");
        assert_eq!(is_first, is_offered, "{typed} after {choices}");
    }
}

#[gpui::test]
fn the_start_of_an_apps_name_leaves_the_order_of_what_is_there(cx: &mut TestAppContext) {
    let items = shipped_items(cx);
    let without: Vec<_> = shipped_items(cx)
        .into_iter()
        .filter(|item| item.offered().is_none())
        .collect();
    let titles = |items: &[LauncherItem], typed: &str| -> Vec<String> {
        let hits = ranked(items, &Query::parse(typed), &LauncherUsage::default(), 0);
        hits.iter().map(|hit| items[hit.index].title.clone()).collect()
    };
    for typed in ["cla", "cod", "cur", "dis", "lin", "mic", "sla", "vis"] {
        let (all, there) = (titles(&items, typed), titles(&without, typed));
        assert!(!there.is_empty() && !there[0].starts_with("Ask"), "{typed}: {there:?}");
        assert_eq!(all[..there.len()], there, "{typed}");
        assert!(all.len() > there.len(), "{typed}");
    }
}

#[gpui::test]
fn a_whole_word_of_an_apps_name_puts_real_matches_then_the_offers_then_scattered_letters(cx: &mut TestAppContext) {
    use proptest::{collection::vec, prelude::*, test_runner::TestRunner};

    let named = |id: &str, title: &str, words: &str| {
        let mut app = app_entry(id, title);
        app.name = title.into();
        let mut item = LauncherItem::desktop(app);
        item.aliases = words.into();
        item
    };
    let titles = |items: &[LauncherItem], typed: &str, usage: &LauncherUsage| -> Vec<String> {
        let hits = ranked(items, &Query::parse(typed), usage, 100);
        hits.iter().map(|hit| items[hit.index].title.clone()).collect()
    };
    let mut items = shipped_items(cx);
    items.push(named("other.desktop", "Check launcher updates", ""));
    assert_eq!(
        titles(&items, "claude", &LauncherUsage::default()),
        [
            "Harnesses",
            "Install Claude Code",
            "Install Claude Desktop",
            "Check launcher updates"
        ]
    );
    items.pop();

    let names = shipped_offers().into_iter().map(|offer| offer.title.to_lowercase());
    let words: Vec<_> = names
        .flat_map(|name| name.split(' ').map(str::to_owned).collect::<Vec<_>>())
        .filter(|word| word.chars().count() > 1)
        .collect();
    assert!(words.len() > 26);
    let items = RefCell::new(items);
    let strategy = (
        proptest::sample::select(words),
        vec("[a-z ]{0,3}", 40),
        vec(0..3usize, 0..4),
        any::<bool>(),
    );
    TestRunner::default()
        .run(&strategy, |(typed, fillers, real, is_chosen)| {
            let letters = typed.chars().zip(&fillers);
            let scattered: String = letters.flat_map(|(c, filler)| filler.chars().chain([c])).collect();
            prop_assume!(!scattered.contains(&typed));
            let mut items = items.borrow_mut();
            let before = items.len();
            items.push(named("scattered.desktop", &scattered, ""));
            for (n, kind) in real.iter().enumerate() {
                let (title, words) = [
                    (format!("{typed} {n}"), ""),
                    ("_".to_owned(), typed.as_str()),
                    (format!("_ x{typed}"), ""),
                ][*kind]
                    .clone();
                items.push(named(&format!("real-{n}.desktop"), &title, words));
            }
            let mut usage = LauncherUsage::default();
            if is_chosen {
                usage.record("scattered.desktop", Some(&typed), 100).unwrap();
            }
            let hits = ranked(&items, &Query::parse(&typed), &usage, 100);
            let ids: Vec<_> = hits.iter().map(|hit| items[hit.index].id.clone()).collect();
            items.truncate(before);
            let is_offer = |id: &String| id.starts_with("crowbaros:offer/");
            let first = ids.iter().position(is_offer).unwrap();
            let last = ids.iter().rposition(is_offer).unwrap();
            let is_whole_name = ids[first] == format!("crowbaros:offer/{typed}");
            for (n, kind) in real.iter().enumerate() {
                let at = ids.iter().position(|id| *id == format!("real-{n}.desktop")).unwrap();
                prop_assert_eq!(at < first, *kind == 0 || !is_whole_name, "{} {:?}", kind, ids);
            }
            let at = ids.iter().position(|id| id == "scattered.desktop").unwrap();
            if is_chosen && !is_whole_name {
                prop_assert!(at < first, "{:?}", ids);
            } else {
                prop_assert!(at > last, "{:?}", ids);
            }
            Ok(())
        })
        .unwrap();
}

fn selected(win: &mut VisualTestContext) -> Option<String> {
    win.update(|w, cx| {
        let view = w.root::<Launcher>().unwrap().unwrap().read(cx);
        view.selected_item().map(|item| item.title.clone())
    })
}

fn says(win: &mut VisualTestContext, status: &str) -> bool {
    let tree = crowbar_ui::assert_window_tree(win);
    tree.find(Role::Status, status).is_some()
}

#[gpui::test]
fn an_offer_that_moves_keeps_the_selection_it_had_before_a_key_was_pressed(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    let mut known = catalog(vec![app_entry("long.desktop", "Split lab checks")]);
    known.software.offers.push(offer("Slack", "Team chat", ""));
    learn(&model, known.clone(), &mut win);
    assert_eq!(search(&mut win, "slack"), ["Install Slack", "Split lab checks"]);
    known.apps.push(app_entry("slackware.desktop", "Slackware News"));
    learn(&model, known, &mut win);
    assert_eq!(rows(&mut win)[..2], ["Slackware News", "Install Slack"]);
    assert_eq!(selected(&mut win).unwrap(), "Install Slack");
}

#[gpui::test]
fn an_offer_that_goes_gives_enter_to_its_own_app_alone(cx: &mut TestAppContext) {
    let entry = |id: &str, name: &str| vec![app_entry(id, name)];
    for (apps, takes_its_place) in [
        (entry("slack.desktop", "Slack Beta"), true),
        (entry("com.example.Chat.desktop", "slack"), true),
        (entry("slackware.desktop", "Slackware News"), false),
        (entry("long.desktop", "Split lab checks"), false),
        (Vec::new(), false),
    ] {
        let (model, handle, mut win) = opened(cx);
        let mut known = catalog(Vec::new());
        known.software.offers.push(offer("Slack", "Team chat", ""));
        learn(&model, known.clone(), &mut win);
        assert_eq!(search(&mut win, "slack"), ["Install Slack"]);
        known.software.offers.pop();
        known.apps.clone_from(&apps);
        learn(&model, known, &mut win);
        let app = apps.first().filter(|_| takes_its_place).map(|app| app.name.clone());
        assert_eq!(selected(&mut win), app, "{apps:?}");
        assert_eq!(says(&mut win, "App installed"), !takes_its_place, "{apps:?}");
        win.simulate_keystrokes("enter");
        assert_eq!(handle.read_with(&win, |view, _| view.busy).unwrap(), takes_its_place);
    }
}

fn press(win: &mut VisualTestContext, keys: &str) {
    if !keys.is_empty() {
        win.simulate_keystrokes(keys);
    }
}

#[gpui::test]
fn an_offer_that_comes_leaves_enter_to_the_row_that_was_there(cx: &mut TestAppContext) {
    for keys in ["", "down up"] {
        let (model, _, mut win) = opened(cx);
        for (typed, there) in [("codex", "Harnesses"), ("spotify", "Ask Agent")] {
            let mut known = catalog(Vec::new());
            known.software.offers.push(offer("Codex", "Coding agent", ""));
            let before = Catalog {
                software: Software::default(),
                ..known.clone()
            };
            learn(&model, before, &mut win);
            assert!(search(&mut win, typed)[0].starts_with(there));
            press(&mut win, keys);
            for _ in 0..2 {
                learn(&model, known.clone(), &mut win);
                assert!(rows(&mut win).iter().any(|row| row.starts_with("Install")));
                let selected = selected(&mut win).unwrap();
                assert!(selected.starts_with(there), "{typed} {keys}: {selected}");
                known.software.offers[0].line.push('.');
            }
            assert!(search(&mut win, typed)[0].starts_with("Install"));
        }
    }
}

#[gpui::test]
fn ask_agent_keeps_a_selection_that_was_moved_to_it_when_an_app_comes(cx: &mut TestAppContext) {
    for (keys, there) in [("", "Spotify"), ("down up", "Ask Agent")] {
        let (model, _, mut win) = opened(cx);
        let mut known = catalog(Vec::new());
        known.software.offers.clear();
        learn(&model, known.clone(), &mut win);
        assert!(asks(&search(&mut win, "spotify")));
        press(&mut win, keys);
        known.apps.push(app_entry("spotify.desktop", "Spotify"));
        learn(&model, known, &mut win);
        assert_eq!(rows(&mut win).last().unwrap(), "Spotify");
        assert!(selected(&mut win).unwrap().starts_with(there), "{keys}");
    }
}

#[gpui::test]
fn a_row_an_offer_moved_down_keeps_the_selection_through_later_changes(cx: &mut TestAppContext) {
    let (first, second) = ("Split lab checks", "Stale lab clocks kept");
    let there = [app_entry("first.desktop", first), app_entry("second.desktop", second)];
    let slack = offer("Slack", "Team chat", "");
    let before = catalog(there.to_vec());
    let mut offered = before.clone();
    offered.software.offers.push(slack);
    let mut above = offered.clone();
    above.apps.push(app_entry("slackware.desktop", "Slackware News"));
    let mut neither = before.clone();
    neither.apps.remove(0);
    let mut gone = offered.clone();
    gone.apps.remove(0);

    for (then, all, kept, reason) in [
        (&before, vec![first, second], Some(first), None),
        (
            &above,
            vec!["Slackware News", "Install Slack", first, second],
            Some(first),
            None,
        ),
        (&neither, vec![second], None, Some("App removed")),
        (&gone, vec!["Install Slack", second], None, Some("App removed")),
    ] {
        let (model, _, mut win) = opened(cx);
        learn(&model, before.clone(), &mut win);
        assert_eq!(search(&mut win, "slack"), [first, second]);
        learn(&model, offered.clone(), &mut win);
        assert_eq!(rows(&mut win), ["Install Slack", first, second]);
        assert_eq!(selected(&mut win).unwrap(), first);
        learn(&model, then.clone(), &mut win);
        assert_eq!(rows(&mut win), all);
        assert_eq!(selected(&mut win).as_deref(), kept, "{all:?}");
        if let Some(reason) = reason {
            assert!(says(&mut win, reason), "{all:?}");
        }
    }
}

#[gpui::test]
fn only_an_untouched_first_row_passes_enter_on_when_its_window_closes_and_never_to_an_offer(cx: &mut TestAppContext) {
    let there = vec![app_entry("notes.desktop", "Old work notes")];
    let by_name = offer("Work notes", "Notes", "");
    let by_a_search_word = offer("Notion", "Notes", "work notes wiki");
    for (keys, apps, offered, comes_later) in [
        ("", Vec::new(), &by_name, false),
        ("down up", Vec::new(), &by_name, false),
        ("", Vec::new(), &by_a_search_word, false),
        ("down up", Vec::new(), &by_a_search_word, false),
        ("", there.clone(), &by_name, true),
        ("down up", there, &by_name, false),
    ] {
        let (model, handle, mut win) = opened(cx);
        windows::install(&model, &mut win.cx);
        let mut known = catalog(apps.clone());
        if comes_later {
            learn(&model, known.clone(), &mut win);
            assert_eq!(search(&mut win, "work notes")[0], "Work notes");
        }
        known.software.offers.push(offered.clone());
        learn(&model, known, &mut win);
        if !comes_later {
            assert_eq!(search(&mut win, "work notes")[0], "Work notes");
        }
        press(&mut win, keys);
        win.cx
            .update(|cx| handle_events(&model, vec![Event::Snapshot(Default::default())], cx));
        win.run_until_parked();
        let left = rows(&mut win);
        assert_eq!(left.len(), 1 + apps.len(), "{left:?}");
        if keys.is_empty() && !apps.is_empty() {
            assert_eq!(selected(&mut win).unwrap(), left[0]);
            continue;
        }
        assert_eq!(selected(&mut win), None, "{keys}: {left:?}");
        assert!(says(&mut win, "Results changed"), "{keys}: {left:?}");
        win.simulate_keystrokes("enter");
        assert!(!handle.read_with(&win, |view, _| view.busy).unwrap());
        win.simulate_keystrokes("down");
        assert_eq!(selected(&mut win).unwrap(), left[0]);
    }
}

#[gpui::test]
fn an_offer_that_comes_to_an_empty_list_waits_for_a_key(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    windows::install(&model, &mut win.cx);
    assert_eq!(search(&mut win, "work notes")[0], "Work notes");
    win.cx
        .update(|cx| handle_events(&model, vec![Event::Snapshot(Default::default())], cx));
    win.run_until_parked();
    assert_eq!(rows(&mut win), Vec::<String>::new());
    let mut known = catalog(Vec::new());
    known.software.offers.push(offer("Work notes", "Notes", ""));
    for _ in 0..2 {
        learn(&model, known.clone(), &mut win);
        assert_eq!(rows(&mut win), ["Install Work notes"]);
        assert_eq!(selected(&mut win), None);
        assert!(says(&mut win, "Results changed"));
        known.apps.push(app_entry("clock.desktop", "Clock"));
    }
    win.simulate_keystrokes("enter");
    assert!(!handle.read_with(&win, |view, _| view.busy).unwrap());
    win.simulate_keystrokes("down");
    assert_eq!(selected(&mut win).unwrap(), "Install Work notes");
}

fn launched(cx: &mut TestAppContext, run: impl FnOnce(&mut VisualTestContext)) -> Value {
    use crowbar_ipc::line::{read_request_line, write_json_line};

    let (model, handle, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let server = UnixListener::bind(&socket).unwrap();
    model.update(&mut win, |m, _| m.launcher_client = LauncherClient::with_socket(socket));
    run(&mut win);
    assert!(handle.read_with(&win, |view, _| view.busy).unwrap());
    loop {
        let (mut stream, _) = server.accept().unwrap();
        let line = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES).unwrap();
        let mut request: Value = serde_json::from_slice(&line).unwrap();
        write_json_line(&mut stream, &json!({"ok": true})).unwrap();
        if request["op"] == "launch" {
            request.as_object_mut().unwrap().remove("activation_token");
            break request;
        }
    }
}

fn opens_software(cx: &mut TestAppContext, link: &str, run: impl FnOnce(&mut VisualTestContext)) {
    assert_eq!(
        launched(cx, run),
        json!({"op": "launch", "desktop": SOFTWARE_DESKTOP, "args": [link]})
    );
}

#[gpui::test]
fn enter_on_zoom_opens_display_scale_until_the_app_zoom_is_installed(cx: &mut TestAppContext) {
    let launch = launched(cx, |win| {
        let model = model_of(win);
        model.update(win, |m, _| m.quick_status = devices(true));
        let mut known = catalog(apps());
        known.software.offers.push(offer("Zoom", "Video meetings", ""));
        learn(&model, known.clone(), win);
        assert_eq!(search(win, "zoom"), ["Display Scale →", "Install Zoom"]);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(Role::Heading, "Display Scale · DP-1").is_some());
        win.simulate_keystrokes("escape");
        let mut zoom = app_entry("zoom.desktop", "Zoom");
        zoom.path = "/apps/zoom.desktop".into();
        known.apps.push(zoom);
        known.software.offers.pop();
        learn(&model, known, win);
        assert_eq!(search(win, "zoom"), ["Zoom", "Display Scale →"]);
        win.simulate_keystrokes("enter");
    });
    assert_eq!(launch, json!({"op": "launch", "desktop": "/apps/zoom.desktop"}));
}

#[gpui::test]
fn choosing_an_offer_opens_its_page_in_software(cx: &mut TestAppContext) {
    for keys in ["enter", "tab enter"] {
        opens_software(cx, "crowbar-packages://app/google-chrome", |win| {
            search(win, "google chrome");
            win.simulate_keystrokes("tab");
            let tree = crowbar_ui::assert_window_tree(win);
            let actions = tree.controls.iter().filter(|control| control.role == Role::MenuItem);
            assert_eq!(
                actions.map(|action| action.name.as_str()).collect::<Vec<_>>(),
                ["Open in Software"]
            );
            win.simulate_keystrokes("escape shift-enter");
            let is_idle = |w: &mut Window, cx: &mut App| !w.root::<Launcher>().unwrap().unwrap().read(cx).busy;
            assert!(win.update(is_idle));
            win.simulate_keystrokes(keys);
        });
    }
}

#[gpui::test]
fn remove_asks_software_and_is_offered_for_the_apps_it_can_remove_alone(cx: &mut TestAppContext) {
    opens_software(cx, "crowbar-packages://entry/org.gnome.baobab.desktop/remove", |win| {
        for (name, has_it) in [("chromium", false), ("disk usage", true)] {
            search(win, name);
            win.simulate_keystrokes("tab");
            let tree = crowbar_ui::assert_window_tree(win);
            assert_eq!(tree.find(Role::MenuItem, "Remove…").is_some(), has_it, "{name}");
            if !has_it {
                win.simulate_keystrokes("escape");
            }
        }
        win.simulate_input("remove…");
        win.simulate_keystrokes("enter");
    });
}

#[gpui::test]
fn an_open_action_list_follows_whether_software_can_remove_the_app(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    let mut known = catalog(apps());
    learn(&model, known.clone(), &mut win);
    search(&mut win, "disk usage");
    win.simulate_keystrokes("tab");
    for is_removable in [false, true] {
        known.software.removable = is_removable.then(|| DISK_USAGE.to_owned()).into_iter().collect();
        learn(&model, known.clone(), &mut win);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.find(Role::MenuItem, "Remove…").unwrap().disabled, !is_removable);
        win.simulate_input(if is_removable { "" } else { "remove…" });
        win.simulate_keystrokes("enter");
        assert_eq!(handle.read_with(&win, |view, _| view.busy).unwrap(), is_removable);
    }
}

fn show_grid(win: &mut VisualTestContext) {
    let model = model_of(win);
    win.cx.update(|cx| toggle_applications(model, cx));
    win.run_until_parked();
}

#[gpui::test]
fn the_grid_ends_with_get_more_apps_which_opens_software(cx: &mut TestAppContext) {
    for keys in ["enter", "tab enter"] {
        opens_software(cx, "crowbar-packages://discover", |win| {
            show_grid(win);
            assert_eq!(rows(win), ["Chromium", "Disk Usage", "Get more apps"]);
            let tree = crowbar_ui::assert_window_tree(win);
            assert!(tree.find(Role::Status, "2 apps").is_some());
            win.simulate_input("disk");
            assert_eq!(rows(win), ["Disk Usage"]);
            win.simulate_input("x");
            assert_eq!(rows(win), [""; 0]);
            win.simulate_keystrokes("escape left");
            win.simulate_keystrokes(keys);
        });
    }
}

#[gpui::test]
fn the_grids_last_tile_says_what_it_is_where_there_is_no_room_for_the_count(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    show_grid(&mut win);
    win.simulate_resize(size(px(213.), px(240.)));
    for (key, place) in [("right", "2 of 2"), ("right", "Get more apps"), ("right", "1 of 2")] {
        win.simulate_keystrokes(key);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, place).is_some(), "{place}");
    }
}

#[gpui::test]
fn get_more_apps_stays_out_of_the_launcher_and_offers_stay_out_of_the_grid(cx: &mut TestAppContext) {
    let model = test_model(Vec::new(), cx);
    cx.update(|cx| {
        crowbar_ui::bind_text_input_keys(cx);
        crate::ui::bind_keys(cx);
        toggle(model.clone(), cx);
    });
    let handle = super::kept_handle(&model, cx);
    let mut win = VisualTestContext::from_window(*handle, cx);
    learn(&model, catalog(apps()), &mut win);
    assert!(!search(&mut win, "get more apps").contains(&"Get more apps".to_owned()));
    show_grid(&mut win);
    assert_eq!(search(&mut win, "spotify"), [""; 0]);
}

#[gpui::test]
fn an_offered_website_with_no_picture_has_the_browsers_symbol_whatever_an_entry_names(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    let mut now = catalog(apps());
    now.software.offers[0].icon = crowbar_actions::apps::WEBSITE_ICON.into();
    let pixels = Arc::new(vec![9; ICON_EDGE * ICON_EDGE * 4]);
    now.icons.insert(crowbar_actions::apps::WEBSITE_ICON.into(), pixels);
    learn(&model, now, &mut win);
    assert_eq!(search(&mut win, "spotify"), ["Install Spotify"]);
    assert!(win.debug_bounds("Picture of Spotify").is_none());
}

#[gpui::test]
fn an_offers_icon_is_its_own_and_a_symbol_until_it_is_drawn(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    for drawn in [false, true] {
        let mut now = catalog(apps());
        now.software.offers[0].plate = true;
        if drawn {
            let pixels = Arc::new(vec![9; ICON_EDGE * ICON_EDGE * 4]);
            now.icons.insert("catalog:spotify".into(), pixels);
        }
        learn(&model, now, &mut win);
        search(&mut win, "spotify");
        assert_eq!(win.debug_bounds("Picture of Spotify").is_some(), drawn);
        let has = |icons: &Icons| icons.contains_key("catalog:spotify");
        assert_eq!(model.read_with(&win, |m, _| has(&m.icons)), drawn);
    }
}
