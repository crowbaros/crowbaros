// SPDX-License-Identifier: MIT

use super::{Desk, Key, Studio, choose, click, keys, press, read, resize, says, tree, typed};
use crate::ui::Page;
use crowbar_actions::appearance::library::{
    LibraryTheme, ThemeOrigin, WorkingTheme,
    marketplace::fixture::{Published, Site},
    open_theme, save_theme,
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext};
use std::{
    fs,
    time::{Duration, Instant},
};

pub(super) struct Shop {
    pub(super) desk: Desk,
    pub(super) site: Site,
}

fn png(color: [u8; 3]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(32, 18, image::Rgb(color))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

pub(super) fn theme(slug: &str, name: &str, stars: u32) -> Published {
    Published {
        stars,
        pictures: vec![("dawn.png".into(), png([stars as u8, 80, 90]))],
        ..Published::new(slug, name)
    }
}

impl Shop {
    pub(super) fn new(themes: &[Published]) -> Self {
        let mut desk = Desk::new();
        let site = Site::new(desk.dir.path().join("site")).unwrap();
        site.publish(themes).unwrap();
        for theme in themes {
            site.put(&Site::preview_url(theme), &png([20, 30, 40])).unwrap();
        }
        desk.paths = desk
            .paths
            .with_curl(site.curl())
            .with_cache_dir(desk.dir.path().join("cache"));
        Self { desk, site }
    }

    fn asked(&self, part: &str) -> usize {
        self.site.requests().iter().filter(|url| url.contains(part)).count()
    }

    pub(super) fn until_asked(&self, part: &str, times: usize, cx: &mut VisualTestContext) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            cx.run_until_parked();
            let asked = self.asked(part);
            if asked == times {
                return;
            }
            assert!(Instant::now() < until, "{part}: asked {asked} times and not {times}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn personal(&self) -> Vec<LibraryTheme> {
        let mine = |entry: &LibraryTheme| entry.origin == ThemeOrigin::Personal;
        self.desk.store.library().into_iter().filter(mine).collect()
    }
}

pub(super) fn heavy() -> (Published, Shop) {
    let mut bay = theme("bay", "Bay", 3);
    bay.pictures.push(("night.png".into(), png([1, 2, 3])));
    bay.sizes = vec![("dawn.png".into(), 30_000_000)];
    let shop = Shop::new(std::slice::from_ref(&bay));
    shop.site
        .put(&Site::raw_url(&bay, "backgrounds/dawn.png"), &vec![0; 30_000_000])
        .unwrap();
    (bay, shop)
}

fn made_older(shop: &Shop, by: Duration) {
    let kept = shop.desk.dir.path().join("cache/omarchy-marketplace/catalog.json");
    let kept = fs::File::options().write(true).open(kept).unwrap();
    kept.set_modified(std::time::SystemTime::now() - by).unwrap();
}

fn pictures(s: &Studio) -> usize {
    match &s.page {
        Some(Page::Import(page)) => page.pictures(),
        _ => 0,
    }
}

async fn enter(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "Marketplace");
    quiet(studio, cx).await;
}

async fn quiet(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    cx.condition(studio, |s, _| match &s.page {
        Some(Page::Import(page)) => !page.is_fetching() && page.settled(),
        _ => !s.busy,
    })
    .await;
    cx.run_until_parked();
}

async fn imported(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    cx.condition(studio, |s, _| s.page.is_none()).await;
    cx.run_until_parked();
}

fn cards(cx: &mut VisualTestContext) -> Vec<String> {
    let shown = tree(cx);
    let names = shown.controls.iter().filter(|item| item.role == Role::Button);
    names
        .filter_map(|item| {
            let name = item.name.strip_prefix("Import ").or(item.name.strip_prefix("Open "))?;
            Some(name.to_owned())
        })
        .collect()
}

#[gpui::test]
async fn nothing_leaves_the_machine_until_the_marketplace_tab_is_opened(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let themes: Vec<_> = (0..90)
        .map(|number| theme(&format!("bay-{number}"), &format!("Bay {number}"), 90 - number))
        .collect();
    let shop = Shop::new(&themes);
    let (studio, cx) = shop.desk.open(cx);
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "Link");
    click(cx, Role::Tab, "File");
    keys(cx, "escape ctrl-p");
    assert!(shop.site.requests().is_empty());
    enter(&studio, cx).await;
    says(cx, "90 themes");
    cx.condition(&studio, |s, _| match &s.page {
        Some(Page::Import(page)) => page.pictures() >= 12,
        _ => false,
    })
    .await;
    assert_eq!(shop.asked("catalog.min.json"), 1);
    assert_eq!(shop.asked("/previews/bay-0/"), 1);
    assert_eq!(shop.asked("/previews/bay-80/"), 0);
    assert_eq!(shop.asked("github"), 0);
    let shown = tree(cx);
    let first = shown.assert_visible(Role::Button, "Import Bay 0");
    assert_eq!(first.value.as_deref(), Some("tidewright · Dark"));
    keys(cx, "escape ctrl-p");
    quiet(&studio, cx).await;
    assert_eq!(cards(cx)[0], "Bay 0");
    assert_eq!(shop.asked("catalog.min.json"), 1);
    shop.desk.untouched();
}

