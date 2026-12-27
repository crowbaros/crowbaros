use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::claims::{self, For, Held};
use super::{
    AsRoot, Context, START_FILE, check_home, check_root_acts, kept_program, label, names, next_step, packages,
    refuse_systems_root, refuse_while_its_packages_need_an_update, reported_version, run_unmet_root_acts, system,
    void_app, web, write_start,
};
use crate::format::appimage::{self, AppImage};
use crate::format::unpacked;
use crate::journal::{self, Journal};
use crate::origin::{Asset, Release};
use crate::output::Output;
use crate::store::{AppImageRecord, AppImageVersion, Lock, Record, STAGED};
use crate::{RecipeRevision, desktop_entry, digest, fetch, format, launcher, step, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::StepName;
use crowbar_actions::software::installed_versions;
use crowbar_actions::vendor_apps::recipe::{Format, Found, with_version};
use crowbar_actions::vendor_apps::{VendorAppInstallResult, VendorAppsInstallArgs};

/// Typed `vendor-apps install`: carries out the recipe. The release is
/// downloaded and held to its checksum first, so that any `[root]` acts, which
/// run through Base's root helper behind one Fulcrum ask, come only once
/// nothing but this machine can stop the install. On a `no`, nothing runs and
/// nothing changes. Pre-install checks (asset, checksum, lock recovery,
/// `link_is_free`, `step::check_free`) come before all of it.
pub(crate) fn install_app(
    cx: &Context,
    root_helper_socket: &Path,
    args: &VendorAppsInstallArgs,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, ActionError> {
    refuse_systems_root()?;
    out.step(StepName::Look);
    let name = &args.name;
    let found = cx.recipe(name, out)?;
    if let Some(revision) = &args.revision
        && !revision.eq_ignore_ascii_case(&RecipeRevision::of(&found.toml).to_string())
    {
        return Err(ActionError::conflict(format!(
            "The {name} recipe changed. Review it again before installing."
        )));
    }
    names::refuse_a_name_in_use(cx, &found)?;
    if let Some(web) = found.entry.web().cloned() {
        return web::install(cx, found, &web, out);
    }
    if let Some(app) = found.entry.void() {
        let done = void_app::install(cx, root_helper_socket, &found, app, out)?;
        return Ok(with_the_step_left(cx, &found, done));
    }
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    recipe.check_supported().map_err(ActionError::invalid_input)?;
    check_home(cx, &found).map_err(ActionError::invalid_input)?;
    let machine = recipe.machine(cx.arch, cx.musl).map_err(ActionError::invalid_input)?;
    let release = system::release(cx, &found, &machine).map_err(ActionError::unavailable)?;
    if let Some(shown) = &args.release
        && !shown.eq_ignore_ascii_case(&release.id(&found.toml).map_err(ActionError::unavailable)?)
    {
        return Err(ActionError::conflict(
            "The release names another file now. Look it over again.",
        ));
    }
    check_root_acts(recipe, &release.tag)?;
    let Preflight::Proceed(checked) = preflight_install(cx, &found, &release, &machine, None, out)? else {
        unreachable!("install preflight has no expected record to skip on");
    };
    refuse_while_its_packages_need_an_update(root_helper_socket, recipe)?;
    let was_installed = checked.was_installed;
    let carry_out = || {
        let fetched = fetch_checked(cx, &found, &release, checked, &|| false, out)?;
        let as_root = run_unmet_root_acts(
            cx,
            root_helper_socket,
            &found,
            For::Install,
            &release.tag,
            fetched.unpacked.as_ref(),
            out,
        )?;
        names::refuse_a_name_in_use(cx, &found)
            .map_err(|e| e.message)
            .and_then(|()| journal::lock(&cx.home, out))
            .and_then(|lock| put_in_place(cx, &found, &release, &lock, &as_root, &fetched, out))
            .map_err(|e| as_root.naming_what_stays(classify_install_error(e)))
    };
    let done = carry_out().inspect_err(|_| {
        if was_installed
            && cx.home.is_gone(name)
            && let Err(e) = packages::forget_if_removed(cx, name)
        {
            out.err_line(&format!("crowbar vendor-apps: {e}"));
        }
    })?;
    Ok(with_the_step_left(cx, &found, done))
}

fn with_the_step_left(cx: &Context, found: &Found, done: VendorAppInstallResult) -> VendorAppInstallResult {
    VendorAppInstallResult {
        next: next_step::left_after_install(cx, found),
        ..done
    }
}

#[derive(Clone)]
pub(super) struct Checked {
    expected: digest::Expected,
    more: Vec<digest::Expected>,
    was_installed: bool,
    _needs: Option<Arc<Held>>,
}

struct Download(PathBuf);

impl Drop for Download {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) struct Fetched {
    download: Download,
    checked: Checked,
    pub(super) unpacked: Option<system::Unpacked>,
}

fn announce(found: &Found, release: &Release, asset: &Asset, expected: &digest::Expected, out: &Output<'_>) {
    out.out_line(&format!("{}: {}", found.entry.app.name, found.entry.description));
    out.out_line(&format!("  Origin:  {}, release {}", release.origin, release.tag));
    out.out_line(&format!("  File:    {}", asset.name));
    out.out_line(&format!(
        "  {}: {} ({})",
        expected.algorithm.name(),
        expected.hex,
        expected.source
    ));
    if let Some(step) = found.entry.download().and_then(|recipe| recipe.install.as_ref()) {
        let run: Vec<String> = step.run.iter().map(|arg| with_version(arg, &release.tag)).collect();
        let creates: Vec<String> = step.creates.iter().map(|path| format!("~/{path}")).collect();
        out.out_line(&format!(
            "  Then:    {}, the vendor's own install step, which makes {}",
            run.join(" "),
            creates.join(", ")
        ));
    }
}

pub(super) fn fetch_checked(
    cx: &Context,
    found: &Found,
    release: &Release,
    checked: Checked,
    given_up: &dyn Fn() -> bool,
    out: &Output<'_>,
) -> Result<Fetched, ActionError> {
    let asset = release.file().map_err(ActionError::unavailable)?;
    announce(found, release, asset, &checked.expected, out);
    out.step(StepName::Download);
    let get = |file: &Asset, expected: &digest::Expected, name: &str, before: u64| {
        out.out_line(&format!("Downloading {}", file.url));
        let path = cx.home.download(name);
        let here = |done, said: Option<u64>| {
            let said = said.filter(|_| checked.more.is_empty());
            out.bytes(before + done, said.or_else(|| release.size_told()));
        };
        let got = release
            .download(file, &path, &here, given_up)
            .map_err(ActionError::unavailable)?;
        let download = Download(path);
        refuse_mismatch(expected, &got).map_err(ActionError::io)?;
        Ok::<_, ActionError>((download, got))
    };
    let (download, hashes) = get(asset, &checked.expected, &found.name, 0)?;
    let mut others = Vec::new();
    let mut before = asset.size.unwrap_or(0);
    let files = release.files().map_err(ActionError::unavailable)?;
    for (number, (file, expected)) in files.into_iter().skip(1).zip(&checked.more).enumerate() {
        others.push(get(file, expected, &format!("{}.{number}", found.name), before)?.0);
        before += file.size.unwrap_or(0);
    }
    let packages: Vec<&Path> = [&download]
        .into_iter()
        .chain(&others)
        .map(|file| file.0.as_path())
        .collect();
    let unpacked = system::Unpacked::of(cx, found, &packages, hashes, out)?;
    Ok(Fetched {
        download,
        checked,
        unpacked,
    })
}

pub(super) enum Preflight {
    Proceed(Checked),
    Skipped(String),
}

/// Validates release asset, checksum metadata, kept journals, link freedom,
/// install-step path freedom, and (for updates) that the installed record has
/// not changed, before raising any Fulcrum root ask. The Void packages the
/// recipe names are then claimed for as long as the answer lives, so that no
/// removal takes one, and an install that needs one a removal takes is refused.
pub(super) fn preflight_install(
    cx: &Context,
    found: &Found,
    release: &Release,
    machine: &str,
    expected_record: Option<&Record>,
    out: &Output<'_>,
) -> Result<Preflight, ActionError> {
    let recipe = found.download().map_err(ActionError::invalid_input)?;
    let name = &found.name;
    let expected = system::expected(recipe, release, machine).map_err(ActionError::unavailable)?;
    let more = system::expected_of_the_others(recipe, release, machine).map_err(ActionError::unavailable)?;
    let _lock = journal::lock(&cx.home, out).map_err(ActionError::io)?;
    journal::refuse_while_kept(&cx.home, name, "installed").map_err(ActionError::conflict)?;
    names::refuse_another_kind(cx, found)?;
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
    if recipe.system.is_none() {
        system::refuse_to_replace(replacing.as_ref())?;
    }
    if let Some(step) = &recipe.install {
        let made_before = replacing.as_ref().map_or_default(|old| old.creates.as_slice());
        step::check_free(&cx.home, name, step, made_before).map_err(classify_install_error)?;
    }
    for link in recipe.links_for(cx.arch).keys() {
        cx.home.link_is_free(link, name).map_err(classify_install_error)?;
    }
    let needs = recipe.root.as_ref().map_or(&[][..], |root| &root.packages);
    let of = if expected_record.is_some() {
        For::Update
    } else {
        For::Install
    };
    Ok(Preflight::Proceed(Checked {
        expected,
        more,
        was_installed: replacing.is_some(),
        _needs: claims::for_what_it_needs(cx, name, of, needs)?.map(Arc::new),
    }))
}

pub(super) fn classify_install_error(msg: String) -> ActionError {
    if msg.contains("is not an app's name") || msg.contains("is not supported yet") || msg.contains("is refused") {
        ActionError::invalid_input(msg)
    } else if msg.contains("is not ") && msg.contains("link") {
        ActionError::conflict(msg)
    } else {
        ActionError::io(msg)
    }
}

/// The launcher entry and icons of an app unpacked in `staged`, its entry
/// made to start the program the app keeps.
fn stage_launcher(cx: &Context, found: &Found, staged: &Path) -> Result<launcher::Files, String> {
    let recipe = found.download()?;
    let Some(desktop) = &recipe.desktop else {
        return Ok(Vec::new());
    };
    let name = &found.name;
    let named = desktop.entry.as_deref().map(|named| match recipe.format {
        Format::Deb => unpacked::package_entry(named),
        _ => named.into(),
    });
    let (entry, text) = unpacked::entry(staged, named.as_deref())?;
    let icons = unpacked::icons(staged, desktop_entry::value(&text, "Icon"), desktop.icons.as_deref());
    let icon = (!icons.is_empty()).then_some(name.as_str());
    let rewritten = launcher_entry(cx, found, &text, icon)
        .map_err(|e| format!("the app's launcher entry {entry} is refused: {e}"))?;
    Ok(launcher::files(&cx.home, name, rewritten, icons))
}

fn launcher_entry(cx: &Context, found: &Found, text: &str, icon: Option<&str>) -> Result<String, String> {
    let recipe = found.download()?;
    let kept = kept_program(cx, found)?;
    let mut entry = desktop_entry::rewrite(text, &kept, icon)?;
    if let Some(start) = &recipe.start {
        entry = desktop_entry::add_actions(&entry, &kept, &start.actions)?;
    }
    if let Some(id) = recipe.desktop.as_ref().and_then(|d| d.app_id.as_deref()) {
        entry = desktop_entry::with_app_id(&entry, id)?;
    }
    Ok(entry)
}

/// An AppImage made ready in the staging folder: the file in the app's
/// folder, the entry it was read from, and the launcher's files.
struct StagedAppImage {
    record: AppImageRecord,
    files: launcher::Files,
}

/// Moves the checked AppImage into the staged app folder under its fixed
/// name, runnable, and reads its launcher entry and icons out of it. The
/// entry starts the kept AppImage or the `[start]` script beside it.
fn stage_appimage(
    cx: &Context,
    found: &Found,
    tag: &str,
    download: &Path,
    staged: &Path,
) -> Result<StagedAppImage, String> {
    use std::os::unix::fs::PermissionsExt;
    let name = &found.name;
    let file = appimage::file_name(name);
    std::fs::create_dir_all(staged).map_err(|e| format!("cannot make {}: {e}", staged.display()))?;
    let path = staged.join(&file);
    std::fs::rename(download, &path).map_err(|e| format!("cannot move the download into place: {e}"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot make the AppImage runnable: {e}"))?;
    let desktop = found.download()?.desktop.as_ref();
    let supplied = desktop
        .and_then(|d| d.icon_file.as_deref())
        .map(|file| appimage::recipe_icon(&found.path, file))
        .transpose()?;
    let (version, text, icons) = if let Some(terminal) = desktop.and_then(|d| d.terminal.as_deref()) {
        appimage::check_dwarfs(&path)?;
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={terminal}\nExec=AppRun\nIcon=utilities-terminal\nCategories=System;TerminalEmulator;\n"
        );
        (
            AppImageVersion::Release(tag.to_owned()),
            text,
            supplied.into_iter().collect(),
        )
    } else {
        let image = AppImage::open(&path)?;
        let (entry, text) = image.entry(desktop.and_then(|d| d.entry.as_deref()))?;
        let icons = match supplied {
            Some(icon) => vec![icon],
            None => desktop_entry::value(&text, "Icon").map_or_else(Vec::new, |icon| image.icons(icon)),
        };
        (AppImageVersion::Entry(entry), text, icons)
    };
    let icon = (!icons.is_empty()).then_some(name.as_str());
    let rewritten = launcher_entry(cx, found, &text, icon)
        .map_err(|e| format!("the AppImage's launcher entry for {name} is refused: {e}"))?;
    Ok(StagedAppImage {
        record: AppImageRecord { file, version },
        files: launcher::files(&cx.home, name, rewritten, icons),
    })
}

fn refuse_mismatch(expected: &digest::Expected, got: &digest::Hashes) -> Result<(), String> {
    if expected.matches(got) {
        return Ok(());
    }
    Err(format!(
        "the download does not match its {}, so it is refused and deleted.\n  Expected: {}\n  Got:      {}",
        expected.algorithm.name(),
        expected.hex,
        got.of(expected.algorithm)
    ))
}

/// Puts the app in place from the file fetched for this release, which is held
/// to its checksum once more.
pub(super) fn put_in_place(
    cx: &Context,
    found: &Found,
    release: &Release,
    lock: &Lock,
    as_root: &AsRoot,
    fetched: &Fetched,
    out: &Output<'_>,
) -> Result<VendorAppInstallResult, String> {
    let recipe = found.download()?;
    let name = &found.name;
    let asset = release.file()?;
    let expected = &fetched.checked.expected;
    names::refuse_another_kind(cx, found).map_err(|e| e.message)?;
    let replacing = cx.home.record(name)?;
    if let Some(step) = &recipe.install {
        let made_before = replacing.as_ref().map_or_default(|old| old.creates.as_slice());
        step::check_free(&cx.home, name, step, made_before)?;
    }
    if replacing.is_some() {
        out.out_line(&format!("{name} is installed already: this release takes its place."));
    }

    // Begin journal before modifying anything outside the apps folder so failure/kill rolls back.
    let mut journal = Journal::begin(&cx.home, name, lock, out)?;
    let staging = cx.home.staging(name, lock)?;
    let download = staging.path.join("download");
    let got = if let Some(unpacked) = &fetched.unpacked {
        unpacked.hashes.clone()
    } else {
        std::fs::rename(&fetched.download.0, &download).map_err(|e| format!("cannot use the download: {e}"))?;
        let got = fetch::hashes_of(&download)?;
        let kind = expected.algorithm.name();
        refuse_mismatch(expected, &got)?;
        journal.output.out_line(&format!("The download matches its {kind}."));
        got
    };
    if recipe.signature.is_some() {
        journal
            .output
            .out_line("No signature was checked: the recipe names one, and crowbar vendor-apps checks none yet.");
    } else {
        journal
            .output
            .out_line("No signature was checked: crowbar vendor-apps checks none yet.");
    }

    let staged = staging.path.join(STAGED);
    let (appimage, desktop) = if let Some(unpacked) = &fetched.unpacked {
        unpacked.link_into(&staged, &recipe.links_for(cx.arch))?;
        (None, stage_launcher(cx, found, &unpacked.package())?)
    } else if recipe.format == Format::Appimage {
        let staged = stage_appimage(cx, found, &release.tag, &download, &staged)?;
        (Some(staged.record), staged.files)
    } else {
        format::unpack(recipe.format, &download, &asset.name, &staged)?;
        match std::fs::remove_file(&download) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot remove the download: {e}"));
            }
            _ => {}
        }
        (None, stage_launcher(cx, found, &staged)?)
    };
    let ours = replacing.as_ref().map_or(&[][..], |old| &old.desktop[..]);
    launcher::check_free(&cx.home, &desktop, ours)?;
    let desktop_paths: Vec<_> = desktop.iter().map(|(path, _)| path.clone()).collect();
    let mut links = recipe.links_for(cx.arch);
    if let Some(start) = &recipe.start {
        if let Some(target) = recipe.version.first().and_then(|program| links.get_mut(program)) {
            check_program(&staged, target).map_err(|e| format!("cannot start {name}: {e}"))?;
            *target = START_FILE.into();
        }
        write_start(cx, found, start, &staged)?;
    }
    let programs = fetched
        .unpacked
        .as_ref()
        .map_or(staged.as_path(), system::Unpacked::files);
    for (link, target) in &links {
        check_program(programs, target).map_err(|e| format!("cannot link {link}: {e}"))?;
        cx.home.link_is_free(link, name)?;
    }
    if let Some(step) = &recipe.install {
        let program = &step.run[0];
        check_program(&staged, program).map_err(|e| format!("cannot run the install step: {e}"))?;
        // Journal and back up step-created paths before running the step so failure restores prior files.
        for path in &step.creates {
            journal.take_for_step(path)?;
        }
        let id = journal.id().to_string();
        step::run(
            name,
            step,
            step::StepPaths {
                staged: &staged,
                staging: &staging.path,
            },
            &release.tag,
            &id,
            journal.output,
            &mut |group| journal.state.step_started(group),
        )?;
        let version = &recipe.version[0];
        if !links.contains_key(version) && !cx.home.exists(&format!(".local/bin/{version}"))? {
            return Err(format!(
                "{name}'s install step did not make ~/.local/bin/{version}, so {name} is not installed"
            ));
        }
        // Verify the installed version matches the release even if the step exited 0 (e.g. updates disabled).
        if let Some(wanted) = version::number(&release.tag) {
            let program = match links.get(version) {
                Some(target) => staged.join(target),
                None => cx.home.bin().join(version),
            };
            let reported = version::reported(&program, &recipe.version[1..], &recipe.version_env)
                .map_err(|e| format!("{name}'s install step ran, but {e}, so {name} is not installed"))?;
            if version::number(&reported) != Some(wanted) {
                return Err(format!(
                    "{name}'s install step ended, but {version} reports {reported}, not the release {} just \
                     checked, so this release of {name} is not installed",
                    release.tag
                ));
            }
        }
        // Remove the staged binary once the install step has placed it so it is not stored twice.
        if recipe.format == Format::Binary && links.is_empty() {
            let _ = std::fs::remove_file(staged.join(program));
        }
    }
    let mut record = Record {
        web: None,
        void: None,
        recipe: found.path.clone(),
        origin: release.origin.clone(),
        taken_from: Some(release.taken_from()?),
        release: Some(release.tag.clone()),
        revision: Some(RecipeRevision::of(&found.toml).to_string()),
        asset: asset.name.clone(),
        sha256: got.sha256.clone(),
        sha512: Some(got.sha512.clone()),
        links: links.clone(),
        version: recipe.version.clone(),
        version_env: recipe.version_env.clone(),
        creates: recipe.install.as_ref().map_or_default(|step| step.creates.clone()),
        appimage,
        desktop: desktop_paths.clone(),
        deb_version: (recipe.format == Format::Deb).then(|| release.tag.clone()),
        root_remove: recipe.remove_root_commands(&release.tag)?,
        packages: recipe.root.as_ref().map_or_default(|root| root.packages.clone()),
        system: fetched.unpacked.as_ref().map(|unpacked| unpacked.goes_in.clone()),
        removal: recipe.remove.clone(),
        install_id: String::new(),
    };

    // Journal every target path before mutating it; commit the record last.
    journal.swap(&staged)?;
    let mut linked = Vec::new();
    for (link, target) in &links {
        journal.take(&format!(".local/bin/{link}"))?;
        linked.push(cx.home.link(link, name, target)?);
    }
    for path in &desktop_paths {
        journal.take(&path.to_string_lossy())?;
    }
    launcher::write(&cx.home, &desktop)?;
    if let Some(old) = &replacing {
        for link in old.links.keys().filter(|link| !links.contains_key(*link)) {
            // Leave any path the user replaced with their own command; only remove links owned by this app.
            if cx.home.owns_link(link, name)? {
                journal.take(&format!(".local/bin/{link}"))?;
            }
        }
        // Back up obsolete step-created paths via the journal so they only disappear on commit.
        for path in old.creates.iter().filter(|path| !record.creates.contains(path)) {
            journal.take_for_step(path)?;
        }
        for path in old.desktop.iter().filter(|p| !desktop_paths.contains(p)) {
            journal.take(&path.to_string_lossy())?;
        }
    }
    journal.commit(&mut record)?;
    let installed_folder = cx.home.app(name);
    out.out_line(&format!("Installed {name} in {}.", cx.home.show(&installed_folder)));
    for path in &linked {
        out.out_line(&format!("Linked {}.", cx.home.show(path)));
    }
    if !desktop.is_empty() {
        let icons = desktop_paths.iter().filter(|p| launcher::is_icon(&cx.home, p)).count();
        let entry = launcher::shown_entry(&cx.home, &desktop_paths).unwrap_or_default();
        match icons {
            0 => out.out_line(&format!("Wrote its launcher entry {entry}. No icon was installed.")),
            n => out.out_line(&format!(
                "Wrote its launcher entry {entry}, and {n} {} in {}.",
                if n == 1 { "icon" } else { "icons" },
                cx.home.show(&cx.home.icons())
            )),
        }
    }
    if let Some(old) = &replacing {
        for path in old.creates.iter().filter(|path| !record.creates.contains(path)) {
            out.out_line(&format!(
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
        out.out_line(&format!(
            "{} is not on this shell's PATH, though it is on the desktop's.",
            cx.home.show(&cx.home.bin())
        ));
    }
    say_what_it_lacks(cx, found, out);
    let reported = reported_version(cx, name, &record).ok();
    let desktop_entries = desktop_paths
        .iter()
        .filter(|p| !launcher::is_icon(&cx.home, p))
        .map(|p| cx.home.join(p).display().to_string())
        .collect();
    Ok(VendorAppInstallResult {
        name: name.clone(),
        origin: release.origin.clone(),
        release: Some(release.tag.clone()),
        asset: Some(asset.name.clone()),
        sha256: Some(got.sha256),
        sha512: Some(got.sha512),
        installed_path: Some(installed_folder.display().to_string()),
        version: reported,
        links: linked.iter().map(|p| p.display().to_string()).collect(),
        desktop_entries,
        root_acts_ran: as_root.acts,
        next: None,
    })
}

fn say_what_it_lacks(cx: &Context, found: &Found, out: &Output<'_>) {
    let Some(root) = found
        .entry
        .download()
        .and_then(|recipe| recipe.root.as_ref())
        .filter(|root| !root.packages.is_empty())
    else {
        return;
    };
    let Ok(there) = installed_versions() else {
        return;
    };
    let lacking: Vec<&str> = root
        .packages
        .iter()
        .filter(|name| !there.contains_key(*name))
        .map(String::as_str)
        .collect();
    if !lacking.is_empty() {
        out.err_line(&format!(
            "crowbar vendor-apps: {0} needs {1}, which {2} not installed. Install {0} again to have {3}.",
            label(cx, &found.name),
            lacking.join(", "),
            if lacking.len() == 1 { "is" } else { "are" },
            if lacking.len() == 1 { "it" } else { "them" },
        ));
    }
}

/// A file the recipe links must be in the app's folder and runnable.
pub(super) fn check_program(folder: &Path, target: &str) -> Result<(), String> {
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
