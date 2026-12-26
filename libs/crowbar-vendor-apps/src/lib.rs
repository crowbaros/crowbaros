// SPDX-License-Identifier: MIT
//! The vendor-app installer engine: it finds a
//! recipe's release, downloads and checks it, unpacks it into the person's
//! home, and keeps the record that lets it update or remove the app.
//!
//! `crowbar-actions` holds the ten `vendor-apps` actions' arguments, answers,
//! and recipe model. This crate carries them out, as [`Engine`] behind
//! `crowbar-actions`'s `VendorAppsPort` for the `crowbar` command, and through
//! the functions here for an app that installs in its own process.

mod beneath;
mod checksum;
mod desktop_entry;
mod digest;
mod exec;
mod fetch;
mod format;
mod install;
mod journal;
mod launcher;
mod leftovers;
mod machine;
mod origin;
mod output;
mod step;
mod store;
#[expect(
    unsafe_code,
    reason = "a pre_exec hook is unsafe by signature, and sigaction, signal, raise, and _exit have no safe call"
)]
mod sys;
mod theme;
mod trash;
mod version;
mod void;
mod website;

use crowbar_actions::error::ActionError;
use crowbar_actions::job::{OnProgress, text_alone};
use crowbar_actions::root_helper;
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, CatalogWatcher};
use crowbar_actions::vendor_apps::drawing::{self, Drawing};
use crowbar_actions::vendor_apps::recipe::{AppKind, TakenFrom};
use crowbar_actions::vendor_apps::{
    PlannedUpdates, ShownWebsite, VendorAppCheckResult, VendorAppDetails, VendorAppDiscardResult,
    VendorAppInstallResult, VendorAppList, VendorAppNextResult, VendorAppProcess, VendorAppRemoveResult,
    VendorAppSaveArgs, VendorAppSaveResult, VendorAppSummary, VendorAppUpdateResult, VendorAppsAddWebsiteArgs,
    VendorAppsInstallArgs, VendorAppsNextArgs, VendorAppsPort, VendorAppsRemoveArgs, VendorAppsShowArgs,
};
use crowbar_actions::watch::WatchHandle;
use crowbar_ipc::root_helper::OutputStream;
use install::Context;
use output::Output;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// The engine in this process, as the `vendor-apps` actions reach it.
pub struct Engine;

impl VendorAppsPort for Engine {
    fn list(&self) -> Result<VendorAppList, ActionError> {
        install::list_apps(&Context::from_env()?, &Output::Discard)
    }

    fn show(&self, args: &VendorAppsShowArgs) -> Result<VendorAppDetails, ActionError> {
        install::show_app(
            &Context::from_env()?,
            &root_helper::default_socket_path(),
            args,
            &Output::Discard,
        )
    }

    fn label(&self, name: &str) -> String {
        Context::from_env().map_or_else(|_| name.to_string(), |cx| install::label(&cx, name))
    }

    fn kind(&self, name: &str) -> Option<AppKind> {
        install::kind(&Context::from_env().ok()?, name)
    }

    fn is_installed(&self, name: &str) -> bool {
        Context::from_env().map_or(true, |cx| install::is_installed(&cx, name))
    }

    fn packages_added(&self, name: &str) -> Vec<String> {
        Context::from_env().map_or_default(|cx| {
            let added = cx.home.added_packages().unwrap_or_default().remove(name);
            added.unwrap_or_default().into_iter().collect()
        })
    }

    fn settle_packages(&self, chosen: &[String]) -> Result<(), ActionError> {
        install::settle_packages(&Context::from_env()?, chosen)
    }

    fn save(&self, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
        install::save_recipe(&Context::from_env()?, args)
    }

    fn discard(&self, name: &str) -> Result<VendorAppDiscardResult, ActionError> {
        install::discard_recipe(&Context::from_env()?, name, &Output::Discard)
    }

    fn install(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsInstallArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        install::install_app(&Context::from_env()?, root_helper_socket, args, &Output::Reported(on))
    }

    fn add_website(
        &self,
        args: &VendorAppsAddWebsiteArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        install::add_website(&Context::from_env()?, args, &Output::Reported(on))
    }

    fn add_shown_website(
        &self,
        shown: &ShownWebsite<'_>,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError> {
        install::add_shown_website(&Context::from_env()?, shown, &Output::Reported(on))
    }

