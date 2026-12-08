//! What the vendor-app engine does: install, list, show, save, update, and
//! remove.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crowbar_ipc::root_helper::RootAct;

use crate::error::ActionError;
use crate::root_helper;
use crate::vendor_apps::checksum::Algorithm;
use crate::vendor_apps::format::appimage::{self, AppImage};
use crate::vendor_apps::journal::Journal;
use crate::vendor_apps::origin::{self, Release};
use crate::vendor_apps::recipe::{Format, Found, Places, RootCommand, with_version};
use crate::vendor_apps::store::{AppImageRecord, Home, Lock, Record, STAGED};
use crate::vendor_apps::{
    CheckedRelease, VendorAppDetails, VendorAppInstallResult, VendorAppList, VendorAppRemoveResult, VendorAppSaveArgs,
    VendorAppSaveResult, VendorAppSummary, VendorAppUpdateItem, VendorAppUpdateResult, checksum, desktop_entry,
    emit_err_line, emit_out_line, fetch, format, is_systems_root, launcher, machine, step, version, void,
};

pub struct Context {
    pub home: Home,
    pub places: Places,
    pub arch: &'static str,
    /// Whether the system's libc is musl's.
    pub musl: bool,
}

impl Context {
    pub fn from_env() -> Result<Context, String> {
        let home = Home::from_env()?;
        let places = Places::new(home.recipes());
        Ok(Context {
            home,
            places,
            arch: std::env::consts::ARCH,
            musl: machine::is_musl(),
        })
    }

    /// The recipe of this name, saying where it came from, or why there is
    /// none, with whether Void carries the name.
    fn recipe(&self, name: &str) -> Result<Found, ActionError> {
        if let Some(found) = self.places.find(name).map_err(ActionError::invalid_input)? {
            emit_out_line(&found.describe());
            return Ok(found);
        }
        Err(missing_recipe_error(self, name))
    }
}

fn missing_recipe_error(cx: &Context, name: &str) -> ActionError {
    let void = match void::carries(name) {
        void::Carried::Yes => {
            format!(
                "Void's repositories carry {name}: install it with `sudo xbps-install {name}`. Or run `crowbar software install {name}`."
            )
        }
        void::Carried::No => {
            format!("Void's repositories do not carry {name} either. Create a recipe with `crowbar vendor-apps save`.")
        }
        void::Carried::Unknown(why) => format!("Whether Void's repositories carry {name} is not known: {why}."),
    };
    ActionError::invalid_input(format!(
        "there is no recipe for {name} in {} or {}.\n{void}",
        cx.home.show(&cx.places.person),
        cx.places.shipped.display()
    ))
}

fn refuse_systems_root() -> Result<(), ActionError> {
    if is_systems_root() {
        return Err(ActionError::permission_denied(
            "crowbar-install runs as the person, never as root: nothing a vendor ships is installed as root",
        ));
    }
    Ok(())
}

fn record_version(cx: &Context, name: &str, record: Option<&Record>) -> (Option<String>, Option<String>) {
    match record {
        Some(rec) => match reported_version(cx, name, rec) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        },
        None => (None, None),
    }
}

/// Lists every known vendor-app recipe (shipped and person's own, plus any
/// installed app whose recipe is missing) with installed status and version.
pub fn list_apps(cx: &Context) -> Result<VendorAppList, ActionError> {
    refuse_systems_root()?;
    let _lock = cx.home.lock().map_err(ActionError::io)?;
    let installed = cx.home.installed().map_err(ActionError::io)?;
    let (found_list, warnings) = cx.places.list_all();
    let by_name: BTreeMap<String, Found> = found_list.into_iter().map(|f| (f.name.clone(), f)).collect();
    let all_names: BTreeSet<String> = by_name.keys().chain(installed.keys()).cloned().collect();

    let mut apps = Vec::with_capacity(all_names.len());
    for name in all_names {
        let found = by_name.get(&name);
        let record = installed.get(&name);
        let (version, version_error) = record_version(cx, &name, record);
        let summary = match found {
            Some(f) => VendorAppSummary {
                name: name.clone(),
                description: f.recipe.description.clone(),
                format: Some(f.recipe.format.as_str().to_string()),
                updates_itself: Some(f.recipe.updates_itself),
                needs_root: f.recipe.needs_root() || record.is_some_and(|r| !r.root_remove.is_empty()),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                origin: Some(f.recipe.origin_summary()),
                installed: record.is_some(),
                version,
                version_error,
            },
            None => {
                let rec = record.expect("name came from installed");
                VendorAppSummary {
                    name: name.clone(),
                    description: String::new(),
                    format: None,
                    updates_itself: None,
                    needs_root: !rec.root_remove.is_empty(),
                    source: "missing".to_string(),
                    replaces_shipped: false,
                    recipe_path: None,
                    origin: Some(rec.origin.clone()),
                    installed: true,
                    version,
                    version_error,
                }
            }
        };
        apps.push(summary);
    }

    Ok(VendorAppList { apps, warnings })
}

