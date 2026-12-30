use super::guards::names_in;
use super::settings::{Found, between, has_git, look};
use super::{CopySource, CopyStart, File, Path, Progress, Result, failure, shown};

fn named(path: &Path) -> &str {
    shown(path).unwrap_or("a folder below it")
}

pub(super) fn check_repository(source: &CopySource) -> Result<()> {
    let Some(task) = &source.task else {
        return Ok(());
    };
    let root = Path::new(&source.read().path);
    let mut folders = between(source.read(), &task.from).map(|folder| root.join(folder));
    let Some(repository) = folders.find(|folder| has_git(folder)) else {
        return Ok(());
    };
    Err(failure(&format!(
        "This thread works in {}, and a copy of {} leaves out the Git repository in {repository}. Work in the folder, or ask the person to add {repository} as a project.",
        named(Path::new(&task.from.path)),
        named(root),
        repository = named(&repository)
    )))
}

pub(super) fn check_folder(root: &File, source: &CopySource, dest: &File, progress: &mut Progress<'_>) -> Result<()> {
    let Some(task) = &source.task else {
        return Ok(());
    };
    let Some(folder) = between(source.read(), &task.from).next() else {
        return Ok(());
    };
    let is_empty = |of: &File| -> Result<Option<bool>> {
        Ok(match look(of, folder)? {
            Found::Folder(dir) => Some(names_in(&dir)?.is_empty()),
            _ => None,
        })
    };
    let copied = is_empty(dest)?;
    if copied == Some(true)
        && let Some(watch) = &mut progress.watch
    {
        watch.target(Path::new(&task.from.path))?;
    }
    if copied == Some(false) || copied.is_some() && is_empty(root)? == Some(true) {
        return Ok(());
    }
    let request = progress.request;
    let advice = if request.exclude.iter().any(|path| folder.starts_with(path)) {
        "Take it out of exclude."
    } else if request.start != CopyStart::Current {
        "Leave out start."
    } else {
        "Work in the folder, or ask the person to add it as a project."
    };
    Err(failure(&format!(
        "This thread works in {}, which this copy of {} would leave out. {advice}",
        named(Path::new(&task.from.path)),
        named(Path::new(&source.read().path))
    )))
}
