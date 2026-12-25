// SPDX-License-Identifier: MIT
//! Whether a program XBPS knows nothing of uses a Void package.
//!
//! XBPS counts what its own packages need. CrowbarOS's programs and vendor apps
//! are plain files, so a package only they use looks unused to it. Before an
//! update removes such a package, the root helper looks for a use in the
//! system's files and the vendor-app installer in the apps'. Both look here, so
//! they agree on what a use is.
//!
//! A use is the name of one of the package's programs or libraries anywhere in
//! a file. That finds a library a program links to, one it opens while it runs,
//! and a program it starts, in a binary and in a script alike. It can find too
//! much, never too little of those.

use crate::root_helper::is_valid_xbps_package_name;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const READ_AT_ONCE: usize = 256 * 1024;
const QUERIES_AT_ONCE: usize = 8;
const PROGRAM_FOLDERS: [&str; 3] = ["/usr/bin/", "/usr/sbin/", "/usr/libexec/"];

/// The name and the version of a package from `<name>-<version>`, or `None`
/// when that is no package's.
pub fn split_package(identifier: &str) -> Option<(&str, &str)> {
    identifier
        .rsplit_once('-')
        .filter(|(name, version)| is_valid_xbps_package_name(name) && !version.is_empty())
}

/// The files an installed package holds, and the names a use of it goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageFiles {
    paths: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl PackageFiles {
    /// Reads what `xbps-query -f` and `xbps-query -p alternatives` print for
    /// one package. A program also goes by the name of each alternative that
    /// leads to it: Void's `awk` is a link to `gawk`'s program.
    pub fn parse(files: &str, alternatives: &str) -> Self {
        let paths: BTreeSet<String> = files
            .lines()
            .map(|line| line.split_once(" -> ").map_or(line, |(link, _)| link))
            .filter(|path| path.starts_with('/'))
            .map(str::to_string)
            .collect();
        let names = paths
            .iter()
            .filter(|path| is_a_program(path) || is_a_library(path))
            .map(String::as_str)
            .chain(alternatives.lines().filter_map(|line| {
                let (link, target) = line.trim().split_once(":/")?;
                is_a_program(&format!("/{target}")).then_some(link)
            }))
            .map(last_part)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        Self { paths, names }
    }

    /// Whether the file or link at `path` is the package's own.
    pub fn holds(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    /// Whether anything in `folder` is the package's own.
    pub fn holds_beneath(&self, folder: &str) -> bool {
        let folder = format!("{}/", folder.trim_end_matches('/'));
        self.paths
            .range(folder.clone()..)
            .next()
            .is_some_and(|path| path.starts_with(&folder))
    }

    /// Whether the package holds a library.
    pub fn has_library(&self) -> bool {
        self.paths.iter().any(|path| is_a_library(path))
    }
}

fn is_a_program(path: &str) -> bool {
    PROGRAM_FOLDERS.iter().any(|folder| path.starts_with(folder))
}

fn is_a_library(path: &str) -> bool {
    path.starts_with("/usr/lib") && last_part(path).contains(".so")
}

fn last_part(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Reads the files of each of `packages`, by name. `query` answers what
/// `xbps-query` prints for the arguments it is given, and is asked for a few
/// packages at a time.
pub fn read_packages<E: Send>(
    packages: &[String],
    query: &(dyn Fn(&[&str]) -> Result<String, E> + Sync),
) -> Result<BTreeMap<String, PackageFiles>, E> {
    let read = |package: &String| {
        let files = query(&["-f", package])?;
        let alternatives = query(&["-p", "alternatives", package])?;
        Ok((package.clone(), PackageFiles::parse(&files, &alternatives)))
    };
    std::thread::scope(|scope| {
        let parts: Vec<_> = packages
            .chunks(packages.len().div_ceil(QUERIES_AT_ONCE).max(1))
            .map(|part| scope.spawn(move || part.iter().map(read).collect::<Result<Vec<_>, E>>()))
            .collect();
        let mut all = BTreeMap::new();
        for part in parts {
            all.extend(part.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))?);
        }
        Ok(all)
    })
}