#[gpui::test]
async fn one_click_puts_a_theme_in_the_library_and_cancel_leaves_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bay = Published {
        videos: 2,
        ..theme("bay", "Bay", 3)
    };
    let shop = Shop::new(&[bay.clone(), theme("cove", "Cove", 1)]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    let picture = Site::raw_url(&bay, "backgrounds/dawn.png");
    shop.site.hold(&picture).unwrap();
    click(cx, Role::Button, "Import Bay");
    shop.until_asked("dawn.png", 1, cx);
    says(cx, "Importing Bay");
    let shown = tree(cx);
    assert!(shown.assert_visible(Role::Button, "Cancel").focused);
    assert!(shown.assert_visible(Role::Button, "Import Cove").disabled);
    click(cx, Role::Tab, "File");
    says(cx, "Importing Bay");
    assert!(tree(cx).assert_visible(Role::Button, "Choose file…").disabled);
    click(cx, Role::Tab, "Marketplace");
    keys(cx, "escape");
    says(cx, "Import stopped.");
    assert!(tree(cx).assert_visible(Role::Button, "Import Bay").focused);
    shop.site.release(&picture).unwrap();
    assert!(shop.personal().is_empty());

    keys(cx, "enter");
    imported(&studio, cx).await;
    says(cx, "Added to your library. 2 videos were left out.");
    let mine = shop.personal();
    assert_eq!((mine.len(), mine[0].theme.id.as_str()), (1, "bay"));
    assert_eq!(mine[0].theme.backgrounds, ["dawn.png"]);
    let credits = mine[0].theme.credits.clone().unwrap();
    assert!(credits.contains(&format!("github.com/{}", bay.project())) && credits.contains("MIT"));
    read(&studio, cx, |s| {
        assert_eq!(s.theme().and_then(WorkingTheme::id), Some("bay"));
        assert!(!s.dirty() && !s.is_applied());
        assert!(s.unsaved().is_empty());
    });
    click(cx, Role::Button, "What was imported");
    says(cx, &bay.commit()[..12]);

    keys(cx, "ctrl-p");
    quiet(&studio, cx).await;
    let before = shop.asked("github");
    let shown = tree(cx);
    let card = shown.assert_visible(Role::Button, "Open Bay");
    assert!(card.value.as_deref().unwrap().contains("In your library"));
    click(cx, Role::Button, "Open Bay");
    imported(&studio, cx).await;
    read(&studio, cx, |s| {
        assert_eq!(s.theme().and_then(WorkingTheme::id), Some("bay"));
    });
    assert_eq!((shop.asked("github"), shop.personal().len()), (before, 1));
    shop.desk.untouched();
}

#[gpui::test]
async fn the_keyboard_searches_filters_and_walks_the_cards(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut themes: Vec<_> = (0..30)
        .map(|number| theme(&format!("bay-{number}"), &format!("Bay {number:02}"), 60 - number))
        .collect();
    themes[1].dark = false;
    themes[2].tags = vec!["lagoon".into()];
    let shop = Shop::new(&themes);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    let focused = |cx: &mut VisualTestContext| {
        let shown = tree(cx);
        shown
            .controls
            .iter()
            .find(|item| item.focused)
            .map(|item| item.name.clone())
    };
    press(&studio, cx, Key::ImportStep(crate::ui::import::Command::Tone(None)));
    keys(cx, "right right");
    assert_eq!(cards(cx), ["Bay 01"]);
    keys(cx, "tab");
    typed(cx, "lagoon");
    says(cx, "No light theme matches “lagoon”.");
    click(cx, Role::Button, "Look in all themes");
    assert_eq!(cards(cx), ["Bay 02"]);
    assert_eq!(focused(cx).as_deref(), Some("Search the marketplace"));
    keys(cx, "enter");
    assert_eq!(focused(cx).as_deref(), Some("Import Bay 02"));
    keys(cx, "up");
    assert_eq!(focused(cx).as_deref(), Some("Search the marketplace"));
    keys(cx, "escape");
    assert!(cards(cx).len() > 1 && focused(cx).as_deref() == Some("Search the marketplace"));
    typed(cx, "bay");
    keys(cx, "down right right end");
    assert_eq!(focused(cx).as_deref(), Some("Import Bay 29"));
    keys(cx, "home down");
    let across = 5;
    assert_eq!(focused(cx), Some(format!("Import Bay {across:02}")));
    keys(cx, "enter");
    imported(&studio, cx).await;
    assert_eq!(shop.personal()[0].theme.name, format!("Bay {across:02}"));
    keys(cx, "ctrl-p");
    quiet(&studio, cx).await;
    assert_eq!(focused(cx), Some(format!("Open Bay {across:02}")));
}

