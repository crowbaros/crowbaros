// SPDX-License-Identifier: MIT

use super::{app, shelf};
use crate::model::act::Act;
use crate::model::item::{AppItem, From, ItemId, Mine, Picture};
use crate::model::job::JobView;
use crate::model::page;
use crate::model::shelf::{Loaded, Reading, Shelf};
use crate::model::website::{IconRow, WebsiteForm, app_of, is_an_address};
use crate::sample;
use crowbar_actions::vendor_apps::recipe::check_app_name;
use crowbar_vendor_apps::{LookedUp, Website, website_address};
use proptest::prelude::*;

const PICTURE: &[u8] = b"a picture";

fn site(host: &str, name: &str) -> Website {
    Website {
        address: format!("https://{host}/"),
        name: name.into(),
        icon: Some(PICTURE.into()),
        unread: None,
    }
}

fn found(typed: &str, site: Website) -> WebsiteForm {
    let mut form = WebsiteForm::default();
    form.type_address(typed);
    form.begin_looking();
    form.hear(Ok(LookedUp::New(site)));
    form
}

fn words(form: &WebsiteForm) -> (String, Option<String>) {
    let shelf = shelf();
    let beside = form.beside_the_address(&shelf).map(|button| button.label);
    (form.about_the_address(&shelf).words, beside)
}

fn said(words: &str, beside: Option<&str>) -> (String, Option<String>) {
    (words.into(), beside.map(str::to_owned))
}

#[test]
fn each_state_of_a_look_up_says_what_is_known_and_what_can_be_done() {
    let mut form = WebsiteForm::default();
    assert_eq!(
        words(&form),
        said("The address of any website, such as calendar.google.com.", None)
    );
    form.type_address("calendar.google.com");
    assert_eq!(
        words(&form),
        said("Press Enter to look up its name and icon.", Some("Look up"))
    );
    form.begin_looking();
    assert_eq!(words(&form), said("Looking it up…", Some("Stop")));
    let calendar = site("calendar.google.com", "Google Calendar");
    form.hear(Ok(LookedUp::Reading(calendar.clone())));
    let reading = "Website at calendar.google.com. Reading its name and icon…";
    assert_eq!(words(&form), said(reading, Some("Stop")));
    assert_eq!(form.name(), "", "a name that may change is not filled in");
    assert_eq!(form.icon_row().words, "Reading the site's icon… Add waits for it.");
    let waits = Some("Its name and icon are still being read. Wait for them, or stop.");
    assert_eq!(form.add(&shelf()).blocked.as_deref(), waits);
    let mut stopped = form.clone();
    form.hear(Ok(LookedUp::New(calendar)));
    assert_eq!(words(&form), said("Website at calendar.google.com", None));
    assert_eq!(form.name(), "Google Calendar");
    stopped.stop();
    let unread =
        "Website at calendar.google.com. The site was not read. The look-up was stopped. You can still add it.";
    assert_eq!(words(&stopped), said(unread, Some("Try again")));
    assert_eq!(stopped.name(), "Google Calendar");
    assert_eq!(stopped.icon_row().words, "No icon of its own");
    assert_eq!(stopped.add(&shelf()).blocked, None);
    let mut offline = shelf();
    offline.take(Reading::Network { online: false });
    assert!(stopped.add(&offline).blocked.is_some());
    let line = stopped.about_the_address(&offline).words;
    assert!(line.ends_with("The look-up was stopped."), "{line}");
}

#[test]
fn a_website_that_is_an_app_already_is_named_with_a_way_to_it() {
    for (name, words_for_it) in [
        ("discord", "Discord is this website already."),
        ("linear", "Linear is this website already, and it is installed."),
        ("gone", "gone is this website already."),
    ] {
        let mut form = WebsiteForm::default();
        form.type_address("example.org");
        form.begin_looking();
        form.hear(Ok(LookedUp::Known { name: name.into() }));
        assert_eq!(words(&form), said(words_for_it, Some("Show it")));
        assert!(form.add(&shelf()).blocked.is_some());
        form.leave();
        assert!(form.is_unknown(), "it can be gone when the person is back");
    }
}

#[test]
fn a_look_up_that_ends_without_an_answer_says_so() {
    let mut form = WebsiteForm::default();
    form.type_address("example.org");
    form.begin_looking();
    form.no_more();
    assert_eq!(
        words(&form),
        said("It can't be looked up right now. Try again.", Some("Try again"))
    );
    assert!(form.enter_looks_up());
    let mut form = found("example.org", site("example.org", "Example"));
    let before = form.clone();
    form.no_more();
    assert_eq!(form, before);
}

