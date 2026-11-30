//! What the command does: install, list, update, and remove.

use std::collections::BTreeMap;
use std::path::Path;

use crate::format::appimage::{self, AppImage};
use crate::journal::Journal;
use crate::origin::{self, Release};
use crate::recipe::{Format, Found, Places, with_version};
use crate::store::{AppImageRecord, Home, Lock, Record, STAGED};
use crate::{checksum, desktop_entry, fetch, format, launcher, machine, step, version, void};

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
    fn recipe(&self, name: &str) -> Result<Found, String> {
        if let Some(found) = self.places.find(name)? {
            println!("{}", found.describe());
            return Ok(found);
        }
        let void = match void::carries(name) {
            void::Carried::Yes => {
                format!("Void's repositories carry {name}: install it with `sudo xbps-install {name}`.")
            }
            void::Carried::No => format!("Void's repositories do not carry {name} either."),
            void::Carried::Unknown(why) => format!("Whether Void's repositories carry {name} is not known: {why}."),
        };
        Err(format!(
            "there is no recipe for {name} in {} or {}.\n{void}",
            self.home.show(&self.places.person),
            self.places.shipped.display()
        ))
    }
}

/// `crowbar-install <name>`.
pub fn install(cx: &Context, name: &str) -> Result<(), String> {
    let found = cx.recipe(name)?;
    found.recipe.check_supported()?;
    check_home(cx, &found)?;
    let machine = found.recipe.machine(cx.arch, cx.musl)?;
    let release = origin::release(&found.recipe, &machine)?;
    let lock = cx.home.lock()?;
    put_in_place(cx, &found, &release, &lock)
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
fn put_in_place(cx: &Context, found: &Found, release: &Release, lock: &Lock) -> Result<(), String> {
    let recipe = &found.recipe;
    let name = &found.name;
    let machine = recipe.machine(cx.arch, cx.musl)?;
    let asset = release.asset(&recipe.asset_of(&machine, &release.tag)?)?;
    let expected = checksum::expected(&recipe.checksum, release, asset, &machine)?;
    let replacing = cx.home.record(name)?;
    println!("{}", recipe.description);
    println!("  Origin:  {}, release {}", release.origin, release.tag);
    println!("  File:    {}", asset.name);
    println!("  SHA-256: {} ({})", expected.sha256, expected.source);
    if let Some(step) = &recipe.install {
        let run: Vec<String> = step.run.iter().map(|arg| with_version(arg, &release.tag)).collect();
        let creates: Vec<String> = step.creates.iter().map(|path| format!("~/{path}")).collect();
        println!(
            "  Then:    {}, the vendor's own install step, which makes {}",
            run.join(" "),
            creates.join(", ")
        );
        let made_before = replacing.as_ref().map(|old| old.creates.as_slice()).unwrap_or_default();
        step::check_free(&cx.home, name, step, made_before)?;
    }
    if replacing.is_some() {
        println!("{name} is installed already: this release takes its place.");
    }

    // Written before anything outside the apps' folder changes, so a
    // failure, or a stop, puts back all that this install changes.
    let mut journal = Journal::begin(&cx.home, name, lock)?;
    let staging = cx.home.staging(name, lock)?;
    let download = staging.path.join("download");
    println!("Downloading {}", asset.url);
    let got = fetch::download(&asset.url, &download)?;
    if got != expected.sha256 {
        return Err(format!(
            "the download does not match its SHA-256, so it is refused and deleted.\n  Expected: {}\n  Got:      {got}",
            expected.sha256
        ));
    }
    println!("The download matches its SHA-256.");
    if recipe.signature.is_some() {
        println!("No signature was checked: the recipe names one, and crowbar-install checks none yet.");
    } else {
        println!("No signature was checked: crowbar-install checks none yet.");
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
        sha256: expected.sha256,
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
    println!("Installed {name} in {}.", cx.home.show(&cx.home.app(name)));
    for path in &linked {
        println!("Linked {}.", cx.home.show(path));
    }
    if !desktop.is_empty() {
        let icons = desktop_paths.iter().filter(|p| launcher::is_icon(&cx.home, p)).count();
        let entry = launcher::shown_entry(&cx.home, &desktop_paths).unwrap_or_default();
        match icons {
            0 => println!("Wrote its launcher entry {entry}. The release holds no icon for it."),
            n => println!(
                "Wrote its launcher entry {entry}, and {n} icons in {}.",
                cx.home.show(&cx.home.icons())
            ),
        }
    }
    if let Some(old) = &replacing {
        for path in old.creates.iter().filter(|path| !record.creates.contains(path)) {
            println!("Removed ~/{path}, which {name}'s install step made before and no longer does.");
        }
    }
    let program_on_path = !links.is_empty()
        || recipe
            .install
            .as_ref()
            .is_some_and(|step| step.makes_program(&recipe.version[0]));
    if program_on_path && !on_path(&cx.home.bin()) {
        println!(
            "{} is not on this shell's PATH, though it is on the desktop's.",
            cx.home.show(&cx.home.bin())
        );
    }
    Ok(())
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
        None if crate::recipe::makes_program(&record.creates, program) => cx.home.bin().join(program),
        None => return Err(format!("its version command names {program}, which it does not link")),
    };
    version::reported(&path, args)
}

/// `crowbar-install --list`.
pub fn list(cx: &Context) -> Result<(), String> {
    // The lock puts right an install that was stopped partway.
    let _lock = cx.home.lock()?;
    let installed = cx.home.installed()?;
    if installed.is_empty() {
        println!("No vendor apps are installed.");
    }
    let width = installed.keys().map(String::len).max().unwrap_or(0);
    for (name, record) in &installed {
        let version = reported_version(cx, name, record).unwrap_or_else(|e| format!("(no version: {e})"));
        println!("{name:width$}  {version}");
    }
    Ok(())
}

/// `crowbar-install --update [name ...]`: each app that does not update
/// itself, or those named, gets its latest release where the version it
/// reports is not that release's.
pub fn update(cx: &Context, names: &[String]) -> Result<(), String> {
    // The lock puts right an install that was stopped partway. Each app's
    // update takes it again.
    drop(cx.home.lock()?);
    let mut installed = cx.home.installed()?;
    if !names.is_empty() {
        let mut chosen = BTreeMap::new();
        for name in names {
            let record = installed
                .remove(name)
                .ok_or_else(|| format!("{name} is not installed"))?;
            chosen.insert(name.clone(), record);
        }
        installed = chosen;
    }
    if installed.is_empty() {
        println!("No vendor apps are installed.");
    }
    let mut failed = Vec::new();
    for (name, record) in &installed {
        if let Err(e) = update_one(cx, name, record) {
            eprintln!("crowbar-install: {name}: {e}");
            failed.push(name.as_str());
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("not updated: {}", failed.join(", ")))
    }
}

fn update_one(cx: &Context, name: &str, record: &Record) -> Result<(), String> {
    let Some(found) = cx.places.find(name)? else {
        return Err("its recipe is gone, so it cannot be updated".into());
    };
    if found.recipe.updates_itself {
        println!("{name} updates itself, so it is left to.");
        return Ok(());
    }
    found.recipe.check_supported()?;
    check_home(cx, &found)?;
    let machine = found.recipe.machine(cx.arch, cx.musl)?;
    let release = origin::release(&found.recipe, &machine)?;
    let reported = reported_version(cx, name, record);
    if found.recipe.format == Format::Deb {
        let asset = release.asset(&found.recipe.asset_of(&machine, &release.tag)?)?;
        let expected = checksum::expected(&found.recipe.checksum, &release, asset, &machine)?;
        if asset.name == record.asset && expected.sha256 == record.sha256 {
            match &reported {
                Ok(line) => println!("{name} is up to date: {line}"),
                Err(_) => println!(
                    "{name} is up to date: the release {} is the one installed.",
                    release.tag
                ),
            }
            return Ok(());
        }
        if let Some(installed) = &record.deb_version
            && crate::origin::apt::compare(&release.tag, installed) == std::cmp::Ordering::Less
        {
            println!(
                "{name} has {installed} installed, which is newer than the repository's {}; leaving it.",
                release.tag
            );
            return Ok(());
        }
    } else {
        let latest = version::number(&release.tag);
        if let Ok(line) = &reported
            && latest.is_some()
            && version::number(line) == latest
        {
            println!("{name} is up to date: {line}");
            return Ok(());
        }
        // A tag with no version number, or one the app writes another way, is
        // not installed again when its file is the one installed.
        let asset = release.asset(&found.recipe.asset_of(&machine, &release.tag)?)?;
        if asset.name == record.asset
            && checksum::expected(&found.recipe.checksum, &release, asset, &machine)?.sha256 == record.sha256
        {
            println!(
                "{name} is up to date: the release {} is the one installed.",
                release.tag
            );
            return Ok(());
        }
    }
    match reported {
        Ok(line) => println!("{name} reports {line}; the latest release is {}.", release.tag),
        Err(e) => println!("{name} gives no version ({e}); the latest release is {}.", release.tag),
    }
    println!("{}", found.describe());
    let lock = cx.home.lock()?;
    // The release was looked up with no lock held; another run may have
    // removed or installed the app meanwhile.
    match cx.home.record(name)? {
        Some(now) if now == *record => {}
        None => {
            println!("{name} was removed while its update was looked up, so it is not installed again.");
            return Ok(());
        }
        Some(_) => {
            println!("{name} was installed again while its update was looked up, so it is left as it now is.");
            return Ok(());
        }
    }
    put_in_place(cx, &found, &release, &lock)
}

/// `crowbar-install --remove <name>`: the app's folder and its links go,
/// and what the app keeps in the home of its own stays.
pub fn remove(cx: &Context, name: &str) -> Result<(), String> {
    crate::recipe::check_name(name)?;
    let _lock = cx.home.lock()?;
    crate::journal::refuse_while_kept(&cx.home, name, "removed")?;
    let record = cx
        .home
        .record(name)?
        .ok_or_else(|| format!("{name} is not installed"))?;
    for link in record.links.keys() {
        if cx.home.unlink(link, name)? {
            println!("Removed the link {}.", cx.home.show(&cx.home.bin().join(link)));
        }
    }
    for path in &record.creates {
        // A record that names more than a step may make is not followed.
        if let Err(e) = crate::recipe::check_creates(path) {
            eprintln!("crowbar-install: {name}'s record is not followed here, and the path is left: {e}");
            continue;
        }
        if cx.home.remove(path)? {
            println!("Removed ~/{path}, which {name}'s install step made.");
        }
    }
    let removed = launcher::remove(&cx.home, &record.desktop)?;
    if removed > 0 {
        println!("Removed its launcher entry and icons, {removed} files.");
    }
    let folder = cx.home.app(name);
    cx.home.remove_app(name)?;
    println!("Removed {}.", cx.home.show(&folder));
    println!("{name}'s own settings and data in your home are kept.");
    Ok(())
}
