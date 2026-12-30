mod files;
mod git;
mod giver;
mod guards;
mod limits;
pub(crate) mod removal;
mod rules;
mod saved;
mod seen;
mod settings;
mod stage;
#[cfg(test)]
mod tests;
pub(crate) mod version;
mod watch;

use super::ProjectError;
use super::entries::{Ignores, excluded_name};
use crate::observation::Observation;
use crowbar_fs::open_dir_beneath_nofollow;
use crowbar_protocol::lever::{
    CopyExclusion, CopyExclusions, CopyFolder, CopyStart, CopyUser, CreateProjectCopy, DirectoryIdentity, LaunchCopy,
    ProjectCopy, ProjectCopyStatus, UpdateProject,
};
pub(crate) use git::review::{Review, update};
pub(super) use git::{head, info_exclude, read_start, starts, tracked};
use git2::Oid;
pub use guards::texts_in;
use rustix::fs::FileType;
pub(crate) use saved::{ReadSaved, unavailable};
pub(super) use saved::{SavedBook, SavedFile, SavedFiles};
use seen::Seen;
pub use settings::{PersonSettings, SettingsAbove, SettingsFiles};
pub(super) use stage::present;
#[cfg(test)]
pub(crate) use stage::set_aside_with;
pub(crate) use stage::{Leftover, SetAside, leftovers, set_aside};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, Metadata};
use std::io;
use std::ops::Bound::{Excluded, Unbounded};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use watch::RuleWatch;

pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(120);
pub(crate) const INTERRUPTED_UPDATE: &str =
    "A review update was interrupted. Keep this copy for inspection and start a fresh child in a new copy.";
pub(crate) const TIMEOUT: &str = "The copy took more than two minutes. Try again or choose another place to work.";
pub(crate) const BRANCH_TAKEN: &str = "Another copy already uses this branch. Choose a different name.";
pub(crate) const SHOW_CHANGES: &str = concat!(
    r#"(d=$(mktemp -d) && trap 'rm -rf -- "$d"' EXIT && "#,
    r#"export GIT_INDEX_FILE="$d/index" && "#,
    "git read-tree $(git rev-parse -q --verify HEAD) lever-start && ",
    "git update-index -q --refresh && ",
    r#"git ls-files -moz --exclude-standard --exclude="${d##*/}/" >"$d/new" && "#,
    r#"export GIT_OBJECT_DIRECTORY="$d" && "#,
    r#"{ test ! -s "$d/new" || git --literal-pathspecs add --ignore-errors "#,
    r#"--pathspec-from-file="$d/new" --pathspec-file-nul; "#,
    "GIT_ALTERNATE_OBJECT_DIRECTORIES=.git/objects git diff --cached lever-start; })",
);
const NO_SPACE: &str =
    "There is not enough free space for this copy. Free some space and try again, or choose another place to work.";
const TRIES: usize = 3;
const EXAMPLES: usize = 3;
const NAMED_EXAMPLES: usize = 16;
const MAX_ENTRIES: usize = 150_000;
const MAX_DEPTH: usize = 64;
const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
const MAX_PATH: usize = 4096;
const MAX_BLOB: usize = 64 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 32 * 1024 * 1024;

type Result<T> = std::result::Result<T, ProjectError>;

pub(crate) struct CopySource {
    pub(crate) project: CopyFolder,
    pub(crate) managed: Option<Box<ProjectCopy>>,
    pub(crate) saved: Option<ReadSaved>,
    pub(crate) task: Option<CopyTask>,
}

pub(crate) struct PreparedCopy {
    pub(crate) copy: Box<ProjectCopy>,
    pub(crate) paths: Option<[u8; 32]>,
}

pub(crate) struct CopyTask {
    pub(crate) parent: String,
    pub(crate) from: CopyFolder,
    pub(crate) harness: String,
    pub(crate) settings: SettingsFiles,
    pub(crate) person: PersonSettings,
    pub(crate) acts_freely: bool,
    pub(crate) lever_settings: Option<PathBuf>,
}