#[test]
fn the_host_shown_is_the_one_a_browser_would_open_whatever_the_name_claims() {
    let long = format!("accounts.google.com.{}evil.example", "sign-in.".repeat(8));
    for (typed, host) in [
        ("g\u{43e}\u{43e}gle.com", "xn--ggle-55da.com"),
        ("google.com.evil.example/google.com", "google.com.evil.example"),
        (long.as_str(), "sign-in.sign-in.evil.example"),
    ] {
        let address = website_address(typed).unwrap();
        let google = Website {
            address,
            ..site("", "Google")
        };
        let line = found(typed, google).about_the_address(&shelf()).words;
        assert!(line.starts_with("Website at ") && line.ends_with(host), "{line}");
    }
}

#[test]
fn what_is_wrong_with_a_name_is_said_for_a_person() {
    let long = "a".repeat(41);
    for (name, wrong) in [
        ("Calendar", None),
        ("", Some("Type a name for it.")),
        ("  ", Some("Type a name for it.")),
        (long.as_str(), Some("A name has at most 40 characters.")),
        ("Notes\\Home", Some("A name can't have a backslash in it.")),
        (
            "Goo\u{202e}elg",
            Some("This name has a character in it that can't be seen. Type it without that."),
        ),
    ] {
        let mut form = found("example.org", site("example.org", "Example"));
        form.type_name(name);
        assert_eq!(form.wrong_name(), wrong, "{name:?}");
        assert_eq!(form.add(&shelf()).blocked.as_deref(), wrong, "{name:?}");
    }
    assert_eq!(WebsiteForm::default().wrong_name(), None);
}

#[test]
fn a_chosen_icon_stands_in_for_the_site_s_until_it_is_left_out() {
    let mut form = found("example.org", site("example.org", "Example"));
    let row = |form: &WebsiteForm| {
        let row = form.icon_row();
        let labels: Vec<String> = row.buttons.into_iter().map(|button| button.label).collect();
        (row.words, labels.join(", "), row.icon.picture.is_some(), row.wrong)
    };
    let of = |words: &str, labels: &str, is_there| (words.to_owned(), labels.to_owned(), is_there, None);
    assert_eq!(row(&form), of("Icon from the site", "Choose another", true));
    form.choose("/home/alex/My\u{202e}icon.svg".into());
    let both = "Choose another, Use the site's";
    let drawing = "Reading My\\u{202e}icon.svg… Add waits for it.";
    assert_eq!(row(&form), of(drawing, both, false));
    let blocked = |form: &WebsiteForm| form.add(&shelf()).blocked;
    let waits = "Its icon is still being read. Wait for it, or leave it out.";
    assert_eq!(blocked(&form).as_deref(), Some(waits));
    let mut without = form.clone();
    without.use_sites_icon();
    assert_eq!(blocked(&without), None);
    form.draw(Ok(PICTURE.into()));
    assert_eq!(blocked(&form), None);
    assert_eq!(row(&form), of("My\\u{202e}icon.svg", both, true));
    form.choose("/home/alex/notes.txt".into());
    form.draw(Err("“notes.txt” can't be the icon.".into()));
    let wrong = Some("“notes.txt” can't be the icon.".to_owned());
    assert_eq!(
        row(&form),
        ("Icon from the site".into(), "Choose another".into(), true, wrong)
    );
    form.use_sites_icon();
    assert_eq!(row(&form), of("Icon from the site", "Choose another", true));

    let mut plain = found(
        "example.org",
        Website {
            icon: None,
            ..site("example.org", "Example")
        },
    );
    assert_eq!(
        row(&plain),
        of("The site gives no icon that can be used", "Choose one", false)
    );
    plain.choose("/home/alex/a.png".into());
    plain.draw(Ok(PICTURE.into()));
    assert_eq!(row(&plain), of("a.png", "Choose another, Leave it out", true));
}

#[test]
fn a_picker_that_did_not_open_takes_no_icon_away() {
    let mut form = found("example.org", site("example.org", "Example"));
    form.choose("/home/alex/mine.svg".into());
    form.draw(Ok(PICTURE.into()));
    let before = form.icon_row();
    form.cannot_choose();
    let after = form.icon_row();
    assert_eq!(
        after.wrong.as_deref(),
        Some("A file can't be chosen right now. Try again.")
    );
    assert_eq!(IconRow { wrong: None, ..after }, before);
}

