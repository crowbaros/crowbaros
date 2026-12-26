// SPDX-License-Identifier: MIT

use super::{app, details, labels, shelf};
use crate::model::act::Act;
use crate::model::installed;
use crate::model::item::{AppItem, Mine, State};
use crate::model::page::{AppPage, Details, page};
use crate::model::remove::question;
use crate::model::shelf::{Loaded, Shelf};
use crate::sample;
use proptest::prelude::*;

const GOES: &str = "Its window and launcher entry go. Your browser keeps the site's data and sign-in.";

fn facts(page: &AppPage) -> Vec<(&str, &str, Option<&str>)> {
    let shown = page
        .facts
        .iter()
        .map(|fact| (fact.label, fact.value.as_str(), fact.small.as_deref()));
    shown.collect()
}

fn with_own_website() -> Shelf {
    let mut shelf = shelf();
    shelf.catalog.push(sample::own_website());
    shelf
}

#[test]
fn the_page_of_a_web_app_says_where_it_opens_and_shows_nothing_a_website_has_not() {
    let shelf = shelf();
    let id = app("discord");
    let item = shelf.item(&id).unwrap();
    let shown = page(&item, &details(&id), &shelf);
    assert_eq!(shown.line, "Voice, video and text communities · Web app");
    assert_eq!(labels(&shown.head), ["Install"]);
    assert_eq!(
        (shown.panels.as_slice(), shown.missing.as_ref(), shown.recipe.as_ref()),
        (&[][..], None, None)
    );
    assert_eq!(
        facts(&shown),
        [
            (
                "From",
                "discord.com",
                Some("Opens in its own window in Chromium, with your sign-ins there.")
            ),
            ("Needs", "Nothing. It installs in your home folder", None),
            (
                "Good to know",
                "Screen sharing in calls doesn't work on CrowbarOS yet.",
                None
            ),
        ]
    );
    let Loaded::Ready(Details::Web(mut none)) = details(&id) else {
        panic!("Discord is a web app");
    };
    none.browser = None;
    let shown = page(&item, &Loaded::Ready(Details::Web(none)), &shelf);
    assert_eq!(
        facts(&shown)[0].2,
        Some("None of your browsers can open it in a window of its own. Install Chromium for it.")
    );
}

#[test]
fn an_installed_web_app_is_listed_as_one_and_a_website_of_the_persons_own_by_its_address() {
    let shelf = with_own_website();
    let linear = shelf.item(&app("linear")).unwrap();
    assert_eq!((installed::line(&linear).as_str(), linear.whose()), ("Web app", None));
    assert_eq!((linear.version.as_ref(), linear.bytes), (None, None));
    assert_eq!(
        linear.spoken(),
        "Linear, Issues and project planning, Web app, installed"
    );
    let own = shelf.item(&sample::own_website().id).unwrap();
    assert_eq!(installed::line(&own), "Website at news.ycombinator.com");
    assert_eq!(
        own.spoken(),
        "Hacker News, Website at news.ycombinator.com, Web app, installed"
    );
    let shown = page(&own, &details(&own.id), &shelf);
    assert_eq!(labels(&shown.head), ["Open", "Remove…"]);
    assert_eq!(
        shown.panels[0].words,
        "CrowbarOS hasn't tested it. Check that this is the website you expect. The recipe is website-news.ycombinator.com.toml."
    );
    let labelled: Vec<&str> = facts(&shown).iter().map(|fact| fact.0).collect();
    assert_eq!(labelled, ["From"]);
    assert!(shown.recipe.unwrap().contains("[web]"));
}

#[test]
fn a_web_app_without_a_recipe_still_works_and_misses_no_update() {
    let mut shelf = shelf();
    shelf.catalog.push(AppItem {
        line: "Website at news.ycombinator.com · Its recipe is gone".into(),
        mine: Mine::No,
        revision: None,
        ..sample::own_website()
    });
    let item = shelf.item(&sample::own_website().id).unwrap();
    assert_eq!(
        installed::line(&item),
        "Website at news.ycombinator.com · Its recipe is gone"
    );
    let shown = page(&item, &Loaded::Loading, &shelf);
    assert_eq!(shown.panels[0].title, "Its recipe is gone");
    assert_eq!(shown.panels[0].words, "It still works. You can remove it.");
    assert_eq!(labels(&shown.head), ["Open", "Remove…"]);
}

proptest! {
    #[test]
    fn a_web_app_is_removed_without_an_offer_of_the_trash_whatever_is_read_of_it(
        is_own in any::<bool>(),
        is_ticked in any::<bool>(),
        is_there in any::<bool>(),
        read in 0_usize..3,
    ) {
        let shelf = with_own_website();
        let id = if is_own { sample::own_website().id } else { app("linear") };
        let mut item = shelf.item(&id).unwrap();
        if !is_there {
            item.state = State::NotInstalled;
        }
        let read = [Loaded::Loading, Loaded::Failed("It can't be looked up right now.".into()), details(&id)][read].clone();
        let asked = question(&item, &read, is_ticked, &shelf);
        prop_assert_eq!(asked.act, Act::Remove { id, trash: false });
        prop_assert_eq!(asked.offer, None);
        prop_assert_eq!(asked.says, is_there.then_some(GOES));
        let its_recipe = (is_own && is_there).then(|| "Your own recipe for it goes too.".to_owned());
        prop_assert_eq!(asked.notes, Vec::from_iter(its_recipe));
        prop_assert_eq!(asked.blocked.is_none(), is_there);
    }
}
