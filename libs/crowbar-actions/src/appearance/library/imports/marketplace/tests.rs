// SPDX-License-Identifier: MIT

use super::{
    fixture::{Published, Site},
    *,
};
use crate::{
    ErrorKind,
    appearance::{
        AppearancePaths,
        library::{
            Imported, Progress, Watch, delete_theme, import_listed, import_omarchy, lacks_license, open_theme,
            save_imported, save_theme, sourced,
        },
        tests::{ONE_BLUE_PIXEL_PNG, ONE_ORANGE_PIXEL_PNG},
    },
    dispatch::{format_human, run_json},
    text::plain_line,
};
use crowbar_ipc::root_helper::unseen;
use proptest::prelude::*;
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    fs,
    time::{Duration, Instant, SystemTime},
};

struct Desk {
    home: tempfile::TempDir,
    paths: AppearancePaths,
    site: Site,
}

impl Desk {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let site = Site::new(home.path().join("site")).unwrap();
        let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"))
            .with_cache_dir(home.path().join("cache"))
            .with_curl(site.curl());
        Self { home, paths, site }
    }

    fn publishing(themes: &[Published]) -> Self {
        let desk = Self::new();
        desk.site.publish(themes).unwrap();
        desk
    }

    fn market(&self) -> Marketplace {
        self.paths.marketplace()
    }

    fn import(&self, address: &str) -> Result<Imported, ActionError> {
        self.import_all(address, false)
    }

    fn import_all(&self, address: &str, all: bool) -> Result<Imported, ActionError> {
        let watch = Watch {
            cancelled: &|| false,
            progress: &|_| (),
        };
        import_omarchy(&self.paths, address, all, watch)
    }

    fn kept_file(&self) -> std::path::PathBuf {
        self.home.path().join("cache/omarchy-marketplace/catalog.json")
    }

    fn made_older(&self, by: Duration) {
        let file = fs::File::options().write(true).open(self.kept_file()).unwrap();
        file.set_modified(SystemTime::now() - by).unwrap();
    }
}

const HOUR: Duration = Duration::from_secs(60 * 60);

fn slugs(catalog: &Catalog, places: &[usize]) -> Vec<String> {
    places
        .iter()
        .map(|&place| catalog.themes()[place].slug().to_owned())
        .collect()
}

#[test]
fn a_page_a_repository_and_a_name_are_all_understood_as_a_person_pastes_them() {
    let listed = |slug: &str| Address::Page(slug.into());
    let named = |name: &str| Address::Name(name.into());
    let github = |url: &str| Address::GitHub(url.into());
    for (text, address) in [
        ("https://themes.omarchy.org/themes/salt-road", listed("salt-road")),
        (" themes.omarchy.org/themes/salt-road/ \n", listed("salt-road")),
        (
            "https://themes.omarchy.org/themes/salt-road?ref=home#top",
            listed("salt-road"),
        ),
        ("HTTPS://Themes.Omarchy.org/themes/salt-road", listed("salt-road")),
        ("THEMES.OMARCHY.ORG/THEMES/Salt-Road/", listed("salt-road")),
        (
            "https://themes.omarchy.org/themes/salt-road/?ref=home",
            listed("salt-road"),
        ),
        ("salt-road", named("salt-road")),
        (" Salt  Road ", named("Salt Road")),
        ("静かな森", named("静かな森")),
        ("nord..", named("nord..")),
        ("https://github.com/a/b", github("https://github.com/a/b")),
        ("github.com/a/b/tree/main", github("https://github.com/a/b/tree/main")),
        ("HTTP://github.com/a/b", github("https://github.com/a/b")),
        ("GitHub.com/A/b/", github("https://github.com/A/b")),
        ("https://www.github.com/a/b", github("https://github.com/a/b")),
        (
            "WWW.GitHub.com/a/b/tree/main",
            github("https://github.com/a/b/tree/main"),
        ),
        ("http://themes.omarchy.org/themes/nord", listed("nord")),
        (
            "https://github.com/a/b?tab=readme-ov-file",
            github("https://github.com/a/b"),
        ),
    ] {
        assert_eq!(Address::parse(text).unwrap(), address, "{text}");
    }
    let foreign = "is not from themes.omarchy.org or GitHub";
    let elsewhere = "is not a theme";
    for (text, words) in [
        ("", "Give a theme's page"),
        ("  ", "Give a theme's page"),
        ("http://example.org/a/b", foreign),
        ("https://github.com.example.org/a/b", foreign),
        ("https://www.github.com.example.org/a/b", foreign),
        ("https://www.example.org/github.com/a/b", foreign),
        ("https://themes.omarchy.org.example.org/themes/nord", foreign),
        ("https://themes.omarchy.org/themes/", elsewhere),
        ("https://themes.omarchy.org/themes", elsewhere),
        ("https://themes.omarchy.org", elsewhere),
        ("themes.omarchy.org", elsewhere),
        ("HTTPS://THEMES.OMARCHY.ORG/", elsewhere),
        ("https://themes.omarchy.org/themes/a/b", elsewhere),
        ("https://themes.omarchy.org/themes/%2e%2e", elsewhere),
        ("https://themes.omarchy.org/collections/winter", elsewhere),
        ("https://user@themes.omarchy.org/themes/nord", foreign),
        ("https://cdn.themes.omarchy.org/v1/themes/nord.json", foreign),
        ("file:///etc/passwd", foreign),
        ("https://example.org/nord", foreign),
        ("../nord", foreign),
    ] {
        let error = Address::parse(text).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{text}");
        assert!(error.message.contains(words), "{text}: {}", error.message);
    }
    let long = format!("https://themes.omarchy.org/themes/{}", "a".repeat(65));
    assert!(Address::parse(&long).is_err());
    for (text, hosted) in [
        ("HTTPS://github.com/a/b", true),
        ("hTTp://example.org", true),
        ("Themes.Omarchy.Org", true),
        ("github.com/a/b", true),
        ("github.community/a", false),
        ("bay", false),
        ("./github.com/a", false),
        ("a/b", false),
    ] {
        assert_eq!(has_host(text), hosted, "{text}");
    }
}

proptest! {
    #[test]
    fn no_text_leads_to_another_host_or_out_of_the_themes_folder(
        text in prop_oneof![
            ".{0,80}",
            "(https?://)?(themes\\.omarchy\\.org|github\\.com)?/?(themes/)?[a-z0-9./%@:_ -]{0,40}",
        ],
    ) {
        match Address::parse(&text) {
            Ok(Address::Page(slug)) => {
                prop_assert!(!slug.is_empty() && slug.len() <= 64 && !slug.contains(".."));
                prop_assert!(slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)));
            }
            Ok(Address::Name(name)) => prop_assert!(!name.contains(['/', '\n']) && name.chars().count() <= 80),
            Ok(Address::GitHub(url)) => prop_assert!(url.starts_with("https://github.com/")),
            Err(error) => prop_assert_eq!(error.kind, ErrorKind::InvalidInput),
        }
    }

    #[test]
    fn text_from_the_site_is_one_short_plain_line(
        text in proptest::collection::vec(
            prop_oneof![
                any::<char>(),
                proptest::char::range('a', 'e'),
                Just(' '),
                proptest::char::range('\u{200b}', '\u{206f}'),
                proptest::char::range('\u{e0000}', '\u{e007f}'),
                proptest::sample::select(vec!['\n', '\u{ad}', '\u{61c}', '\u{34f}', '\u{3164}', '\u{feff}']),
            ],
            0..60,
        ),
        limit in 1_usize..40,
    ) {
        let text = String::from_iter(text);
        let words = |text: &str| text.chars().filter(|c| !unseen(*c) && !c.is_whitespace()).collect::<String>();
        match plain_line(&text, limit) {
            Some(shown) => {
                prop_assert!(!shown.is_empty() && shown.chars().count() <= limit);
                prop_assert!(shown.trim() == shown && !shown.contains("  ") && !shown.contains(unseen));
                prop_assert!(words(&text).starts_with(&words(&shown)));
                prop_assert_eq!(plain_line(&shown, limit), Some(shown.clone()));
            }
            None => prop_assert!(words(&text).is_empty()),
        }
    }
}