#[test]
fn the_app_of_a_website_is_the_one_at_its_very_address() {
    let at = |address: &str, name: &str| AppItem {
        id: app(name),
        from: From::address(address),
        ..sample::own_website()
    };
    let (alpha, beta) = ("https://example.org/team/", "https://example.org/team");
    let mut shelf = shelf();
    shelf.catalog.push(at(alpha, "website-example.org"));
    let of = |shelf: &Shelf, address: &str| app_of(&ItemId::Website(address.into()), shelf).map(|app| app.id.clone());
    assert_eq!(of(&shelf, beta), None, "its own app is not read yet");
    shelf.catalog.push(at(beta, "website-example.org-2"));
    assert_eq!(of(&shelf, alpha), Some(app("website-example.org")));
    assert_eq!(of(&shelf, beta), Some(app("website-example.org-2")));
}

#[test]
fn a_website_that_is_added_goes_by_its_host_where_one_line_has_no_room_for_its_name() {
    let working = |name: &str, host: &str| {
        let mut shelf = shelf();
        let job = JobView {
            job: "1".into(),
            ..JobView::of_a_website(&format!("https://{host}/"), name)
        };
        shelf.take(Reading::Job {
            app: Some(job),
            updating: None,
        });
        page::working(&shelf).unwrap()
    };
    let calendar = working("Google Calendar", "evil.example");
    assert_eq!(
        (calendar.name.as_str(), calendar.host.as_deref()),
        ("Google Calendar", Some("evil.example"))
    );
    assert_eq!(calendar.title, "Adding Google Calendar (evil.example)");
    assert_eq!(calendar.in_short(), "Adding evil.example");
    let long = working("Google", "accounts.google.com.sign-in.of.evil.example");
    assert_eq!(long.in_short(), "Adding …com.sign-in.of.evil.example");
    let mut shelf = shelf();
    shelf.take(Reading::Job {
        app: Some(sample::installing()),
        updating: None,
    });
    let spotify = page::working(&shelf).unwrap();
    assert_eq!(
        (spotify.host.as_ref(), spotify.in_short().as_str()),
        (None, "Installing Spotify · 62%")
    );
}

#[test]
fn a_website_of_the_persons_own_goes_by_its_host_while_a_job_for_its_app_runs() {
    let working = |app: AppItem| {
        let mut shelf = shelf();
        let job = JobView {
            job: "1".into(),
            ..JobView::of_a_removal(&app)
        };
        shelf.catalog.push(app);
        shelf.take(Reading::Job {
            app: Some(job),
            updating: None,
        });
        page::working(&shelf).unwrap()
    };
    let at = |address: &str| AppItem {
        from: From::address(address),
        ..sample::own_website()
    };
    let removing = working(at("https://calendar.google.com.sign-in.evil.example/google.com"));
    assert_eq!(removing.name, "Hacker News");
    assert_eq!(
        removing.host.as_deref(),
        Some("calendar.google.com.sign-in.evil.example")
    );
    assert_eq!(removing.in_short(), "Removing …le.com.sign-in.evil.example");
    let shipped = AppItem {
        mine: Mine::No,
        ..at("https://discord.com/app")
    };
    let shipped = working(shipped);
    assert_eq!(
        (shipped.host.as_ref(), shipped.in_short().as_str()),
        (None, "Removing Hacker News")
    );
}

#[test]
fn nothing_is_added_offline_or_while_another_job_runs() {
    let form = found("example.org", site("example.org", "Example"));
    let blocked = |shelf: &Shelf| form.add(shelf).blocked;
    let mut there = shelf();
    assert_eq!(blocked(&there), None);
    there.take(Reading::Network { online: false });
    assert_eq!(blocked(&there).as_deref(), Some("It waits for the network."));
    there.take(Reading::Job {
        app: Some(sample::installing()),
        updating: None,
    });
    assert_eq!(
        blocked(&there).as_deref(),
        Some("Spotify is being installed. One at a time.")
    );
}

#[test]
fn only_an_address_is_offered_as_a_website() {
    for typed in [
        "example.org",
        " Example.org/a ",
        "https://localhost/",
        "m\u{fc}ller.example",
    ] {
        assert!(is_an_address(typed), "{typed}");
    }
    for typed in ["localsend", "", "two words", "two words.org", "ftp://example.org"] {
        assert!(!is_an_address(typed), "{typed}");
    }
}

