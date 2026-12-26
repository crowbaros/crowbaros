use super::icon::EDGE;
use super::*;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::Places;
use image::{ImageFormat, Rgba, RgbaImage};
use proptest::prelude::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;

#[derive(Clone, Debug)]
enum Served {
    Body(Vec<u8>),
    Page(&'static str, Vec<u8>),
    Moved(String),
}

#[derive(Default)]
struct Web {
    pages: BTreeMap<String, Served>,
    asked: RefCell<Vec<Url>>,
}

impl Web {
    fn of(pages: &[(&str, Served)]) -> Self {
        Self {
            pages: pages
                .iter()
                .map(|(at, served)| (at.to_string(), served.clone()))
                .collect(),
            asked: RefCell::default(),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().iter().map(Url::to_string).collect()
    }
}

impl Reader for Web {
    fn get(&self, url: &Url, _: &str, most: u64, _: Duration) -> Result<Answer, String> {
        self.asked.borrow_mut().push(url.clone());
        match self.pages.get(url.as_str()) {
            Some(served @ (Served::Body(body) | Served::Page(_, body))) => Ok(Answer {
                location: None,
                kind: match served {
                    Served::Page(kind, _) => (*kind).to_string(),
                    _ => String::new(),
                },
                body: body.iter().copied().take(most as usize + 1).collect(),
            }),
            Some(Served::Moved(to)) => Ok(Answer {
                location: Some(to.clone()),
                kind: "text/html".into(),
                body: Vec::new(),
            }),
            None => Err("It answered with HTTP status 404.".into()),
        }
    }
}

const SVG: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

fn picture(edge: u32, color: [u8; 4], format: ImageFormat) -> Served {
    let mut bytes = Vec::new();
    RgbaImage::from_pixel(edge, edge, Rgba(color))
        .write_to(&mut Cursor::new(&mut bytes), format)
        .unwrap();
    Served::Body(bytes)
}

fn page(html: &str) -> Served {
    Served::Page("text/html; charset=utf-8", html.as_bytes().to_vec())
}

fn color(icon: Option<Vec<u8>>) -> Option<[u8; 4]> {
    let picture = image::load_from_memory_with_format(&icon?, ImageFormat::Png).unwrap();
    assert_eq!((picture.width(), picture.height()), (EDGE, EDGE));
    Some(picture.into_rgba8().get_pixel(EDGE / 2, EDGE / 2).0)
}

#[test]
fn a_site_s_name_is_its_shortest_own_one_and_its_icon_the_largest_that_is_not_cut_to_a_shape() {
    let at = "https://notes.example/app/";
    let web = Web::of(&[
        (
            at,
            page(
                "<!-- <title>Not this</title> --><script>'<title>Nor this</title>'</script>\
                 <LINK rel='shortcut icon' href=/small.png sizes=16x16>\
                 <link rel=manifest href='site.json?a=1&amp;b=2'>\
                 <META Property=OG:Site_Name content='Example Notes'>\
                 <title>\n Write it down &ndash; Notes </title><svg><title>Menu</title></svg>",
            ),
        ),
        (
            "https://notes.example/app/site.json?a=1&b=2",
            page(
                r#"{"name": "Notes by Example", "short_name": "Notes\u202e", "icons": [
                    {"src": "cut.png", "sizes": "512x512", "purpose": "maskable"},
                    {"src": "/large.png", "sizes": "48x48 192x192"},
                    {"src": "flat.png", "sizes": "512x512", "purpose": "monochrome"}
                ]}"#,
            ),
        ),
        ("https://notes.example/large.png", picture(192, GREEN, ImageFormat::Png)),
        ("https://notes.example/small.png", picture(16, RED, ImageFormat::Png)),
        ("https://notes.example/app/cut.png", picture(512, RED, ImageFormat::Png)),
    ]);
    let site = look_up(&web, at);
    assert_eq!(site.name, "Notes by Example");
    assert_eq!(site.unread, None);
    assert_eq!(color(site.icon), Some(GREEN));
    assert_eq!(
        web.asked(),
        [
            at,
            "https://notes.example/app/site.json?a=1&b=2",
            "https://notes.example/large.png"
        ]
    );
}