#[gpui::test]
async fn an_absent_marketplace_says_so_offers_another_try_and_later_shows_the_kept_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    shop.site.go_away().unwrap();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    says(cx, "The Omarchy Marketplace cannot be reached.");
    assert!(cards(cx).is_empty());
    shop.site.come_back().unwrap();
    click(cx, Role::Button, "Try again");
    quiet(&studio, cx).await;
    assert_eq!(cards(cx), ["Bay"]);
    assert!(
        tree(cx)
            .assert_visible(Role::TextInput, "Search the marketplace")
            .focused
    );

    let kept = shop.desk.dir.path().join("cache/omarchy-marketplace/catalog.json");
    let old = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60 + 60);
    fs::File::options()
        .write(true)
        .open(kept)
        .unwrap()
        .set_modified(old)
        .unwrap();
    shop.site.go_away().unwrap();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    says(cx, "Offline · 3 days old");
    click(cx, Role::Button, "Import Bay");
    quiet(&studio, cx).await;
    says(cx, "The Omarchy Marketplace cannot be reached.");
    assert!(tree(cx).assert_visible(Role::Button, "Import Bay").focused);
    shop.site.come_back().unwrap();
    click(cx, Role::Button, "Try again");
    quiet(&studio, cx).await;
    says(cx, "1 theme");
    assert!(shop.personal().is_empty());
}

#[gpui::test]
async fn a_newer_list_never_moves_the_cards_under_the_hand(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3), theme("cove", "Cove", 2)]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    keys(cx, "escape");
    shop.site
        .publish(&[theme("cove", "Cove", 9), theme("bay", "Bay", 3)])
        .unwrap();
    let kept = shop.desk.dir.path().join("cache/omarchy-marketplace/catalog.json");
    let old = std::time::SystemTime::now() - Duration::from_secs(5 * 60 * 60);
    fs::File::options()
        .write(true)
        .open(kept)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let (studio, cx) = shop.desk.open(cx);
    shop.site.hold(&Site::catalog_url()).unwrap();
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "Marketplace");
    shop.until_asked("catalog.min.json", 2, cx);
    assert_eq!(cards(cx), ["Bay", "Cove"]);
    keys(cx, "tab tab down right");
    shop.site.release(&Site::catalog_url()).unwrap();
    quiet(&studio, cx).await;
    assert_eq!(cards(cx), ["Bay", "Cove"]);
    assert!(tree(cx).assert_visible(Role::Button, "Import Cove").focused);
    click(cx, Role::RadioButton, "Dark marketplace themes");
    assert_eq!(cards(cx), ["Cove", "Bay"]);
}

#[gpui::test]
async fn heavy_wallpapers_wait_for_a_download_that_can_stop_and_joins_the_right_theme(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut bay = theme("bay", "Bay", 3);
    bay.pictures.push(("night.png".into(), png([1, 2, 3])));
    bay.sizes = vec![("dawn.png".into(), 30_000_000)];
    let shop = Shop::new(std::slice::from_ref(&bay));
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    says(cx, "2 wallpapers");
    assert_eq!(shop.asked("backgrounds/"), 0);
    let gone = |s: &Studio| s.session.as_ref().unwrap().download.is_none();
    click(cx, Role::Button, "Download");
    cx.condition(&studio, move |s, _| gone(s)).await;
    says(cx, "GitHub sent something other than the file it lists");
    read(&studio, cx, |s| assert!(s.theme().unwrap().left().is_some()));

    let whole = vec![0; 30_000_000];
    shop.site
        .put(&Site::raw_url(&bay, "backgrounds/dawn.png"), &whole)
        .unwrap();
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 1, cx);
    says(cx, "Downloading…");
    click(cx, Role::Button, "Cancel");
    says(cx, "Download stopped.");
    assert!(tree(cx).assert_visible(Role::Button, "Download").focused);
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 2, cx);
    choose(&studio, cx, "nord");
    shop.site.release(&night).unwrap();
    cx.condition(&studio, |s, _| s.message.contains("added")).await;
    says(cx, "1 wallpaper added to “Bay”. 1 could not be read.");
    choose(&studio, cx, "bay");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().pictures()[0].name(), "night.png");
        assert!(s.dirty() && s.theme().unwrap().left().is_none());
    });
    keys(cx, "ctrl-z");
    read(&studio, cx, |s| {
        assert!(s.theme().unwrap().pictures().is_empty() && !s.dirty());
    });
    tree(cx).assert_visible(Role::Button, "Download");
    keys(cx, "ctrl-shift-z");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().pictures().len(), 1));
    assert!(!tree(cx).controls.iter().any(|item| item.name == "Download"));
}