/// Shows one vendor app's recipe, installed status, version, and root acts.
pub fn show_app(cx: &Context, name: &str) -> Result<VendorAppDetails, ActionError> {
    refuse_systems_root()?;
    crate::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
    let _lock = cx.home.lock().map_err(ActionError::io)?;
    let found = cx.places.find(name).map_err(ActionError::invalid_input)?;
    let record = cx.home.record(name).map_err(ActionError::io)?;
    if found.is_none() && record.is_none() {
        return Err(missing_recipe_error(cx, name));
    }
    let (version, version_error) = record_version(cx, name, record.as_ref());
    let installed_path = record.as_ref().map(|_| cx.home.app(name).display().to_string());
    match found {
        Some(f) => {
            let toml_text = std::fs::read_to_string(&f.path).ok();
            let (root_packages, root_install, root_remove) = match &f.recipe.root {
                Some(r) => (r.packages.clone(), r.install.clone(), r.remove.clone()),
                None => (
                    Vec::new(),
                    Vec::new(),
                    record.as_ref().map(|r| r.root_remove.clone()).unwrap_or_default(),
                ),
            };
            let links = f.recipe.links_for(cx.arch);
            let creates = f.recipe.install.as_ref().map(|s| s.creates.clone()).unwrap_or_default();
            Ok(VendorAppDetails {
                name: name.to_string(),
                description: f.recipe.description.clone(),
                format: Some(f.recipe.format.as_str().to_string()),
                updates_itself: Some(f.recipe.updates_itself),
                needs_root: f.recipe.needs_root() || !root_remove.is_empty(),
                source: if f.mine { "person" } else { "shipped" }.to_string(),
                replaces_shipped: f.replaces.is_some(),
                recipe_path: Some(f.path.display().to_string()),
                toml: toml_text,
                origin: Some(f.recipe.origin_summary()),
                installed: record.is_some(),
                version,
                version_error,
                installed_path,
                links,
                creates,
                root_packages,
                root_install,
                root_remove,
            })
        }
        None => {
            let rec = record.expect("checked above");
            Ok(VendorAppDetails {
                name: name.to_string(),
                description: String::new(),
                format: None,
                updates_itself: None,
                needs_root: !rec.root_remove.is_empty(),
                source: "missing".to_string(),
                replaces_shipped: false,
                recipe_path: None,
                toml: None,
                origin: Some(rec.origin.clone()),
                installed: true,
                version,
                version_error,
                installed_path,
                links: rec.links,
                creates: rec.creates,
                root_packages: Vec::new(),
                root_install: Vec::new(),
                root_remove: rec.root_remove,
            })
        }
    }
}