    fn remove(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsRemoveArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppRemoveResult, ActionError> {
        install::remove_app(&Context::from_env()?, root_helper_socket, args, &Output::Reported(on))
    }

    fn next(&self, args: &VendorAppsNextArgs) -> Result<VendorAppNextResult, ActionError> {
        install::next(&Context::from_env()?, args)
    }

    fn update(
        &self,
        root_helper_socket: &Path,
        names: &[String],
        on: OnProgress<'_>,
    ) -> Result<VendorAppUpdateResult, ActionError> {
        install::update_apps(&Context::from_env()?, root_helper_socket, names, &Output::Reported(on))
    }

    fn check(&self, names: &[String]) -> Result<VendorAppCheckResult, ActionError> {
        install::check_apps(
            &Context::from_env()?,
            &root_helper::default_socket_path(),
            names,
            &Output::Discard,
        )
    }

    fn plan_updates(&self, on: OnProgress<'_>) -> Result<Box<dyn PlannedUpdates + '_>, ActionError> {
        let socket = root_helper::default_socket_path();
        Ok(Box::new(install::plan_updates(Context::from_env()?, &socket, on)?))
    }
}

/// The catalog as it is on this machine.
#[derive(Default)]
pub struct Catalog {
    /// Every app the recipes describe, and whether it is there. An installed
    /// web app has the address it opens.
    pub apps: Vec<CatalogApp>,
    /// Where the files of an installed download came from, or where its recipe
    /// takes them from, by the app's name.
    pub taken_from: BTreeMap<String, TakenFrom>,
    /// The installed apps whose recipe is gone, refused, or for an app of
    /// another kind than is installed, without versions.
    pub with_no_recipe: Vec<VendorAppSummary>,
    /// The names of those in `apps` and `with_no_recipe` that the home has a
    /// record of while root has none of their files in place.
    pub files_missing: Vec<String>,
    /// A line for each recipe that is refused.
    pub warnings: Vec<String>,
}

/// Reads the catalog from files alone, so it is far faster than [`list`],
/// which asks each installed app for its version.
pub fn catalog() -> Result<Catalog, ActionError> {
    let cx = Context::from_env()?;
    let (known, warnings) = catalog::read(&cx.places, &cx.home.machine());
    Ok(Catalog {
        warnings,
        ..install::told_by_recipe(&cx, known)
    })
}

/// Calls `on_change` on a thread of its own each time [`catalog`] may read
/// otherwise, or the setup of a Void app began or ended, until it answers false
/// or the handle is dropped.
pub fn watch_catalog(on_change: impl FnMut() -> bool + Send + 'static) -> Result<WatchHandle, ActionError> {
    let cx = Context::from_env()?;
    CatalogWatcher::new(&cx.places, &cx.home.machine())
        .map_err(|e| ActionError::io(format!("Could not follow the catalog: {e}")))?
        .spawn(on_change)
}

/// The room an installed app takes in the home: its folder and what its
/// install step made. None for a web app and for a Void app, which have nothing
/// there. It reads every folder of the app's.
pub fn size(name: &str) -> Option<u64> {
    install::size(&Context::from_env().ok()?, name)
}

/// What runs of an installed app, and what has to be closed before what it
/// keeps can go to the Trash.
pub struct InUse {
    /// As [`VendorAppDetails::running`].
    pub running: Vec<VendorAppProcess>,
    /// As [`VendorAppDetails::trash_waits_for`].
    pub trash_waits_for: Vec<VendorAppProcess>,
}

/// The part of [`show`] that changes while the person closes an app. It starts
/// nothing and measures nothing, so it can be asked for again and again. An
/// error where nothing may go to the Trash.
pub fn in_use(name: &str) -> Result<InUse, ActionError> {
    install::in_use(&Context::from_env()?, name)
}

/// The Void packages that installed apps need, each with the apps that need
/// it.
pub fn packages_in_use() -> Result<BTreeMap<String, Vec<String>>, ActionError> {
    Ok(install::packages_in_use(&Context::from_env()?))
}

/// The app whose install put the launcher entry of this ID in the home.
pub fn app_of_entry(entry: &str) -> Option<String> {
    Context::from_env().ok()?.home.machine().app_of_entry(entry)
}

/// Lists all known vendor-app recipes and which are installed, with versions.
pub fn list() -> Result<VendorAppList, ActionError> {
    Engine.list()
}

/// Shows one vendor app's recipe details, TOML, installed state, and root
/// acts, reading no network.
pub fn show(name: &str) -> Result<VendorAppDetails, ActionError> {
    Engine.show(&VendorAppsShowArgs {
        name: name.to_string(),
        release: false,
    })
}

/// A website before it is added, for the person to look over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Website {
    /// The page its app would open at.
    pub address: String,
    /// The name it gives itself, or one made from its address.
    pub name: String,
    /// Its icon as a PNG, 256 pixels a side. None when it gives none that can
    /// be used, or was not read.
    pub icon: Option<Vec<u8>>,
    /// Why it could not be read, in a sentence or two for the person. It can
    /// still be added.
    pub unread: Option<String>,
}

/// What [`look_up_site`] tells of an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookedUp {
    /// A new website whose page is being read. Its name is made from its
    /// address, and it can be added as it is.
    Reading(Website),
    New(Website),
    /// An app of the catalog or of the person's own has this website already.
    Known {
        /// The name of its recipe.
        name: String,
    },
}

/// Reads what a person typed as the address of a website, as `vendor-apps
/// add-website` takes it and a browser writes it. An error says in words what
/// is wrong with it.
pub fn website_address(typed: &str) -> Result<String, ActionError> {
    website::address_of(typed).map_err(ActionError::invalid_input)
}

