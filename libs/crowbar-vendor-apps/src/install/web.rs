use std::path::Path;

use super::{Context, label, refuse_systems_root};
use crate::desktop_entry;
use crate::format::appimage::Icon;
use crate::journal::{self, Journal};
use crate::launcher::{self, Files};
use crate::output::Output;
use crate::store::{Lock, Record, STAGED};
use crate::website::{self, Found as Site, Online};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::{App, EntryInput, Found, Source, WebApp, check_app_name};
use crowbar_actions::vendor_apps::{VendorAppInstallResult, VendorAppsAddWebsiteArgs};

const ICON_FOLDER: &str = "hicolor/256x256/apps";
const NAMED_FOR_A_WEBSITE: &str = "website-";
const MOST_AT_ONE_HOST: usize = 99;
const LONGEST_HOST: usize = 53;
const LONGEST_SHOWN_HOST: usize = 69;

pub(super) fn install(
    cx: &Context,
    found: Found,
    web: &WebApp,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    let app = CatalogApp { found, present: false };
    let icon = match website::from_catalog(&app) {
        Some(icon) => Some(icon),
        None => read_site(&web.address, out).icon,
    };
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    put_in_place(cx, &app.found, web, icon, Vec::new(), &lock, out)
}

fn read_site(address: &str, out: &Output<'_>) -> Site {
    out.out_line(&format!("Reading {address} for what the site gives an app of it."));
    let site = website::look_up(&Online::new(), address);
    if let Some(why) = &site.unread {
        out.err_line(&format!("The website could not be read. {why}"));
    } else if site.icon.is_none() {
        out.out_line("It gives no icon that can be used, so its app has the shared one for websites.");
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
    let replacing = cx.home.record(name).map_err(ActionError::io)?;
    if replacing.as_ref().is_some_and(|old| old.web.is_none()) {
        return Err(ActionError::conflict(format!(
            "{} is installed as a download. Remove it before its website is made an app.",
            label(cx, name)
        )));
    }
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
        launcher::write(&cx.home, &own_recipe)?;
        launcher::write(&cx.home, &files)?;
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
        installed_path: cx.home.app(name).display().to_string(),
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
    })
}

pub(crate) fn known(cx: &Context, address: &str, out: &Output<'_>) -> Result<Option<String>, ActionError> {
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
    refuse_systems_root()?;
    out.step(StepName::Look);
    let web = WebApp {
        address: website::address_of(&args.address).map_err(ActionError::invalid_input)?,
    };
    refuse_known(cx, known(cx, &web.address, out)?)?;
    let title = args.name.as_deref().map(str::trim);
    if let Some(title) = title {
        check_app_name(title).map_err(ActionError::invalid_input)?;
    }
    let chosen = args.icon.as_deref().map(website::from_file).transpose();
    let chosen = chosen.map_err(ActionError::invalid_input)?;
    let (title, icon) = match (title, chosen) {
        (Some(title), Some(icon)) => (title.to_string(), Some(icon)),
        (title, chosen) => {
            let site = read_site(&web.address, out);
            (title.map_or(site.name, str::to_string), chosen.or(site.icon))
        }
    };
    let lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    refuse_known(cx, app_at(cx, &web.address))?;
    let name = free_name(cx, &web.host())?;
    let input = EntryInput {
        description: description(&web.host()),
        app: Some(App {
            name: title,
            ..App::named_for(&name)
        }),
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
    put_in_place(cx, &found, &web, icon, own_recipe, &lock, out)
}

fn description(host: &str) -> String {
    format!("Website at {}", website::end_of_host(host, LONGEST_SHOWN_HOST))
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
        cx.places.file(name).is_none() && !journal::kept(&cx.home, name) && its_own.iter().all(|path| is_nothing(path))
    };
    std::iter::once(plain.clone())
        .chain((2..=MOST_AT_ONE_HOST).map(|nth| format!("{plain}-{nth}")))
        .find(is_free)
        .ok_or_else(|| ActionError::conflict(format!("There are too many apps of {host} already.")))
}

fn is_nothing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Home;
    use crowbar_actions::job::Progress;
    use crowbar_actions::vendor_apps::recipe::Places;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::TempDir;

    fn context(dir: &TempDir) -> Context {
        let home = Home::at(dir.path());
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
}