impl CopyTask {
    fn observe(&self) -> Observation {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        Observation::take(
            Path::new(&self.from.path),
            self.lever_settings.as_deref(),
            now.as_secs() as i64,
        )
    }
}

impl From<CopyFolder> for CopySource {
    fn from(project: CopyFolder) -> Self {
        Self {
            project,
            managed: None,
            saved: None,
            task: None,
        }
    }
}

impl CopySource {
    pub(crate) fn read(&self) -> &CopyFolder {
        self.managed.as_ref().map_or(&self.project, |copy| &copy.working)
    }

    fn givers(&self) -> Vec<CopyFolder> {
        let Some(task) = &self.task else {
            return Vec::new();
        };
        let mut from = self.managed.as_ref().map_or_else(Vec::new, |copy| copy.from.clone());
        from.push(task.from.clone());
        from
    }

    fn verify(&self) -> Result<File> {
        let folder = verify(&self.project)?;
        if let Some(task) = &self.task {
            verify(&task.from)?;
        }
        self.managed.as_ref().map_or(Ok(folder), |copy| verify(&copy.working))
    }
}

pub(crate) enum CopyPlan {
    New { source: CopyFolder, state: PathBuf },
    Existing(Box<ProjectCopy>),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CopyPage {
    pub(crate) copies: Vec<ProjectCopy>,
    pub(crate) before: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CopyLimits {
    revision: u64,
    allowed: Option<Vec<String>>,
}

impl CopyLimits {
    pub(crate) fn new(revision: u64, allowed: Option<Vec<String>>) -> Self {
        Self { revision, allowed }
    }

    pub(crate) fn unchecked() -> ProjectError {
        ProjectError::Filesystem(
            "Lever could not check which harnesses this copy allows. Check the project’s folders and try again.".into(),
        )
    }

    pub(crate) fn permits(&self, revision: u64, instance: &str) -> Result<bool> {
        if self.revision != revision {
            return Err(Self::unchecked());
        }
        let named = |ids: &Vec<String>| ids.iter().any(|id| id == instance);
        Ok(self.allowed.as_ref().is_none_or(named))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CopyUse {
    pub(crate) used_by: Option<CopyUser>,
    pub(crate) held: bool,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn failure(message: &str) -> ProjectError {
    ProjectError::Filesystem(message.into())
}

impl From<io::Error> for ProjectError {
    fn from(error: io::Error) -> Self {
        Self::Filesystem(match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => NO_SPACE.into(),
            _ => format!("Could not prepare the project copy. {error}"),
        })
    }
}

impl From<rustix::io::Errno> for ProjectError {
    fn from(error: rustix::io::Errno) -> Self {
        io::Error::from(error).into()
    }
}

fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.contains(char::is_control)
}

fn shown(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|name| text(name, 512) && !name.contains(UpdateProject::unsafe_character))
}

pub(super) fn relative(path: &str) -> bool {
    text(path, MAX_PATH) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

pub(crate) fn valid_id(value: &str) -> bool {
    text(value, 128)
}

pub(crate) fn launch_start(options: &LaunchCopy) -> Result<CopyStart> {
    if let Some(CopyStart::RecoveryPoint(point)) = &options.start {
        check_point(point, options.compare_with.is_some())?;
    }
    match (&options.start, options.base_ref.as_deref(), options.start_from_origin) {
        (start, None, false) => Ok(start.clone().unwrap_or_default()),
        (None, None, true) => Ok(CopyStart::RemoteDefault),
        (None, Some(reference), false) => {
            if reference == "HEAD" || (reference.len() == 40 && reference.bytes().all(|b| b.is_ascii_hexdigit())) {
                Ok(CopyStart::Revision(reference.into()))
            } else {
                Ok(CopyStart::Branch(
                    reference.strip_prefix("refs/heads/").unwrap_or(reference).into(),
                ))
            }
        }
        _ => Err(invalid(
            "Choose one starting point with start, base_ref or start_from_origin.",
        )),
    }
}

fn check_point(point: &crowbar_protocol::lever::RecoveryStart, comparing: bool) -> Result<()> {
    if !point.valid() {
        return Err(invalid(
            "Choose a thread and a positive turn number for the recovery point.",
        ));
    }
    if comparing {
        return Err(invalid("Choose a recovery point without a comparison commit."));
    }
    Ok(())
}

pub(crate) fn validate(request: &CreateProjectCopy) -> Result<()> {
    if !valid_id(&request.project)
        || !valid_id(&request.key)
        || request
            .folder
            .as_deref()
            .is_some_and(|p| !text(p, MAX_PATH) || !Path::new(p).is_absolute())
    {
        return Err(invalid(
            "Choose a project, a registered folder and a request key of up to 128 bytes.",
        ));
    }
    if let CopyStart::RecoveryPoint(point) = &request.start {
        check_point(point, request.compare_with.is_some())?;
    }
    if request.branch.as_deref().is_some_and(|b| !text(b, 200))
        || matches!(&request.start, CopyStart::Branch(b) | CopyStart::Revision(b) if !text(b,200))
    {
        return Err(invalid("Use a branch or revision name of up to 200 bytes."));
    }
    if request
        .compare_with
        .as_deref()
        .is_some_and(|id| id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid(
            "Give compare_with as a full commit ID, such as the one git merge-base main HEAD prints.",
        ));
    }
    if request.exclude.len() > 32
        || request.exclude.iter().any(|p| !relative(p))
        || request.exclude.iter().map(String::len).sum::<usize>() > MAX_PATH
    {
        return Err(invalid(
            "Exclude up to 32 relative paths (4 KiB in total) without dot or parent components.",
        ));
    }
    Ok(())
}

fn identity(folder: &File) -> io::Result<String> {
    DirectoryIdentity::of(folder).map(|identity| identity.0)
}

fn open_folder(path: &Path) -> io::Result<File> {
    let relative = path.strip_prefix("/").map_err(io::Error::other)?;
    open_dir_beneath_nofollow(Path::new("/"), relative)
}

pub(crate) fn verify(folder: &CopyFolder) -> Result<File> {
    let check = || -> io::Result<File> {
        let file = open_folder(Path::new(&folder.path))?;
        if folder.identity != identity(&file)? {
            return Err(io::Error::other("folder identity changed"));
        }
        Ok(file)
    };
    check().map_err(|_| {
        failure(&format!(
            "The folder is missing or was replaced. Check {}.",
            folder.path
        ))
    })
}

pub(crate) fn inspect(copy: ProjectCopy, taken: CopyUse) -> ProjectCopyStatus {
    ProjectCopyStatus {
        source_available: verify(&copy.source).is_ok(),
        working_available: verify(&copy.working).is_ok(),
        used_by: taken.used_by,
        held: taken.held,
        copy,
    }
}

pub(crate) fn used_through_alias(copy: &ProjectCopy, paths: &BTreeSet<String>) -> bool {
    paths.iter().any(|path| {
        Path::new(path)
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&copy.working.path))
    })
}