/// Validates and saves a person's recipe to `~/.config/crowbaros/recipes/<name>.toml`.
pub fn save_recipe(cx: &Context, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError> {
    refuse_systems_root()?;
    crate::vendor_apps::recipe::check_name(&args.name).map_err(ActionError::invalid_input)?;
    let (recipe, rendered_toml) = match (&args.recipe, &args.toml) {
        (Some(recipe), None) => {
            recipe.validate().map_err(ActionError::invalid_input)?;
            let toml = recipe.to_toml();
            // Confirm canonical TOML round-trips cleanly.
            let reparsed = crate::vendor_apps::recipe::parse(&toml).map_err(ActionError::internal)?;
            reparsed.check_supported().map_err(ActionError::internal)?;
            (reparsed, toml)
        }
        (None, Some(raw)) => {
            let parsed = crate::vendor_apps::recipe::parse(raw).map_err(ActionError::invalid_input)?;
            parsed.check_supported().map_err(ActionError::invalid_input)?;
            let normalized = if raw.ends_with('\n') {
                raw.clone()
            } else {
                format!("{raw}\n")
            };
            (parsed, normalized)
        }
        (Some(_), Some(_)) => {
            return Err(ActionError::invalid_input(
                "Pass either 'recipe' (structured object) or 'toml' (raw TOML string), not both.",
            ));
        }
        (None, None) => {
            return Err(ActionError::invalid_input(
                "Missing recipe definition: pass either 'recipe' or 'toml'.",
            ));
        }
    };

    let tmp_found = Found {
        name: args.name.clone(),
        path: cx.places.person.join(format!("{}.toml", args.name)),
        recipe: recipe.clone(),
        mine: true,
        replaces: None,
    };
    check_home(cx, &tmp_found).map_err(ActionError::invalid_input)?;

    let checked_release = if args.check_release.unwrap_or(false) {
        let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
        let release = origin::release(&recipe, &machine).map_err(ActionError::unavailable)?;
        let asset_name = recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
        let matched_asset = asset.name.clone();
        Some(CheckedRelease {
            origin: release.origin,
            release: release.tag,
            asset: matched_asset,
            sha256: (expected.algorithm == Algorithm::Sha256).then(|| expected.hex.clone()),
            sha512: (expected.algorithm == Algorithm::Sha512).then_some(expected.hex),
            checksum_source: expected.source,
        })
    } else {
        None
    };

    let replaces_shipped = cx.places.shipped.join(format!("{}.toml", args.name)).is_file();
    let path = cx
        .home
        .write_recipe(&args.name, &rendered_toml)
        .map_err(ActionError::io)?;

    Ok(VendorAppSaveResult {
        name: args.name.clone(),
        path: path.display().to_string(),
        replaces_shipped,
        needs_root: recipe.needs_root(),
        toml: rendered_toml,
        checked_release,
    })
}

/// Runs `crowbar-install <name>` (legacy CLI entrypoint, printing directly to
/// stdout/stderr and using the default root helper socket).
pub fn install(cx: &Context, name: &str) -> Result<(), String> {
    install_app(cx, &root_helper::default_socket_path(), name)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Typed `vendor-apps install`: carries out the recipe, running any `[root]`
/// acts through Base's root helper behind one Fulcrum ask before touching
/// anything in home. Pre-install checks (asset, checksum, lock recovery,
/// `link_is_free`, `step::check_free`) run first so a recipe that cannot
/// install never raises a root ask. On a `no`, nothing runs and nothing changes.
pub fn install_app(cx: &Context, root_helper_socket: &Path, name: &str) -> Result<VendorAppInstallResult, ActionError> {
    refuse_systems_root()?;
    let found = cx.recipe(name)?;
    found.recipe.check_supported().map_err(ActionError::invalid_input)?;
    check_home(cx, &found).map_err(ActionError::invalid_input)?;
    let machine = found
        .recipe
        .machine(cx.arch, cx.musl)
        .map_err(ActionError::invalid_input)?;
    let release = origin::release(&found.recipe, &machine).map_err(ActionError::unavailable)?;
    let root_acts = found
        .recipe
        .install_root_acts(&release.tag)
        .map_err(ActionError::invalid_input)?;
    let _ = found
        .recipe
        .remove_root_commands(&release.tag)
        .map_err(ActionError::invalid_input)?;
    let (preflighted, root_acts_ran) = if root_acts.is_empty() {
        (None, 0)
    } else {
        let Preflight::Proceed(expected) = preflight_install(cx, &found, &release, &machine, None)? else {
            unreachable!("install preflight has no expected record to skip on");
        };
        let ran = run_root_acts(root_helper_socket, "root", &root_acts)?;
        (Some(expected), ran)
    };
    let lock = cx.home.lock().map_err(ActionError::io)?;
    put_in_place(cx, &found, &release, &lock, root_acts_ran, preflighted).map_err(classify_install_error)
}

enum Preflight {
    Proceed(checksum::Expected),
    Skipped(String),
}

/// Validates release asset, checksum metadata, kept journals, link freedom,
/// install-step path freedom, and (for updates) that the installed record has
/// not changed, before raising any Fulcrum root ask.
fn preflight_install(
    cx: &Context,
    found: &Found,
    release: &Release,
    machine: &str,
    expected_record: Option<&Record>,
) -> Result<Preflight, ActionError> {
    let recipe = &found.recipe;
    let name = &found.name;
    let asset_name = recipe
        .asset_of(machine, &release.tag)
        .map_err(ActionError::invalid_input)?;
    let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
    let expected = checksum::expected(&recipe.checksum, release, asset, machine).map_err(ActionError::unavailable)?;
    let _lock = cx.home.lock().map_err(ActionError::io)?;
    crate::vendor_apps::journal::refuse_while_kept(&cx.home, name, "installed").map_err(ActionError::conflict)?;
    let replacing = cx.home.record(name).map_err(ActionError::io)?;
    if let Some(expected) = expected_record {
        match replacing.as_ref() {
            Some(now) if now == expected => {}
            None => {
                return Ok(Preflight::Skipped(format!(
                    "{name} was removed while its update was looked up, so it is not installed again."
                )));
            }
            Some(_) => {
                return Ok(Preflight::Skipped(format!(
                    "{name} was installed again while its update was looked up, so it is left as it now is."
                )));
            }
        }
    }
    if let Some(step) = &recipe.install {
        let made_before = replacing.as_ref().map(|old| old.creates.as_slice()).unwrap_or_default();
        step::check_free(&cx.home, name, step, made_before).map_err(classify_install_error)?;
    }
    for link in recipe.links_for(cx.arch).keys() {
        cx.home.link_is_free(link, name).map_err(classify_install_error)?;
    }
    Ok(Preflight::Proceed(expected))
}

fn run_root_acts(root_helper_socket: &Path, label: &str, acts: &[RootAct]) -> Result<usize, ActionError> {
    if acts.is_empty() {
        return Ok(0);
    }
    emit_out_line(&format!(
        "Running {} {label} {} behind one Fulcrum ask...",
        acts.len(),
        if acts.len() == 1 { "act" } else { "acts" }
    ));
    root_helper::run_acts_streaming(root_helper_socket, acts, |stream, text| {
        crate::vendor_apps::emit_chunk(stream, text);
    })?;
    Ok(acts.len())
}

fn classify_install_error(msg: String) -> ActionError {
    if msg.contains("is not an app's name") || msg.contains("is not supported yet") || msg.contains("is refused") {
        ActionError::invalid_input(msg)
    } else if msg.contains("is not ") && msg.contains("link") {
        ActionError::conflict(msg)
    } else {
        ActionError::io(msg)
    }
}

/// Refuses, before anything is written, a home whose path the app's
/// launcher entry could not hold safely: its `Exec` line names the AppImage,
/// or the program a package's entry starts, by its full path.
fn check_home(cx: &Context, found: &Found) -> Result<(), String> {
    if found.recipe.format == Format::Appimage {
        desktop_entry::exec_argument(&kept_appimage(cx, &found.name))?;
    }
    if found.recipe.format == Format::Deb && found.recipe.desktop.is_some() {
        desktop_entry::exec_argument(&kept_program(cx, found)?)?;
    }
    Ok(())
}

/// The program a package's launcher entry starts, where the app keeps it:
/// the one the recipe's `version` names, which it links.
fn kept_program(cx: &Context, found: &Found) -> Result<std::path::PathBuf, String> {
    let program = &found.recipe.version[0];
    let links = found.recipe.links_for(cx.arch);
    let target = links
        .get(program)
        .ok_or_else(|| format!("`version` starts with `{program}`, which is not one of the programs in `links`"))?;
    Ok(cx.home.app(&found.name).join(target))
}

/// The launcher entry and icons of a package unpacked in `staged`, its
/// entry made to start the program the app keeps.
fn stage_deb_launcher(cx: &Context, found: &Found, staged: &Path) -> Result<launcher::Files, String> {
    let Some(desktop) = &found.recipe.desktop else {
        return Ok(Vec::new());
    };
    let name = &found.name;
    let (entry, text) = format::deb::entry(staged, desktop.entry.as_deref())?;
    let icons = format::deb::icons(staged, desktop_entry::value(&text, "Icon"), desktop.icons.as_deref());
    let icon = (!icons.is_empty()).then_some(name.as_str());
    let rewritten = desktop_entry::rewrite(&text, &kept_program(cx, found)?, icon)
        .map_err(|e| format!("the package's launcher entry {entry} is refused: {e}"))?;
    Ok(launcher::files(&cx.home, name, rewritten, icons))
}

/// Where an app's AppImage is kept, under its fixed name.
fn kept_appimage(cx: &Context, name: &str) -> std::path::PathBuf {
    cx.home.app(name).join(appimage::file_name(name))
}

/// An AppImage made ready in the staging folder: the file in the app's
/// folder, the entry it was read from, and the launcher's files.
struct StagedAppImage {
    record: AppImageRecord,
    files: launcher::Files,
}

/// Moves the checked AppImage into the staged app folder under its fixed
/// name, runnable, and reads its launcher entry and icons out of it. The
/// entry is made to start the AppImage where it will be kept.
fn stage_appimage(cx: &Context, found: &Found, download: &Path, staged: &Path) -> Result<StagedAppImage, String> {
    use std::os::unix::fs::PermissionsExt;
    let name = &found.name;
    let file = appimage::file_name(name);
    std::fs::create_dir_all(staged).map_err(|e| format!("cannot make {}: {e}", staged.display()))?;
    let path = staged.join(&file);
    std::fs::rename(download, &path).map_err(|e| format!("cannot move the download into place: {e}"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot make the AppImage runnable: {e}"))?;
    let image = AppImage::open(&path)?;
    let named = found.recipe.desktop.as_ref().and_then(|d| d.entry.as_deref());
    let (entry, text) = image.entry(named)?;
    let icons = desktop_entry::value(&text, "Icon").map_or_else(Vec::new, |icon| image.icons(icon));
    let icon = (!icons.is_empty()).then_some(name.as_str());
    let rewritten = desktop_entry::rewrite(&text, &kept_appimage(cx, name), icon)
        .map_err(|e| format!("the AppImage's launcher entry {entry} is refused: {e}"))?;
    Ok(StagedAppImage {
        record: AppImageRecord { file, entry },
        files: launcher::files(&cx.home, name, rewritten, icons),
    })
}

/// Downloads the recipe's file from this release, checks it, and puts the
/// app in place. Nothing of a file that does not match is kept.
fn put_in_place(
    cx: &Context,
    found: &Found,
    release: &Release,
    lock: &Lock,
    root_acts_ran: usize,
    preflighted: Option<checksum::Expected>,
) -> Result<VendorAppInstallResult, String> {
    let recipe = &found.recipe;
    let name = &found.name;
    let machine = recipe.machine(cx.arch, cx.musl)?;
    let asset = release.asset(&recipe.asset_of(&machine, &release.tag)?)?;
    let expected = match preflighted {
        Some(expected) => expected,
        None => checksum::expected(&recipe.checksum, release, asset, &machine)?,
    };
    let replacing = cx.home.record(name)?;
    emit_out_line(&recipe.description);
    emit_out_line(&format!("  Origin:  {}, release {}", release.origin, release.tag));
    emit_out_line(&format!("  File:    {}", asset.name));
    emit_out_line(&format!(
        "  {}: {} ({})",
        expected.algorithm.name(),
        expected.hex,
        expected.source
    ));
    if let Some(step) = &recipe.install {
        let run: Vec<String> = step.run.iter().map(|arg| with_version(arg, &release.tag)).collect();
        let creates: Vec<String> = step.creates.iter().map(|path| format!("~/{path}")).collect();
        emit_out_line(&format!(
            "  Then:    {}, the vendor's own install step, which makes {}",
            run.join(" "),
            creates.join(", ")
        ));
        let made_before = replacing.as_ref().map(|old| old.creates.as_slice()).unwrap_or_default();
        step::check_free(&cx.home, name, step, made_before)?;
    }
    if replacing.is_some() {
        emit_out_line(&format!("{name} is installed already: this release takes its place."));
    }

    // Written before anything outside the apps' folder changes, so a
    // failure, or a stop, puts back all that this install changes.
    let mut journal = Journal::begin(&cx.home, name, lock)?;
    let staging = cx.home.staging(name, lock)?;
    let download = staging.path.join("download");
    emit_out_line(&format!("Downloading {}", asset.url));
    let got = fetch::download(&asset.url, &download)?;
    let kind = expected.algorithm.name();
    if !expected.matches(&got) {
        return Err(format!(
            "the download does not match its {kind}, so it is refused and deleted.\n  Expected: {}\n  Got:      {}",
            expected.hex,
            got.of(expected.algorithm)
        ));
    }
    emit_out_line(&format!("The download matches its {kind}."));
    if recipe.signature.is_some() {
        emit_out_line("No signature was checked: the recipe names one, and crowbar-install checks none yet.");
    } else {
        emit_out_line("No signature was checked: crowbar-install checks none yet.");
    }

    let staged = staging.path.join(STAGED);
    let (appimage, desktop) = if recipe.format == Format::Appimage {
        let staged = stage_appimage(cx, found, &download, &staged)?;
        (Some(staged.record), staged.files)
    } else {
        format::unpack(recipe.format, &download, &asset.name, &staged)?;
        match std::fs::remove_file(&download) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot remove the download: {e}"));
            }
            _ => {}
        }
        match recipe.format {
            Format::Deb => (None, stage_deb_launcher(cx, found, &staged)?),
            _ => (None, Vec::new()),
        }
    };
    let ours = replacing.as_ref().map_or(&[][..], |old| &old.desktop[..]);
    launcher::check_free(&cx.home, &desktop, ours)?;
    let desktop_paths: Vec<_> = desktop.iter().map(|(path, _)| path.clone()).collect();
    let links = recipe.links_for(cx.arch);
    for (link, target) in &links {
        check_program(&staged, target).map_err(|e| format!("cannot link {link}: {e}"))?;
        cx.home.link_is_free(link, name)?;
    }
    if let Some(step) = &recipe.install {
        let program = &step.run[0];
        check_program(&staged, program).map_err(|e| format!("cannot run the install step: {e}"))?;
        // Each path the step makes is in the journal, and what is there is
        // set aside, before it runs: a step that fails, or a stop, puts back
        // what an install before had there, even what the step overwrote.
        for path in &step.creates {
            journal.take_for_step(path)?;
        }
        let id = journal.id().to_string();
        step::run(name, step, &staged, &staging.path, &release.tag, &id, &mut |group| {
            journal.step_started(group)
        })?;
        let version = &recipe.version[0];
        if !links.contains_key(version) && !cx.home.exists(&format!(".local/bin/{version}"))? {
            return Err(format!(
                "{name}'s install step did not make ~/.local/bin/{version}, so {name} is not installed"
            ));
        }
        // A step can end well and install nothing, as one with updates
        // turned off does, leaving the program an earlier install placed.
        // The program must report the release just checked.
        if let Some(wanted) = version::number(&release.tag) {
            let program = match links.get(version) {
                Some(target) => staged.join(target),
                None => cx.home.bin().join(version),
            };
            let reported = version::reported(&program, &recipe.version[1..])
                .map_err(|e| format!("{name}'s install step ran, but {e}, so {name} is not installed"))?;
            if version::number(&reported) != Some(wanted) {
                return Err(format!(
                    "{name}'s install step ended, but {version} reports {reported}, not the release {} just \
                     checked, so this release of {name} is not installed",
                    release.tag
                ));
            }
        }
        // A bare program its step has placed is not kept twice, as the
        // vendor's own installer deletes its download.
        if recipe.format == Format::Binary && links.is_empty() {
            let _ = std::fs::remove_file(staged.join(program));
        }
    }
    let mut record = Record {
        recipe: found.path.clone(),
        origin: release.origin.clone(),
        asset: asset.name.clone(),
        sha256: got.sha256.clone(),
        sha512: Some(got.sha512.clone()),
        links: links.clone(),
        version: recipe.version.clone(),
        creates: recipe
            .install
            .as_ref()
            .map(|step| step.creates.clone())
            .unwrap_or_default(),
        appimage,
        desktop: desktop_paths.clone(),
        deb_version: (recipe.format == Format::Deb).then(|| release.tag.clone()),
        root_remove: recipe.remove_root_commands(&release.tag)?,
        install_id: String::new(),
    };

    // The new folder takes the old one's place, the links are made, and old
    // links the release no longer has are set aside; the record is written
    // last. Each path is in the journal before it changes.
    journal.swap(&staged)?;
    let mut linked = Vec::new();
    for (link, target) in &links {
        journal.take(&format!(".local/bin/{link}"))?;
        linked.push(cx.home.link(link, name, target)?);
    }
    // The launcher's files too: each is in the journal, and what is there
    // set aside, before it is written.
    for path in &desktop_paths {
        journal.take(&path.to_string_lossy())?;
    }
    launcher::write(&cx.home, &desktop)?;
    if let Some(old) = &replacing {
        for link in old.links.keys().filter(|link| !links.contains_key(*link)) {
            // Only a link still the app's goes; a person's own command put
            // at that path since stays, as `--remove` leaves it.
            if cx.home.owns_link(link, name)? {
                journal.take(&format!(".local/bin/{link}"))?;
            }
        }
        // What the step of the install before made, and this recipe no
        // longer lists, is set aside, and goes with the commit.
        for path in old.creates.iter().filter(|path| !record.creates.contains(path)) {
            journal.take_for_step(path)?;
        }
        for path in old.desktop.iter().filter(|p| !desktop_paths.contains(p)) {
            journal.take(&path.to_string_lossy())?;
        }
    }
    journal.commit(&mut record)?;
    let installed_folder = cx.home.app(name);
    emit_out_line(&format!("Installed {name} in {}.", cx.home.show(&installed_folder)));
    for path in &linked {
        emit_out_line(&format!("Linked {}.", cx.home.show(path)));
    }
    if !desktop.is_empty() {
        let icons = desktop_paths.iter().filter(|p| launcher::is_icon(&cx.home, p)).count();
        let entry = launcher::shown_entry(&cx.home, &desktop_paths).unwrap_or_default();
        match icons {
            0 => emit_out_line(&format!(
                "Wrote its launcher entry {entry}. The release holds no icon for it."
            )),
            n => emit_out_line(&format!(
                "Wrote its launcher entry {entry}, and {n} icons in {}.",
                cx.home.show(&cx.home.icons())
            )),
        }
    }
    if let Some(old) = &replacing {
        for path in old.creates.iter().filter(|path| !record.creates.contains(path)) {
            emit_out_line(&format!(
                "Removed ~/{path}, which {name}'s install step made before and no longer does."
            ));
        }
    }
    let program_on_path = !links.is_empty()
        || recipe
            .install
            .as_ref()
            .is_some_and(|step| step.makes_program(&recipe.version[0]));
    if program_on_path && !on_path(&cx.home.bin()) {
        emit_out_line(&format!(
            "{} is not on this shell's PATH, though it is on the desktop's.",
            cx.home.show(&cx.home.bin())
        ));
    }
    let reported = reported_version(cx, name, &record).ok();
    let desktop_entries = desktop_paths
        .iter()
        .filter(|p| !launcher::is_icon(&cx.home, p))
        .map(|p| cx.home.join(p).display().to_string())
        .collect();
    Ok(VendorAppInstallResult {
        name: name.to_string(),
        origin: release.origin.clone(),
        release: release.tag.clone(),
        asset: asset.name.clone(),
        sha256: got.sha256,
        sha512: got.sha512,
        installed_path: installed_folder.display().to_string(),
        version: reported,
        links: linked.iter().map(|p| p.display().to_string()).collect(),
        desktop_entries,
        root_acts_ran,
    })
}

/// A file the recipe links must be in the app's folder and runnable.
fn check_program(folder: &Path, target: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let not_there = || format!("the release has no program {target}");
    let path = folder.join(target).canonicalize().map_err(|_| not_there())?;
    let folder = folder.canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(&folder) {
        return Err(format!("{target} points outside the app's folder"));
    }
    let metadata = std::fs::metadata(&path).map_err(|_| not_there())?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(format!("{target} in the release is not a program"));
    }
    Ok(())
}

fn on_path(bin: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|p| p == bin))
}