#[gpui::test]
async fn a_link_a_name_or_a_repository_is_imported_and_a_wrong_one_stays_for_correction(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut nord = theme("nord-night", "Nord", 3);
    (nord.license, nord.notice) = (None, None);
    let shop = Shop::new(&[nord.clone(), theme("cove", "Cove", 1)]);
    let (studio, cx) = shop.desk.open(cx);
    keys(cx, "ctrl-p");
    click(cx, Role::Tab, "Link");
    assert!(tree(cx).assert_visible(Role::Button, "Import").disabled);
    for (wrong, words) in [
        (
            "https://example.org/owner/theme",
            "is not from themes.omarchy.org or GitHub",
        ),
        ("fjord", "no theme called “fjord”"),
    ] {
        click(cx, Role::TextInput, "Link or theme name");
        keys(cx, "ctrl-a");
        typed(cx, wrong);
        keys(cx, "enter");
        quiet(&studio, cx).await;
        says(cx, words);
        let field = tree(cx).assert_visible(Role::TextInput, "Link or theme name").clone();
        assert!(field.focused && field.value.as_deref() == Some(wrong));
    }
    keys(cx, "backspace");
    read(&studio, cx, |s| assert!(!s.error));
    keys(cx, "ctrl-a");
    typed(cx, "themes.omarchy.org/themes/nord-night?ref=1");
    keys(cx, "enter");
    imported(&studio, cx).await;
    says(cx, "Added to your library as “Nord 2”.");
    assert_eq!(shop.asked("catalog"), 1);

    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Export…");
    assert!(
        tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains("came without a license"))
    );
    keys(cx, "escape");

    enter(&studio, cx).await;
    click(cx, Role::TextInput, "Search the marketplace");
    let cove = theme("cove", "Cove", 1);
    typed(cx, &format!("https://github.com/{}", cove.project()));
    says(cx, "This is a link to a theme.");
    click(cx, Role::Button, "Import it");
    imported(&studio, cx).await;
    assert_eq!(shop.personal().len(), 2);
    shop.desk.untouched();
}

#[gpui::test]
async fn every_tab_stays_usable_in_the_smallest_windows(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let themes: Vec<_> = (0..30)
        .map(|number| theme(&format!("bay-{number}"), &format!("Bay {number:02}"), 60 - number))
        .collect();
    let shop = Shop::new(&themes);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    for (width, height) in [
        (213., 170.),
        (213., 240.),
        (360., 300.),
        (480., 640.),
        (800., 200.),
        (2400., 1350.),
    ] {
        resize(cx, width, height);
        let shown = tree(cx);
        for tab in ["File", "Link", "Marketplace"] {
            shown.assert_visible(Role::Tab, tab);
        }
        keys(cx, "ctrl-f down");
        let shown = tree(cx);
        assert!(
            shown.assert_visible(Role::Button, "Import Bay 00").focused,
            "{width} × {height}"
        );
        keys(cx, "up");
        assert!(
            tree(cx)
                .assert_visible(Role::TextInput, "Search the marketplace")
                .focused
        );
    }
}