fn confirm_selection(
    selection: saved::Selection<'_>,
    source: &CopyFolder,
    read: Option<&ReadSaved>,
    stage: &File,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let files = read.ok_or_else(unavailable)?(&progress.request.project, source)?;
    progress.check()?;
    let root = verify(source)?;
    progress.watch = Some(RuleWatch::new(&root)?);
    if let Some(branch) = selection.branch() {
        git::saved_source(Path::new(&source.path), branch, progress)?;
    }
    selection.confirm(&root, &files, stage, progress)
}

fn confirm_saved(copy: &ProjectCopy, stage: &File, read: Option<&ReadSaved>, deadline: Instant) -> Result<RuleWatch> {
    let request = CreateProjectCopy {
        project: copy.project.clone(),
        folder: Some(copy.source.path.clone()),
        key: copy.key.clone(),
        start: copy.start.clone(),
        exclude: copy.requested_exclusions.clone(),
        branch: copy.git.as_ref().map(|git| git.branch.clone()),
        compare_with: None,
    };
    let cancel = AtomicBool::new(false);
    let mut progress = Progress::new(&request, None, &cancel, deadline);
    confirm_selection(
        saved::Selection::Recorded(copy),
        &copy.source,
        read,
        stage,
        &mut progress,
    )?;
    progress.watch.ok_or_else(unavailable)
}