#[test]
fn a_name_comes_from_the_next_place_that_has_one_a_person_can_read_and_last_from_the_address() {
    for (html, name) in [
        (
            "<meta name=Application-Name content=Linear><title>Linear – Plan</title>",
            "Linear",
        ),
        ("<meta name=apple-mobile-web-app-title content=' A&amp;B '>", "A&B"),
        ("<title>Inbox (3) - Mail</title>", "Mail"),
        ("<title>Tasks | Work · Home</title>", "Home"),
        ("<title>A\u{200b}B</title>", "Example Notes"),
        ("<title>A\\B</title>", "Example Notes"),
        ("<title>\u{fffd}</title>", "Example Notes"),
        ("<title></title>", "Example Notes"),
        (
            "<title>A title that goes on for far more than forty characters</title>",
            "Example Notes",
        ),
        ("no page", "Example Notes"),
    ] {
        let at = "https://notes.example.org/";
        let site = look_up(&Web::of(&[(at, page(html))]), at);
        assert_eq!(site.name, name, "{html}");
    }
    for (address, name) in [
        ("https://calendar.google.com/", "Google Calendar"),
        ("https://app.todoist.com/app", "Todoist"),
        ("https://www.notion.so/", "Notion"),
        ("https://news.bbc.co.uk/", "Bbc News"),
        ("https://my-site.example/", "My Site"),
        ("https://xn--mller-kva.example/", "xn--mller-kva.example"),
        ("https://192.168.1.5/", "192.168.1.5"),
        ("https://[fd00::1]/", "[fd00::1]"),
        ("https://nas/", "Nas"),
        (
            "https://accounts.google.com.xn--mller-kva.evil.example/",
            "…s.google.com.xn--mller-kva.evil.example",
        ),
        ("https://www.abc.example/", "Abc"),
        ("https://www.svt.se/", "Svt"),
        ("https://app.any.do/", "Any"),
        ("https://www.zdf.de./", "Zdf"),
        ("https://www.abc.net.au/", "Abc"),
        ("https://www.gov.uk/", "Gov"),
    ] {
        let site = look_up(&Web::default(), address);
        assert_eq!(site.name, name, "{address}");
        assert_eq!(site.icon, None);
        assert_eq!(site.unread.as_deref(), Some("It answered with HTTP status 404."));
    }
}

#[test]
fn nothing_is_taken_from_a_sign_in_page_or_another_owner_s_that_a_site_leads_to() {
    let asked = "https://calendar.google.com/";
    let html = "<title>Sign in</title><link rel=icon href=/icon.png>";
    for other in [
        "https://accounts.google.com/v3/signin",
        "https://google.example/",
        "https://sso.google.com/",
    ] {
        let theirs = Url::parse(other).unwrap().join("/icon.png").unwrap();
        let web = Web::of(&[
            (asked, Served::Moved(other.into())),
            (other, page(html)),
            (theirs.as_str(), picture(64, RED, ImageFormat::Png)),
            (
                "https://calendar.google.com/favicon.ico",
                picture(64, GREEN, ImageFormat::Png),
            ),
        ]);
        let site = look_up(&web, asked);
        assert_eq!(site.name, "Google Calendar", "{other}");
        assert_eq!(color(site.icon), Some(GREEN), "{other}");
        assert!(!web.asked().contains(&theirs.to_string()));
    }
    for (asked, own) in [
        ("https://notion.example/", "https://www.notion.example/"),
        ("https://app.notion.example/", "https://notion.example/"),
        ("https://zdf.de/", "https://www.zdf.de/"),
        ("https://www.ard.de/", "https://ard.de/"),
        ("https://bbc.co.uk/", "https://www.bbc.co.uk/"),
        ("https://gov.uk/", "https://www.gov.uk/"),
    ] {
        let web = Web::of(&[
            (asked, Served::Moved(own.into())),
            (own, page("<title>Its Own</title>")),
        ]);
        assert_eq!(look_up(&web, asked).name, "Its Own", "{asked}");
    }
    for (asked, other) in [
        ("https://one.co.uk/", "https://two.co.uk/"),
        ("https://one.github.io/", "https://two.github.io/"),
        ("https://github.io.example/", "https://github.io/"),
        (asked, "https://www.google.com/calendar/"),
        ("https://one.com.au/", "https://www.two.com.au/"),
        ("https://zdf.de/", "https://notzdf.de/"),
        ("https://1.2.3.4/", "https://9.2.3.4/"),
    ] {
        let web = Web::of(&[
            (asked, Served::Moved(other.into())),
            (other, page("<title>Another</title>")),
        ]);
        assert_ne!(look_up(&web, asked).name, "Another", "{asked}");
    }
}