#[test]
fn the_web_apps_tab_has_the_person_s_own_websites_apart_from_the_catalog_s() {
    use crate::model::discover::{own_websites, web_apps};
    use crate::model::item::State;
    let mut shelf = shelf();
    let names = |apps: Vec<&AppItem>| apps.iter().map(|app| app.name.clone()).collect::<Vec<_>>();
    let shipped = [
        "Discord",
        "Figma",
        "Linear",
        "Microsoft Teams",
        "Notion",
        "Todoist",
        "WhatsApp",
        "Zoom",
    ];
    assert_eq!(
        (names(web_apps(&shelf)), names(own_websites(&shelf))),
        (shipped.map(String::from).to_vec(), vec![])
    );
    let own = sample::own_website();
    let with_no_recipe = AppItem {
        id: app("website-gone.example"),
        name: "Gone".into(),
        mine: Mine::No,
        revision: None,
        ..own.clone()
    };
    let once_shipped = AppItem {
        id: app("todoist"),
        ..with_no_recipe.clone()
    };
    let only_a_recipe = AppItem {
        id: app("website-later.example"),
        state: State::NotInstalled,
        ..own.clone()
    };
    shelf
        .catalog
        .extend([own, with_no_recipe, only_a_recipe, sample::own_recipe()]);
    assert_eq!(names(own_websites(&shelf)), ["Hacker News", "Gone"]);
    assert_eq!(names(web_apps(&shelf)), shipped);
    shelf.catalog.retain(|app| app.name != "Todoist");
    shelf.catalog.push(once_shipped);
    assert_eq!(names(own_websites(&shelf)), ["Hacker News", "Gone"]);
    assert_eq!(names(web_apps(&shelf)).last().unwrap(), "Gone");
    shelf.packages = Loaded::Loading;
    assert_eq!(names(own_websites(&shelf)).len(), 2);
}

#[derive(Clone, Debug)]
enum Does {
    Address(String),
    Name(String),
    LookUp,
    Hear(u8, String),
    Stop,
    NoMore,
    Leave,
    Choose,
    Draw(bool),
    SitesIcon,
}

fn does() -> impl Strategy<Value = Does> {
    prop_oneof![
        "[a-c]{0,2}".prop_map(Does::Address),
        "[a-c\\\\\u{202e} ]{0,3}".prop_map(Does::Name),
        Just(Does::LookUp),
        (0_u8..4, "[x-z]{1,3}").prop_map(|(kind, name)| Does::Hear(kind, name)),
        Just(Does::Stop),
        Just(Does::NoMore),
        Just(Does::Leave),
        Just(Does::Choose),
        any::<bool>().prop_map(Does::Draw),
        Just(Does::SitesIcon),
    ]
}

proptest! {
    #[test]
    fn two_addresses_are_never_shown_as_one(rest in "[a/?#]{0,5}", more in "[a/?#]{0,2}") {
        let address = |rest: &str| website_address(&format!("https://example.org/{rest}")).unwrap();
        let (one, other) = (address(&rest), address(&format!("{rest}{more}")));
        prop_assert_eq!(one == other, From::address(&one) == From::address(&other));
    }

    #[test]
    fn whatever_is_done_only_the_website_at_the_address_that_is_there_can_be_added_and_a_typed_name_stays(
        acts in prop::collection::vec(does(), 0..24),
    ) {
        let shelf = shelf();
        let mut form = WebsiteForm::default();
        let mut typed = String::new();
        let mut asked = None;
        for act in acts {
            match act {
                Does::Address(address) => {
                    if form.type_address(&address) {
                        asked = None;
                    }
                }
                Does::Name(name) => {
                    form.type_name(&name);
                    typed = name;
                }
                Does::LookUp => {
                    form.begin_looking();
                    asked = Some(form.address().to_owned());
                }
                Does::Hear(kind, name) => {
                    let Some(address) = &asked else {
                        continue;
                    };
                    let site = site(address, &name);
                    form.hear(match kind {
                        0 => Err("No.".into()),
                        1 => Ok(LookedUp::Known { name }),
                        2 => Ok(LookedUp::Reading(site)),
                        _ => Ok(LookedUp::New(site)),
                    });
                }
                Does::Stop => form.stop(),
                Does::NoMore => form.no_more(),
                Does::Leave => form.leave(),
                Does::Choose => form.choose("/a.png".into()),
                Does::Draw(is_drawn) => form.draw(is_drawn.then(|| PICTURE.into()).ok_or_else(|| "No.".into())),
                Does::SitesIcon => form.use_sites_icon(),
            }
            if !typed.trim().is_empty() {
                prop_assert_eq!(form.name(), &typed);
            }
            let add = form.add(&shelf);
            if add.blocked.is_none() {
                let Act::AddWebsite { address, name, icon } = add.act else {
                    panic!("it adds a website");
                };
                let handed_over = icon.map(|png| Picture::Read(png.into()));
                prop_assert_eq!(handed_over, form.icon().picture, "what is seen is what is added");
                prop_assert_eq!(form.undrawn(), None, "no picture is on its way");
                prop_assert_eq!(&address, &format!("https://{}/", form.address()));
                prop_assert!(check_app_name(&name).is_ok());
                let line = form.about_the_address(&shelf);
                let of_the_host = format!("Website at {}", form.address());
                prop_assert!(line.words.starts_with(&of_the_host) && !line.is_wrong, "{}", line.words);
            }
        }
    }
}