#[test]
fn the_list_puts_featured_themes_first_and_finds_names_before_tags() {
    let theme = |slug: &str, name: &str, stars, featured, dark, tags: &[&str]| Published {
        stars,
        featured,
        dark,
        tags: tags.iter().map(|&tag| tag.into()).collect(),
        ..Published::new(slug, name)
    };
    let desk = Desk::publishing(&[
        theme("low-tide", "Low Tide", 3, false, true, &["sea"]),
        theme("sea-glass", "Sea Glass", 1, false, false, &["pixel-art"]),
        theme("chalk", "Chalk", 40, false, false, &["Sea", "paper"]),
        theme("lantern", "Lántern", 0, true, true, &[]),
    ]);
    let catalog = desk.market().refresh(None, &|| false).unwrap();
    let find = |query, tone| slugs(&catalog, &catalog.find(query, tone));
    assert_eq!(find("", None), ["lantern", "chalk", "low-tide", "sea-glass"]);
    assert_eq!(find("  SEA ", None), ["sea-glass", "chalk", "low-tide"]);
    assert_eq!(find("sea", Some(Appearance::Light)), ["sea-glass", "chalk"]);
    assert_eq!(find("pixel art", None), ["sea-glass"]);
    assert_eq!(find("lantern", None), ["lantern"]);
    assert_eq!(find("low sea", None), ["low-tide"]);
    assert_eq!(find("tidewright", None).len(), 4);
    assert!(find("fjord", None).is_empty());
}

#[test]
fn a_theme_with_a_bad_field_is_left_out_and_nothing_from_the_list_is_followed() {
    let good = json!({
        "slug": "bay", "name": "Bay\u{202e}\u{61c}\u{e0041}\n <b>One</b>", "repo": "https://github.com/tide/bay", "mode": "dark",
        "commit": "a".repeat(40), "author": "tide", "background": "#101820", "foreground": "#e8eef2",
        "accent": "#7fc8d8", "thumb": "https://example.org/track.webp", "unknown": {"later": true}
    });
    let mut themes = vec![good.clone(), good.clone(), json!(null), json!("bay"), json!({})];
    for (field, value) in [
        ("slug", json!("../bay")),
        ("slug", json!("Bay")),
        ("slug", json!("bay/../../other")),
        ("commit", json!("main")),
        ("commit", json!("A".repeat(40))),
        ("repo", json!("https://example.org/tide/bay")),
        ("repo", json!("https://github.com/tide/bay/../../other")),
        ("repo", json!("http://github.com/tide/bay")),
        ("mode", json!("sepia")),
        ("accent", json!("url(x)")),
        ("author", json!("\u{200b}")),
        ("name", json!(7)),
        ("stars", json!(-1)),
    ] {
        let mut bad = good.clone();
        bad["slug"] = json!(format!("bad-{}", themes.len()));
        bad[field] = value;
        themes.push(bad);
    }
    let desk = Desk::new();
    desk.site.list(&json!({"schema_version": 1, "themes": themes})).unwrap();
    let catalog = desk.market().refresh(None, &|| false).unwrap();
    assert_eq!(catalog.themes().len(), 1);
    let bay = &catalog.themes()[0];
    assert_eq!((bay.slug(), bay.name()), ("bay", "Bay <b>One</b>"));
    assert_eq!(bay.repository(), "https://github.com/tide/bay");
    let preview = format!(
        "https://cdn.themes.omarchy.org/v1/previews/bay/{}/480.webp",
        "a".repeat(40)
    );
    desk.site.put(&preview, &ONE_BLUE_PIXEL_PNG).unwrap();
    assert!(desk.market().picture(&bay.preview(), &|| false).is_ok());
    assert_eq!(desk.site.requests(), [Site::catalog_url(), preview]);
}

#[test]
fn a_list_that_is_no_list_is_refused_and_a_newer_format_says_so() {
    let desk = Desk::new();
    let many = |count: usize| json!({"schema_version": 1, "themes": vec![json!(0); count]});
    for (list, trouble) in [
        (json!({"schema_version": 2, "themes": {}}), Trouble::Newer),
        (json!({"schema_version": 1, "themes": []}), Trouble::Unreadable),
        (json!({"schema_version": 1, "themes": [{}]}), Trouble::Unreadable),
        (json!({"schema_version": 0, "themes": [{}]}), Trouble::Unreadable),
        (json!({"themes": []}), Trouble::Unreadable),
        (json!([]), Trouble::Unreadable),
        (many(10_000), Trouble::Unreadable),
        (many(10_001), Trouble::TooLarge),
        (many(1_000_000), Trouble::TooLarge),
    ] {
        desk.site.list(&list).unwrap();
        assert_eq!(desk.market().refresh(None, &|| false).unwrap_err(), trouble);
        assert!(!desk.kept_file().exists());
    }
    desk.site
        .put(&Site::catalog_url(), &vec![b' '; MAX_CATALOG as usize + 1])
        .unwrap();
    assert_eq!(desk.market().refresh(None, &|| false).unwrap_err(), Trouble::TooLarge);
}

#[test]
fn every_failure_has_its_own_words_and_only_the_site_that_did_not_answer_is_offline() {
    let desk = Desk::publishing(&[Published::new("bay", "Bay")]);
    desk.market().refresh(None, &|| false).unwrap();
    desk.made_older(3 * HOUR);
    let trouble = |status: Option<u16>| {
        if let Some(status) = status {
            desk.site.refuse(&Site::catalog_url(), status).unwrap();
        } else {
            desk.site.go_away().unwrap();
        }
        let (kept, late) = desk.market().latest(&|| false).unwrap();
        assert_eq!(kept.themes()[0].slug(), "bay");
        late.unwrap()
    };
    let mut told = Vec::new();
    for (status, expected, passes) in [
        (Some(301), Trouble::Moved, false),
        (Some(302), Trouble::Moved, false),
        (Some(307), Trouble::Moved, false),
        (Some(308), Trouble::Moved, false),
        (Some(404), Trouble::Refused(404), false),
        (Some(429), Trouble::Refused(429), true),
        (Some(503), Trouble::Refused(503), true),
        (None, Trouble::Away, true),
    ] {
        let found = trouble(status);
        assert_eq!((found, found.may_pass()), (expected, passes), "{status:?}");
        assert_eq!(found.label() == "Offline", status.is_none());
        assert_eq!(found.message().contains("cannot be reached"), status.is_none());
        assert_eq!(found.message().contains("ry again"), passes, "{}", found.message());
        told.push(found.message());
    }
    for trouble in [Trouble::Newer, Trouble::TooLarge, Trouble::Unreadable] {
        assert_eq!(trouble.message().contains("ry again"), trouble.may_pass());
        told.push(trouble.message());
    }
    told.sort();
    told.dedup();
    assert_eq!(told.len(), 8);
}

#[test]
fn the_list_is_asked_for_once_then_checked_by_its_tag_and_kept_for_when_the_site_is_away() {
    let desk = Desk::publishing(&[Published::new("bay", "Bay")]);
    let market = desk.market();
    assert!(market.kept().is_none());
    assert!(desk.site.requests().is_empty());
    let (first, late) = market.latest(&|| false).unwrap();
    assert!(late.is_none() && first.is_recent());
    let (again, _) = market.latest(&|| false).unwrap();
    assert_eq!(again.themes(), first.themes());
    assert_eq!(desk.site.requests().len(), 1);

    desk.made_older(30 * HOUR);
    let old = market.kept().unwrap();
    assert!(!old.is_recent() && old.age().unwrap() >= 29 * HOUR);
    let same = market.refresh(Some(&old), &|| false).unwrap();
    assert!(same.same_as(&old) && same.is_recent());
    assert!(market.kept().unwrap().is_recent());

    desk.made_older(30 * HOUR);
    desk.site.publish(&[Published::new("cove", "Cove")]).unwrap();
    let (changed, _) = market.latest(&|| false).unwrap();
    assert_eq!(changed.themes()[0].slug(), "cove");
    assert_eq!(market.kept().unwrap().themes(), changed.themes());

    desk.made_older(30 * HOUR);
    desk.site.go_away().unwrap();
    let (kept, late) = market.latest(&|| false).unwrap();
    assert_eq!(kept.themes()[0].slug(), "cove");
    assert!(kept.age().unwrap() >= 29 * HOUR);
    assert_eq!(late, Some(Trouble::Away));
}

#[test]
fn a_damaged_or_foreign_kept_list_is_not_used_and_the_next_answer_replaces_it() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let desk = Desk::publishing(&[Published::new("bay", "Bay")]);
    let market = desk.market();
    market.refresh(None, &|| false).unwrap();
    let file = desk.kept_file();
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    let whole = fs::read(&file).unwrap();
    for bytes in [&b""[..], b"no line", b"\"tag\"\n{", &whole[..whole.len() / 2]] {
        fs::write(&file, bytes).unwrap();
        assert!(market.kept().is_none());
        assert_eq!(market.latest(&|| false).unwrap().0.themes()[0].slug(), "bay");
        assert!(market.kept().is_some());
    }
    let elsewhere = desk.home.path().join("elsewhere");
    fs::rename(&file, &elsewhere).unwrap();
    symlink(&elsewhere, &file).unwrap();
    assert!(market.kept().is_none());
    market.refresh(None, &|| false).unwrap();
    assert!(market.kept().is_some() && !file.is_symlink());
    desk.made_older(Duration::ZERO);
    let ahead = fs::File::options().write(true).open(&file).unwrap();
    ahead.set_modified(SystemTime::now() + 48 * HOUR).unwrap();
    let kept = market.kept().unwrap();
    assert!(!kept.is_recent() && kept.age().is_none());
    desk.site.go_away().unwrap();
    let (action, page) = run_json("theme", "marketplace", json!({}), &desk.paths).unwrap();
    assert_eq!(page["age_minutes"], json!(null));
    assert!(format_human(action, &page).contains("This list is older."));
}