/// A search of files for the names of packages, which keeps the packages that
/// were named. A name of one letter is in almost any file, so it counts as
/// found from the start.
pub struct UseSearch<'a> {
    packages: Vec<(&'a str, &'a PackageFiles)>,
    is_used: Vec<bool>,
    names: Vec<(&'a [u8], usize)>,
    starts: Vec<u32>,
}

impl<'a> UseSearch<'a> {
    /// A search for the names of `packages`.
    pub fn new(packages: &'a BTreeMap<String, PackageFiles>) -> Self {
        let packages: Vec<_> = packages.iter().map(|(name, files)| (name.as_str(), files)).collect();
        let mut names: Vec<_> = packages
            .iter()
            .enumerate()
            .flat_map(|(package, (_, files))| files.names.iter().map(move |name| (name.as_bytes(), package)))
            .collect();
        names.sort_unstable();
        let mut search = Self {
            is_used: vec![false; packages.len()],
            packages,
            names,
            starts: Vec::new(),
        };
        let one_letter = search
            .names
            .iter()
            .filter(|(name, _)| name.len() == 1)
            .map(|(_, package)| *package)
            .collect();
        search.found(one_letter);
        search
    }

    /// The packages named so far.
    pub fn used(&self) -> BTreeSet<String> {
        self.packages
            .iter()
            .zip(&self.is_used)
            .filter(|(_, is_used)| **is_used)
            .map(|((name, _), _)| name.to_string())
            .collect()
    }

