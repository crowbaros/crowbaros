use super::super::checkouts::without_dots;
use super::super::entries::{READ_FILE, changed, excluded_name, open_entry};
use super::files::{copy_file, is_executable};
use super::guards::{Taken, names_in, paths_in, taken};
use super::limits::{Limits, PathRules, text};
use super::seen::{self, Seen};
use super::stage::{DIRECTORY, PRIVATE, pinned};
use super::{
    CopyExclusion, CopyFolder, CopySource, CopyStart, CopyTask, File, Path, PathBuf, Progress, ProjectError, Result,
    RuleWatch, failure, shown,
};
use rustix::fs::{AtFlags, FileType, Mode, mkdirat, openat, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::{self, BufRead, BufReader, ErrorKind};
use std::os::unix::fs::{FileExt, MetadataExt};

const SCRIPTS: [&str; 13] = [
    "bash", "cjs", "cts", "fish", "js", "lua", "mjs", "mts", "pl", "py", "rb", "sh", "ts",
];

/// How far above the working folder a harness kind reads a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAbove {
    Never,
    /// Up to the top of the Git repository around the working folder.
    Repository,
    /// As `Repository`, and up to `/` outside a repository.
    RepositoryOrRoot,
    /// Up to `/`, also in a repository.
    Root,
}

/// The files of a project whose settings can limit what a harness kind does
/// there. It reads them by itself.
#[derive(Clone, Copy, Debug)]
pub struct SettingsFiles {
    /// Paths from the working folder. A folder stands for every file in it.
    pub names: &'static [&'static str],
    /// Files and folders of the project that the kind follows by itself, with
    /// what they add as well as what they limit.
    pub loads: &'static [&'static str],
    /// Folders in `loads` with programs that the kind runs by itself, also
    /// when no settings file names them.
    pub code: &'static [&'static str],
    /// Where the kind reads `names` and `code` above the working folder.
    pub above: SettingsAbove,
    /// What else in `loads` the kind follows above the working folder.
    pub adds: &'static [(&'static str, SettingsAbove)],
    /// Reads the rules in such a file that deny something or ask first, or
    /// none when it can't. Absent for a kind whose rules name no paths.
    pub limits: Option<Limits>,
    /// Finds the commands and other files that such a file has the kind use.
    pub uses: fn(&Path, &str) -> Vec<String>,
}

/// Where the person keeps their own settings of a harness.
#[derive(Clone, Debug)]
pub struct PersonSettings {
    /// What `~` means in them.
    pub home: PathBuf,
    /// Folders the harness follows wherever it works.
    pub folders: Vec<PathBuf>,
    /// Files and folders of files. Some may be missing.
    pub files: Vec<PathBuf>,
    /// Environment variables that hold settings themselves, each with its
    /// value.
    pub variables: Vec<(&'static str, String)>,
}

impl SettingsFiles {
    pub const NONE: Self = Self {
        names: &[],
        loads: &[],
        code: &[],
        above: SettingsAbove::Never,
        adds: &[],
        limits: None,
        uses: |_, _| Vec::new(),
    };

    fn limiting(&self) -> impl Iterator<Item = &'static Path> {
        self.names.iter().chain(self.code).map(Path::new)
    }
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) files: Vec<PathBuf>,
    guards: BTreeSet<PathBuf>,
    climbing_guards: BTreeSet<PathBuf>,
    private: BTreeSet<PathBuf>,
    are_guarding: bool,
}

impl Settings {
    pub(super) fn followed(&self, task: &CopyTask) -> BTreeSet<PathBuf> {
        let loads = task.settings.loads.iter().filter(|_| self.are_guarding);
        loads.map(PathBuf::from).chain(self.guards.iter().cloned()).collect()
    }

    pub(super) fn kept(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.iter().chain(&self.guards)
    }

    pub(super) fn follow(&self, path: &Path, task: &CopyTask) -> bool {
        self.guards.contains(path) || task.settings.loads.iter().any(|name| path.starts_with(name))
    }
}

pub(super) enum Found {
    Missing,
    File(File, Metadata),
    Folder(File),
    Other,
}

pub(super) fn look(root: &File, path: &Path) -> Result<Found> {
    watched(root, path, None)
}

