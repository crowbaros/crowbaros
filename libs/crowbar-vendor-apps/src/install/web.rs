use super::{Context, label, names, refuse_systems_root};
use crate::desktop_entry;
use crate::format::appimage::Icon;
use crate::journal::{self, Journal};
use crate::launcher::{self, Files};
use crate::output::Output;
use crate::store::{Lock, Record, STAGED};
use crate::website::{self, Found as Site, Online, Reader, WhileWanted};
use crate::{LookedUp, Website};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::{App, EntryInput, Found, Source, WebApp, check_app_name};
use crowbar_actions::vendor_apps::{ShownWebsite, VendorAppInstallResult, VendorAppsAddWebsiteArgs};

const ICON_FOLDER: &str = "hicolor/256x256/apps";
pub(crate) const NAMED_FOR_A_WEBSITE: &str = "website-";
const MOST_AT_ONE_HOST: usize = 99;
const LONGEST_HOST: usize = 53;
const FOR_WEBSITES: &str = "the shared icon for websites";

pub(super) fn install(
    cx: &Context,
    found: Found,
    web: &WebApp,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let app = CatalogApp { found, present: false };
    let icon = icon_of(&app, web, &Online::new(), out);
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    put_in_place(cx, &app.found, web, icon, Vec::new(), &lock, out)
}

fn icon_of(app: &CatalogApp, web: &WebApp, reader: &dyn Reader, out: &Output<'_>) -> Option<Vec<u8>> {
    let beside_its_recipe = website::from_catalog(app);
    if app.found.mine && beside_its_recipe.is_some() {
        return beside_its_recipe;
    }
    let stands_in = match beside_its_recipe {
        Some(_) => "the catalog's icon",
        None => FOR_WEBSITES,
    };
    read_site(&web.address, reader, stands_in, out)
        .icon
        .or(beside_its_recipe)
}

fn read_site(address: &str, reader: &dyn Reader, stands_in: &str, out: &Output<'_>) -> Site {
    out.out_line(&format!("Reading {address} for what the site gives an app of it."));
    let site = website::look_up(reader, address);
    if let Some(why) = &site.unread {
        out.err_line(&format!(
            "The website could not be read. {why} Its app has {stands_in}."
        ));
    } else if site.icon.is_none() {
        out.out_line(&format!(
            "It gives no icon that can be used, so its app has {stands_in}."
        ));
    }
    site
}

fn put_in_place(
    cx: &Context,
    found: &Found,
    web: &WebApp,
    icon: Option<Vec<u8>>,
    own_recipe: Files,
    lock: &Lock,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let name = &found.name;
    journal::refuse_while_kept(&cx.home, name, "installed").map_err(ActionError::conflict)?;
    names::refuse_a_name_in_use(cx, found)?;
    let replacing = cx.home.record(name).map_err(ActionError::io)?;
    out.step(StepName::Install);
    let entry = desktop_entry::of_web_app(name, &found.entry, web, icon.is_some());
    let icon = icon.map(|bytes| Icon {
        folder: ICON_FOLDER.into(),
        extension: "png",
        bytes,
    });
    let files = launcher::files(&cx.home, name, entry, icon.into_iter().collect());
    let old = replacing.map_or_default(|old| old.desktop);
    for files in [&files, &own_recipe] {
        launcher::check_free(&cx.home, files, &old).map_err(ActionError::conflict)?;
    }
    let mut record = Record {
        recipe: found.path.clone(),
        origin: web.address.clone(),
        web: Some(web.address.clone()),
        desktop: files.iter().map(|(path, _)| path.clone()).collect(),
        ..Record::default()
    };
    let mut put = || -> Result<(), String> {
        let mut journal = Journal::begin(&cx.home, name, lock, out)?;
        let staging = cx.home.staging(name, lock)?;
        let staged = staging.path.join(STAGED);
        std::fs::create_dir(&staged).map_err(|e| format!("cannot make {}: {e}", staged.display()))?;
        journal.swap(&staged)?;
        let recipe = own_recipe.iter().map(|(path, _)| path);
        for path in record.desktop.iter().chain(&old).chain(recipe) {
            journal.take(&path.to_string_lossy())?;
        }
        launcher::write(&cx.home, &own_recipe, out)?;
        launcher::write(&cx.home, &files, out)?;
        journal.commit(&mut record)
    };
    put().map_err(ActionError::io)?;
    let title = label(cx, name);
    out.out_line(&format!("{title} opens in a window of its own and is in the launcher."));
    Ok(VendorAppInstallResult {
        name: name.clone(),
        origin: web.address.clone(),
        release: None,
        asset: None,
        sha256: None,
        sha512: None,
        installed_path: Some(cx.home.app(name).display().to_string()),
        version: None,
        links: Vec::new(),
        desktop_entries: vec![
            cx.home
                .applications()
                .join(format!("{name}.desktop"))
                .display()
                .to_string(),
        ],
        root_acts_ran: 0,
        next: None,
    })
}