/// What the app says its version is. An AppImage's is the one its launcher
/// entry gives, read from the AppImage as it is now.
fn reported_version(cx: &Context, name: &str, record: &Record) -> Result<String, String> {
    if let Some(image) = &record.appimage {
        return appimage::version(&cx.home.app(name).join(&image.file), &image.entry);
    }
    let (program, args) = record
        .version
        .split_first()
        .ok_or("its record names no version command")?;
    let path = match record.links.get(program) {
        Some(target) => cx.home.app(name).join(target),
        None if crate::vendor_apps::recipe::makes_program(&record.creates, program) => cx.home.bin().join(program),
        None => return Err(format!("its version command names {program}, which it does not link")),
    };
    version::reported(&path, args)
}

/// `crowbar-install --list` (legacy CLI output: installed apps only).
pub fn list(cx: &Context) -> Result<(), String> {
    // The lock puts right an install that was stopped partway.
    let _lock = cx.home.lock()?;
    let installed = cx.home.installed()?;
    if installed.is_empty() {
        emit_out_line("No vendor apps are installed.");
    }
    let width = installed.keys().map(String::len).max().unwrap_or(0);
    for (name, record) in &installed {
        let version = reported_version(cx, name, record).unwrap_or_else(|e| format!("(no version: {e})"));
        emit_out_line(&format!("{name:width$}  {version}"));
    }
    Ok(())
}