#[test]
fn a_listed_theme_comes_from_the_version_the_marketplace_checked_with_its_whole_credit() {
    let theme = Published {
        pictures: vec![
            ("2 Lägoon.png".into(), ONE_ORANGE_PIXEL_PNG.to_vec()),
            ("1.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
        ],
        videos: 2,
        author: "Nova Lin".into(),
        ..Published::new("salt-road", "Salt: Road")
    };
    let desk = Desk::publishing(std::slice::from_ref(&theme));
    for address in ["https://themes.omarchy.org/themes/salt-road", "salt-road"] {
        let imported = desk.import(address).unwrap();
        assert_eq!(imported.theme.name, "Salt: Road");
        assert_eq!(imported.theme.pictures().len(), 2);
        assert!(imported.videos == 2 && imported.theme.left().is_none());
        let report = serde_json::to_value(&imported.report).unwrap();
        assert!(report["source"].as_str().unwrap().contains(&theme.commit()));
        assert_eq!(imported.report.rows()[0].0, "Credits");
    }
    let asked = desk.site.requests();
    assert_eq!(asked[0], Site::entry_url("salt-road"));
    assert!(asked[1].ends_with(&format!("/commits/{}", theme.commit())));
    assert!(
        !asked
            .iter()
            .any(|url| url.contains("catalog") || url.contains("HEAD") || url.contains("loop"))
    );
    assert!(!desk.paths.config_dir().exists());

    let saved = save_theme(&desk.paths, &desk.import("salt-road").unwrap().theme).unwrap();
    let kept = desk.paths.theme_store().get_theme(saved.id().unwrap()).unwrap();
    let credits = kept.credits.unwrap();
    let commit = &theme.commit()[..12];
    assert_eq!(
        credits,
        format!(
            "Omarchy · github.com/tidewright/omarchy-salt-road-theme · {commit} · MIT · Nova Lin · Copyright (c) 2026 Tide Wright"
        )
    );
    assert!(!lacks_license(&credits));
    let catalog = desk.market().refresh(None, &|| false).unwrap();
    assert!(catalog.themes()[0].is_credited_in(&credits));
    assert!(!catalog.themes()[0].is_credited_in(&credits.replace("-theme", "-theme-2")));
    assert_eq!(
        open_theme(&desk.paths, "salt-road").unwrap().pictures()[0].name(),
        "1.png"
    );
}

#[test]
fn a_missing_license_is_named_and_long_credits_keep_the_source() {
    let bare = Published {
        license: None,
        notice: None,
        ..Published::new("bay", "Bay")
    };
    let long = Published {
        owner: "o".repeat(39),
        author: "Someone With A Very Long Name Indeed".into(),
        notice: Some(format!("MIT License\nCopyright {}", "x".repeat(60))),
        ..Published::new(&"s".repeat(40), "Long")
    };
    let hostile = Published {
        license: Some("https://y".into()),
        notice: None,
        palette: Some("background='#101820'\nforeground='#ffffff'\naccent='#7fc8d8'\nauthor='me@example.org'\nname='/etc/passwd'\nlicense='http://x'".into()),
        ..Published::new("odd", "Odd/../One")
    };
    let desk = Desk::publishing(&[bare.clone(), long.clone(), hostile.clone()]);
    let credits = |theme: &Published| {
        let imported = desk.import(&theme.slug).unwrap();
        let rows = imported.report.rows();
        (imported.theme.name.clone(), rows[0].1.to_owned())
    };
    let source = |theme: &Published| format!("github.com/{} · {}", theme.project(), &theme.commit()[..12]);
    assert_eq!(
        credits(&bare),
        ("Bay".into(), format!("Omarchy · {} · No license", source(&bare)))
    );
    assert!(lacks_license(&credits(&bare).1));
    let (_, credit) = credits(&long);
    assert!(credit.contains(&format!("github.com/{}", long.project())) && credit.contains("MIT"));
    assert!(
        credit.ends_with(&"x".repeat(60)) && credit.contains("Someone With"),
        "{credit}"
    );
    assert_eq!(
        credits(&hostile),
        (
            "Odd".into(),
            format!("Omarchy · {} · See themes.omarchy.org", source(&hostile))
        )
    );
}

#[test]
fn an_unknown_name_a_foreign_repository_and_an_absent_site_each_say_what_is_wrong() {
    let desk = Desk::publishing(&[Published::new("bay", "Bay")]);
    let refused = |address: &str, kind, words: &str| {
        let error = desk.import(address).unwrap_err();
        assert_eq!(error.kind, kind);
        assert!(error.message.contains(words), "{}", error.message);
    };
    refused("fjord", ErrorKind::InvalidInput, "no theme called “fjord”");
    let entry = |repo: &str, slug: &str| {
        json!({"slug": slug, "name": "Bay", "repo": repo, "mode": "dark", "commit": "a".repeat(40),
            "license": null, "author": {"login": "tide"}})
    };
    let put = |body: &[u8]| desk.site.put(&Site::entry_url("bay"), body).unwrap();
    put(entry("https://example.org/tide/bay", "bay").to_string().as_bytes());
    refused("bay", ErrorKind::InvalidInput, "“Bay” is not kept on GitHub");
    put(entry("https://github.com/tide/bay", "cove").to_string().as_bytes());
    refused("bay", ErrorKind::Unavailable, "cannot read");
    put(b"<!doctype html>");
    refused("bay", ErrorKind::Unavailable, "cannot read");
    put(&vec![b' '; MAX_ENTRY as usize + 1]);
    refused("bay", ErrorKind::Unavailable, "more than CrowbarOS reads");
    let mut later = entry("https://github.com/tide/bay", "bay");
    later["schema_version"] = json!(2);
    put(later.to_string().as_bytes());
    refused("bay", ErrorKind::Unavailable, "newer format");
    put(entry("https://github.com/tide/gone", "bay").to_string().as_bytes());
    refused("bay", ErrorKind::Unavailable, "“Bay” is no longer on GitHub");
    refused(
        "github.com/tide/gone",
        ErrorKind::Unavailable,
        "GitHub does not have this theme",
    );
    desk.site.go_away().unwrap();
    refused(
        "bay",
        ErrorKind::Unavailable,
        "The Omarchy Marketplace cannot be reached",
    );
    refused(
        "github.com/tide/bay",
        ErrorKind::Unavailable,
        "GitHub cannot be reached",
    );
    let hosts = ["https://cdn.themes.omarchy.org/", "https://api.github.com/"];
    assert!(
        desk.site
            .requests()
            .iter()
            .all(|url| hosts.iter().any(|host| url.starts_with(host)))
    );
}

#[test]
fn a_repository_without_readable_colors_takes_the_ones_the_site_read() {
    let mut without = Published::new("ember", "Ember");
    without.palette = None;
    let mut broken = Published::new("coal", "Coal");
    broken.palette = Some("[colors]\nprimary = 1".into());
    let desk = Desk::publishing(&[without.clone(), broken]);
    for slug in ["ember", "coal"] {
        let imported = desk.import(slug).unwrap();
        assert_eq!(imported.theme.colors().canvas, 0x101820);
        assert!(
            serde_json::to_string(&imported.report)
                .unwrap()
                .contains("read by the marketplace")
        );
    }
    let error = desk.import(&format!("github.com/{}", without.project())).unwrap_err();
    assert_eq!(error.message, "This repository has no colors.toml.");
}

#[test]
fn heavy_wallpapers_wait_until_they_are_asked_for_and_the_colors_come_at_once() {
    let theme = Published {
        pictures: vec![
            ("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("b.png".into(), ONE_ORANGE_PIXEL_PNG.to_vec()),
        ],
        sizes: vec![("a.png".into(), 25_000_000)],
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::publishing(std::slice::from_ref(&theme));
    let imported = desk.import("bay").unwrap();
    assert!(imported.theme.pictures().is_empty());
    let left = imported.report.wallpapers_left().unwrap();
    assert_eq!(
        (left.count, left.bytes),
        (2, 25_000_000 + ONE_ORANGE_PIXEL_PNG.len() as u64)
    );
    assert!(!desk.site.requests().iter().any(|url| url.contains("backgrounds/")));

    let pictures = imported.theme.left().unwrap();
    assert_eq!(pictures.left(), left);
    let watch = Watch {
        cancelled: &|| false,
        progress: &|_| (),
    };
    assert!(pictures.read(&desk.paths, watch).is_err());
    assert!(desk.import_all("bay", true).is_err());
    let exact = Published {
        sizes: Vec::new(),
        ..theme
    };
    desk.site.publish(&[exact]).unwrap();
    assert_eq!(desk.import_all("bay", true).unwrap().theme.pictures().len(), 2);
}

#[test]
fn a_picture_that_cannot_be_used_is_counted_and_the_others_still_come() {
    let theme = Published {
        pictures: vec![
            ("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("b.png".into(), b"version https://git-lfs.github.com/spec/v1".to_vec()),
            ("c.png".into(), ONE_BLUE_PIXEL_PNG[..20].to_vec()),
            ("d.jpg".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("e.png".into(), Vec::new()),
            ("f.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("bad..name.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
        ],
        sizes: vec![("f.png".into(), 65 * 1024 * 1024)],
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::publishing(&[theme]);
    let imported = desk.import("bay").unwrap();
    assert_eq!(imported.theme.pictures().len(), 1);
    let report = serde_json::to_value(&imported.report).unwrap();
    for words in [
        "Pictures that cannot be read (4)",
        "Mismatched extensions (1)",
        "Pictures that are too large (1)",
    ] {
        assert!(report["skipped"].as_str().unwrap().contains(words), "{report}");
    }
}

#[test]
fn an_import_tells_how_far_it_is_and_stops_at_once_when_asked() {
    let pictures = [("a.png", ONE_BLUE_PIXEL_PNG), ("b.png", ONE_ORANGE_PIXEL_PNG)];
    let theme = Published {
        pictures: pictures
            .iter()
            .map(|(name, bytes)| ((*name).into(), bytes.to_vec()))
            .collect(),
        ..Published::new("bay", "Bay")
    };
    let size: usize = pictures.iter().map(|(_, bytes)| bytes.len()).sum();
    let desk = Desk::publishing(std::slice::from_ref(&theme));
    let steps = RefCell::new(Vec::new());
    let watch = Watch {
        cancelled: &|| false,
        progress: &|step| steps.borrow_mut().push(step),
    };
    import_omarchy(&desk.paths, "bay", false, watch).unwrap();
    let steps = steps.into_inner();
    assert_eq!(steps[0], Progress::Colors);
    let read: Vec<_> = steps
        .iter()
        .filter_map(|step| match step {
            Progress::Pictures { read, total } => {
                assert_eq!(*total, size as u64);
                Some(*read)
            }
            Progress::Colors => None,
        })
        .collect();
    assert!(read.is_sorted() && read[0] == 0 && *read.last().unwrap() == size as u64);

    let held = Site::raw_url(&theme, "backgrounds/b.png");
    desk.site.hold(&held).unwrap();
    let reached = Cell::new(None);
    let watch = Watch {
        cancelled: &|| {
            reached
                .get()
                .is_some_and(|at: Instant| at.elapsed() > Duration::from_millis(100))
        },
        progress: &|step| {
            if matches!(step, Progress::Pictures { read, .. } if read as usize == ONE_BLUE_PIXEL_PNG.len())
                && reached.get().is_none()
            {
                reached.set(Some(Instant::now()));
            }
        },
    };
    let started = Instant::now();
    let error = import_omarchy(&desk.paths, "bay", false, watch).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!desk.paths.config_dir().exists());
}

fn wait_for<T>(mut found: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn only_shown_pictures_are_asked_for_and_a_kept_one_needs_no_network() {
    let themes: Vec<_> = (0..12)
        .map(|number| Published::new(&format!("bay-{number}"), "Bay"))
        .collect();
    let desk = Desk::publishing(&themes);
    for theme in &themes[..11] {
        desk.site.put(&Site::preview_url(theme), &ONE_BLUE_PIXEL_PNG).unwrap();
    }
    let market = desk.market();
    let catalog = market.refresh(None, &|| false).unwrap();
    let preview = |number: usize| {
        let slug = &themes[number].slug;
        catalog
            .themes()
            .iter()
            .find(|theme| theme.slug() == slug)
            .unwrap()
            .preview()
    };
    let (queue, mut arrivals) = market.previews(|made| made.map(|picture| picture.width).ok());
    assert_eq!(desk.site.requests().len(), 1);

    let held = Site::preview_url(&themes[0]);
    desk.site.hold(&held).unwrap();
    queue.show([preview(0)]);
    wait_for(|| desk.site.requests().contains(&held).then_some(()));
    queue.show([preview(1), preview(11)]);
    let mut came: Vec<_> = (0..2).map(|_| pollster(&mut arrivals)).collect();
    came.sort_by_key(|(_, made)| made.is_none());
    assert_eq!(came, [(preview(1), Some(1)), (preview(11), None)]);
    queue.show([preview(0)]);
    desk.site.release(&held).unwrap();
    assert_eq!(pollster(&mut arrivals), (preview(0), Some(1)));
    assert!(!desk.site.requests().iter().any(|url| url.contains("bay-5/")));

    desk.site.go_away().unwrap();
    let before = desk.site.requests().len();
    let (queue, mut arrivals) = desk.market().previews(|made| made.map(|picture| picture.width).ok());
    queue.show([preview(1)]);
    assert_eq!(pollster(&mut arrivals), (preview(1), Some(1)));
    assert_eq!(desk.site.requests().len(), before);
}

fn pollster<T: Send + 'static>(
    arrivals: &mut crate::appearance::thumbnails::ThumbnailArrivals<T, Preview>,
) -> (Preview, T) {
    wait_for(|| {
        let mut next = std::pin::pin!(arrivals.next());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match next.as_mut().poll(&mut context) {
            std::task::Poll::Ready(found) => Some(found.unwrap()),
            std::task::Poll::Pending => None,
        }
    })
}

#[test]
fn the_command_searches_in_pages_and_names_the_theme_that_came_from_here() {
    let mut themes: Vec<_> = (0..60)
        .map(|number| Published::new(&format!("bay-{number:02}"), &format!("Bay {number:02}")))
        .collect();
    themes[7].dark = false;
    let desk = Desk::publishing(&themes);
    let run = |args| run_json("theme", "marketplace", args, &desk.paths).unwrap().1;
    let first = run(json!({}));
    assert_eq!((&first["total"], &first["next_offset"]), (&json!(60), &json!(50)));
    assert_eq!(first["themes"].as_array().unwrap().len(), 50);
    let rest = run(json!({"offset": 50}));
    assert_eq!(rest["themes"].as_array().unwrap().len(), 10);
    assert_eq!(rest["next_offset"], json!(null));
    assert!(run(json!({"offset": 900}))["themes"].as_array().unwrap().is_empty());
    let light = run(json!({"query": "BAY", "appearance": "light"}));
    assert_eq!(light["themes"][0]["slug"], "bay-07");
    assert_eq!(light["themes"][0]["library_id"], json!(null));
    let args = json!({"name": "Mine", "import": {"format": "omarchy", "address": "bay-07"}});
    run_json("theme", "create", args, &desk.paths).unwrap();
    assert_eq!(run(json!({"query": "07"}))["themes"][0]["library_id"], "mine");
    assert_eq!(
        desk.site
            .requests()
            .iter()
            .filter(|url| url.contains("catalog"))
            .count(),
        1
    );
    desk.made_older(3 * HOUR);
    desk.site.go_away().unwrap();
    let old = run(json!({"query": "07"}));
    assert!(old["warning"].as_str().unwrap().contains("cannot be reached"));
    assert!(old["age_minutes"].as_u64().unwrap() >= 179);
}

#[test]
fn a_name_from_the_list_finds_its_theme_and_a_shared_one_offers_the_choices() {
    let desk = Desk::publishing(&[
        Published::new("blackgold", "Black Gold"),
        Published::new("quiet-forest", "静かな森"),
        Published::new("nord", "Nord Classic"),
        Published::new("nord-ice", "Nord"),
        Published::new("nord-fire", "NORD"),
        Published::new("salt-road", "Salt: Road"),
    ]);
    let found = |name: &str| desk.import(name).map(|imported| imported.theme.name);
    for (typed, name) in [
        ("black  gold", "Black Gold"),
        ("blackgold", "Black Gold"),
        ("nord", "Nord Classic"),
        ("nord classic", "Nord Classic"),
        ("Salt Road", "Salt: Road"),
    ] {
        assert_eq!(found(typed).unwrap(), name, "{typed}");
    }
    assert!(desk.import("静かな森").is_ok());
    let shared = found("Nord").unwrap_err();
    assert_eq!(
        shared.message,
        "2 marketplace themes are called “Nord”. Use one of these names instead: nord-fire, nord-ice."
    );
    for unknown in ["fjord", "Black Golden", "nord..", "%2e%2e"] {
        let error = found(unknown).unwrap_err();
        assert!(error.message.contains(&format!("no theme called “{unknown}”")));
    }
    let asked = desk.site.requests();
    assert_eq!(asked.iter().filter(|url| url.contains("catalog")).count(), 1);
    assert!(!asked.iter().any(|url| url.contains("..") || url.contains('%')));
    desk.made_older(3 * HOUR);
    desk.site.refuse(&Site::catalog_url(), 503).unwrap();
    assert_eq!(found("Black Gold").unwrap(), "Black Gold");
    for unknown in ["fjord", "Fjord", "Deep Fjord", "Fjord: One"] {
        let error = found(unknown).unwrap_err();
        assert!(error.message.contains("status 503"), "{unknown}: {}", error.message);
    }
}

#[test]
fn a_theme_that_left_the_list_is_named_as_its_card_named_it() {
    let desk = Desk::publishing(&[Published::new("bay", "Bay: Night Edition")]);
    let catalog = desk.market().refresh(None, &|| false).unwrap();
    let watch = Watch {
        cancelled: &|| false,
        progress: &|_| (),
    };
    let import = || import_listed(&desk.paths, &catalog.themes()[0], false, watch);
    assert_eq!(import().unwrap().theme.name, "Bay: Night Edition");
    desk.site.refuse(&Site::entry_url("bay"), 404).unwrap();
    assert_eq!(
        import().unwrap_err().message,
        "“Bay: Night Edition” is no longer in the Omarchy Marketplace."
    );
}

#[test]
fn a_fork_is_known_by_its_own_repository_whatever_its_author_credits() {
    let old = Published {
        owner: "harbor".into(),
        ..Published::new("old", "Old")
    };
    let mut fork = Published::new("bay", "Bay");
    let line = |field: &str| format!("{field} = 'github.com/{} · 0123456789ab'\n", old.project());
    fork.palette = fork
        .palette
        .map(|text| text + &line("credits") + &line("author") + &line("license"));
    let desk = Desk::publishing(&[fork.clone(), old]);
    let made = desk.import("bay").unwrap();
    save_theme(&desk.paths, &made.theme).unwrap();
    let credits = made.theme.credits().unwrap();
    assert_eq!(sourced(&credits).unwrap().project, fork.project());
    let page = marketplace(&desk.paths, &MarketplaceArgs::default(), &|| false).unwrap();
    for theme in &page.themes {
        assert_eq!(theme.library_id.is_some(), theme.slug == "bay", "{}", theme.slug);
    }
}

#[test]
fn a_license_is_found_under_its_usual_names_and_an_odd_one_never_stops_an_import() {
    let bay = Published {
        notice: None,
        license: None,
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::publishing(std::slice::from_ref(&bay));
    let colors = bay.palette.as_ref().unwrap().len();
    let imported = |name: &str, mode: &str, text: &[u8], size: usize| {
        let sha = "a".repeat(40);
        let tree = json!({"truncated": false, "tree": [
            {"path": name, "type": "blob", "mode": mode, "sha": sha, "size": size},
            {"path": "license-notes", "type": "blob", "mode": "100644", "sha": sha, "size": 5},
            {"path": "colors.toml", "type": "blob", "mode": "100644", "sha": sha, "size": colors}]});
        let api = format!("https://api.github.com/repos/{}", bay.project());
        let url = format!("{api}/git/trees/{}", bay.commit());
        desk.site.put(&url, tree.to_string().as_bytes()).unwrap();
        desk.site.put(&Site::raw_url(&bay, name), text).unwrap();
        let made = desk.import(&format!("https://github.com/{}", bay.project())).unwrap();
        let credits = made.theme.credits().unwrap();
        let license = sourced(&credits).unwrap().license.to_owned();
        assert_eq!(lacks_license(&credits), license == "No license");
        (credits, license, serde_json::to_string(&made.report).unwrap())
    };
    let latin = b"MIT License\n\nCopyright (c) 2026 \xc9lan\n\x0c";
    let marked = b"# The MIT License\n\n**Copyright (c) 2026 Tide**\n";
    for (name, text, license, holder) in [
        ("LICENSE", latin.as_slice(), "MIT License", "Copyright (c) 2026 Élan"),
        ("license.md", marked, "The MIT License", "Copyright (c) 2026 Tide"),
        ("COPYING", b"\xff\xfe\0\0", "See COPYING", ""),
        ("Licence.txt", b"", "See Licence.txt", ""),
        ("NOTES", b"MIT License", "No license", ""),
    ] {
        let (credits, found, _) = imported(name, "100644", text, text.len());
        assert_eq!(found, license, "{name}");
        assert!(credits.ends_with(holder), "{credits}");
    }
    for (mode, size) in [("120000", 7), ("100644", 70_000)] {
        let (_, license, report) = imported("LICENSE", mode, b"", size);
        assert_eq!(license, "See LICENSE");
        assert!(report.contains("LICENSE, which cannot be read"), "{report}");
    }
}

#[test]
fn what_is_said_about_a_license_is_the_sites_word_then_the_repositorys() {
    let colors = Published::new("bay", "Bay").palette.unwrap();
    let bay = |license: Option<&str>, own: Option<&str>, notice: Option<&str>| Published {
        license: license.map(str::to_owned),
        palette: Some(own.map_or_else(|| colors.clone(), |own| format!("{colors}license = '{own}'\n"))),
        notice: notice.map(str::to_owned),
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::new();
    let said = |theme: &Published| {
        desk.site.publish(std::slice::from_ref(theme)).unwrap();
        let credits = desk.import("bay").unwrap().theme.credits().unwrap();
        let license = sourced(&credits).unwrap().license.to_owned();
        assert_eq!(lacks_license(&credits), license == "No license", "{credits}");
        license
    };
    const PAGES: &str = "See themes.omarchy.org";
    let long = "Free for all. ".repeat(12);
    for (site, own, notice, expected) in [
        (Some("GPL-3.0"), Some("MIT"), Some("MIT License"), "GPL-3.0"),
        (None, Some("CC0"), Some("MIT License"), "CC0"),
        (None, None, Some("The Unlicense license"), "The Unlicense license"),
        (Some("NOASSERTION"), None, Some("MIT License"), "MIT License"),
        (
            Some("noassertion"),
            Some("None"),
            Some("Do as you like."),
            "See LICENSE",
        ),
        (Some("NONE"), Some("NoAssertion"), None, "No license"),
        (Some("none"), Some("MIT · CC0"), None, "MIT, CC0"),
        (None, Some("no license"), Some("ISC License"), "ISC License"),
        (None, None, None, "No license"),
        (Some("MIT OR Apache-2.0"), Some("CC0"), None, "MIT OR Apache-2.0"),
        (Some("example.org/terms"), Some("MIT"), Some("MIT License"), PAGES),
        (Some(" \u{200b}"), None, None, "No license"),
        (None, Some("MIT/Apache-2.0"), None, "See colors.toml"),
        (
            None,
            Some("https://example.org/MIT"),
            Some("MIT License"),
            "See colors.toml",
        ),
        (None, Some("CC BY 4.0: share alike"), None, "See colors.toml"),
        (None, Some(&long), None, "See colors.toml"),
        (None, None, Some("License: https://example.org/x"), "See LICENSE"),
    ] {
        assert_eq!(said(&bay(site, own, notice)), expected, "{site:?} {own:?} {notice:?}");
    }
    let mut claims = bay(Some("MIT"), None, None);
    claims.palette = Some(format!("{colors}credits = 'Tide · No license'\n"));
    assert_eq!(said(&claims), "MIT");
    claims.license = None;
    claims.palette = Some(format!("{colors}license = 7\n"));
    assert_eq!(said(&claims), "See colors.toml");
}

#[test]
fn a_colors_file_whose_colors_cannot_be_used_still_says_who_made_it_and_under_which_license() {
    let desk = Desk::new();
    for (own, expected) in [
        (
            "accent = '#7fc8d8'\nauthor = 'Nova Lin'\nlicense = 'GPL-3.0'\n",
            "GPL-3.0 · Nova Lin",
        ),
        (
            "author = 'Nova Lin'\nlicense = 'MIT/X11'\n[colors]\nbackground = 'sea'\n",
            "See colors.toml · Nova Lin",
        ),
        (
            "credits = 'After Fjord'\nlicense = ['MIT', 'ISC']\nbackground = 'sea'\n",
            "See colors.toml · After Fjord",
        ),
        ("license = 'MIT\n", "No license"),
    ] {
        let theme = Published {
            license: None,
            notice: None,
            palette: Some(own.into()),
            ..Published::new("bay", "Bay")
        };
        desk.site.publish(std::slice::from_ref(&theme)).unwrap();
        let imported = desk.import("bay").unwrap();
        let credits = imported.theme.credits().unwrap();
        let commit = &theme.commit()[..12];
        assert_eq!(
            credits,
            format!("Omarchy · github.com/{} · {commit} · {expected}", theme.project())
        );
        assert_eq!(lacks_license(&credits), expected == "No license");
        let report = serde_json::to_string(&imported.report).unwrap();
        assert!(report.contains("Colors read by the marketplace"), "{report}");
    }
}

#[test]
fn the_longest_project_on_github_keeps_its_commit_and_license_in_credits_that_can_be_exported() {
    use crate::appearance::export::{ExportSource, ThemeExportArgs, export};
    for (owner, slug) in [
        ("o".repeat(39), "s".repeat(100)),
        ("o".repeat(39), format!(".{}..{}", "s".repeat(30), "s".repeat(31))),
        ("o-".to_owned(), "s".repeat(64)),
    ] {
        for (license, palette) in [
            (None, String::new()),
            (Some("L".repeat(40)), String::new()),
            (None, format!("license = '{}'\n", "l".repeat(120))),
        ] {
            let base = Published::new("bay", "Bay");
            let theme = Published {
                owner: owner.clone(),
                project_slug: Some(slug.clone()),
                notice: None,
                license: license.clone(),
                author: "Nova Lin".into(),
                palette: base.palette.clone().map(|colors| colors + &palette),
                ..base
            };
            let desk = Desk::publishing(std::slice::from_ref(&theme));
            for address in ["bay".to_owned(), format!("https://github.com/{}", theme.project())] {
                let imported = desk.import(&address).unwrap();
                let credits = imported.theme.credits().unwrap();
                let source = sourced(&credits).unwrap();
                assert_eq!(source.project, theme.project());
                assert_eq!(source.commit, &theme.commit()[..12]);
                let listed = license.as_deref().filter(|_| address == "bay");
                let whole = "l".repeat(120);
                let own = if slug.len() > 80 || owner.len() > 30 {
                    "See colors.toml"
                } else {
                    &whole
                };
                let own = (!palette.is_empty()).then_some(own);
                assert_eq!(source.license, listed.or(own).unwrap_or("No license"));
            }
            let saved = save_imported(&desk.paths, &desk.import("bay").unwrap(), &|| false).unwrap();
            let kept = open_theme(&desk.paths, saved.id().unwrap()).unwrap();
            let args = ThemeExportArgs {
                source: ExportSource::Theme {
                    theme: saved.id().unwrap().to_owned(),
                    expected_version: kept.version().unwrap(),
                    author: "Tide".into(),
                    license: "CC0-1.0".into(),
                },
                destination: desk.home.path().join("export"),
                confirm: None,
            };
            let report = export(&desk.paths, &args).unwrap();
            assert_eq!(report.attribution.credits, kept.credits());
        }
    }
}

#[test]
fn a_card_takes_the_version_checked_by_now_but_never_another_repository() {
    let bay = Published::new("bay", "Bay");
    let desk = Desk::publishing(std::slice::from_ref(&bay));
    let catalog = desk.market().refresh(None, &|| false).unwrap();
    let watch = Watch {
        cancelled: &|| false,
        progress: &|_| (),
    };
    let import = || import_listed(&desk.paths, &catalog.themes()[0], false, watch);

    let newer = Published {
        revision: 1,
        ..bay.clone()
    };
    assert_ne!(newer.commit(), bay.commit());
    desk.site.publish(std::slice::from_ref(&newer)).unwrap();
    let credits = import().unwrap().theme.credits().unwrap();
    assert_eq!(sourced(&credits).unwrap().commit, &newer.commit()[..12]);

    let other = Published {
        owner: "harbor".into(),
        ..bay
    };
    desk.site.publish(std::slice::from_ref(&other)).unwrap();
    let before = desk.site.requests().len();
    let error = import().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(error.message.contains("“Bay” has changed in the marketplace"));
    assert_eq!(desk.site.requests()[before..], [Site::entry_url("bay")]);
    assert!(desk.import("bay").is_ok());
}

#[test]
fn a_theme_that_moved_and_an_answer_that_is_too_large_are_named_for_what_they_are() {
    let bay = Published::new("bay", "Bay");
    let desk = Desk::publishing(std::slice::from_ref(&bay));
    let refused = |address: &str| desk.import(address).unwrap_err().message;
    let api = format!("https://api.github.com/repos/{}", bay.project());
    for status in [301, 302, 307, 308] {
        for revision in ["HEAD", &bay.commit()] {
            desk.site.refuse(&format!("{api}/commits/{revision}"), status).unwrap();
        }
        assert!(refused(&format!("github.com/{}", bay.project())).contains("This repository has moved."));
        let listed = refused("bay");
        assert!(listed.contains("“Bay” has moved on GitHub") && listed.contains(&bay.project()));
    }
    for (status, words) in [(302, "has moved"), (500, "status 500"), (429, "status 429")] {
        desk.site.refuse(&Site::entry_url("bay"), status).unwrap();
        assert!(refused("bay").contains(words));
    }
}

#[test]
fn an_import_from_the_network_goes_on_past_links_and_files_that_are_too_large() {
    let base = Published {
        pictures: vec![
            ("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("b.png".into(), ONE_ORANGE_PIXEL_PNG.to_vec()),
        ],
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::new();
    let large = base.palette.clone().unwrap() + &" ".repeat(256 * 1024);
    for theme in [
        Published {
            links: vec!["colors.toml".into()],
            ..base.clone()
        },
        Published {
            palette: Some(large),
            ..base.clone()
        },
        Published {
            palette: Some("\u{0}".into()),
            ..base.clone()
        },
    ] {
        desk.site.publish(std::slice::from_ref(&theme)).unwrap();
        let imported = desk.import("bay").unwrap();
        assert_eq!(imported.theme.colors().canvas, 0x101820);
        assert_eq!(imported.theme.pictures().len(), 2);
        assert!(
            serde_json::to_string(&imported.report)
                .unwrap()
                .contains("read by the marketplace")
        );
        assert!(desk.import(&format!("github.com/{}", theme.project())).is_err());
    }
    let linked = Published {
        links: vec!["a.png".into()],
        ..base.clone()
    };
    let folder = Published {
        links: vec!["backgrounds".into()],
        ..base
    };
    for (theme, pictures, words) in [
        (linked, 1, "Pictures that are only links (1)"),
        (folder, 0, "The backgrounds folder, which cannot be read"),
    ] {
        desk.site.publish(std::slice::from_ref(&theme)).unwrap();
        for address in ["bay".to_owned(), format!("github.com/{}", theme.project())] {
            let imported = desk.import(&address).unwrap();
            assert_eq!(imported.theme.pictures().len(), pictures);
            let report = serde_json::to_value(&imported.report).unwrap();
            assert!(report["skipped"].as_str().unwrap().contains(words), "{report}");
        }
    }
}

#[test]
fn hidden_text_never_leaves_a_repository() {
    let hidden = "\u{202e}\u{61c}\u{e0041}\u{e007f}\u{ad}";
    let bay = Published {
        palette: Published::new("bay", "Bay").palette.map(|text| {
            format!(
                "{text}author = 'No{hidden}va'\ncredits = '{hidden}'\nname = 'B{hidden}ay'\nlicense = 'M{hidden}IT'\n"
            )
        }),
        license: None,
        notice: Some(format!("ISC{hidden} License\nCopyright{hidden} Tide\n")),
        pictures: vec![
            ("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            (format!("b{hidden}.png"), ONE_ORANGE_PIXEL_PNG.to_vec()),
        ],
        ..Published::new("bay", &format!("B{hidden}ay"))
    };
    let desk = Desk::publishing(std::slice::from_ref(&bay));
    for address in ["bay".to_owned(), format!("github.com/{}", bay.project())] {
        let imported = desk.import(&address).unwrap();
        assert_eq!(imported.theme.name, "B ay");
        assert_eq!(imported.theme.pictures().len(), 1);
        let args = json!({"name": "Mine", "import": {"format": "omarchy", "address": address}});
        let (action, made) = run_json("theme", "create", args, &desk.paths).unwrap();
        let credits = made["import"]["credits"].as_str().unwrap();
        assert!(credits.contains("No va") && credits.contains("M IT"), "{credits}");
        for text in [
            credits,
            &made["import"].to_string(),
            &format_human(action, &made).replace('\n', ""),
        ] {
            assert!(!text.contains(unseen), "{text:?}");
        }
        let args = json!({"id": "mine", "expected_version": made["version"]});
        run_json("theme", "delete", args, &desk.paths).unwrap();
    }
}

#[test]
fn a_search_is_as_long_as_it_says_it_may_be_and_one_wallpaper_is_one() {
    let heavy = Published {
        pictures: vec![("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec())],
        sizes: vec![("a.png".into(), 30_000_000)],
        ..Published::new("bay", "Bay")
    };
    let desk = Desk::publishing(&[heavy]);
    let search = |length| {
        run_json(
            "theme",
            "marketplace",
            json!({"query": "é".repeat(length)}),
            &desk.paths,
        )
    };
    let error = search(201).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert!(desk.site.requests().is_empty());
    assert!(search(200).is_ok());
    let args = json!({"name": "Mine", "import": {"format": "omarchy", "address": "bay"}});
    let (action, made) = run_json("theme", "create", args, &desk.paths).unwrap();
    let told = format_human(action, &made);
    assert!(told.contains("Not downloaded · 1 wallpaper, 30 MB."), "{told}");
}

fn note(desk: &Desk, theme: &str) -> std::path::PathBuf {
    let folder = desk.home.path().join("cache/omarchy-marketplace/wallpapers-left");
    folder.join(format!("{theme}.json"))
}

fn heavy_bay() -> Published {
    Published {
        pictures: vec![("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec())],
        sizes: vec![("a.png".into(), 30_000_000)],
        ..Published::new("bay", "Bay")
    }
}

#[test]
fn a_note_is_read_as_a_file_that_anybody_may_have_changed() {
    use std::os::unix::fs::symlink;
    let desk = Desk::publishing(&[heavy_bay()]);
    let imported = desk.import("bay").unwrap();
    let saved = save_imported(&desk.paths, &imported, &|| false).unwrap();
    let asked = desk.site.requests().len();
    let offered = || {
        let open = open_theme(&desk.paths, saved.id().unwrap()).unwrap();
        open.left().map(|left| left.left())
    };
    assert_eq!(offered(), imported.report.wallpapers_left());
    assert_eq!(desk.site.requests().len(), asked);

    let note = note(&desk, "bay");
    let bytes = fs::read(&note).unwrap();
    let whole: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let with = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut changed = whole.clone();
        change(&mut changed);
        fs::write(&note, changed.to_string()).unwrap();
        offered().is_some()
    };
    assert!(with(&|_| ()));
    let twice = json!([whole["files"][0], whole["files"][0]]);
    for (field, value) in [
        ("project", json!("tidewright/other")),
        ("project", json!("../../x")),
        ("commit", json!("b".repeat(40))),
        ("commit", json!("../..")),
        ("commit", json!("")),
        ("files", json!([])),
        ("files", twice),
        ("unknown", json!(1)),
    ] {
        assert!(!with(&|note| note[field] = value.clone()), "{field} {value}");
    }
    for (field, value) in [
        ("name", json!("../a.png")),
        ("name", json!("a.sh")),
        ("name", json!("a\n.png")),
        ("name", json!("a\u{202e}.png")),
        ("name", json!("a\u{e0041}.png")),
        ("size", json!(0)),
        ("size", json!(1_u64 << 40)),
        ("blob", json!("a".repeat(39))),
        ("blob", json!(null)),
    ] {
        assert!(
            !with(&|note| note["files"][0][field] = value.clone()),
            "{field} {value}"
        );
    }
    assert!(with(&|_| ()));

    let elsewhere = desk.home.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let foreign = elsewhere.join("bay.json");
    fs::rename(&note, &foreign).unwrap();
    symlink(&foreign, &note).unwrap();
    assert!(offered().is_none());
    fs::remove_file(&note).unwrap();
    let folder = note.parent().unwrap();
    fs::remove_dir(folder).unwrap();
    symlink(&elsewhere, folder).unwrap();
    assert!(offered().is_none());
    fs::write(elsewhere.join("letters.json"), "mine").unwrap();
    let again = save_imported(&desk.paths, &imported, &|| false).unwrap();
    for id in ["bay", again.id().unwrap()] {
        let version = open_theme(&desk.paths, id).unwrap().version().unwrap();
        delete_theme(&desk.paths, id, &version).unwrap();
    }
    let mut kept: Vec<_> = fs::read_dir(&elsewhere)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    kept.sort();
    assert_eq!(kept, ["bay.json", "letters.json"]);
}

#[test]
fn a_picture_is_known_by_the_name_that_git_gives_its_contents() {
    use crate::appearance::library::source::blob_id;
    for (contents, id) in [
        ("", "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"),
        ("hello\n", "ce013625030ba8dba906f756967f9e9ca394464a"),
    ] {
        assert_eq!(blob_id(contents.as_bytes()), id);
    }
}

/// Bay as it is imported with its two wallpapers, as it is without them, and what comes later.
fn whole_and_light() -> (Imported, Imported, Vec<crate::appearance::library::Picture>) {
    let bay = |sizes| Published {
        pictures: vec![
            ("a.png".into(), ONE_BLUE_PIXEL_PNG.to_vec()),
            ("b.png".into(), ONE_ORANGE_PIXEL_PNG.to_vec()),
        ],
        sizes,
        ..Published::new("bay", "Bay")
    };
    let shop = Desk::publishing(&[bay(vec![("a.png".into(), 30_000_000)])]);
    let light = shop.import("bay").unwrap();
    shop.site.publish(&[bay(Vec::new())]).unwrap();
    let whole = shop.import("bay").unwrap();
    assert!(light.theme.left().is_some() && whole.theme.left().is_none());
    assert_eq!(whole.theme.selected(), Some(0));
    assert!(!whole.theme.chose_wallpaper());
    let later = whole.theme.pictures().to_vec();
    (whole, light, later)
}

#[derive(Clone, Copy)]
enum Desktop {
    Plain(crowbar_theme::wallpaper::Plain),
    Pinned,
    KeptShipped,
}

impl Desktop {
    fn put_on(self, paths: &AppearancePaths) {
        use crate::appearance::{self, AppearanceChange, WallpaperChange};
        let mut change = AppearanceChange::default();
        match self {
            Self::Plain(kind) => change.wallpaper = Some(WallpaperChange::Plain(kind)),
            Self::KeptShipped => change.setup.keep = Some(true),
            Self::Pinned => {
                let (revision, _) = appearance::load_for_edit(paths).unwrap();
                appearance::set_personal_wallpaper(paths, &revision, (1, 1), 1, 1, &[7; 4]).unwrap();
                return;
            }
        }
        appearance::apply(paths, &change).unwrap();
    }
}

#[test]
fn an_import_and_the_wallpapers_that_come_later_leave_what_the_person_put_on_the_desktop() {
    use crate::appearance::{
        self,
        library::{WorkingTheme, save_and_apply},
    };
    use crowbar_theme::wallpaper::Plain;
    let (whole, light, later) = whole_and_light();
    let gradient = Desktop::Plain(Plain::Gradient);
    let solid = Desktop::Plain(Plain::Solid);
    for before in [gradient, solid, Desktop::Pinned, Desktop::KeptShipped] {
        let waits_for_choice = matches!(before, Desktop::Plain(_));
        for all in [true, false] {
            let desk = Desk::new();
            before.put_on(&desk.paths);
            let paths = &desk.paths;
            let desktop = || paths.theme_store().display_appearance().unwrap();
            let shown = || {
                let desktop = desktop();
                let pixels = desktop.wallpaper_bytes(&paths.theme_store()).unwrap();
                let source = appearance::load_for_edit(paths).unwrap().0.wallpaper_source();
                let setup = desktop.wallpaper();
                (
                    setup.plain,
                    setup.keep,
                    source,
                    desktop.wallpaper_info().cloned(),
                    pixels,
                )
            };
            let was = shown();
            let by_itself = (!waits_for_choice).then_some(0);
            let has_what_it_should = |theme: &WorkingTheme| {
                assert_eq!(theme.selected(), by_itself);
                assert!(!theme.chose_wallpaper());
                assert_eq!(theme.leaves_wallpaper(&desktop()), waits_for_choice);
            };
            let mut theme = save_imported(paths, if all { &whole } else { &light }, &|| false).unwrap();
            if !all {
                assert_eq!(theme.selected(), None);
                theme.add_pictures(paths, later.clone()).unwrap();
            }
            has_what_it_should(&theme);
            let (mut theme, applied) = save_and_apply(paths, &theme, None).unwrap();
            applied.unwrap();
            assert_eq!(desktop().theme_id(), "bay");
            assert_eq!(shown(), was);
            has_what_it_should(&theme);
            has_what_it_should(&open_theme(paths, "bay").unwrap());
            if waits_for_choice {
                theme.select(1).unwrap();
                save_and_apply(paths, &theme, None).unwrap().1.unwrap();
                assert_eq!(desktop().wallpaper().plain, None);
                assert_eq!(desktop().background(), Some("b.png"));
            }
        }
    }
}

#[test]
fn wallpapers_that_arrive_never_take_the_name_of_one_the_desktop_still_shows() {
    use crate::appearance::{self, AppearanceChange, WallpaperChange};
    let (whole, light, later) = whole_and_light();
    for all in [true, false] {
        let desk = Desk::new();
        let paths = &desk.paths;
        let first = save_imported(paths, &whole, &|| false).unwrap();
        let elsewhere = AppearanceChange {
            wallpaper: Some(WallpaperChange::Picture("bay/b.png".parse().unwrap())),
            ..Default::default()
        };
        appearance::apply(paths, &elsewhere).unwrap();
        delete_theme(paths, "bay", &first.version().unwrap()).unwrap();
        let mut again = save_imported(paths, if all { &whole } else { &light }, &|| false).unwrap();
        if !all {
            again.add_pictures(paths, later.clone()).unwrap();
        }
        let names: Vec<_> = again
            .pictures()
            .iter()
            .map(crate::appearance::library::Picture::name)
            .collect();
        assert_eq!(names, ["a.png", "b-2.png"]);
    }
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Import(bool),
    Name,
    Copy,
    Open(usize),
    Close,
    Download,
    ByHand,
    Edit(u32),
    Remove,
    Undo,
    Save,
    Change(usize, u32),
    Delete(usize),
    Vanish(usize),
    Restore(usize),
    Note(usize, usize),
}

fn act() -> impl Strategy<Value = Act> {
    let any_theme = 0..2_usize;
    prop_oneof![
        3 => any::<bool>().prop_map(Act::Import),
        1 => Just(Act::Name),
        2 => Just(Act::Copy),
        3 => any_theme.clone().prop_map(Act::Open),
        1 => Just(Act::Close),
        5 => Just(Act::Download),
        2 => Just(Act::ByHand),
        3 => (0..0xff_ffff_u32).prop_map(Act::Edit),
        2 => Just(Act::Remove),
        4 => Just(Act::Undo),
        6 => Just(Act::Save),
        1 => (any_theme.clone(), 0..0xff_ffff_u32).prop_map(|(id, seed)| Act::Change(id, seed)),
        3 => any_theme.clone().prop_map(Act::Delete),
        1 => any_theme.clone().prop_map(Act::Vanish),
        1 => any_theme.clone().prop_map(Act::Restore),
        2 => (any_theme, 0..4_usize).prop_map(|(id, kind)| Act::Note(id, kind)),
    ]
}

const IDS: [&str; 2] = ["bay", "bay-copy"];

/// What must be true of the theme in hand and of the library, told without reading either.
#[derive(Default)]
struct Expected {
    waits: bool,
    has: bool,
    before: Vec<bool>,
    offers: std::collections::BTreeMap<String, bool>,
}

#[test]
fn the_offer_of_wallpapers_lives_exactly_as_long_as_the_saved_theme_lacks_them() {
    use crate::appearance::library::{PictureUse, WorkingTheme, restore_theme};
    use crowbar_theme::color::Rgb;
    let shop = Desk::publishing(&[heavy_bay()]);
    let heavy = shop.import("bay").unwrap();
    let exact = Published {
        sizes: Vec::new(),
        ..heavy_bay()
    };
    shop.site.publish(&[exact]).unwrap();
    let whole = shop.import_all("bay", true).unwrap();
    let pictures = whole.theme.pictures().to_vec();
    assert!(heavy.theme.left().is_some() && whole.theme.left().is_none());

    let config = ProptestConfig {
        cases: 160,
        failure_persistence: None,
        ..Default::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let acts = proptest::collection::vec(act(), 1..40);
    let run = |acts: Vec<Act>| {
        let desk = Desk::new();
        let paths = &desk.paths;
        let mine = desk.home.path().join("mine.png");
        fs::write(&mine, ONE_BLUE_PIXEL_PNG).unwrap();
        let mut hand: Option<WorkingTheme> = None;
        let mut trail: Vec<WorkingTheme> = Vec::new();
        let mut expected = Expected::default();
        for act in acts {
            let step = |theme: &WorkingTheme, trail: &mut Vec<WorkingTheme>, expected: &mut Expected| {
                trail.push(theme.clone());
                expected.before.push(expected.has);
            };
            match act {
                Act::Import(all) => {
                    let saved = save_imported(paths, if all { &whole } else { &heavy }, &|| false).unwrap();
                    expected.offers.insert(saved.id().unwrap().to_owned(), !all);
                    (expected.waits, expected.has) = (!all, all);
                    expected.before.clear();
                    trail.clear();
                    hand = Some(saved);
                }
                Act::Name => {
                    let mut blank = WorkingTheme::blank();
                    blank.name = "Bay".into();
                    if save_theme(paths, &blank).is_ok() {
                        assert_eq!(expected.offers.insert("bay".into(), false), None);
                    }
                }
                Act::Copy => {
                    if let Some(theme) = &mut hand {
                        *theme = theme.duplicate();
                        theme.name = "Bay copy".into();
                    }
                }
                Act::Open(id) => {
                    if let Ok(theme) = open_theme(paths, IDS[id]) {
                        expected.waits = expected.offers[IDS[id]];
                        expected.has = !theme.pictures().is_empty();
                        expected.before.clear();
                        trail.clear();
                        hand = Some(theme);
                    }
                }
                Act::Close => hand = None,
                Act::Download => {
                    if let Some(theme) = hand.as_mut().filter(|theme| theme.left().is_some()) {
                        step(theme, &mut trail, &mut expected);
                        assert_eq!(theme.add_pictures(paths, pictures.clone()).unwrap().added, 1);
                        expected.has = true;
                    }
                }
                Act::ByHand => {
                    if let Some(theme) = hand.as_mut().filter(|_| !expected.has) {
                        step(theme, &mut trail, &mut expected);
                        theme.picture(paths, &mine, PictureUse::Add).unwrap();
                        expected.has = true;
                    }
                }
                Act::Edit(seed) => {
                    if let Some(theme) = &mut hand {
                        step(theme, &mut trail, &mut expected);
                        theme.choose_accent(Rgb::from_color(seed));
                    }
                }
                Act::Remove => {
                    if let Some(theme) = hand.as_mut().filter(|theme| !theme.pictures().is_empty()) {
                        step(theme, &mut trail, &mut expected);
                        theme.remove(0).unwrap();
                        expected.has = false;
                    }
                }
                Act::Undo => {
                    if let (Some(theme), Some(earlier)) = (&mut hand, trail.pop()) {
                        *theme = theme.returned_to(&earlier);
                        expected.has = expected.before.pop().unwrap();
                    }
                }
                Act::Save => {
                    if let Some(saved) = hand.as_ref().and_then(|theme| save_theme(paths, theme).ok()) {
                        let wrote = !hand.as_ref().unwrap().unchanged();
                        let id = saved.id().unwrap();
                        assert_eq!(!saved.pictures().is_empty(), expected.has);
                        assert_eq!(open_theme(paths, id).unwrap().pictures().len(), saved.pictures().len());
                        if wrote {
                            expected.waits &= !expected.has;
                            expected.offers.insert(id.to_owned(), expected.waits);
                        }
                        hand = Some(saved);
                    }
                }
                Act::Change(id, seed) => {
                    if let Ok(mut other) = open_theme(paths, IDS[id]) {
                        other.choose_accent(Rgb::from_color(seed));
                        save_theme(paths, &other).unwrap();
                    }
                }
                Act::Delete(id) => {
                    if let Ok(theme) = open_theme(paths, IDS[id]) {
                        delete_theme(paths, IDS[id], &theme.version().unwrap()).unwrap();
                        expected.offers.remove(IDS[id]);
                        assert!(!note(&desk, IDS[id]).exists());
                    }
                }
                Act::Vanish(id) => {
                    let folder = paths.theme_store().user_themes_dir().join(IDS[id]);
                    if folder.exists() {
                        fs::remove_dir_all(folder).unwrap();
                        expected.offers.remove(IDS[id]);
                    }
                }
                Act::Restore(id) => assert!(restore_theme(paths, IDS[id]).is_err()),
                Act::Note(id, kind) => {
                    let note = note(&desk, IDS[id]);
                    if let Ok(bytes) = fs::read(&note) {
                        let mut changed: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
                        match kind {
                            0 => fs::remove_file(&note).unwrap(),
                            1 => fs::write(&note, "{").unwrap(),
                            _ if changed.is_null() => (),
                            2 => {
                                changed["commit"] = json!("0".repeat(40));
                                fs::write(&note, changed.to_string()).unwrap();
                            }
                            _ => {
                                let one = changed["files"][0].clone();
                                changed["files"] = json!([one, one]);
                                fs::write(&note, changed.to_string()).unwrap();
                            }
                        }
                        expected.offers.entry(IDS[id].into()).and_modify(|offer| *offer = false);
                    }
                }
            }
            let left = hand.as_ref().is_some_and(|theme| theme.left().is_some());
            assert_eq!(
                left,
                hand.is_some() && expected.waits && !expected.has,
                "in hand after {act:?}"
            );
            for id in IDS {
                let offered = open_theme(paths, id).ok().map(|theme| theme.left().is_some());
                assert_eq!(offered, expected.offers.get(id).copied(), "{id} after {act:?}");
            }
        }
        Ok(())
    };
    runner.run(&acts, run).unwrap();
}