fn confirm_rules<T>(
    guard: Option<&(T, RuleWatch)>,
    source: impl FnOnce() -> Result<File>,
    check: impl Fn() -> Result<()>,
) -> Result<()> {
    if let Some((_, rules)) = guard {
        source()?;
        rules.confirm(check)?;
    }
    Ok(())
}

fn publish_recorded<T>(
    copy: &ProjectCopy,
    deadline: Instant,
    saved: Option<&ReadSaved>,
    permit: impl FnOnce() -> Result<T>,
    now: impl Fn() -> Instant,
    sync_state: impl FnOnce(File) -> rustix::io::Result<()>,
) -> Result<()> {
    let check_deadline = || {
        if now() >= deadline {
            return Err(failure(super::FOLDER_TIMEOUT));
        }
        Ok(())
    };
    check_deadline()?;
    let mut stage = stage::Stage::reopen(copy)?;
    let state = Path::new(&copy.working.path)
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| failure("Missing Lever state folder."))?;
    sync_state(open_folder(state)?)?;
    stage.publish(
        check_deadline,
        |path, directory| {
            let watch = matches!(copy.start, CopyStart::RecoveryPoint(_))
                .then(|| confirm_saved(copy, directory, saved, deadline))
                .transpose()?;
            if let Some(git) = &copy.git {
                git::verify_branch(path, &git.branch)?;
            }
            verify(&copy.source)?;
            watch.map(|rules| Ok((permit()?, rules))).transpose()
        },
        |guard| confirm_rules(guard.as_ref(), || verify(&copy.source), check_deadline),
    )
}

pub(crate) fn prepared_folder(copy: &ProjectCopy) -> Result<CopyFolder> {
    let stage = stage::Stage::reopen(copy)?;
    Ok(CopyFolder {
        path: stage.staging_path().to_string_lossy().into_owned(),
        identity: copy.working.identity.clone(),
    })
}

pub(crate) fn recover<T>(
    copy: &ProjectCopy,
    deadline: Instant,
    saved: Option<&ReadSaved>,
    permit: impl FnOnce() -> Result<T>,
) -> Result<()> {
    let path = Path::new(&copy.working.path);
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        && let Err(error) = publish_recorded(copy, deadline, saved, permit, Instant::now, rustix::fs::syncfs)
        && verify(&copy.working).is_err()
    {
        return Err(error);
    }
    Ok(())
}

pub(crate) fn verify_launch(copy: &ProjectCopy) -> Result<()> {
    verify_destination(
        &copy.source,
        &copy.working,
        copy.git.as_ref().map(|git| git.branch.as_str()),
    )
}

pub(crate) fn verify_destination(source: &CopyFolder, working: &CopyFolder, branch: Option<&str>) -> Result<()> {
    verify(source)?;
    verify(working)?;
    if let Some(branch) = branch {
        git::verify_branch(Path::new(&working.path), branch)?;
    }
    Ok(())
}

fn check_places(source: &CopySource, state: &Path, progress: &Progress<'_>) -> Result<()> {
    let path = Path::new(&source.project.path);
    if path.starts_with(state)
        || state.starts_with(path)
        || std::env::home_dir().as_deref() == Some(path)
        || path.ancestors().any(|part| {
            matches!(
                progress.reason(part),
                Some(CopyExclusion::GitMetadata | CopyExclusion::Sensitive)
            )
        })
    {
        return Err(invalid(
            "Choose a folder separate from home, Git metadata, sensitive files and Lever's state.",
        ));
    }
    let published = |managed: &ProjectCopy| {
        let path = Path::new(&managed.working.path);
        managed.source == source.project
            && path.parent() == Some(&state.join("copies"))
            && path
                .file_name()
                .is_some_and(|name| !name.as_encoded_bytes().starts_with(b"."))
    };
    let inside = |task: &CopyTask| Path::new(&task.from.path).starts_with(&source.read().path);
    if !source.managed.as_deref().is_none_or(published) || !source.task.as_ref().is_none_or(inside) {
        return Err(invalid(
            "Choose a published copy of this project, or a folder inside it.",
        ));
    }
    Ok(())
}

