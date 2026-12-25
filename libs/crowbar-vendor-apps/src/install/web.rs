use std::path::Path;

use super::{Context, label, refuse_systems_root};
use crate::desktop_entry;
use crate::format::appimage::Icon;
use crate::journal::{self, Journal};
use crate::launcher;
use crate::output::Output;
use crate::store::{Lock, Record, STAGED};
use crate::website::{self, Found as Site, Online};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::{App, EntryInput, Found, Source, WebApp, check_app_name};
use crowbar_actions::vendor_apps::{VendorAppInstallResult, VendorAppsAddWebsiteArgs};

const ICON_FOLDER: &str = "hicolor/256x256/apps";
const MOST_AT_ONE_HOST: usize = 99;
const LONGEST_NAME: usize = 60;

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
    put_in_place(cx, &app.found, web, icon, &lock, out)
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
    launcher::check_free(&cx.home, &files, &old).map_err(ActionError::conflict)?;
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
        for path in record.desktop.iter().chain(&old) {
            journal.take(&path.to_string_lossy())?;
        }
        launcher::write(&cx.home, &files)?;
        journal.commit(&mut record)
    };
    put().map_err(ActionError::io)?;
    let title = &found.entry.app.name;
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

/// The app that has this website already, by its recipe's name.
pub(crate) fn known(cx: &Context, address: &str) -> Option<String> {
    let (recipes, _) = cx.places.list_all();
    let is_it = |found: &Found| found.entry.web().is_some_and(|web| web.is_at(address));
    recipes.into_iter().find(is_it).map(|found| found.name)
}

fn refuse_known(cx: &Context, address: &str) -> Result<(), ActionError> {
    let Some(name) = known(cx, address) else {
        return Ok(());
    };
    let title = label(cx, &name);
    Err(ActionError::conflict(if super::is_installed(cx, &name) {
        format!("{title} is this website already, and it is installed.")
    } else {
        format!("{title} is this website already. Install it with `crowbar vendor-apps install {name}`.")
    }))
}

/// Typed `vendor-apps add-website`: reads what the site says of itself, saves
/// a recipe for it among the person's own, and installs it. A failure leaves
/// no recipe.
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
    refuse_known(cx, &web.address)?;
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
    refuse_known(cx, &web.address)?;
    let name = free_name(cx, &web.host())?;
    let input = EntryInput {
        description: description(&web.host()),
        app: Some(App {
            name: title,
            ..App::named_for(&name)
        }),
        source: Source::Web(web.clone()),
    };
    let toml = input.named(&name).map_err(ActionError::invalid_input)?.to_toml();
    let saved = || {
        cx.home.write_recipe(&name, &toml).map_err(ActionError::io)?;
        if let Some(icon) = &icon {
            cx.home.write_recipe_icon(&name, icon).map_err(ActionError::io)?;
        }
        let found = cx.places.find(&name).map_err(ActionError::internal)?;
        found.ok_or_else(|| ActionError::io(format!("The recipe {name} was not saved.")))
    };
    saved()
        .and_then(|found| put_in_place(cx, &found, &web, icon.clone(), &lock, out))
        .inspect_err(|_| {
            if let Err(e) = cx.home.remove_recipe(&name) {
                out.err_line(&format!("crowbar vendor-apps: {e}"));
            }
        })
}

fn description(host: &str) -> String {
    let long = format!("Website at {host}");
    if long.chars().count() <= 80 {
        long
    } else {
        "Website".into()
    }
}

fn free_name(cx: &Context, host: &str) -> Result<String, ActionError> {
    let plain: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' })
        .collect();
    let from = plain.len().saturating_sub(LONGEST_NAME);
    let plain = plain[from..].trim_matches(['.', '-']);
    let is_free = |name: &String| {
        cx.places.file(name).is_none()
            && is_nothing(&cx.home.app(name))
            && is_nothing(&cx.home.applications().join(format!("{name}.desktop")))
    };
    std::iter::once(plain.to_string())
        .chain((2..=MOST_AT_ONE_HOST).map(|nth| format!("{plain}-{nth}")))
        .find(is_free)
        .ok_or_else(|| ActionError::conflict(format!("There are too many apps of {host} already.")))
}

fn is_nothing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}