pub(crate) fn look_up_site(
    cx: &Context,
    reader: &dyn Reader,
    typed: &str,
    tell: &dyn Fn(LookedUp),
    goes_on: &dyn Fn() -> bool,
) -> Result<(), ActionError> {
    let address = website::address_of(typed).map_err(ActionError::invalid_input)?;
    if let Some(name) = known(cx, &address, &Output::Discard)? {
        tell(LookedUp::Known { name });
        return Ok(());
    }
    tell(LookedUp::Reading(Website {
        name: website::name_from(&address),
        address: address.clone(),
        icon: None,
        unread: None,
    }));
    let site = website::look_up(&WhileWanted { reader, goes_on }, &address);
    if goes_on() {
        tell(LookedUp::New(Website {
            address,
            name: site.name,
            icon: site.icon,
            unread: site.unread,
        }));
    }
    Ok(())
}

fn known(cx: &Context, address: &str, out: &Output<'_>) -> Result<Option<String>, ActionError> {
    drop(journal::lock_if_free(&cx.home, out).map_err(ActionError::io)?);
    Ok(app_at(cx, address))
}

fn app_at(cx: &Context, address: &str) -> Option<String> {
    let (recipes, _) = cx.places.list_all();
    let is_it = |found: &Found| found.entry.web().is_some_and(|web| web.is_at(address));
    recipes.into_iter().find(is_it).map(|found| found.name)
}

fn refuse_known(cx: &Context, known: Option<String>) -> Result<(), ActionError> {
    let Some(name) = known else {
        return Ok(());
    };
    let title = label(cx, &name);
    Err(ActionError::conflict(if super::is_installed(cx, &name) {
        format!("{title} is this website already, and it is installed.")
    } else {
        format!("{title} is this website already. Install it with `crowbar vendor-apps install {name}`.")
    }))
}

pub(crate) fn add_website(
    cx: &Context,
    args: &VendorAppsAddWebsiteArgs,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let web = new_website(cx, &args.address, out)?;
    let title = args.name.as_deref().map(app_name).transpose()?;
    let chosen = args.icon.as_deref().map(website::from_file).transpose();
    let chosen = chosen.map_err(ActionError::invalid_input)?;
    let (title, icon) = match (title, chosen) {
        (Some(title), Some(icon)) => (title.to_string(), Some(icon)),
        (title, chosen) => {
            let stands_in = match chosen {
                Some(_) => "the icon you chose",
                None => FOR_WEBSITES,
            };
            let site = read_site(&web.address, &Online::new(), stands_in, out);
            (title.map_or(site.name, str::to_string), chosen.or(site.icon))
        }
    };
    add(cx, &web, title, icon, out)
}

pub(crate) fn add_shown_website(
    cx: &Context,
    shown: &ShownWebsite<'_>,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let web = new_website(cx, shown.address, out)?;
    let title = app_name(shown.name)?.to_string();
    let icon = shown.icon.map(|png| {
        let drawn = website::from_site(png);
        drawn.ok_or_else(|| ActionError::invalid_input("The icon can't be drawn."))
    });
    add(cx, &web, title, icon.transpose()?, out)
}