/// `crowbar-install --update [name ...]`.
pub fn update(cx: &Context, names: &[String]) -> Result<(), String> {
    update_apps(cx, &root_helper::default_socket_path(), names)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Typed `vendor-apps update`.
pub fn update_apps(
    cx: &Context,
    root_helper_socket: &Path,
    names: &[String],
) -> Result<VendorAppUpdateResult, ActionError> {
    refuse_systems_root()?;
    // The lock puts right an install that was stopped partway. Each app's
    // update takes it again.
    drop(cx.home.lock().map_err(ActionError::io)?);
    let mut installed = cx.home.installed().map_err(ActionError::io)?;
    if !names.is_empty() {
        let mut chosen = BTreeMap::new();
        for name in names {
            crate::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
            let record = installed
                .remove(name)
                .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
            chosen.insert(name.clone(), record);
        }
        installed = chosen;
    }
    if installed.is_empty() {
        emit_out_line("No vendor apps are installed.");
    }
    let mut failed = Vec::new();
    let mut first_error: Option<ActionError> = None;
    let mut results = Vec::new();
    for (name, record) in &installed {
        match update_one(cx, root_helper_socket, name, record) {
            Ok(item) => results.push(item),
            Err(err) => {
                emit_err_line(&format!("crowbar-install: {name}: {}", err.message));
                results.push(VendorAppUpdateItem {
                    name: name.clone(),
                    status: "failed".to_string(),
                    release: None,
                    version: None,
                    message: Some(err.message.clone()),
                    root_acts_ran: 0,
                });
                if first_error.is_none() {
                    first_error = Some(err);
                }
                failed.push(name.as_str());
            }
        }
    }
    if failed.is_empty() {
        Ok(VendorAppUpdateResult { results })
    } else if failed.len() == 1
        && let Some(err) = first_error
    {
        Err(err)
    } else {
        let (kind, detail) = match first_error {
            Some(err) => (
                err.kind,
                format!("not updated: {} ({})", failed.join(", "), err.message),
            ),
            None => (
                crate::error::ErrorKind::IoError,
                format!("not updated: {}", failed.join(", ")),
            ),
        };
        Err(ActionError::new(kind, detail))
    }
}

fn update_one(
    cx: &Context,
    root_helper_socket: &Path,
    name: &str,
    record: &Record,
) -> Result<VendorAppUpdateItem, ActionError> {
    let Some(found) = cx.places.find(name).map_err(ActionError::invalid_input)? else {
        return Err(ActionError::invalid_input(
            "its recipe is gone, so it cannot be updated",
        ));
    };
    if found.recipe.updates_itself {
        emit_out_line(&format!("{name} updates itself, so it is left to."));
        return Ok(VendorAppUpdateItem {
            name: name.to_string(),
            status: "updates_itself".to_string(),
            release: None,
            version: reported_version(cx, name, record).ok(),
            message: Some(format!("{name} updates itself, so it is left to.")),
            root_acts_ran: 0,
        });
    }
    found.recipe.check_supported().map_err(ActionError::invalid_input)?;
    check_home(cx, &found).map_err(ActionError::invalid_input)?;
    let machine = found
        .recipe
        .machine(cx.arch, cx.musl)
        .map_err(ActionError::invalid_input)?;
    let release = origin::release(&found.recipe, &machine).map_err(ActionError::unavailable)?;
    let reported = reported_version(cx, name, record);
    if found.recipe.format == Format::Deb {
        let asset_name = found
            .recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&found.recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
        if record.is_file(&asset.name, &expected) {
            let msg = match &reported {
                Ok(line) => format!("{name} is up to date: {line}"),
                Err(_) => format!(
                    "{name} is up to date: the release {} is the one installed.",
                    release.tag
                ),
            };
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release.tag),
                version: reported.ok(),
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
        if let Some(installed) = &record.deb_version
            && crate::vendor_apps::origin::apt::compare(&release.tag, installed) == std::cmp::Ordering::Less
        {
            let msg = format!(
                "{name} has {installed} installed, which is newer than the repository's {}; leaving it.",
                release.tag
            );
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release.tag),
                version: reported.ok(),
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
    } else {
        let latest = version::number(&release.tag);
        if let Ok(line) = &reported
            && latest.is_some()
            && version::number(line) == latest
        {
            let msg = format!("{name} is up to date: {line}");
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release.tag),
                version: Some(line.clone()),
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
        // A tag with no version number, or one the app writes another way, is
        // not installed again when its file is the one installed.
        let asset_name = found
            .recipe
            .asset_of(&machine, &release.tag)
            .map_err(ActionError::invalid_input)?;
        let asset = release.asset(&asset_name).map_err(ActionError::unavailable)?;
        let expected =
            checksum::expected(&found.recipe.checksum, &release, asset, &machine).map_err(ActionError::unavailable)?;
        if record.is_file(&asset.name, &expected) {
            let msg = format!(
                "{name} is up to date: the release {} is the one installed.",
                release.tag
            );
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "up_to_date".to_string(),
                release: Some(release.tag),
                version: reported.ok(),
                message: Some(msg),
                root_acts_ran: 0,
            });
        }
    }
    match reported {
        Ok(line) => emit_out_line(&format!(
            "{name} reports {line}; the latest release is {}.",
            release.tag
        )),
        Err(e) => emit_out_line(&format!(
            "{name} gives no version ({e}); the latest release is {}.",
            release.tag
        )),
    }
    emit_out_line(&found.describe());
    let root_acts = found
        .recipe
        .install_root_acts(&release.tag)
        .map_err(ActionError::invalid_input)?;
    let _ = found
        .recipe
        .remove_root_commands(&release.tag)
        .map_err(ActionError::invalid_input)?;
    let (preflighted, root_acts_ran) = if root_acts.is_empty() {
        (None, 0)
    } else {
        match preflight_install(cx, &found, &release, &machine, Some(record))? {
            Preflight::Skipped(msg) => {
                emit_out_line(&msg);
                return Ok(VendorAppUpdateItem {
                    name: name.to_string(),
                    status: "skipped".to_string(),
                    release: Some(release.tag),
                    version: None,
                    message: Some(msg),
                    root_acts_ran: 0,
                });
            }
            Preflight::Proceed(expected) => {
                let ran = run_root_acts(root_helper_socket, "root", &root_acts)?;
                (Some(expected), ran)
            }
        }
    };
    let lock = cx.home.lock().map_err(ActionError::io)?;
    // The release was looked up with no lock held; another run may have
    // removed or installed the app meanwhile.
    let root_note = if root_acts_ran > 0 {
        " Note: the recipe's root acts already ran."
    } else {
        ""
    };
    match cx.home.record(name).map_err(ActionError::io)? {
        Some(now) if now == *record => {}
        None => {
            let msg =
                format!("{name} was removed while its update was looked up, so it is not installed again.{root_note}");
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "skipped".to_string(),
                release: Some(release.tag),
                version: None,
                message: Some(msg),
                root_acts_ran,
            });
        }
        Some(_) => {
            let msg = format!(
                "{name} was installed again while its update was looked up, so it is left as it now is.{root_note}"
            );
            emit_out_line(&msg);
            return Ok(VendorAppUpdateItem {
                name: name.to_string(),
                status: "skipped".to_string(),
                release: Some(release.tag),
                version: None,
                message: Some(msg),
                root_acts_ran,
            });
        }
    }
    let res = put_in_place(cx, &found, &release, &lock, root_acts_ran, preflighted).map_err(classify_install_error)?;
    Ok(VendorAppUpdateItem {
        name: res.name,
        status: "updated".to_string(),
        release: Some(res.release),
        version: res.version,
        message: None,
        root_acts_ran: res.root_acts_ran,
    })
}