pub(crate) fn create<P: FnOnce() -> Result<T>, T>(
    request: &CreateProjectCopy,
    source: impl Into<CopySource>,
    state: &Path,
    cancel: &AtomicBool,
    deadline: Instant,
    changed: &OnceLock<ProjectError>,
    save: impl FnOnce(PreparedCopy) -> Result<P>,
) -> Result<Option<Observation>> {
    let source = source.into();
    let made = make(
        request,
        &source,
        state,
        (cancel, deadline),
        changed,
        save,
        rustix::fs::syncfs,
    );
    made.map_err(|error| match changed.get() {
        Some(changed) if error == failure(TIMEOUT) => changed.clone(),
        _ => error,
    })
}

fn make<P: FnOnce() -> Result<T>, T>(
    request: &CreateProjectCopy,
    source: &CopySource,
    state: &Path,
    (cancel, deadline): (&AtomicBool, Instant),
    changed: &OnceLock<ProjectError>,
    save: impl FnOnce(PreparedCopy) -> Result<P>,
    sync_state: impl FnOnce(File) -> rustix::io::Result<()>,
) -> Result<Option<Observation>> {
    let state = std::path::absolute(state)?;
    let mut tries = 0;
    let ((mut stage, copy, read), paths) = loop {
        let mut progress = Progress::new(request, source.task.as_ref(), cancel, deadline);
        tries += 1;
        match prepare(source, &state, &mut progress) {
            Err(ProjectError::SourceChanged(_)) => {
                let error = changed.get_or_init(|| kept_changing(source.read(), &request.start));
                if tries >= TRIES {
                    return Err(error.clone());
                }
            }
            prepared => break (prepared?, progress.prepared_paths),
        }
    };
    let database_folder = open_folder(&state)?;
    check(cancel, deadline)?;
    let selection = if matches!(request.start, CopyStart::RecoveryPoint(_)) {
        Some(saved::Selection::New {
            paths: paths.ok_or_else(unavailable)?,
            branch: copy.git.as_ref().map(|git| git.branch.clone()),
        })
    } else {
        None
    };
    let permit = save(PreparedCopy {
        copy: Box::new(copy),
        paths,
    })?;
    stage.recorded();
    check(cancel, deadline)?;
    sync_state(database_folder)?;
    stage.publish(
        || check(cancel, deadline),
        |_, directory| {
            let Some(selection) = selection else {
                return source.verify().map(|_| None);
            };
            let mut progress = Progress::new(request, source.task.as_ref(), cancel, deadline);
            confirm_selection(
                selection,
                source.read(),
                source.saved.as_ref(),
                directory,
                &mut progress,
            )?;
            if source.task.is_some() {
                let root = source.verify()?;
                let copies = state.join("copies");
                let settings = settings::found(&root, source, &copies, &mut progress)?;
                progress.kept = settings.kept().cloned().collect();
                settings::confirm(&settings, &root, source, &copies, directory, &mut progress)?;
                giver::check_repository(source)?;
                giver::check_folder(&root, source, directory, &mut progress)?;
            }
            let watch = progress.watch.take().ok_or_else(unavailable)?;
            drop(progress);
            source.verify()?;
            check(cancel, deadline)?;
            Ok(Some((permit()?, watch)))
        },
        |guard| confirm_rules(guard.as_ref(), || source.verify(), || check(cancel, deadline)),
    )?;
    Ok(read)
}

fn check(cancel: &AtomicBool, deadline: Instant) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ProjectError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(failure(TIMEOUT));
    }
    Ok(())
}

