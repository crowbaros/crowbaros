use std::path::{Path, PathBuf};

pub(crate) fn without_dots(path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for part in path {
        if part != ".." {
            plain.push(part);
        } else if !plain.pop() {
            return None;
        }
    }
    Some(plain)
}

fn git_folder(checkout: &Path) -> Option<PathBuf> {
    let marker = checkout.join(".git");
    if !marker.is_file() {
        return None;
    }
    let marker = std::fs::read_to_string(marker).ok()?;
    Some(checkout.join(marker.strip_prefix("gitdir: ")?.trim_end()))
}

fn shared_git(own: &Path) -> Option<&Path> {
    own.parent().filter(|folder| folder.ends_with("worktrees"))?.parent()
}

fn checkout_with(git: &Path) -> Option<&Path> {
    git.parent().filter(|_| git.ends_with(".git"))
}

pub(crate) fn main_checkout(worktree: &Path) -> Option<PathBuf> {
    let own = git_folder(worktree)?.canonicalize().ok()?;
    checkout_with(shared_git(&own)?).map(Path::to_owned)
}

fn root_of(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|at| at.join(".git").exists())
}

pub(crate) fn places_of(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let root = root_of(folder);
    let main = root.and_then(main_checkout);
    [Some(folder.to_owned()), root.map(Path::to_owned), main]
        .into_iter()
        .flatten()
}

pub(crate) fn shared_places_of(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let own = root_of(folder).and_then(git_folder);
    let spellings = own.map(|own| [without_dots(&own), own.canonicalize().ok()]);
    spellings.into_iter().flatten().flatten().filter_map(|own| {
        let shared = shared_git(&own)?;
        Some(checkout_with(shared).unwrap_or(shared).to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_worktree_belongs_to_the_folder_that_holds_its_git_folder_and_to_a_bare_one_itself() {
        let made = std::env::temp_dir().join(format!("lever-checkouts-{}", crate::sys::random_hex(8)));
        fs::create_dir(&made).unwrap();
        let root = made.canonicalize().unwrap();
        fs::create_dir(root.join("main")).unwrap();
        symlink(root.join("main"), root.join("alias")).unwrap();
        for (at, (git, places, checkout)) in [
            ("main/.git", vec!["main"], Some("main")),
            ("alias/.git", vec!["alias", "main"], Some("main")),
            ("repo.git", vec!["repo.git"], None),
            ("proj/.bare", vec!["proj/.bare"], None),
            ("main/.git/modules/sub", vec!["main/.git/modules/sub"], None),
        ]
        .into_iter()
        .enumerate()
        {
            for (before, name) in [(format!("{}/", root.display()), "full"), ("../".into(), "relative")] {
                let tree = root.join(format!("{name}-{at}"));
                let own = format!("{git}/worktrees/{name}-{at}");
                fs::create_dir_all(root.join(&own)).unwrap();
                fs::create_dir_all(tree.join("part")).unwrap();
                fs::write(tree.join(".git"), format!("gitdir: {before}{own}\n")).unwrap();
                let expected: BTreeSet<_> = places.iter().map(|place| root.join(place)).collect();
                for folder in [&tree, &tree.join("part")] {
                    assert_eq!(shared_places_of(folder).collect::<BTreeSet<_>>(), expected, "{own}");
                    let checkout = checkout.map(|place| root.join(place));
                    let own = [folder.clone(), tree.clone()].into_iter().chain(checkout);
                    assert_eq!(places_of(folder).collect::<Vec<_>>(), own.collect::<Vec<_>>());
                }
            }
        }
        let inner = root.join("main/sub");
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        for folder in [&inner, &root.join("main"), &root] {
            assert_eq!(shared_places_of(folder).count(), 0, "{folder:?}");
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