/// `crowbar-install --remove <name>`.
pub fn remove(cx: &Context, name: &str) -> Result<(), String> {
    remove_app(cx, &root_helper::default_socket_path(), name)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Typed `vendor-apps remove`: runs any recorded `root_remove` commands behind
/// one Fulcrum ask before removing files in home (on a `no`, nothing is
/// removed), then deletes the app's folder, links, `creates`, and launcher
/// files while keeping the app's own settings and data.
pub fn remove_app(cx: &Context, root_helper_socket: &Path, name: &str) -> Result<VendorAppRemoveResult, ActionError> {
    refuse_systems_root()?;
    crate::vendor_apps::recipe::check_name(name).map_err(ActionError::invalid_input)?;
    let (expected_install_id, root_remove): (String, Vec<RootCommand>) = {
        let _lock = cx.home.lock().map_err(ActionError::io)?;
        crate::vendor_apps::journal::refuse_while_kept(&cx.home, name, "removed").map_err(ActionError::conflict)?;
        let record = cx
            .home
            .record(name)
            .map_err(ActionError::io)?
            .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
        (record.install_id, record.root_remove)
    };

    let mut root_acts_ran = 0usize;
    if !root_remove.is_empty() {
        let mut acts = Vec::with_capacity(root_remove.len());
        for cmd in &root_remove {
            acts.push(cmd.to_root_act(None).map_err(ActionError::corrupt_state)?);
        }
        root_acts_ran = run_root_acts(root_helper_socket, "root removal", &acts)?;
    }

    let _lock = cx.home.lock().map_err(ActionError::io)?;
    crate::vendor_apps::journal::refuse_while_kept(&cx.home, name, "removed").map_err(ActionError::conflict)?;
    let record = cx
        .home
        .record(name)
        .map_err(ActionError::io)?
        .ok_or_else(|| ActionError::invalid_input(format!("{name} is not installed")))?;
    if !expected_install_id.is_empty() && record.install_id != expected_install_id {
        return Err(ActionError::conflict(format!(
            "{name} was reinstalled while waiting to remove it, so the newer install is left in place"
        )));
    }
    let mut removed_links = Vec::new();
    for link in record.links.keys() {
        if cx.home.unlink(link, name).map_err(ActionError::io)? {
            let link_path = cx.home.bin().join(link);
            emit_out_line(&format!("Removed the link {}.", cx.home.show(&link_path)));
            removed_links.push(link_path.display().to_string());
        }
    }
    let mut removed_creates = Vec::new();
    for path in &record.creates {
        // A record that names more than a step may make is not followed.
        if let Err(e) = crate::vendor_apps::recipe::check_creates(path) {
            emit_err_line(&format!(
                "crowbar-install: {name}'s record is not followed here, and the path is left: {e}"
            ));
            continue;
        }
        if cx.home.remove(path).map_err(ActionError::io)? {
            emit_out_line(&format!("Removed ~/{path}, which {name}'s install step made."));
            removed_creates.push(path.clone());
        }
    }
    let removed_desktop_files = launcher::remove(&cx.home, &record.desktop).map_err(ActionError::io)?;
    if removed_desktop_files > 0 {
        emit_out_line(&format!(
            "Removed its launcher entry and icons, {removed_desktop_files} files."
        ));
    }
    let folder = cx.home.app(name);
    cx.home.remove_app(name).map_err(ActionError::io)?;
    emit_out_line(&format!("Removed {}.", cx.home.show(&folder)));
    emit_out_line(&format!("{name}'s own settings and data in your home are kept."));
    Ok(VendorAppRemoveResult {
        name: name.to_string(),
        removed_path: folder.display().to_string(),
        removed_links,
        removed_creates,
        removed_desktop_files,
        root_acts_ran,
    })
}