#[gpui::test]
async fn pictures_that_did_not_come_are_asked_for_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bare = theme("reef", "Reef", 1);
    let shop = Shop::new(&[theme("bay", "Bay", 3), theme("cove", "Cove", 2), bare.clone()]);
    shop.site.refuse(&Site::preview_url(&bare), 404).unwrap();
    shop.desk.paths.marketplace().refresh(None, &|| false).unwrap();
    made_older(&shop, Duration::from_secs(5 * 60 * 60));
    shop.site.go_away().unwrap();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    says(cx, "Offline · 5 hours old");
    shop.until_asked("/previews/", 3, cx);
    cx.run_until_parked();
    shop.site.come_back().unwrap();
    click(cx, Role::Button, "Try again");
    quiet(&studio, cx).await;
    says(cx, "3 themes");
    cx.condition(&studio, |s, _| pictures(s) == 2).await;
    shop.until_asked("/previews/reef/", 2, cx);

    keys(cx, "escape");
    let kept = shop.desk.dir.path().join("cache/omarchy-marketplace/previews");
    for file in fs::read_dir(kept).unwrap() {
        fs::remove_file(file.unwrap().path()).unwrap();
    }
    shop.site.go_away().unwrap();
    let before = shop.asked("/previews/");
    keys(cx, "ctrl-p");
    shop.until_asked("/previews/", before + 3, cx);
    cx.run_until_parked();
    shop.site.come_back().unwrap();
    for _ in 0..200 {
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        if read(&studio, cx, pictures) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read(&studio, cx, pictures), 2);
    let settled = shop.asked("/previews/reef/");
    cx.executor().advance_clock(Duration::from_secs(600));
    cx.run_until_parked();
    assert_eq!(shop.asked("/previews/reef/"), settled);
}

#[gpui::test]
async fn a_download_waits_for_the_picture_that_is_being_added(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let mine = shop.desk.picture("mine.png", [200, 10, 10]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 1, cx);
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.run(crate::ui::work::Job::AddPictures(vec![mine]), w, cx);
        });
        shop.site.release(&night).unwrap();
        std::thread::sleep(Duration::from_millis(400));
    });
    cx.condition(&studio, |s, _| !s.busy && s.theme().unwrap().left().is_none())
        .await;
    cx.run_until_parked();
    let names = |s: &Studio| {
        let pictures = s.theme().unwrap().pictures().iter();
        pictures.map(|picture| picture.name().to_owned()).collect::<Vec<_>>()
    };
    let mut both = read(&studio, cx, names);
    both.sort();
    assert_eq!(both, ["mine.png", "night.png"]);
    keys(cx, "ctrl-z");
    assert_eq!(read(&studio, cx, names), ["mine.png"]);
}

#[gpui::test]
async fn a_download_goes_on_when_the_theme_changes_somewhere_else(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 1, cx);
    let mut other = open_theme(&shop.desk.paths, "bay").unwrap();
    other.choose_accent(crowbar_theme::color::Rgb::from_color(0xff8800));
    let version = save_theme(&shop.desk.paths, &other).unwrap().version();
    cx.update(|_, cx| studio.update(cx, Studio::reload));
    cx.condition(&studio, |s, _| s.theme().and_then(WorkingTheme::version) == version)
        .await;
    says(cx, "Downloading…");
    shop.site.release(&night).unwrap();
    cx.condition(&studio, |s, _| s.message.contains("1 wallpaper added"))
        .await;
}

#[gpui::test]
async fn wallpapers_left_behind_are_offered_in_a_new_window_until_they_are_saved(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    let asked = shop.site.requests().len();
    for saves in [false, true] {
        let (studio, cx) = shop.desk.open(cx);
        choose(&studio, cx, "bay");
        cx.condition(&studio, |s, _| {
            s.session.as_ref().is_some_and(|session| !session.loading)
        })
        .await;
        says(cx, "2 wallpapers");
        if !saves {
            assert_eq!(shop.site.requests().len(), asked);
        }
        click(cx, Role::Button, "Download");
        cx.condition(&studio, |s, _| s.message.contains("1 wallpaper added"))
            .await;
        if saves {
            keys(cx, "ctrl-s");
            cx.condition(&studio, |s, _| !s.busy && !s.dirty()).await;
            cx.run_until_parked();
        }
    }
    let (studio, cx) = shop.desk.open(cx);
    choose(&studio, cx, "bay");
    cx.condition(&studio, |s, _| {
        s.session.as_ref().is_some_and(|session| !session.loading)
    })
    .await;
    read(&studio, cx, |s| {
        let session = s.session.as_ref().unwrap();
        assert!(session.theme.left().is_none() && session.theme.pictures().len() == 1);
    });
}

#[gpui::test]
async fn cancel_tells_when_the_theme_was_already_saved(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    use crate::ui::{Action, import::Command};
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(Action::ImportStep(Command::Card(0)), w, cx);
            while shop.personal().is_empty() {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(100));
            s.execute(Action::ImportStep(Command::Stop), w, cx);
        });
    });
    cx.condition(&studio, |s, _| s.message.contains("“Bay” was already in your library"))
        .await;
    assert_eq!(cards(cx), ["Bay"]);
    assert!(tree(cx).assert_visible(Role::Button, "Open Bay").focused);
}