fn kept_changing(folder: &CopyFolder, start: &CopyStart) -> ProjectError {
    let commit = if *start == CopyStart::Current && Path::new(&folder.path).join(".git").exists() {
        ", or start the copy from a commit"
    } else {
        ""
    };
    ProjectError::SourceChanged(format!(
        "Files in {} kept changing while Lever copied them. Try again when that work ends{commit}.",
        shown(Path::new(&folder.path)).unwrap_or("this folder")
    ))
}

fn prepare(
    source: &CopySource,
    state: &Path,
    progress: &mut Progress<'_>,
) -> Result<(stage::Stage, ProjectCopy, Option<Observation>)> {
    progress.check()?;
    let root = source.verify()?;
    check_places(source, state, progress)?;
    giver::check_repository(source)?;
    let read = source.task.as_ref().map(CopyTask::observe);
    let request = progress.request;
    let copies = state.join("copies");
    let settings = settings::found(&root, source, &copies, progress)?;
    progress.kept = settings.kept().cloned().collect();
    let id = format!("c-{}", crate::sys::random_hex(12));
    let mut stage = stage::Stage::new(state, &id)?;
    let git = git::prepare(&root, source, &settings, &stage.directory, &id, progress)?;
    if git.is_none() {
        if matches!(request.start, CopyStart::RecoveryPoint(_)) {
            saved::write(source, &root, &stage.directory, None, progress)?;
        } else {
            files::copy_current(&root, &stage.directory, None, progress)?;
            seen::confirm(&root, progress)?;
        }
    }
    settings::confirm(&settings, &root, source, &copies, &stage.directory, progress)?;
    giver::check_repository(source)?;
    giver::check_folder(&root, source, &stage.directory, progress)?;
    progress.check()?;
    rustix::fs::syncfs(&stage.directory)?;
    progress.check()?;
    source.verify()?;
    stage.prepared()?;
    let copy = ProjectCopy {
        id,
        project: request.project.clone(),
        key: request.key.clone(),
        source: source.project.clone(),
        from: source.givers(),
        working: stage.working.clone(),
        start: request.start.clone(),
        git,
        created_at: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
        files: progress.files,
        bytes: progress.bytes,
        requested_exclusions: request.exclude.clone(),
        exclusions: progress.exclusions(),
    };
    Ok((stage, copy, read))
}

fn below<V>(paths: &BTreeMap<PathBuf, V>, path: &Path, kind: FileType) -> bool {
    if kind != FileType::Directory {
        return paths.contains_key(path);
    }
    paths
        .range::<Path, _>((Excluded(path), Unbounded))
        .next()
        .is_some_and(|(p, _)| p.starts_with(path))
}

struct Committed {
    id: Oid,
    executable: bool,
}

struct Written {
    path: PathBuf,
    executable: bool,
    bytes: u64,
    known: Option<Oid>,
}

#[derive(Default)]
struct Visited {
    entries: usize,
    path_bytes: usize,
}

impl Visited {
    fn visit(&mut self, path: &Path) -> Result<()> {
        self.entries += 1;
        self.path_bytes += path.as_os_str().len();
        if self.entries > MAX_ENTRIES
            || self.path_bytes > MAX_PATH_BYTES
            || path.components().count() > MAX_DEPTH
            || path.as_os_str().len() > MAX_PATH
        {
            return Err(failure(
                "This folder has too many entries or is too deep to copy. Choose another place to work.",
            ));
        }
        Ok(())
    }
}

struct Progress<'a> {
    request: &'a CreateProjectCopy,
    task: Option<&'a CopyTask>,
    cancel: &'a AtomicBool,
    deadline: Instant,
    visited: Visited,
    files: u64,
    bytes: u64,
    remaining: u64,
    excluded: BTreeMap<CopyExclusion, BTreeSet<PathBuf>>,
    omissions: BTreeMap<CopyExclusion, u64>,
    tracked: BTreeMap<PathBuf, Option<git::Indexed>>,
    committed: BTreeMap<PathBuf, Committed>,
    submodules: BTreeSet<PathBuf>,
    seen: BTreeMap<PathBuf, Seen>,
    kept: BTreeSet<PathBuf>,
    written: Vec<Written>,
    prepared_paths: Option<[u8; 32]>,
    watch: Option<RuleWatch>,
    info_exclude: Option<String>,
    ignores: Ignores,
    has_own_git: bool,
    ignores_modes: bool,
    knows_tracked: bool,
}