fn watched(root: &File, path: &Path, mut watch: Option<&mut RuleWatch>) -> Result<Found> {
    let device = root.metadata()?.dev();
    let mut dir = root.try_clone()?;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        if let Some(watch) = watch.as_deref_mut() {
            watch.named(&dir, part)?;
        }
        let stat = match statat(&dir, part, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(Found::Missing),
            Err(error) => return Err(error.into()),
        };
        match (FileType::from_raw_mode(stat.st_mode), parts.peek().is_none()) {
            _ if stat.st_dev != device => return Ok(Found::Other),
            (FileType::Directory, last) => {
                dir = open_entry(&dir, part, DIRECTORY, &stat)?.0;
                if last {
                    return Ok(Found::Folder(dir));
                }
            }
            (FileType::RegularFile, true) if stat.st_nlink == 1 => {
                let (file, meta) = open_entry(&dir, part, READ_FILE, &stat)?;
                return Ok(Found::File(file, meta));
            }
            (FileType::RegularFile, true) if stat.st_nlink == 0 => return Err(changed()),
            (FileType::RegularFile, false) => return Ok(Found::Missing),
            _ => return Ok(Found::Other),
        }
    }
    Ok(Found::Other)
}

fn refused(file: &Path, task: &CopyTask) -> ProjectError {
    failure(&format!(
        "A copy can’t take {}, which can limit what {} may do here. Work in the folder, or ask the person.",
        shown(file).unwrap_or("a settings file"),
        task.harness
    ))
}

pub(super) fn between<'a>(root: &'a CopyFolder, from: &'a CopyFolder) -> impl Iterator<Item = &'a Path> {
    Path::new(&from.path)
        .strip_prefix(&root.path)
        .into_iter()
        .flat_map(Path::ancestors)
        .filter(|path| !path.as_os_str().is_empty())
}

fn above<'a>(
    folder: &'a Path,
    reads: SettingsAbove,
    is_top: bool,
    mut watch: Option<&mut RuleWatch>,
) -> Result<impl Iterator<Item = &'a Path> + use<'a>> {
    let mut top = match reads {
        SettingsAbove::Never | SettingsAbove::Repository => folder,
        SettingsAbove::RepositoryOrRoot if is_top => folder,
        SettingsAbove::RepositoryOrRoot | SettingsAbove::Root => Path::new("/"),
    };
    if !is_top && matches!(reads, SettingsAbove::Repository | SettingsAbove::RepositoryOrRoot) {
        for at in folder.ancestors().skip(1) {
            if let Some(watch) = watch.as_deref_mut() {
                watch.named(&super::open_folder(at)?, OsStr::new(".git"))?;
            }
            if has_git(at) {
                top = at;
                break;
            }
        }
    }
    Ok(folder.ancestors().skip(1).take_while(move |at| at.starts_with(top)))
}

fn is_missing(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
        || path.read_dir().is_ok_and(|mut names| names.next().is_none())
}

pub(super) fn has_git(folder: &Path) -> bool {
    folder.join(".git").symlink_metadata().is_ok()
}

fn check_around(source: &CopySource, task: &CopyTask, copy: &Path, mut watch: Option<&mut RuleWatch>) -> Result<()> {
    let settings = &task.settings;
    let is_own = |path: &Path| task.person.folders.iter().any(|own| path.parent() == Some(own));
    let project = Path::new(&source.project.path);
    let read = Path::new(&source.read().path);
    let copy_has_git = has_git(read);
    if project != read
        && matches!(
            settings.above,
            SettingsAbove::Repository | SettingsAbove::RepositoryOrRoot
        )
        && let Some(watch) = watch.as_deref_mut()
    {
        watch.named(&super::open_folder(project)?, OsStr::new(".git"))?;
    }
    let mut only_above =
        |(folder, folder_has_git): (&Path, bool), (other, other_has_git): (&Path, bool), name, reads| {
            let others: BTreeSet<_> = above(other, reads, other_has_git, watch.as_deref_mut())?.collect();
            for at in above(folder, reads, folder_has_git, watch.as_deref_mut())?.filter(|at| !others.contains(at)) {
                let path = at.join(name);
                if is_own(&path) {
                    continue;
                }
                if let Some(watch) = watch.as_deref_mut() {
                    watch.target(&path)?;
                }
                if !is_missing(&path) {
                    return Ok(Some(path));
                }
            }
            Ok::<_, ProjectError>(None)
        };
    let copy = (copy, copy_has_git);
    for name in settings.limiting() {
        if let Some(path) = only_above((project, has_git(project)), copy, name, settings.above)? {
            return Err(refused(&path, task));
        }
    }
    let limiting = settings.limiting().map(|name| (name, settings.above));
    let adds = settings.adds.iter().filter(|_| !task.acts_freely);
    for (name, reads) in limiting.chain(adds.map(|(name, reads)| (Path::new(name), *reads))) {
        if let Some(path) = only_above(copy, (read, copy_has_git), name, reads)? {
            return Err(failure(&format!(
                "{} would follow {} in a copy, but not in {}. Work in the folder, or ask the person.",
                task.harness,
                shown(&path).unwrap_or("a file above it"),
                shown(read).unwrap_or("this folder")
            )));
        }
    }
    Ok(())
}