/// Looks up what a person typed as a website's address, for them to see before
/// it is added. A job adds it as they saw it and reads the site no second time.
/// It tells what is known without the network, and then, for a new website,
/// what its page gave. That can take most of a minute: nothing more is asked of
/// the site once `goes_on` is false. An error is that of [`website_address`].
pub fn look_up_site(typed: &str, tell: &dyn Fn(LookedUp), goes_on: &dyn Fn() -> bool) -> Result<(), ActionError> {
    install::look_up_site(&Context::from_env()?, &website::Online::new(), typed, tell, goes_on)
}

/// Draws the file a person chose as a website's icon, as `vendor-apps
/// add-website` does: a PNG, 256 pixels a side. A small SVG can take minutes
/// or all of the memory, so the `crowbar` command draws it in a process of its
/// own with a limit to both, which ends once `goes_on` is false. An invalid
/// input says in words why the file cannot be the icon.
pub fn website_icon(file: &Path, goes_on: &dyn Fn() -> bool) -> Result<Vec<u8>, ActionError> {
    icon_of(file, drawing::draw(file, goes_on)?)
}

fn icon_of(file: &Path, drawing: Drawing) -> Result<Vec<u8>, ActionError> {
    match drawing {
        Drawing::Drawn(png) => Ok(png),
        Drawing::Refused(why) => Err(ActionError::invalid_input(why)),
        Drawing::TooMuch => {
            let why = "it takes too much time or memory to draw.";
            Err(ActionError::invalid_input(website::cannot_be_one(file, why)))
        }
    }
}

/// Carries out what [`website_icon`] asks of the `crowbar` command, and limits
/// this process for good.
pub fn draw_website_icon() -> Result<(), ActionError> {
    drawing::carry_out(website::from_file)
}

/// Whether an app has a name that `vendor-apps add-website` gives, which
/// tells a website of the person's own even once its recipe is gone.
pub fn is_named_for_a_website(name: &str) -> bool {
    name.starts_with(install::NAMED_FOR_A_WEBSITE)
}

/// Identifies the recipe from which an install confirmation was prepared.
/// Shown, it is the `revision` of a `vendor-apps install`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeRevision([u8; 32]);

impl RecipeRevision {
    /// Uses the exact TOML returned by [`show`].
    pub fn of(toml: &str) -> Self {
        Self(Sha256::digest(toml).into())
    }
}

impl std::fmt::Display for RecipeRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&fetch::hex(&self.0))
    }
}

/// Installs only if the recipe still matches the one the person confirmed.
pub fn install_confirmed(
    name: &str,
    revision: RecipeRevision,
    on_output: impl FnMut(OutputStream, &str) + Send,
) -> Result<VendorAppInstallResult, ActionError> {
    let args = VendorAppsInstallArgs {
        name: name.to_string(),
        revision: Some(revision.to_string()),
        release: None,
    };
    Engine.install(&root_helper::default_socket_path(), &args, &text_alone(on_output))
}

/// Whether this process is the system's root: user ID 0, which is 0 outside
/// any user namespace too. Root inside a namespace of its own, as Base's
/// build root runs its tests, is an ordinary account outside it and can
/// change nothing root owns. A mapping that cannot be read counts as root.
pub(crate) fn is_systems_root() -> bool {
    let uid = crowbar_ipc::peer::current_euid();
    uid == 0 && std::fs::read_to_string("/proc/self/uid_map").map_or(true, |map| outside_id(&map, uid) == Some(0))
}

/// The user ID outside this namespace that `uid` inside it is, from the
/// lines of `/proc/self/uid_map`: `<inside> <outside> <count>`. None when
/// no line maps it.
pub(crate) fn outside_id(map: &str, uid: u32) -> Option<u32> {
    map.lines().find_map(|line| {
        let mut words = line.split_whitespace().map(|w| w.parse::<u64>().ok());
        let (inside, outside, count) = (words.next()??, words.next()??, words.next()??);
        let uid = u64::from(uid);
        (inside <= uid && uid < inside + count).then(|| (outside + uid - inside) as u32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_the_system_s_only_where_it_maps_to_root_outside() {
        assert_eq!(outside_id("         0          0 4294967295\n", 0), Some(0));
        // Maps `unshare -r` (as in Base's build root) and subordinate-ID namespaces.
        assert_eq!(outside_id("         0       1000          1\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 5), Some(100004));
        assert_eq!(outside_id("1 100000 65536\n", 0), None);
        assert_eq!(outside_id("garbage\n", 0), None);
    }

    #[test]
    fn a_file_that_takes_too_much_to_draw_is_refused_by_its_name() {
        let file = Path::new("/home/alex/bomb.svg");
        let refused = icon_of(file, Drawing::TooMuch).unwrap_err();
        assert_eq!(
            refused.message,
            "“bomb.svg” can't be the icon: it takes too much time or memory to draw."
        );
        let why = icon_of(file, Drawing::Refused("It is a list.".into())).unwrap_err();
        assert_eq!((why.kind, why.message.as_str()), (refused.kind, "It is a list."));
    }
}