impl<'a> Progress<'a> {
    fn new(
        request: &'a CreateProjectCopy,
        task: Option<&'a CopyTask>,
        cancel: &'a AtomicBool,
        deadline: Instant,
    ) -> Self {
        Self {
            request,
            task,
            cancel,
            deadline,
            visited: Visited::default(),
            files: 0,
            bytes: 0,
            remaining: MAX_BYTES,
            excluded: BTreeMap::new(),
            omissions: BTreeMap::new(),
            tracked: BTreeMap::new(),
            committed: BTreeMap::new(),
            submodules: BTreeSet::new(),
            seen: BTreeMap::new(),
            kept: BTreeSet::new(),
            written: Vec::new(),
            prepared_paths: None,
            watch: None,
            info_exclude: None,
            ignores: Ignores::default(),
            has_own_git: false,
            ignores_modes: false,
            knows_tracked: true,
        }
    }

    fn check(&self) -> Result<()> {
        check(self.cancel, self.deadline)
    }

    fn unedited(&self, path: &Path, meta: &Metadata) -> Option<Oid> {
        self.tracked.get(path)?.as_ref()?.unedited(meta)
    }

    fn is_setting(&self, path: &Path) -> bool {
        self.task
            .is_some_and(|task| task.settings.names.iter().any(|name| path.starts_with(name)))
    }

    fn wrote(&mut self, path: &Path, executable: bool, bytes: u64, known: Option<Oid>) {
        self.files += 1;
        self.bytes += bytes;
        self.written.push(Written {
            path: path.to_owned(),
            executable,
            bytes,
            known,
        });
    }

    fn visit(&mut self, path: &Path) -> Result<()> {
        self.check()?;
        self.visited.visit(path)
    }

    fn charge(&mut self, size: u64) -> Result<()> {
        if size > MAX_FILE || size > self.remaining {
            return Err(failure(
                "This copy exceeds the 1 GiB file or 4 GiB total limit. Choose another place to work.",
            ));
        }
        self.remaining -= size;
        Ok(())
    }

    fn skip(&mut self, path: &Path, why: CopyExclusion) {
        if self.has_own_git && path == Path::new(".git") {
            return;
        }
        self.excluded.entry(why).or_default().insert(path.to_owned());
    }

    fn left_out(&self, path: &Path) -> Option<CopyExclusion> {
        self.reason(path)
            .filter(|reason| !matches!(reason, CopyExclusion::Sensitive | CopyExclusion::Generated))
    }

    fn reason(&self, path: &Path) -> Option<CopyExclusion> {
        let exclusion = excluded_name(path);
        if exclusion == Some(CopyExclusion::GitMetadata) {
            exclusion
        } else if self.request.exclude.iter().any(|p| path == Path::new(p)) {
            Some(CopyExclusion::Requested)
        } else if self.submodules.contains(path) {
            Some(CopyExclusion::Submodule)
        } else {
            exclusion
        }
    }

    fn exclusions(&self) -> Vec<CopyExclusions> {
        let mut counts = self.omissions.clone();
        for (&reason, paths) in &self.excluded {
            *counts.entry(reason).or_default() += paths.len() as u64;
        }
        counts
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(&reason, &count)| CopyExclusions {
                reason,
                count,
                examples: self
                    .excluded
                    .get(&reason)
                    .into_iter()
                    .flatten()
                    .filter_map(|path| shown(path))
                    .take(match reason {
                        CopyExclusion::SensitiveEdit | CopyExclusion::Uncompared => NAMED_EXAMPLES,
                        _ => EXAMPLES,
                    })
                    .map(str::to_owned)
                    .collect(),
            })
            .collect()
    }
}