fn collect(
    root: &File,
    path: &Path,
    task: &CopyTask,
    progress: &mut Progress<'_>,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    progress.visit(path)?;
    match watched(root, path, progress.watch.as_mut())? {
        Found::Missing => {}
        Found::File(..) => files.push(path.to_owned()),
        Found::Other => return Err(refused(path, task)),
        Found::Folder(dir) => {
            if let Some(watch) = &mut progress.watch {
                watch.all(&dir)?;
            }
            for name in names_in(&dir)? {
                collect(root, &path.join(name), task, progress, files)?;
            }
        }
    }
    Ok(())
}

pub(super) fn found(root: &File, source: &CopySource, copies: &Path, progress: &mut Progress<'_>) -> Result<Settings> {
    let mut settings = Settings::default();
    let Some(task) = &source.task else {
        return Ok(settings);
    };
    for folder in between(source.read(), &task.from) {
        if progress.watch.is_some() {
            watched(root, &folder.join(".git"), progress.watch.as_mut())?;
        }
        for name in task.settings.limiting() {
            let path = folder.join(name);
            if !matches!(watched(root, &path, progress.watch.as_mut())?, Found::Missing) {
                return Err(refused(&path, task));
            }
        }
    }
    check_around(source, task, &copies.join("copy"), progress.watch.as_mut())?;
    for name in task.settings.names.iter().map(Path::new) {
        collect(root, name, task, progress, &mut settings.files)?;
    }
    if let Some(limits) = task.settings.limits {
        check_rules(source, task, limits, (root, &settings.files), progress.watch.as_mut())?;
    }
    find_guards(root, task, &mut settings, progress)?;
    let left_out = |file: &&PathBuf| progress.request.exclude.iter().any(|path| file.starts_with(path));
    if let Some(file) = settings.kept().find(left_out) {
        return Err(refused(file, task));
    }
    for left_out in progress.request.exclude.iter().map(Path::new) {
        if settings.follow(left_out, task)
            && !matches!(watched(root, left_out, progress.watch.as_mut())?, Found::Missing)
        {
            return Err(refused(left_out, task));
        }
    }
    Ok(settings)
}

fn is_script(path: &Path, found: &Found) -> Result<bool> {
    let kind = path.extension().and_then(OsStr::to_str);
    if kind.is_some_and(|kind| SCRIPTS.contains(&kind)) {
        return Ok(true);
    }
    let Found::File(file, _) = found else {
        return Ok(false);
    };
    let mut start = [0; 2];
    let len = file.read_at(&mut start, 0)?;
    Ok(start[..len] == *b"#!")
}

fn climbing(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let from = root.join(path);
    from.symlink_metadata()?;
    let folder = from.parent().unwrap_or(root).canonicalize()?;
    Ok(folder.join(from.file_name().unwrap_or_default()))
}