#[gpui::test]
async fn a_failed_import_names_its_card_and_its_error_stays_on_the_page(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay: Night Edition", 3)]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    shop.site.refuse(&Site::entry_url("bay"), 404).unwrap();
    click(cx, Role::Button, "Import Bay: Night Edition");
    quiet(&studio, cx).await;
    says(cx, "“Bay: Night Edition” is no longer in the Omarchy Marketplace.");
    keys(cx, "escape");
    read(&studio, cx, |s| {
        assert!(s.page.is_none() && s.message.is_empty() && !s.error);
    });
}

#[gpui::test]
async fn the_tools_never_push_the_cards_away(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    cx.executor().allow_parking();
    let themes: Vec<_> = (0..1013)
        .map(|number| theme(&format!("bay-{number}"), &format!("Bay {number:04}"), 2000 - number))
        .collect();
    let shop = Shop::new(&themes);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    for late in [false, true] {
        if late {
            keys(cx, "escape");
            made_older(&shop, Duration::from_secs(3 * 24 * 60 * 60));
            shop.site.go_away().unwrap();
        }
        let (studio, cx) = shop.desk.open(cx);
        enter(&studio, cx).await;
        for text in [TextSize::DEFAULT, TextSize::STOPS[7]] {
            cx.update(|_, cx| {
                studio.update(cx, |s, cx| {
                    s.chosen = s.chosen.with_text_size(text);
                    cx.notify();
                });
            });
            for width in [320., 400., 480., 500., 540., 640., 760., 1000., 1440.] {
                resize(cx, width, 720.);
                let shown = tree(cx);
                let bounds = |role, name: &str| shown.assert_visible(role, name).bounds.unwrap();
                let search = bounds(Role::TextInput, "Search the marketplace");
                let tabs = bounds(Role::Tab, "Marketplace");
                let card = bounds(Role::Button, "Import Bay 0000");
                let line = f64::from(f32::from(read(&studio, cx, |s| s.palette.grow(32.))));
                let scale = f64::from(cx.update(|w, _| w.scale_factor()));
                let rows = if late { 3. } else { 2. };
                let above = (card.y0 - tabs.y1) / scale;
                assert!(above <= rows * (line + 8.) + 32., "{width} {text:?} {late}: {above}");
                assert!(search.x1 / scale <= f64::from(width) - 11., "{width} {text:?} {late}");
                if late {
                    says(cx, "Offline · 3 days old");
                    tree(cx).assert_visible(Role::Button, "Try again");
                }
            }
        }
    }
}

fn focused(cx: &mut VisualTestContext) -> Option<String> {
    let shown = tree(cx);
    let item = shown.controls.iter().find(|item| item.focused && !item.hidden)?;
    Some(item.name.clone())
}

fn offers(cx: &mut VisualTestContext, name: &str) -> bool {
    tree(cx).controls.iter().any(|item| item.name == name)
}

#[gpui::test]
async fn a_kept_list_says_why_it_was_not_renewed_and_offers_only_what_can_help(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    shop.desk.paths.marketplace().refresh(None, &|| false).unwrap();
    let newer = serde_json::json!({"schema_version": 2, "themes": []});
    for (label, words, helps) in [
        (
            "Newer format · 3 days old",
            "has a newer format. Update CrowbarOS",
            false,
        ),
        ("Site has moved · 3 days old", "has moved. Update CrowbarOS", false),
        ("Site has a problem · 3 days old", "status 503. Try again later", true),
        ("Offline · 3 days old", "", true),
    ] {
        made_older(&shop, Duration::from_secs(3 * 24 * 60 * 60 + 60));
        match label {
            _ if label.starts_with("Newer") => shop.site.list(&newer).unwrap(),
            _ if label.contains("moved") => shop.site.refuse(&Site::catalog_url(), 302).unwrap(),
            _ if label.contains("problem") => shop.site.refuse(&Site::catalog_url(), 503).unwrap(),
            _ => shop.site.go_away().unwrap(),
        }
        let (studio, cx) = shop.desk.open(cx);
        enter(&studio, cx).await;
        assert_eq!(cards(cx), ["Bay"]);
        says(cx, label);
        if !words.is_empty() {
            says(cx, words);
        }
        assert_eq!(offers(cx, "Try again"), helps, "{label}");
        resize(cx, 700., 270.);
        says(cx, label);
    }
}