    /// Searches what `file` holds. When it is the file at `path` of a package,
    /// a name in it is no use of that package.
    pub fn read(&mut self, path: &str, mut file: impl Read) -> io::Result<()> {
        let longest = self.names.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
        let own: Vec<bool> = self.packages.iter().map(|(_, files)| files.holds(path)).collect();
        let mut bytes = vec![0; READ_AT_ONCE + longest];
        let mut len = 0;
        while !self.names.is_empty() {
            match file.read(&mut bytes[len..]) {
                Ok(0) => break,
                Ok(read) => len += read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            self.scan(&bytes[..len], &own);
            let kept = len.min(longest.saturating_sub(1));
            bytes.copy_within(len - kept..len, 0);
            len = kept;
        }
        Ok(())
    }

    /// Searches the file at `path`, or every file beneath it when it is a
    /// folder, but for `except`. The paths are those of a system whose root is
    /// `root`. A link is read as the path it holds and never followed. A path
    /// that is not there, or went meanwhile, is passed over.
    pub fn tree(&mut self, root: &Path, path: &Path, except: &[&str]) -> io::Result<()> {
        let mut left = vec![path.to_path_buf()];
        while let Some(path) = left.pop() {
            if self.names.is_empty() {
                return Ok(());
            }
            let shown = path.to_string_lossy();
            if except.contains(&shown.as_ref()) {
                continue;
            }
            let real = root.join(path.strip_prefix("/").unwrap_or(&path));
            match self.entry(&real, &shown) {
                Ok(within) => left.extend(within.into_iter().map(|name| path.join(name))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io::Error::new(e.kind(), format!("{shown}: {e}"))),
            }
        }
        Ok(())
    }

    fn entry(&mut self, real: &Path, shown: &str) -> io::Result<Vec<PathBuf>> {
        let kind = fs::symlink_metadata(real)?.file_type();
        if kind.is_dir() {
            return fs::read_dir(real)?
                .map(|entry| Ok(PathBuf::from(entry?.file_name())))
                .collect();
        }
        if kind.is_symlink() {
            self.read(shown, fs::read_link(real)?.as_os_str().as_bytes())?;
        } else if kind.is_file() {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(real)?;
            self.read(shown, file)?;
        }
        Ok(Vec::new())
    }

    fn scan(&mut self, bytes: &[u8], own: &[bool]) {
        let mut found = Vec::new();
        let starts = self.starts.as_slice();
        for (at, pair) in bytes.windows(2).enumerate() {
            let pair = usize::from(u16::from_be_bytes([pair[0], pair[1]]));
            let (from, to) = (starts[pair], starts[pair + 1]);
            if from == to {
                continue;
            }
            found.extend(
                self.names[from as usize..to as usize]
                    .iter()
                    .filter(|(name, package)| !own[*package] && bytes[at..].starts_with(name))
                    .map(|(_, package)| *package),
            );
        }
        self.found(found);
    }

    fn found(&mut self, packages: Vec<usize>) {
        if packages.is_empty() && !self.starts.is_empty() {
            return;
        }
        for package in packages {
            self.is_used[package] = true;
        }
        let is_used = &self.is_used;
        self.names.retain(|(_, package)| !is_used[*package]);
        self.starts = vec![0; usize::from(u16::MAX) + 2];
        for (name, _) in &self.names {
            self.starts[usize::from(u16::from_be_bytes([name[0], name[1]])) + 1] += 1;
        }
        let mut before = 0;
        for start in &mut self.starts {
            before += *start;
            *start = before;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::os::unix::fs::symlink;

    fn package(files: &[&str]) -> PackageFiles {
        PackageFiles::parse(&files.join("\n"), "")
    }

    fn packages(all: &[(&str, &[&str])]) -> BTreeMap<String, PackageFiles> {
        all.iter()
            .map(|(name, files)| (name.to_string(), package(files)))
            .collect()
    }

    fn named(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_package_goes_by_its_programs_its_libraries_and_the_alternatives_that_lead_to_them() {
        let gawk = PackageFiles::parse(
            "/etc/profile.d/gawk.sh\n/usr/bin/gawk\n/usr/lib/gawk/fork.so\n/usr/share/man/man1/gawk.1\n/usr/lib/libz.so.1 -> /usr/lib/libz.so.1.4\n",
            "alternatives:\n  awk:\n  \tawk:/usr/bin/gawk\n  \t/usr/bin/nawk:/usr/bin/gawk\n  \tawk.1:/usr/share/man/man1/gawk.1\n",
        );
        assert_eq!(gawk.names, named(&["awk", "fork.so", "gawk", "libz.so.1", "nawk"]));
        assert!(gawk.holds("/usr/lib/libz.so.1") && gawk.holds("/etc/profile.d/gawk.sh"));
        assert!(!gawk.holds("/usr/lib/libz.so.1.4"));
        assert!(gawk.has_library());
        assert!(!package(&["/usr/bin/gawk", "/usr/share/a.so"]).has_library());
        assert!(gawk.holds_beneath("/etc/profile.d") && gawk.holds_beneath("/etc/profile.d/"));
        assert!(!gawk.holds_beneath("/etc/profile"));
    }

    #[test]
    fn a_name_and_a_version_are_told_apart_at_the_last_hyphen() {
        assert_eq!(split_package("linux6.18-6.18.69_1"), Some(("linux6.18", "6.18.69_1")));
        assert_eq!(
            split_package("nvidia-libs-32bit-1_1"),
            Some(("nvidia-libs-32bit", "1_1"))
        );
        for other in ["", "tree", "tree-", "-1_1", "../x-1_1"] {
            assert_eq!(split_package(other), None, "{other}");
        }
    }

    #[test]
    fn every_package_is_read_and_a_query_that_fails_fails_them_all() {
        let all: Vec<String> = (0..20).map(|n| format!("p{n}")).collect();
        let query = |args: &[&str]| match args {
            ["-f", "p7"] => Err("p7 is broken"),
            ["-f", name] => Ok(format!("/usr/bin/{name}\n")),
            ["-p", "alternatives", name] => Ok(format!("  \tlink-{name}:/usr/bin/{name}\n")),
            _ => panic!("{args:?}"),
        };
        assert_eq!(read_packages(&all, &query), Err("p7 is broken"));
        let rest: Vec<String> = all.into_iter().filter(|name| name != "p7").collect();
        let read = read_packages(&rest, &query).unwrap();
        assert!(read.keys().eq(rest.iter().collect::<BTreeSet<_>>()));
        assert_eq!(read["p3"].names, named(&["link-p3", "p3"]));
        assert_eq!(read_packages(&[], &query), Ok(BTreeMap::new()));
    }

    #[test]
    fn a_tree_is_searched_through_its_links_but_not_beyond_them() {
        let root = tempfile::tempdir().unwrap();
        let at = |path: &str| root.path().join(path);
        for folder in ["etc/sub", "usr/local/bin", "elsewhere"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        fs::write(at("usr/local/bin/program"), b"\x7fELF\0libused.so.1\0").unwrap();
        fs::write(at("etc/ld.so.cache"), "libcached.so.1").unwrap();
        fs::write(at("etc/sub/own.conf"), "own other").unwrap();
        fs::write(at("elsewhere/file"), "beyond").unwrap();
        symlink("/usr/bin/linked", at("etc/link")).unwrap();
        symlink("../elsewhere", at("etc/out")).unwrap();
        symlink("nowhere", at("etc/broken")).unwrap();
        let all = packages(&[
            ("used", &["/usr/lib/libused.so.1"]),
            ("cached", &["/usr/lib/libcached.so.1"]),
            ("own", &["/usr/bin/own", "/etc/sub/own.conf"]),
            ("other", &["/usr/bin/other"]),
            ("linked", &["/usr/bin/linked"]),
            ("beyond", &["/usr/bin/beyond"]),
        ]);
        let mut search = UseSearch::new(&all);
        for path in ["/usr/local", "/etc", "/not/there"] {
            search
                .tree(root.path(), Path::new(path), &["/etc/ld.so.cache"])
                .unwrap();
        }
        assert_eq!(search.used(), named(&["linked", "other", "used"]));
    }

    #[test]
    fn a_file_that_cannot_be_read_fails_the_search_and_is_named() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("file"), "x").unwrap();
        let all = packages(&[("tool", &["/usr/bin/tool"])]);
        let error = UseSearch::new(&all)
            .tree(root.path(), Path::new("/file/within"), &[])
            .unwrap_err();
        assert!(error.to_string().starts_with("/file/within: "), "{error}");
    }

    struct InPieces<'a>(&'a [u8], usize);

    impl Read for InPieces<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let some = self.0.len().min(self.1).min(into.len());
            into[..some].copy_from_slice(&self.0[..some]);
            self.0 = &self.0[some..];
            Ok(some)
        }
    }

