// SPDX-License-Identifier: MIT

use super::shelf;
use crate::model::act::Act;
use crate::model::agent::{Asked, Went, found, offer, request_for};
use crate::model::item::{AppItem, Mine};
use crate::model::page::{Details, Look, page};
use crate::model::shelf::{Loaded, Reading};
use crate::sample;
use crowbar_protocol::quote::agent::AgentRequest;
use proptest::prelude::*;

#[test]
fn a_thread_s_recipe_says_the_agent_found_it_and_one_that_names_none_claims_no_author() {
    let shelf = shelf();
    let shown = |item: &AppItem| {
        let details = sample::details(&item.id).map_or(Loaded::Loading, Loaded::Ready);
        page(item, &details, &shelf)
    };
    let item = sample::found_by_the_agent();
    let of_the_agent = shown(&item);
    assert_eq!(of_the_agent.panels, []);
    let shown_for = |item: &AppItem| found(item).unwrap();
    let of_thread = shown_for(&item);
    assert_eq!(of_thread.title, "The Agent found this for you");
    let words = "CrowbarOS hasn't tested it. Check that this is where you expect it to come from. The recipe is localsend.toml.";
    assert_eq!(of_thread.words, words);
    assert_eq!(of_thread.open.act, Act::OpenThread("t-0123456789ab".into()));
    let needs = of_the_agent.facts.iter().find(|fact| fact.label == "Needs").unwrap();
    assert_eq!(
        needs.small.as_deref(),
        Some("Recipes the Agent writes can never install the maker's files as root.")
    );
    let replacing = AppItem {
        mine: Mine::Own { replaces_shipped: true },
        ..item
    };
    assert!(
        shown_for(&replacing)
            .words
            .ends_with("It replaces CrowbarOS's own for LocalSend.")
    );

    let own = shown(&sample::own_recipe());
    assert_eq!(own.panels[0].title, "A recipe in your own folder");
    assert_eq!(found(&sample::own_recipe()), None);
    let shipped = AppItem {
        mine: Mine::No,
        ..replacing
    };
    assert_eq!(found(&shipped), None);
}

#[test]
fn where_a_checksum_comes_from_is_said_as_a_sentence() {
    let item = sample::found_by_the_agent();
    let Some(Details::App(mut app)) = sample::details(&item.id) else {
        panic!("LocalSend is a download");
    };
    app.latest.as_mut().unwrap().checksum_source = "the checksum its release gives the file".into();
    let page = page(&item, &Loaded::Ready(Details::App(app)), &shelf());
    let checked = page.facts.iter().find(|fact| fact.label == "Checked by").unwrap();
    assert_eq!(checked.value, "The checksum its release gives the file");
}

fn went() -> impl Strategy<Value = Went> {
    prop_oneof![
        Just(Went::Sent),
        "[a-z ]{1,20}".prop_map(Went::Waits),
        "[a-z ]{1,20}".prop_map(Went::Refused),
    ]
}

proptest! {
    #[test]
    fn an_app_is_asked_for_once_at_a_time_and_only_over_the_network(
        name in "[a-c]{1,2}",
        went in prop::option::of(went()),
        [is_asking, online] in any::<[bool; 2]>(),
    ) {
        let mut shelf = shelf();
        shelf.take(Reading::Network { online });
        let asked = Asked { is_asking, went: went.clone() };
        let offer = offer(&name, Some(&asked).filter(|asked| **asked != Asked::default()), &shelf);
        prop_assert_eq!(offer.button.blocked.is_none(), online && !is_asking);
        prop_assert_eq!(offer.button.look == Look::Primary, went != Some(Went::Sent));
        prop_assert_eq!(offer.button.act, Act::AskAgent(name));
        let is_problem = offer.said.as_ref().map(|(_, is_problem)| *is_problem);
        prop_assert_eq!(is_problem, match &went {
            None => None,
            Some(Went::Sent | Went::Waits(_)) => Some(false),
            Some(Went::Refused(_)) => Some(true),
        });
    }

    #[test]
    fn whatever_is_searched_for_the_agent_can_be_asked_for_it(name in any::<String>(), repeat in 1usize..300) {
        let request = AgentRequest::Ask { text: request_for(&name.repeat(repeat)) };
        prop_assert_eq!(request.validate(), Ok(()));
    }
}

#[test]
fn why_a_recipe_is_refused_and_what_still_works_are_two_sentences() {
    let item = AppItem {
        revision: None,
        ..sample::own_recipe()
    };
    let Some(Details::App(mut app)) = sample::details(&item.id) else {
        panic!("LocalSend is a download");
    };
    for why in ["It asks for root", "It asks for root."] {
        app.recipe_error = Some(why.into());
        let page = page(&item, &Loaded::Ready(Details::App(app.clone())), &shelf());
        let words = &page.panels[0].words;
        assert!(words.starts_with("It asks for root. It still works"), "{words}");
    }
}