#[gpui::test]
async fn without_a_list_the_reason_is_told_and_the_keyboard_is_on_something_that_is_there(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    for (status, words, target) in [(503, "has a problem", "Try again"), (301, "has moved", "Marketplace")] {
        shop.site.refuse(&Site::catalog_url(), status).unwrap();
        let (studio, cx) = shop.desk.open(cx);
        enter(&studio, cx).await;
        says(cx, words);
        assert_eq!(offers(cx, "Try again"), target == "Try again");
        keys(cx, "escape ctrl-p");
        quiet(&studio, cx).await;
        assert_eq!(focused(cx).as_deref(), Some(target));
    }
}

#[gpui::test]
async fn a_card_whose_repository_changed_imports_nothing_and_shows_the_new_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bay = theme("bay", "Bay", 3);
    let shop = Shop::new(&[bay.clone(), theme("cove", "Cove", 2)]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    let other = Published {
        owner: "harbor".into(),
        author: "harbor".into(),
        stars: 1,
        ..bay
    };
    shop.site.publish(&[other.clone(), theme("cove", "Cove", 2)]).unwrap();
    click(cx, Role::Button, "Import Bay");
    quiet(&studio, cx).await;
    says(cx, "“Bay” has changed in the marketplace");
    assert_eq!((shop.asked("github"), shop.personal().len()), (0, 0));
    assert_eq!(shop.asked("catalog.min.json"), 2);
    assert_eq!(cards(cx), ["Cove", "Bay"]);
    let card = tree(cx).assert_visible(Role::Button, "Import Bay").clone();
    assert!(card.focused && card.value.as_deref() == Some("harbor · Dark"));
    keys(cx, "enter");
    imported(&studio, cx).await;
    let credits = shop.personal()[0].theme.credits.clone().unwrap();
    assert!(credits.contains(&other.project()), "{credits}");
}

#[gpui::test]
async fn a_click_on_the_open_tab_asks_for_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shop = Shop::new(&[theme("bay", "Bay", 3)]);
    shop.site.go_away().unwrap();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    let asked = shop.asked("catalog");
    click(cx, Role::Tab, "Marketplace");
    quiet(&studio, cx).await;
    assert_eq!(shop.asked("catalog"), asked);
    says(cx, "cannot be reached");
    click(cx, Role::Tab, "Link");
    click(cx, Role::Tab, "Marketplace");
    quiet(&studio, cx).await;
    assert_eq!(shop.asked("catalog"), asked + 1);
}

#[gpui::test]
async fn a_picture_that_is_too_large_is_asked_for_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, cove) = (theme("bay", "Bay", 3), theme("cove", "Cove", 2));
    let shop = Shop::new(&[bay.clone(), cove]);
    shop.site
        .put(&Site::preview_url(&bay), &vec![0; 1024 * 1024 + 1])
        .unwrap();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    cx.condition(&studio, |s, _| pictures(s) == 1).await;
    shop.until_asked("/previews/bay/", 1, cx);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(10));
        cx.executor().advance_clock(Duration::from_secs(600));
        cx.run_until_parked();
    }
    assert_eq!(shop.asked("/previews/bay/"), 1);
}

#[gpui::test]
async fn a_download_with_nothing_usable_says_so_and_can_be_tried_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bay = Published {
        pictures: vec![("dawn.png".into(), vec![0; 26_000_000])],
        ..theme("bay", "Bay", 3)
    };
    let shop = Shop::new(&[bay]);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    says(cx, "1 wallpaper");
    click(cx, Role::Button, "Download");
    cx.condition(&studio, |s, _| s.session.as_ref().unwrap().download.is_none())
        .await;
    says(cx, "None of these wallpapers can be read.");
    assert_eq!(focused(cx).as_deref(), Some("Download"));
    read(&studio, cx, |s| assert!(s.error && !s.dirty()));
}

#[gpui::test]
async fn a_download_that_ends_during_a_save_joins_after_it_and_keeps_its_offer_until_then(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 1, cx);
    keys(cx, "ctrl-l");
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(crate::ui::Action::Save, w, cx);
            assert!(s.busy);
        });
        shop.site.release(&night).unwrap();
        std::thread::sleep(Duration::from_millis(400));
    });
    cx.condition(&studio, |s, _| {
        !s.busy && s.session.as_ref().unwrap().download.is_none()
    })
    .await;
    cx.run_until_parked();
    let offered = || {
        let saved = open_theme(&shop.desk.paths, "bay").unwrap();
        (saved.pictures().len(), saved.left().is_some())
    };
    assert_eq!(offered(), (0, true));
    read(&studio, cx, |s| {
        assert!(s.dirty() && s.theme().unwrap().pictures().len() == 1);
    });
    keys(cx, "ctrl-s");
    cx.condition(&studio, |s, _| !s.busy && !s.dirty()).await;
    assert_eq!(offered(), (1, false));
}