    proptest! {
        #[test]
        fn a_package_is_used_exactly_when_a_file_that_is_not_its_own_holds_one_of_its_names(
            all in prop::collection::btree_map("[p-r]", prop::collection::btree_set("[abc]{1,4}", 1..4), 1..4),
            files in prop::collection::vec("[abcz]{0,24}", 0..4),
            owner in prop::option::of("[p-r]"),
            piece in 1..9_usize,
        ) {
            let packages: BTreeMap<String, PackageFiles> = all
                .iter()
                .map(|(package, names)| {
                    let mut paths: Vec<String> = names.iter().map(|name| format!("/usr/bin/{name}")).collect();
                    if owner.as_ref() == Some(package) {
                        paths.push("/etc/0".into());
                    }
                    (package.clone(), PackageFiles::parse(&paths.join("\n"), ""))
                })
                .collect();
            let mut search = UseSearch::new(&packages);
            for (index, text) in files.iter().enumerate() {
                search.read(&format!("/etc/{index}"), InPieces(text.as_bytes(), piece)).unwrap();
            }
            let expected: BTreeSet<String> = all
                .iter()
                .filter(|(package, names)| {
                    names.iter().any(|name| {
                        name.len() == 1
                            || files.iter().enumerate().any(|(index, text)| {
                                text.contains(name.as_str()) && !(index == 0 && owner.as_ref() == Some(*package))
                            })
                    })
                })
                .map(|(package, _)| package.clone())
                .collect();
            prop_assert_eq!(search.used(), expected);
        }
    }

    #[test]
    fn a_name_across_two_reads_of_a_large_file_is_found() {
        let all = packages(&[("tool", &["/usr/bin/a-long-name"])]);
        for before in [READ_AT_ONCE - 5, READ_AT_ONCE, READ_AT_ONCE + 5, 3 * READ_AT_ONCE - 1] {
            let mut text = vec![b'-'; before];
            text.extend_from_slice(b"a-long-name");
            let mut search = UseSearch::new(&all);
            search.read("/x", &text[..]).unwrap();
            assert_eq!(search.used(), named(&["tool"]), "{before}");
        }
    }
}