fn new_website(cx: &Context, address: &str, out: &Output<'_>) -> Result<WebApp, ActionError> {
    refuse_systems_root()?;
    out.step(StepName::Look);
    let web = WebApp {
        address: website::address_of(address).map_err(ActionError::invalid_input)?,
    };
    refuse_known(cx, known(cx, &web.address, out)?)?;
    Ok(web)
}

fn app_name(typed: &str) -> Result<&str, ActionError> {
    let name = typed.trim();
    check_app_name(name).map_err(ActionError::invalid_input)?;
    Ok(name)
}

fn add(
    cx: &Context,
    web: &WebApp,
    title: String,
    icon: Option<Vec<u8>>,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    refuse_known(cx, app_at(cx, &web.address))?;
    let name = free_name(cx, &web.host())?;
    let input = EntryInput {
        description: web.description(),
        app: Some(App {
            name: title,
            ..App::named_for(&name)
        }),
        next: None,
        source: Source::Web(web.clone()),
    };
    let entry = input.named(&name).map_err(ActionError::invalid_input)?;
    let toml = entry.to_toml();
    let recipes = cx.home.relative(&cx.home.recipes()).unwrap_or_default();
    let mut own_recipe = vec![(recipes.join(format!("{name}.toml")), toml.clone().into_bytes())];
    own_recipe.extend(
        icon.iter()
            .map(|icon| (recipes.join(format!("{name}.png")), icon.clone())),
    );
    let found = Found {
        path: cx.home.recipes().join(format!("{name}.toml")),
        name,
        toml,
        entry,
        mine: true,
        replaces: None,
    };
    put_in_place(cx, &found, web, icon, own_recipe, &lock, out)
}