fn find_guards(root: &File, task: &CopyTask, settings: &mut Settings, progress: &mut Progress<'_>) -> Result<()> {
    let mut code = Vec::new();
    for name in task.settings.code {
        settings.are_guarding |= !matches!(watched(root, Path::new(name), progress.watch.as_mut())?, Found::Missing);
        collect(root, Path::new(name), task, progress, &mut code)?;
    }
    settings.are_guarding |= !task.acts_freely;
    settings.guards.extend(code);
    let mut named = BTreeSet::new();
    for path in &settings.files {
        let Found::File(file, _) = look(root, path)? else {
            continue;
        };
        let uses = text(&file).map_or_else(|| vec![String::new()], |text| (task.settings.uses)(path, &text));
        settings.are_guarding |= !uses.is_empty();
        for used in uses.iter().flat_map(|used| paths_in(used)) {
            named.extend(path.parent().map(|folder| folder.join(&used)));
            named.insert(used);
        }
    }
    let folder = pinned(root);
    for mut path in named.into_iter().filter(|path| !path.ends_with("..")) {
        progress.check()?;
        let mut climbing_path = None;
        if path.iter().any(|part| part == "..") {
            if progress.watch.is_some() && without_dots(&path).is_some() {
                watched(root, &path, progress.watch.as_mut())?;
            }
            let real = match climbing(&folder, &path) {
                Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    if let Some(watch) = &mut progress.watch {
                        watch.missing(&folder.canonicalize()?.join(&path))?;
                    }
                    continue;
                }
                real => real.ok(),
            };
            let here = folder.canonicalize()?;
            let inside = without_dots(&path).filter(|inside| real == Some(here.join(inside)));
            let resolved = inside.ok_or_else(|| refused(&path, task))?;
            climbing_path = Some(path);
            path = resolved;
        }
        let is_git = path.starts_with(".git") && !path.starts_with(".git/hooks");
        if path.as_os_str().is_empty() || is_git {
            continue;
        }
        let found = watched(root, &path, progress.watch.as_mut())?;
        if matches!(found, Found::Missing | Found::Folder(_)) {
            continue;
        }
        let mut parts = path.ancestors();
        let is_private = parts.any(|part| excluded_name(part) == Some(CopyExclusion::Sensitive));
        if is_private && !is_script(&path, &found)? {
            settings.private.insert(path);
        } else {
            settings.climbing_guards.extend(climbing_path);
            settings.guards.insert(path);
        }
    }
    Ok(())
}

fn check_rules(
    source: &CopySource,
    task: &CopyTask,
    limits: Limits,
    (root, files): (&File, &[PathBuf]),
    mut watch: Option<&mut RuleWatch>,
) -> Result<()> {
    let rules = PathRules::new(&source.read().path, &task.person.home, limits);
    let is_named = |path: &Path| task.settings.names.iter().any(|name| path == Path::new(name));
    for path in files.iter().filter(|path| is_named(path) || PathRules::reads(path)) {
        if let Found::File(file, _) = look(root, path)? {
            rules.check(path, &file)?;
        }
    }
    let mut around = BTreeSet::new();
    for folder in [&source.project, source.read()].map(|folder| Path::new(&folder.path)) {
        for at in above(folder, task.settings.above, has_git(folder), watch.as_deref_mut())? {
            around.extend(task.settings.names.iter().map(|name| at.join(name)));
        }
    }
    for path in around.iter().chain(&task.person.files) {
        rules.check_at(&Path::new(&source.read().path).join(path), watch.as_deref_mut())?;
    }
    for (name, settings) in &task.person.variables {
        rules.check_text(Path::new(name), Some(settings))?;
    }
    Ok(())
}

fn same(root: &File, dest: &File, path: &Path, progress: &mut Progress<'_>) -> Result<bool> {
    let (Found::File(ours, before), Found::File(copied, after)) = (
        watched(root, path, progress.watch.as_mut())?,
        watched(dest, path, progress.watch.as_mut())?,
    ) else {
        return Ok(false);
    };
    let check_mode = !progress.ignores_modes || matches!(progress.request.start, CopyStart::RecoveryPoint(_));
    if before.len() != after.len() || check_mode && is_executable(&before) != is_executable(&after) {
        return Ok(false);
    }
    let (mut ours, mut copied) = (BufReader::new(ours), BufReader::new(copied));
    loop {
        progress.check()?;
        let (left, right) = (ours.fill_buf()?, copied.fill_buf()?);
        let len = left.len().min(right.len());
        if len == 0 || left[..len] != right[..len] {
            return Ok(left.is_empty() && right.is_empty());
        }
        ours.consume(len);
        copied.consume(len);
    }
}

fn cannot_start(file: &Path, differs: &str, source: &CopySource, task: &CopyTask) -> ProjectError {
    failure(&format!(
        "A copy can’t start there. {} {differs} {}, and {} follows it. Leave out start.",
        shown(file).unwrap_or("A settings file"),
        shown(Path::new(&source.read().path)).unwrap_or("this folder"),
        task.harness
    ))
}