#[test]
fn a_file_that_cannot_be_read_as_an_icon_is_refused_in_plain_words() {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let path = folder.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let too_large = vec![b' '; (1 << 20) + 1];
    for (path, why) in [
        (folder.path().join("gone.png"), "it isn't there."),
        (folder.path().join("."), "it isn't a file."),
        (
            file("large.png", &too_large),
            "a PNG is at most 1 MiB, and an SVG at most 256 KiB.",
        ),
        (
            file("large.svg", &too_large[..(256 << 10) + 1]),
            "an SVG is at most 256 KiB.",
        ),
    ] {
        let said = from_file(&path).unwrap_err();
        assert!(said.ends_with(&format!("” can't be the icon: {why}")), "{said}");
    }
    let locked = file("locked.png", b"");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&locked).is_err() {
        assert_eq!(
            from_file(&locked).unwrap_err(),
            "“locked.png” can't be the icon: you aren't allowed to read it."
        );
    }
}

#[test]
fn an_icon_is_told_by_its_bytes_and_one_that_cannot_be_drawn_safely_gives_way() {
    let at = "https://notes.example/";
    let with = |icon: Served| {
        let web = Web::of(&[
            (at, page("<link rel=icon href=/logo.ico>")),
            ("https://notes.example/logo.ico", icon),
            (
                "https://notes.example/favicon.ico",
                picture(32, GREEN, ImageFormat::Ico),
            ),
        ]);
        color(look_up(&web, at).icon)
    };
    for drawn in [picture(64, RED, ImageFormat::Png), picture(48, RED, ImageFormat::Ico)] {
        assert_eq!(with(drawn), Some(RED));
    }
    let Served::Body(mut padded) = picture(64, RED, ImageFormat::Png) else {
        unreachable!()
    };
    padded.resize(ICON_BYTES as usize + 1, 0);
    for refused in [
        picture(1025, RED, ImageFormat::Png),
        Served::Body(padded),
        page("<!doctype html><title>Not found</title>"),
        page(SVG),
        Served::Moved("http://notes.example/logo.png".into()),
        Served::Moved("/logo.ico".into()),
    ] {
        let shown = format!("{refused:.60?}");
        assert_eq!(with(refused), Some(GREEN), "{shown}");
    }
}

