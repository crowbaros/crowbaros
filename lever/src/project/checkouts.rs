use std::path::{Path, PathBuf};

pub(crate) fn main_checkout(worktree: &Path) -> Option<PathBuf> {
    let marker = worktree.join(".git");
    if !marker.is_file() {
        return None;
    }
    let marker = std::fs::read_to_string(marker).ok()?;
    let own = worktree.join(marker.strip_prefix("gitdir: ")?.trim_end());
    let own = own.canonicalize().ok()?;
    let main = own.parent().filter(|folder| folder.ends_with(".git/worktrees"))?;
    Some(main.parent()?.parent()?.to_owned())
}

pub(crate) fn places_of(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let root = folder.ancestors().find(|at| at.join(".git").exists());
    let main = root.and_then(main_checkout);
    [Some(folder.to_owned()), root.map(Path::to_owned), main]
        .into_iter()
        .flatten()
}