pub(super) fn confirm(
    settings: &Settings,
    root: &File,
    source: &CopySource,
    copies: &Path,
    dest: &File,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let Some(task) = &source.task else {
        return Ok(());
    };
    if found(root, source, copies, progress)? != *settings {
        return Err(changed());
    }
    if matches!(progress.request.start, CopyStart::RecoveryPoint(_)) {
        let copied = found(dest, source, copies, progress)?;
        let cannot_keep = |path: &Path| {
            failure(&format!(
                "This recovery point can’t keep {} as it is here. It can limit what {} may do. Choose current work.",
                shown(path).unwrap_or("a settings file"),
                task.harness
            ))
        };
        let mut paths: BTreeSet<_> = settings.kept().chain(copied.kept()).cloned().collect();
        let followed = settings.followed(task);
        for file in taken(root, &followed, progress)? {
            if file.left_out.is_none() && !settings.private.contains(&file.path) {
                paths.insert(file.path);
            }
        }
        let mut files = Vec::new();
        for name in &followed {
            collect(dest, name, task, progress, &mut files)?;
        }
        paths.extend(files);
        for path in paths {
            if !same(root, dest, &path, progress)? {
                return Err(cannot_keep(&path));
            }
        }
        if let Some(path) = settings
            .climbing_guards
            .symmetric_difference(&copied.climbing_guards)
            .next()
        {
            return Err(cannot_keep(path));
        }
        return Ok(());
    }
    let is_current = progress.request.start == CopyStart::Current;
    for path in settings
        .files
        .iter()
        .chain(settings.guards.iter().filter(|_| is_current))
    {
        if !same(root, dest, path, progress)? {
            seen::confirm(root, progress)?;
            return Err(refused(path, task));
        }
    }
    let followed = settings.followed(task);
    let mut copied = Vec::new();
    for name in &followed {
        collect(dest, name, task, progress, &mut copied)?;
    }
    for path in &copied {
        if settings.private.contains(path) || same(root, dest, path, progress)? {
            continue;
        }
        let is_added = matches!(look(root, path)?, Found::Missing);
        if is_added && task.acts_freely {
            continue;
        }
        seen::confirm(root, progress)?;
        let differs = if is_added {
            "is not in"
        } else {
            "differs from the one in"
        };
        return Err(if is_current {
            refused(path, task)
        } else {
            cannot_start(path, differs, source, task)
        });
    }
    if is_current {
        return Ok(());
    }
    for file in taken(root, &followed, progress)? {
        if !matches!(look(dest, &file.path)?, Found::Missing) {
            continue;
        }
        let Some(why) = file.left_out else {
            return Err(cannot_start(&file.path, "is only in", source, task));
        };
        progress.skip(&file.path, why);
    }
    for path in &settings.guards {
        if matches!(look(dest, path)?, Found::Missing) {
            return Err(refused(path, task));
        }
    }
    for path in &settings.private {
        if matches!(look(dest, path)?, Found::Missing) {
            progress.skip(path, CopyExclusion::Sensitive);
        } else if !same(root, dest, path, progress)? {
            progress.skip(path, CopyExclusion::SensitiveEdit);
        }
    }
    Ok(())
}

fn folder_for(dest: &File, path: &Path) -> Result<File> {
    let mut dir = dest.try_clone()?;
    for part in path.parent().into_iter().flatten() {
        if let Err(error) = mkdirat(&dir, part, PRIVATE)
            && error != Errno::EXIST
        {
            return Err(error.into());
        }
        dir = openat(&dir, part, DIRECTORY, Mode::empty())?.into();
    }
    Ok(dir)
}

pub(super) fn copy(settings: &Settings, root: &File, dest: &File, progress: &mut Progress<'_>) -> Result<()> {
    let ignored = |file: &Taken| matches!(file.left_out, Some(CopyExclusion::Ignored | CopyExclusion::Generated));
    let left_out = taken(root, &settings.guards, progress)?;
    let left_out: Vec<_> = left_out.into_iter().filter(ignored).collect();
    let comes_along = |guard: &&PathBuf| left_out.iter().any(|file| guard.starts_with(&file.path));
    let guards = settings.guards.iter().filter(comes_along);
    for path in settings.files.iter().chain(guards).collect::<BTreeSet<_>>() {
        let is_guard = settings.guards.contains(path);
        let (file, meta) = match look(root, path)? {
            Found::File(file, meta) => (file, meta),
            Found::Other if is_guard => continue,
            _ => return Err(changed()),
        };
        if is_guard && !matches!(look(dest, path)?, Found::Missing) {
            continue;
        }
        let name = path.file_name().unwrap_or(OsStr::new(""));
        progress.seen.insert(path.clone(), Seen::file(&meta));
        copy_file(progress, path, file, &meta, &folder_for(dest, path)?, name)?;
    }
    Ok(())
}