#[test]
fn a_site_s_svg_is_passed_over_for_its_next_icon_before_it_is_asked_for() {
    let at = "https://notes.example/";
    let web = Web::of(&[
        (
            at,
            page(
                "<link rel=icon href=/icon.SVG sizes=any><link rel=icon type='image/svg+xml' href=/icon>\
                 <link rel='shortcut icon' href=/any.ico sizes=any><link rel=apple-touch-icon href=/logo.svg.png>\
                 <link rel=manifest href=/m>",
            ),
        ),
        (
            "https://notes.example/m",
            page(r#"{"icons": [{"src": "m", "type": "image/svg+xml", "sizes": "512x512"}, {"src": "m.svg?1"}]}"#),
        ),
        ("https://notes.example/any.ico", picture(32, RED, ImageFormat::Ico)),
        (
            "https://notes.example/logo.svg.png",
            picture(180, GREEN, ImageFormat::Png),
        ),
    ]);
    assert_eq!(color(look_up(&web, at).icon), Some(GREEN));
    assert_eq!(
        web.asked(),
        [at, "https://notes.example/m", "https://notes.example/logo.svg.png"]
    );
}

#[test]
fn only_an_answer_that_says_it_is_a_page_is_read_as_one() {
    let at = "https://notes.example/";
    for (kind, name) in [
        ("text/html", "Mine"),
        ("Text/HTML;charset=utf-8", "Mine"),
        ("application/xhtml+xml", "Mine"),
        ("text/plain", "Notes"),
        ("application/pdf", "Notes"),
        ("image/svg+xml", "Notes"),
        ("text/html-sandboxed", "Notes"),
        ("", "Notes"),
    ] {
        let web = Web::of(&[
            (at, Served::Page(kind, b"<title>Mine</title>".to_vec())),
            (
                "https://notes.example/favicon.ico",
                picture(32, GREEN, ImageFormat::Ico),
            ),
        ]);
        let site = look_up(&web, at);
        assert_eq!((site.name.as_str(), site.unread), (name, None), "{kind}");
        assert_eq!(color(site.icon), Some(GREEN), "{kind}");
    }
}

fn shipped() -> Places {
    let nobody = "/nonexistent/recipes".into();
    Places {
        person: nobody,
        shipped: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-actions/recipes"),
    }
}

#[test]
fn a_dark_mark_of_the_catalog_is_on_a_light_plate_in_the_launcher_too() {
    let from = |name: &str| {
        let found = shipped().find(name).unwrap().unwrap();
        from_catalog(&CatalogApp { found, present: false })
    };
    let drawn = |name: &str| image::load_from_memory(&from(name).unwrap()).unwrap().into_rgba8();
    let linear = drawn("linear");
    let edge = linear.get_pixel(EDGE / 2, 8).0;
    assert_eq!(edge, [0xee, 0xf3, 0xf6, 255]);
    assert_eq!(linear.get_pixel(0, 0).0[3], 0);
    let figma = drawn("figma");
    assert_eq!(figma.get_pixel(8, EDGE / 2).0[3], 0);
    assert_eq!(from("t3-code"), None);
}

#[test]
fn every_web_app_of_the_catalog_opens_at_an_address_as_a_browser_writes_it() {
    let (found, _) = shipped().list_all();
    let web: Vec<_> = found.iter().filter_map(|found| found.entry.web()).collect();
    assert_eq!(web.len(), 8);
    for web in web {
        assert_eq!(address_of(&web.address).as_ref(), Ok(&web.address));
    }
}

#[test]
fn a_title_of_nothing_but_the_start_of_characters_is_read_in_one_pass() {
    let at = "https://notes.example/";
    let html = format!("<title>{}", "&".repeat(PAGE_BYTES as usize - 7));
    let began = std::time::Instant::now();
    assert_eq!(look_up(&Web::of(&[(at, page(&html))]), at).name, "Notes");
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
}

#[test]
fn only_the_start_of_a_page_is_read_and_a_manifest_that_is_none_is_passed_over() {
    let at = "https://notes.example/";
    let late = format!("{}<title>Late</title>", " ".repeat(PAGE_BYTES as usize + 8));
    assert_eq!(look_up(&Web::of(&[(at, page(&late))]), at).name, "Notes");
    let web = Web::of(&[
        (at, page("<title>Mine</title><link rel=manifest href=/m>")),
        ("https://notes.example/m", page("<html>")),
    ]);
    assert_eq!(look_up(&web, at).name, "Mine");
}

#[test]
fn what_a_person_types_becomes_the_address_a_browser_makes_of_it_or_is_refused_in_words() {
    for (typed, address) in [
        (" calendar.google.com ", "https://calendar.google.com/"),
        ("https://Example.org:443/a/../b", "https://example.org/b"),
        (
            "https://müller.example/ü?q=a b",
            "https://xn--mller-kva.example/%C3%BC?q=a%20b",
        ),
        ("example.org:8443/x", "https://example.org:8443/x"),
        (
            "https://example.org/$a`b|c^{d}?e=%zz#f|g",
            "https://example.org/%24a%60b%7Cc%5E%7Bd%7D?e=%25zz#f%7Cg",
        ),
        ("https://nas/files", "https://nas/files"),
        ("192.168.1.5/", "https://192.168.1.5/"),
        (
            "archive.example.org/web/2024/https://example.org/",
            "https://archive.example.org/web/2024/https://example.org/",
        ),
        (
            "example.org/login?next=https://example.org/app",
            "https://example.org/login?next=https://example.org/app",
        ),
        ("example.org:8443/#https://a", "https://example.org:8443/#https://a"),
    ] {
        assert_eq!(address_of(typed).as_deref(), Ok(address), "{typed}");
    }
    let long = format!("example.org/{}", "a".repeat(1024));
    for (typed, why) in [
        ("", "Type the website's address."),
        ("discord", "“discord” isn't a website's address."),
        ("two words", "isn't a website's address"),
        ("https://", "isn't a website's address"),
        ("https://[::]/", "isn't a website's address"),
        ("https://-.-/", "isn't a website's address"),
        ("https://[foo]/", "isn't a website's address"),
        ("javascript:alert(1)", "isn't a website's address"),
        ("file:///etc/passwd", "isn't a website's address"),
        ("ftp://example.org", "isn't a website's address"),
        ("a\u{202e}b", "“ab” isn't"),
        ("http://example.org", "starts with https://"),
        ("someone@example.org", "user name"),
        ("https://someone:secret@example.org/", "user name"),
        (&long, "too long"),
    ] {
        let error = address_of(typed).unwrap_err();
        assert!(error.contains(why), "{typed}: {error}");
        assert!(!error.contains("secret"));
    }
}

fn link() -> impl Strategy<Value = String> {
    prop_oneof![
        "(https?|file|data|ftp|javascript)://(someone@)?(127\\.0\\.0\\.1|notes\\.example|login\\.notes\\.example|[a-c]\\.example)(:[0-9]{1,4})?/[a-c]?",
        "(//)?[a-c./?#@:]{0,8}",
    ]
}

fn said() -> impl Strategy<Value = String> {
    prop_oneof![
        link().prop_map(|to| format!("<link rel=icon href='{to}'>")),
        link().prop_map(|to| format!("<link rel=manifest href=\"{to}\">")),
        link().prop_map(|to| format!("<base href={to}>")),
        link().prop_map(|to| format!(r#"{{"icons": [{{"src": "{to}"}}]}}"#)),
        "<title>\\PC{0,50}</title>",
        "<?[a-z!/&#;='\"<> -]{0,20}",
        "\\PC{0,12}",
    ]
}

proptest! {
    #[test]
    fn whatever_a_page_says_only_https_with_no_account_is_asked_for_and_only_so_often(
        pages in prop::collection::btree_map(
            "https://(notes|a|b|c)\\.example/[a-c]?",
            prop_oneof![
                3 => prop::collection::vec(said(), 0..6).prop_map(|said| page(&said.concat())),
                1 => link().prop_map(Served::Moved),
            ],
            0..12,
        ),
    ) {
        let web = Web { pages, asked: RefCell::default() };
        let site = look_up(&web, "https://notes.example/");
        for asked in web.asked.borrow().iter() {
            prop_assert_eq!(asked.scheme(), "https");
            prop_assert!(asked.username().is_empty() && asked.password().is_none());
        }
        prop_assert!(web.asked.borrow().len() <= (2 + MOST_ICONS + 1) * (MOST_REDIRECTS + 1));
        prop_assert!(check_app_name(&site.name).is_ok(), "{:?}", site.name);
    }

    #[test]
    fn an_address_made_of_what_is_typed_is_one_a_launcher_entry_can_hold_and_is_left_as_it_is_afterwards(
        typed in prop_oneof!["\\PC{0,40}", "(https://)?[a-zü]{1,6}\\.example[/?#][ -~é]{0,30}"],
    ) {
        if let Ok(address) = address_of(&typed) {
            prop_assert_eq!(check_address(&address), Ok(()));
            prop_assert_eq!(address_of(&address), Ok(address.clone()));
        }
    }

    #[test]
    fn a_host_of_any_shape_gives_a_name_an_app_can_have(host in "[a-z0-9-]{1,30}(\\.[a-z0-9-]{1,30}){0,4}\\.?") {
        if let Ok(address) = address_of(&format!("https://{host}/")) {
            let name = look_up(&Web::default(), &address).name;
            prop_assert!(check_app_name(&name).is_ok(), "{}", name);
        }
    }
}