fn free_name(cx: &Context, host: &str) -> Result<String, ActionError> {
    let plain: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' })
        .collect();
    let from = plain.len().saturating_sub(LONGEST_HOST);
    let plain = format!("{NAMED_FOR_A_WEBSITE}{}", plain[from..].trim_matches(['.', '-']));
    let is_free = |name: &String| {
        let recipe = |extension: &str| cx.home.recipes().join(format!("{name}.{extension}"));
        let its_own = [
            recipe("svg"),
            recipe("png"),
            cx.home.app(name),
            cx.home.applications().join(format!("{name}.desktop")),
            cx.home.icons().join(ICON_FOLDER).join(format!("{name}.png")),
        ];
        names::is_free(cx, name, &its_own)
    };
    std::iter::once(plain.clone())
        .chain((2..=MOST_AT_ONE_HOST).map(|nth| format!("{plain}-{nth}")))
        .find(is_free)
        .ok_or_else(|| ActionError::conflict(format!("There are too many apps of {host} already.")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Home;
    use crate::website::Answer;
    use crowbar_actions::job::Progress;
    use crowbar_actions::vendor_apps::recipe::Places;
    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tempfile::TempDir;
    use url::Url;

    fn context(dir: &TempDir) -> Context {
        let home = Home::at(dir.path()).on_system(dir.path());
        Context {
            places: Places {
                person: home.recipes(),
                shipped: dir.path().join("shipped"),
            },
            home,
            arch: "x86_64",
            musl: false,
        }
    }

    #[test]
    fn a_name_is_free_only_where_nothing_an_app_of_it_would_write_or_remove_is_there() {
        for there in [
            ".config/crowbaros/recipes/website-a.example.toml",
            ".config/crowbaros/recipes/website-a.example.svg",
            ".config/crowbaros/recipes/website-a.example.png",
            "shipped/website-a.example.toml",
            ".local/share/crowbaros/apps/website-a.example/x",
            ".local/share/crowbaros/apps/.journal-website-a.example.json",
            ".local/share/applications/website-a.example.desktop",
            ".local/share/icons/hicolor/256x256/apps/website-a.example.png",
            "usr/share/applications/website-a.example.desktop",
        ] {
            let dir = TempDir::new().unwrap();
            let cx = context(&dir);
            assert_eq!(free_name(&cx, "a.example").unwrap(), "website-a.example");
            let path = dir.path().join(there);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "mine").unwrap();
            assert_eq!(free_name(&cx, "a.example").unwrap(), "website-a.example-2", "{there}");
        }
    }

    #[test]
    fn nothing_of_a_website_is_written_before_the_install_is_said_to_begin_and_can_no_longer_be_stopped() {
        let dir = TempDir::new().unwrap();
        let cx = context(&dir);
        let recipes = cx.home.recipes();
        let picture = dir.path().join("icon.svg");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
        std::fs::write(&picture, svg).unwrap();
        let args = VendorAppsAddWebsiteArgs {
            address: "notes.example.org".into(),
            name: Some("Notes".into()),
            icon: Some(picture),
        };
        let began = AtomicBool::new(false);
        let told = |progress: Progress<'_>| {
            if matches!(progress, Progress::Step(StepName::Install)) {
                began.store(true, Ordering::SeqCst);
                assert!(!recipes.exists() && !cx.home.applications().exists());
            }
        };
        add_website(&cx, &args, &Output::Reported(&told)).unwrap();
        assert!(began.load(Ordering::SeqCst));
        for file in ["website-notes.example.org.toml", "website-notes.example.org.png"] {
            assert!(recipes.join(file).is_file(), "{file}");
        }
    }

    #[test]
    fn an_icon_that_the_person_chose_is_the_one_named_where_the_website_cannot_be_read() {
        let dir = TempDir::new().unwrap();
        let cx = context(&dir);
        let picture = dir.path().join("icon.svg");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
        std::fs::write(&picture, svg).unwrap();
        for (icon, named) in [(Some(picture), "the icon you chose"), (None, FOR_WEBSITES)] {
            let is_there = icon.is_some();
            let args = VendorAppsAddWebsiteArgs {
                address: format!("https://127.0.0.1:1/{is_there}"),
                name: None,
                icon,
            };
            let said = Mutex::new(String::new());
            let told = |progress: Progress<'_>| {
                if let Progress::Text(_, text) = progress {
                    said.lock().unwrap().push_str(text);
                }
            };
            add_website(&cx, &args, &Output::Reported(&told)).unwrap();
            let said = said.into_inner().unwrap();
            assert_eq!(said.matches(&format!(" Its app has {named}.\n")).count(), 1, "{said}");
        }
    }

    struct Site<'a> {
        html: &'static str,
        picture: Vec<u8>,
        asked: &'a RefCell<Vec<String>>,
    }

    impl Reader for Site<'_> {
        fn get(&self, url: &Url, _: &str, _: u64, _: Duration) -> Result<Answer, String> {
            self.asked.borrow_mut().push(url.to_string());
            Ok(Answer {
                location: None,
                kind: "text/html".into(),
                body: if url.path().ends_with(".png") {
                    self.picture.clone()
                } else {
                    self.html.into()
                },
            })
        }
    }

    fn told(cx: &Context, typed: &str, wanted: usize) -> (Result<(), ActionError>, Vec<LookedUp>, Vec<String>) {
        let told: RefCell<Vec<LookedUp>> = RefCell::default();
        let asked = RefCell::default();
        let site = Site {
            html: "<title>Its Own</title><link rel=manifest href=/site.json><link rel=icon href=/a.png>",
            picture: Vec::new(),
            asked: &asked,
        };
        let goes_on = || asked.borrow().len() < wanted;
        let ended = look_up_site(cx, &site, typed, &|one| told.borrow_mut().push(one), &goes_on);
        (ended, told.into_inner(), asked.into_inner())
    }

    fn site(name: &str) -> Website {
        Website {
            address: "https://calendar.example.org/".into(),
            name: name.into(),
            icon: None,
            unread: None,
        }
    }

    fn first_pixel(png: &[u8]) -> [u8; 4] {
        image::load_from_memory(png).unwrap().into_rgba8().get_pixel(0, 0).0
    }

    #[test]
    fn a_web_app_has_the_icon_of_its_site_and_the_catalog_s_only_where_that_has_none_or_the_person_chose_it() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        let dir = TempDir::new().unwrap();
        let cx = context(&dir);
        let recipe = "description = \"Days\"\n[web]\naddress = \"https://calendar.example.org/\"\n";
        let red = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
        let mut green = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba(GREEN))
            .write_to(&mut green, image::ImageFormat::Png)
            .unwrap();
        for folder in [&cx.places.shipped, &cx.places.person] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("days.toml"), recipe).unwrap();
        }
        let icon = |picture: &[u8], is_read: bool| {
            let found = cx.places.find("days").unwrap().unwrap();
            let web = found.entry.web().unwrap().clone();
            let app = CatalogApp { found, present: false };
            let asked = RefCell::default();
            let site = Site {
                html: "<link rel=icon href=/a.png>",
                picture: picture.into(),
                asked: &asked,
            };
            let reader = WhileWanted {
                reader: &site,
                goes_on: &|| is_read,
            };
            let said = Mutex::new(String::new());
            let told = |progress: Progress<'_>| {
                if let Progress::Text(_, text) = progress {
                    said.lock().unwrap().push_str(text);
                }
            };
            let icon = icon_of(&app, &web, &reader, &Output::Reported(&told));
            let said = said.into_inner().unwrap();
            let named = ["the shared icon for websites", "the catalog's icon"].map(|icon| said.matches(icon).count());
            (icon.as_deref().map(first_pixel), asked.borrow().len(), named)
        };
        let green = green.into_inner();
        assert_eq!(icon(&green, true), (Some(GREEN), 2, [0, 0]));
        assert_eq!(icon(&green, false), (None, 0, [1, 0]));

        std::fs::write(cx.places.person.join("days.svg"), red).unwrap();
        assert_eq!(icon(&green, true), (Some(RED), 0, [0, 0]));

        std::fs::write(cx.places.shipped.join("days.svg"), red).unwrap();
        std::fs::remove_file(cx.places.person.join("days.toml")).unwrap();
        assert_eq!(icon(&green, true), (Some(GREEN), 2, [0, 0]));
        let (drawn, _, named) = icon(b"", true);
        assert_eq!((drawn, named), (Some(RED), [0, 1]));
        assert_eq!(icon(&green, false), (Some(RED), 0, [0, 1]));
    }

    #[test]
    fn a_new_website_is_told_of_by_its_address_first_and_as_its_page_has_it_once_that_is_read() {
        let dir = TempDir::new().unwrap();
        let (ended, told, asked) = told(&context(&dir), " Calendar.example.org ", usize::MAX);
        ended.unwrap();
        assert_eq!(
            told,
            [
                LookedUp::Reading(site("Example Calendar")),
                LookedUp::New(site("Its Own"))
            ]
        );
        assert_eq!(asked.len(), 4, "{asked:?}");
    }

    #[test]
    fn nothing_more_is_asked_of_a_site_once_nobody_waits_for_it() {
        let dir = TempDir::new().unwrap();
        for wanted in 0..4 {
            let (ended, told, asked) = told(&context(&dir), "calendar.example.org", wanted);
            ended.unwrap();
            assert_eq!((told.len(), asked.len()), (1, wanted));
        }
    }

    #[test]
    fn an_address_that_is_wrong_and_one_an_app_has_are_told_of_without_the_network() {
        let dir = TempDir::new().unwrap();
        let cx = context(&dir);
        let (ended, nothing, asked) = told(&cx, "http://calendar.example.org", usize::MAX);
        assert!(ended.unwrap_err().message.contains("https://"));
        assert_eq!((nothing.len(), asked.len()), (0, 0));
        std::fs::create_dir_all(&cx.places.shipped).unwrap();
        let recipe = "description = \"Days\"\n[web]\naddress = \"https://calendar.example.org/\"\n";
        std::fs::write(cx.places.shipped.join("days.toml"), recipe).unwrap();
        let (ended, told, asked) = told(&cx, "calendar.example.org?view=week", usize::MAX);
        ended.unwrap();
        assert_eq!(told, [LookedUp::Known { name: "days".into() }]);
        assert_eq!(asked.len(), 0);
    }
}