#[gpui::test]
async fn nothing_joins_a_theme_while_something_is_worked_on(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    click(cx, Role::Button, "Import Bay");
    imported(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    cx.update(|_, cx| studio.update(cx, |s, _| s.busy = true));
    shop.site.release(&night).unwrap();
    cx.condition(&studio, |s, _| {
        let download = s.session.as_ref().unwrap().download.as_ref();
        download.is_none_or(|download| download.read.is_some())
    })
    .await;
    let count = |s: &Studio| s.theme().unwrap().pictures().len();
    assert_eq!(read(&studio, cx, count), 0);
    cx.update(|w, cx| studio.update(cx, |s, cx| s.rest(w, cx)));
    cx.run_until_parked();
    assert_eq!(read(&studio, cx, count), 1);
    says(cx, "1 wallpaper added.");
}

#[gpui::test]
async fn a_fetch_shows_its_name_and_cancel_in_every_window(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    cx.executor().allow_parking();
    let (bay, shop) = heavy();
    let (studio, cx) = shop.desk.open(cx);
    let resized = |cx: &mut VisualTestContext, text, width, height| {
        cx.update(|_, cx| {
            studio.update(cx, |s, cx| {
                s.chosen = s.chosen.with_text_size(text);
                cx.notify();
            });
        });
        resize(cx, width, height);
    };
    let windows = [
        (TextSize::DEFAULT, 213., 240.),
        (TextSize::DEFAULT, 340., 640.),
        (TextSize::STOPS[7], 340., 640.),
        (TextSize::STOPS[7], 560., 640.),
        (TextSize::STOPS[7], 1180., 780.),
    ];
    let fits = |cx: &mut VisualTestContext, words: &str, width: f32| {
        let scale = f64::from(cx.update(|w, _| w.scale_factor()));
        let shown = tree(cx);
        let told = shown
            .controls
            .iter()
            .find(|item| item.role == Role::Status && item.name.contains(words));
        let told = told.unwrap().bounds.unwrap();
        let cancel = shown.assert_visible(Role::Button, "Cancel").bounds.unwrap();
        assert!((told.x1 - told.x0) / scale >= 60., "{width}: {told:?}");
        assert!(
            told.x1 <= cancel.x0 && cancel.x1 / scale <= f64::from(width) - 8.,
            "{width}: {cancel:?}"
        );
    };
    enter(&studio, cx).await;
    let colors = Site::raw_url(&bay, "colors.toml");
    shop.site.hold(&colors).unwrap();
    click(cx, Role::Button, "Import Bay");
    shop.until_asked("colors.toml", 1, cx);
    for (text, width, height) in windows {
        resized(cx, text, width, height);
        fits(cx, "Importing Bay", width);
    }
    shop.site.release(&colors).unwrap();
    imported(&studio, cx).await;
    let night = Site::raw_url(&bay, "backgrounds/night.png");
    shop.site.hold(&night).unwrap();
    click(cx, Role::Button, "Download");
    shop.until_asked("night.png", 1, cx);
    for (text, width, height) in windows {
        if height > 300. {
            resized(cx, text, width, height);
            fits(cx, "Downloading…", width);
        }
    }
}

#[gpui::test]
async fn the_tools_of_a_low_window_stay_between_the_tabs_and_the_cards(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    cx.executor().allow_parking();
    let themes: Vec<_> = (0..12)
        .map(|number| theme(&format!("bay-{number}"), &format!("Bay {number:02}"), 60 - number))
        .collect();
    let shop = Shop::new(&themes);
    let (studio, cx) = shop.desk.open(cx);
    enter(&studio, cx).await;
    let heights = [TextSize::DEFAULT, TextSize::STOPS[7]].map(|text| {
        cx.update(|_, cx| {
            crowbar_ui::sync_component_theme(crowbar_ui::UiPalette::default().with_text_size(text), cx);
            studio.update(cx, |s, cx| {
                s.chosen = s.chosen.with_text_size(text);
                cx.notify();
            });
        });
        resize(cx, 700., 238.);
        let shown = tree(cx);
        let bounds = |role, name: &str| shown.assert_visible(role, name).bounds.unwrap();
        let search = bounds(Role::TextInput, "Search the marketplace");
        let above = bounds(Role::Tab, "Marketplace").y1;
        let below = bounds(Role::Button, "Import Bay 00").y0;
        assert!(search.y0 >= above && search.y1 <= below, "{text:?}: {search:?}");
        search.y1 - search.y0
    });
    assert_eq!(heights[0], heights[1]);
}
