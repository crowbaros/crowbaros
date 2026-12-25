// SPDX-License-Identifier: MIT
//! Whether a program XBPS knows nothing of uses a Void package.
//!
//! XBPS counts what its own packages need. CrowbarOS's programs and vendor apps
//! are plain files, so a package only they use looks unused to it. Before an
//! update removes such a package, the root helper looks for a use in the
//! system's files and the vendor-app installer in the apps'. Both look here, so
//! they agree on what a use is.
//!
//! Only a package of programs and libraries can be told to be unused that way.
//! A font, a driver, a plugin or a module of Python's is found by its place, and
//! no file names it, so a package that holds anything else is never one of them
//! ([`PackageFiles::is_used_by_name`]).
//!
//! A use is the start of the name of one of the package's programs or libraries
//! anywhere in a file: its first eight bytes, or its first four when it has
//! fewer than eight. That finds a library a program links to, one it opens
//! while it runs, and a program it starts, in a binary and in a script alike,
//! also when a compiler for x86-64 wrote the name into the program's
//! instructions in pieces.
//!
//! Where one function has two names, such a compiler can write the first eight
//! bytes of one of them only, and add a number of 32 bits to get the other's:
//! `xdg-open` is `kde-open` and `0x2000d`. So a constant of eight bytes in an
//! instruction is a use of every name whose first eight bytes are that near to
//! it. A name of five to seven letters is filled up with zeros, as in a buffer
//! of eight bytes.
//!
//! All this finds many a name that only starts the same or is there by chance.
//! It misses a name that is nowhere in a file as such:
//!
//! - one a program puts together while it runs from shorter pieces,
//! - one in a file that is compressed,
//! - one a compiler makes from another name in some other way, as it can for
//!   two names that differ in a single bit,
//! - one a program only compares for its order, which a compiler can write in
//!   reverse.

use crate::root_helper::is_valid_xbps_package_name;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const READ_AT_ONCE: usize = 256 * 1024;
const QUERIES_AT_ONCE: usize = 8;
const PROGRAM_FOLDERS: [&str; 3] = ["/bin/", "/sbin/", "/libexec/"];
const LIBRARY_FOLDERS: [&str; 3] = ["/usr/lib", "/usr/lib32", "/usr/lib64"];
const NAMED_IN_PARTS: [&str; 7] = ["fsck.", "git-", "libGLX_", "libnss_", "mkfs.", "mount.", "umount."];
const FOR_PEOPLE_TO_READ: [&str; 8] = [
    "/usr/share/bash-completion/",
    "/usr/share/doc/",
    "/usr/share/fish/",
    "/usr/share/info/",
    "/usr/share/licenses/",
    "/usr/share/locale/",
    "/usr/share/man/",
    "/usr/share/zsh/",
];
const FOUND_BY_CHANCE: usize = 3;
const MOVABS_LEN: usize = 10;
const PAIRS_AT_ONCE: usize = 256;
const ADDED_AT_MOST: u64 = 1 << 31;

/// The name and the version of a package from `<name>-<version>`, or `None`
/// when that is no package's.
pub fn split_package(identifier: &str) -> Option<(&str, &str)> {
    identifier
        .rsplit_once('-')
        .filter(|(name, version)| is_valid_xbps_package_name(name) && !version.is_empty())
}

/// The name in `<name>-<version>_<revision>`, or `None` when `asked` does not
/// end in a version. A package's own name can end the same way, as
/// `nss-x86_64` does, so look for a package named `asked` first.
pub fn without_version(asked: &str) -> Option<&str> {
    let (name, version) = split_package(asked)?;
    let (version, revision) = version.rsplit_once('_')?;
    let is_version = !version.is_empty() && !revision.is_empty() && revision.bytes().all(|b| b.is_ascii_digit());
    is_version.then_some(name)
}

/// The files an installed package holds, and the names a use of it goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageFiles {
    paths: BTreeSet<String>,
    names: BTreeSet<String>,
    is_found_by_place: bool,
}

#[derive(PartialEq, Eq)]
enum FoundBy {
    Name,
    Place,
    People,
}

impl PackageFiles {
    /// Reads what `xbps-query -f` and `xbps-query -p alternatives` print for
    /// one package. An alternative is a link to one of its files under another
    /// name: Void's `awk` is a link to `gawk`'s program.
    pub fn parse(files: &str, alternatives: &str) -> Self {
        let paths: BTreeSet<String> = files
            .lines()
            .map(|line| line.split_once(" -> ").map_or(line, |(link, _)| link))
            .filter(|path| path.starts_with('/'))
            .map(str::to_string)
            .collect();
        let links = alternatives.lines().filter_map(|line| {
            let (link, target) = line.trim().split_once(':').filter(|(_, target)| !target.is_empty())?;
            let folder = target.rsplit_once('/').map_or("", |(folder, _)| folder);
            let link = if link.starts_with('/') {
                link.to_string()
            } else {
                format!("{folder}/{link}")
            };
            Some([link, target.to_string()])
        });
        let mut names = BTreeSet::new();
        let mut is_found_by_place = false;
        for path in paths.iter().cloned().chain(links.flatten()) {
            match found_by(&path) {
                FoundBy::Name => {
                    names.insert(last_part(&path).to_string());
                }
                FoundBy::Place => is_found_by_place = true,
                FoundBy::People => {}
            }
        }
        Self {
            paths,
            names,
            is_found_by_place,
        }
    }

    /// The path of each of its files and links.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.paths.iter().map(String::as_str)
    }

    /// Whether the file or link at `path` is the package's own.
    pub fn holds(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    /// Whether whatever uses the package has to name it. It holds a program or
    /// a library then, and nothing else but what people read. Of any other
    /// package it cannot be told that nothing uses it.
    pub fn is_used_by_name(&self) -> bool {
        !self.names.is_empty() && !self.is_found_by_place
    }
}

fn found_by(path: &str) -> FoundBy {
    let (folder, name) = path.rsplit_once('/').unwrap_or_default();
    let is_a_program = PROGRAM_FOLDERS.iter().any(|folder| path.contains(folder));
    let is_a_library = LIBRARY_FOLDERS.contains(&folder) && (name.ends_with(".so") || name.contains(".so."));
    if is_a_program || is_a_library {
        if name.is_empty() || NAMED_IN_PARTS.iter().any(|part| name.starts_with(part)) {
            return FoundBy::Place;
        }
        return FoundBy::Name;
    }
    if FOR_PEOPLE_TO_READ.iter().any(|folder| path.starts_with(folder)) {
        return FoundBy::People;
    }
    FoundBy::Place
}

fn last_part(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Answers what `xbps-query` prints for the arguments it is given, or `None`
/// when it finds nothing, which it says of a package with no files and of one
/// that is not there.
pub type Query<'a, E> = &'a (dyn Fn(&[&str]) -> Result<Option<String>, E> + Sync);

/// Reads the files of each of `packages`, by name. `query` is asked for a few
/// packages at a time.
pub fn read_packages<E: Send>(packages: &[String], query: Query<'_, E>) -> Result<BTreeMap<String, PackageFiles>, E> {
    let read = |package: &String| {
        let files = query(&["-f", package])?;
        let alternatives = query(&["-p", "alternatives", package])?;
        let read = files.zip(alternatives);
        let files = read.map_or_default(|(files, alternatives)| PackageFiles::parse(&files, &alternatives));
        Ok((package.clone(), files))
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

/// A search of files for how the names of packages start, which keeps the
/// packages that were found. A name of three letters or fewer is in almost any
/// file, so it counts as found from the start.
pub struct UseSearch<'a> {
    packages: Vec<(&'a str, &'a PackageFiles)>,
    is_used: Vec<bool>,
    names: Vec<(&'a [u8], usize)>,
    starts: Vec<u32>,
    constants: Vec<(u64, usize)>,
    followed: BTreeSet<PathBuf>,
}

impl<'a> UseSearch<'a> {
    /// A search for the names of `packages`.
    pub fn new(packages: &'a BTreeMap<String, PackageFiles>) -> Self {
        let packages: Vec<_> = packages.iter().map(|(name, files)| (name.as_str(), files)).collect();
        let all = || {
            let numbered = packages.iter().enumerate();
            numbered.flat_map(|(package, (_, files))| files.names.iter().map(move |name| (name.as_str(), package)))
        };
        let mut names: Vec<_> = all().map(|(name, package)| (looked_for(name), package)).collect();
        names.sort_unstable();
        let mut constants: Vec<_> = all()
            .filter_map(|(name, package)| Some((as_a_constant(name)?, package)))
            .collect();
        constants.sort_unstable();
        let mut search = Self {
            is_used: vec![false; packages.len()],
            packages,
            names,
            starts: Vec::new(),
            constants,
            followed: BTreeSet::new(),
        };
        let by_chance = search
            .names
            .iter()
            .filter(|(name, _)| name.len() <= FOUND_BY_CHANCE)
            .map(|(_, package)| *package)
            .collect();
        search.found(by_chance);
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
        let own: Vec<bool> = self.packages.iter().map(|(_, files)| files.holds(path)).collect();
        let mut bytes = vec![0; READ_AT_ONCE];
        let mut len = 0;
        while !self.names.is_empty() {
            match file.read(&mut bytes[len..]) {
                Ok(0) => break,
                Ok(read) => len += read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            self.scan(&bytes[..len], &own);
            let kept = len.min(MOVABS_LEN - 1);
            bytes.copy_within(len - kept..len, 0);
            len = kept;
        }
        Ok(())
    }

    /// Searches the file at `path`, or every file beneath it when it is a
    /// folder, but for `except`. The paths are those of a system whose root is
    /// `root`. A link is read as the path it holds, and then as the file it
    /// leads to, once for all the links to it. A folder it leads to is not
    /// searched. A path that is not there, or went meanwhile, is passed over.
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
            match self.entry(root, &real, &shown) {
                Ok(within) => left.extend(within.into_iter().map(|name| path.join(name))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io::Error::new(e.kind(), format!("{shown}: {e}"))),
            }
        }
        Ok(())
    }

    fn entry(&mut self, root: &Path, real: &Path, shown: &str) -> io::Result<Vec<PathBuf>> {
        let kind = fs::symlink_metadata(real)?.file_type();
        if kind.is_dir() {
            return fs::read_dir(real)?
                .map(|entry| Ok(PathBuf::from(entry?.file_name())))
                .collect();
        }
        if kind.is_symlink() {
            self.read(shown, fs::read_link(real)?.as_os_str().as_bytes())?;
            if let Some(file) = leads_to(real)?
                && self.followed.insert(file.clone())
            {
                let shown = file.strip_prefix(root).unwrap_or(&file);
                self.file(&file, &Path::new("/").join(shown).to_string_lossy())?;
            }
        } else if kind.is_file() {
            self.file(real, shown)?;
        }
        Ok(Vec::new())
    }

    fn file(&mut self, real: &Path, shown: &str) -> io::Result<()> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(real)?;
        self.read(shown, file)
    }

    fn scan(&mut self, bytes: &[u8], own: &[bool]) {
        let mut found: Vec<usize> = constants_in_instructions(bytes)
            .flat_map(|constant| self.made_from(constant))
            .filter(|package| !own[*package])
            .collect();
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

    fn made_from(&self, constant: u64) -> impl Iterator<Item = usize> {
        let least = constant.saturating_sub(ADDED_AT_MOST);
        let most = constant.saturating_add(ADDED_AT_MOST);
        let from = self.constants.partition_point(|(name, _)| *name < least);
        let near = self.constants[from..].iter().take_while(move |(name, _)| *name <= most);
        near.map(|(_, package)| *package)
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
        self.constants.retain(|(_, package)| !is_used[*package]);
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

fn looked_for(name: &str) -> &[u8] {
    let at_once = match name.len() {
        0..=3 => name.len(),
        4..=7 => size_of::<u32>(),
        _ => size_of::<u64>(),
    };
    &name.as_bytes()[..at_once]
}

fn constants_in_instructions(bytes: &[u8]) -> impl Iterator<Item = u64> {
    let is_movabs = |pair: &[u8; 2]| (pair[0] & 0xfe == 0x48) & (pair[1] & 0xf8 == 0xb8);
    let pairs = move |from: usize| bytes[from..].array_windows().take(PAIRS_AT_ONCE);
    (0..bytes.len())
        .step_by(PAIRS_AT_ONCE)
        .filter(move |from| pairs(*from).fold(false, |has_one, pair| has_one | is_movabs(pair)))
        .flat_map(move |from| (from..).zip(pairs(from)))
        .filter(move |(_, pair)| is_movabs(pair))
        .filter_map(|(at, _)| Some(u64::from_le_bytes(*bytes[at + 2..].first_chunk()?)))
}

fn as_a_constant(name: &str) -> Option<u64> {
    let mut bytes = [0; size_of::<u64>()];
    let len = name.len().min(bytes.len());
    bytes[..len].copy_from_slice(&name.as_bytes()[..len]);
    (len > size_of::<u32>()).then(|| u64::from_le_bytes(bytes))
}

fn leads_to(link: &Path) -> io::Result<Option<PathBuf>> {
    let is_broken = |e: &io::Error| {
        matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
            || e.raw_os_error() == Some(libc::ELOOP)
    };
    let led = fs::canonicalize(link).and_then(|file| Ok(fs::metadata(&file)?.is_file().then_some(file)));
    match led {
        Err(e) if is_broken(&e) => Ok(None),
        led => led,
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
            "/usr/bin/gawk\n/usr/lib/llvm/22/bin/clang\n/usr/share/man/man1/gawk.1\n/usr/lib/libz.so.1 -> /usr/lib/libz.so.1.4\n",
            "alternatives:\n  awk:\n  \tawk:/usr/bin/gawk\n  \t/usr/bin/nawk:/usr/bin/gawk\n  \tawk.1:/usr/share/man/man1/gawk.1\n  \tlibblas.so.3:/usr/lib/libopenblas.so.0\n  \t/usr/bin/psql:/usr/lib/psql17/bin/psql17\n",
        );
        let names = [
            "awk",
            "clang",
            "gawk",
            "libblas.so.3",
            "libopenblas.so.0",
            "libz.so.1",
            "nawk",
            "psql",
            "psql17",
        ];
        assert_eq!(gawk.names, named(&names));
        assert!(gawk.is_used_by_name());
        assert!(gawk.holds("/usr/lib/libz.so.1") && !gawk.holds("/usr/lib/libz.so.1.4"));
    }

    #[test]
    fn a_package_with_a_file_that_is_found_by_its_place_or_with_none_to_name_is_not_used_by_name() {
        let tool = "/usr/bin/tool\n/usr/lib/libtool.so.1\n";
        let read = "/usr/share/man/man1/tool.1\n/usr/share/doc/tool/README\n/usr/share/locale/nl/LC_MESSAGES/tool.mo\n";
        assert!(PackageFiles::parse(&format!("{tool}{read}"), "").is_used_by_name());
        for nothing_to_name in ["", read] {
            assert!(!PackageFiles::parse(nothing_to_name, "").is_used_by_name());
        }
        for by_place in [
            "/etc/tool.conf",
            "/usr/bin/fsck.tool",
            "/usr/bin/git-tool",
            "/usr/lib/firmware/tool.bin",
            "/usr/lib/gbm/libtool.so",
            "/usr/lib/libGLX_tool.so.0",
            "/usr/lib/libnss_tool.so.2",
            "/usr/lib/tool.so.d/x",
            "/usr/share/tool/data",
            "/var/lib/tool",
        ] {
            assert!(
                !PackageFiles::parse(&format!("{tool}{by_place}\n"), "").is_used_by_name(),
                "{by_place}"
            );
        }
        for alternative in [
            "/etc/kernel.d/post-install/20-tool:/usr/libexec/tool",
            "tool:/etc/sv/tool",
            "/usr/lib/libother.so:libtool.so.1",
            "libother.so:libtool.so.1",
        ] {
            assert!(
                !PackageFiles::parse(tool, alternative).is_used_by_name(),
                "{alternative}"
            );
        }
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
    fn a_name_asked_for_loses_its_version_only_when_it_ends_in_one() {
        assert_eq!(without_version("nss-3.1_1"), Some("nss"));
        assert_eq!(without_version("nvidia-libs-32bit-1_12"), Some("nvidia-libs-32bit"));
        for other in [
            "nss",
            "nvidia-libs-32bit",
            "nss-3.1",
            "nss-3.1_",
            "nss-_1",
            "nss-3.1_a",
            "-3.1_1",
        ] {
            assert_eq!(without_version(other), None, "{other}");
        }
    }

    #[test]
    fn every_package_is_read_and_a_query_that_fails_fails_them_all() {
        let all: Vec<String> = (0..20).map(|n| format!("p{n}")).collect();
        let query = |args: &[&str]| match args {
            ["-f", "p7"] => Err("p7 is broken"),
            ["-f", "p5"] | ["-p", "alternatives", "p6"] => Ok(None),
            ["-f", name] => Ok(Some(format!("/usr/bin/{name}\n"))),
            ["-p", "alternatives", name] => Ok(Some(format!("  \tlink-{name}:/usr/bin/{name}\n"))),
            _ => panic!("{args:?}"),
        };
        assert_eq!(read_packages(&all, &query), Err("p7 is broken"));
        let rest: Vec<String> = all.into_iter().filter(|name| name != "p7").collect();
        let read = read_packages(&rest, &query).unwrap();
        assert!(read.keys().eq(rest.iter().collect::<BTreeSet<_>>()));
        assert_eq!(read["p3"].names, named(&["link-p3", "p3"]));
        assert_eq!([&read["p5"], &read["p6"]], [&PackageFiles::default(); 2]);
        assert_eq!(read_packages(&[], &query), Ok(BTreeMap::new()));
    }

    #[test]
    fn a_tree_is_searched_with_the_files_its_links_lead_to_and_no_other_folder() {
        let root = tempfile::tempdir().unwrap();
        let at = |path: &str| root.path().join(path);
        for folder in ["etc/sub", "usr/local/bin", "elsewhere", "srv/app", "usr/bin"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        fs::write(at("usr/local/bin/program"), b"\x7fELF\0libused.so.1\0").unwrap();
        fs::write(at("etc/ld.so.cache"), "libcached.so.1").unwrap();
        fs::write(at("etc/sub/own.conf"), "itself other").unwrap();
        fs::write(at("elsewhere/file"), "beyond").unwrap();
        symlink("/usr/bin/linked", at("etc/link")).unwrap();
        symlink("../elsewhere", at("etc/out")).unwrap();
        symlink("nowhere", at("etc/broken")).unwrap();
        symlink("round", at("etc/round")).unwrap();
        symlink("ld.so.cache/x", at("etc/through-a-file")).unwrap();
        fs::write(at("srv/app/program"), "starts farther").unwrap();
        fs::write(at("usr/bin/another"), "others").unwrap();
        for link in ["one", "two"] {
            symlink("../../../srv/app/program", at("usr/local/bin").join(link)).unwrap();
        }
        symlink("../bin/another", at("usr/local/name")).unwrap();
        let all = packages(&[
            ("used", &["/usr/lib/libused.so.1"]),
            ("cached", &["/usr/lib/libcached.so.1"]),
            ("itself", &["/usr/bin/itself", "/etc/sub/own.conf"]),
            ("other", &["/usr/bin/other"]),
            ("linked", &["/usr/bin/linked"]),
            ("beyond", &["/usr/bin/beyond"]),
            ("farther", &["/usr/bin/farther"]),
            ("others", &["/usr/bin/others"]),
        ]);
        let mut search = UseSearch::new(&all);
        for path in ["/usr/local", "/etc", "/not/there"] {
            search
                .tree(root.path(), Path::new(path), &["/etc/ld.so.cache"])
                .unwrap();
        }
        assert_eq!(search.used(), named(&["farther", "linked", "other", "others", "used"]));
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

    fn holds_its_start(text: &str, name: &str) -> bool {
        let start = if name.len() < 8 { 4 } else { 8 };
        name.get(..start).is_some_and(|start| text.contains(start))
    }

    fn some_text() -> impl Strategy<Value = String> {
        let parts = prop_oneof!["[ab]{1,12}", "z{0,3}"];
        prop::collection::vec(parts, 0..6).prop_map(|parts| parts.concat())
    }

    proptest! {
        #[test]
        fn a_package_is_used_exactly_when_a_file_that_is_not_its_own_holds_the_start_of_one_of_its_names(
            all in prop::collection::btree_map("[p-r]", prop::collection::btree_set("[ab]{2,12}", 1..4), 1..4),
            files in prop::collection::vec(some_text(), 0..4),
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
                        name.len() <= FOUND_BY_CHANCE
                            || files.iter().enumerate().any(|(index, text)| {
                                holds_its_start(text, name)
                                    && !(index == 0 && owner.as_ref() == Some(*package))
                            })
                    })
                })
                .map(|(package, _)| package.clone())
                .collect();
            prop_assert_eq!(search.used(), expected);
        }

        #[test]
        fn a_name_is_found_exactly_when_32_bits_added_to_a_constant_in_an_instruction_make_it(
            name in "[!-~&&[^/]]{5,12}",
            added in prop_oneof![
                any::<i32>().prop_map(i64::from),
                (-2..=2_i64, prop::bool::ANY).prop_map(|(more, less)| (if less { -1 << 31 } else { 1 << 31 }) + more),
                any::<i64>(),
            ],
            extended in 0x48..=0x49_u8,
            register in 0xb8..=0xbf_u8,
            is_its_own in any::<bool>(),
        ) {
            let mut start = [0; 8];
            let len = name.len().min(8);
            start[..len].copy_from_slice(&name.as_bytes()[..len]);
            let constant = u64::from_le_bytes(start).wrapping_sub(added.cast_unsigned());
            let code = [&[extended, register][..], &constant.to_le_bytes()].concat();
            let program = format!("/usr/bin/{name}");
            let all = packages(&[("tool", &[&program])]);
            let mut search = UseSearch::new(&all);
            search.read(if is_its_own { &program } else { "/x" }, &code[..]).unwrap();
            let is_near = added.unsigned_abs() <= 1 << 31;
            prop_assert_eq!(!search.used().is_empty(), is_near && !is_its_own);
        }
    }

    #[test]
    fn a_name_across_two_reads_of_a_large_file_is_found() {
        let written: [(&str, &[u8]); 3] = [
            ("tree", b"tree"),
            ("a-long-name", b"a-long-name"),
            ("xdg-open", b"\x49\xbekde-open"),
        ];
        for (name, bytes) in written {
            let all = packages(&[("tool", &[&format!("/usr/bin/{name}")])]);
            for before in READ_AT_ONCE - bytes.len()..READ_AT_ONCE + 2 {
                let mut text = vec![b'-'; before];
                text.extend_from_slice(bytes);
                let mut search = UseSearch::new(&all);
                search.read("/x", &text[..]).unwrap();
                assert_eq!(search.used(), named(&["tool"]), "{name} {before}");
            }
        }
    }

    #[test]
    fn a_name_that_a_compiler_makes_from_another_in_the_same_function_is_found() {
        let all = packages(&[
            ("facl", &["/usr/bin/getfacl"]),
            ("gio", &["/usr/bin/gio-open"]),
            ("libcap", &["/usr/bin/setcap"]),
            ("other", &["/usr/bin/xdg-user-dir"]),
            ("xdg", &["/usr/bin/xdg-open"]),
        ]);
        let by_rustc_1_101_0_owned = b"\x49\xbekde-open\xff\x15\0\0\0\0\x49\x81\xc6\x0d\0\x02\0\x4c\x89\x30";
        let by_rustc_1_101_0_compared =
            b"\x48\xb9kde-open\x48\x8d\x91\xfc\x04\x0a\0\xb0\x01\x48\x39\x17\x74\x12\x48\x8d\x91\x0d\0\x02\0\x48\x39\x17";
        let by_gcc = b"\x48\xb8setfacl\0\x48\x8d\x74\x24\x10\x48\x8d\x7c\x24\x08\x48\x89\x44\x24\x08\x48\x83\xe8\x0c";
        let in_a_buffer_of_eight_bytes = b"\x48\xb8getcap\0\0\x48\x83\xc0\x0c";
        let written: [(&[u8], &[&str]); 4] = [
            (by_rustc_1_101_0_owned, &["gio", "xdg"]),
            (by_rustc_1_101_0_compared, &["gio", "xdg"]),
            (by_gcc, &["facl"]),
            (in_a_buffer_of_eight_bytes, &["libcap"]),
        ];
        for (code, used) in written {
            let mut search = UseSearch::new(&all);
            search.read("/x", code).unwrap();
            assert_eq!(search.used(), named(used));
        }
    }

    #[test]
    fn a_name_is_found_in_the_instructions_that_rustc_1_101_0_writes_it_with() {
        let made: [(&str, &[u8]); 5] = [
            ("xhost", b"\xc6\x40\x04t\xc7\x00xhos"),
            ("rfkill", b"\x66\xc7\x40\x04ll\xc7\x00rfki"),
            ("vkpurge", b"\xc7\x40\x03urge\xc7\x00vkpu"),
            ("dbus-send", b"\x48\xb9dbus-sen\x48\x89\x08\xc6\x40\x08d"),
            ("pw-metadata", b"\x48\xb9pw-metad\x48\x89\x08\xc7\x40\x07data"),
        ];
        let compared: [(&str, &[u8]); 6] = [
            ("xhost", b"\xb8xhos\x33\x07\x0f\xb6\x4f\x04\x83\xf1t"),
            ("rfkill", b"\xb8rfki\x33\x07\x0f\xb7\x4f\x04\x81\xf1ll\0\0"),
            ("vkpurge", b"\xb8vkpu\x33\x07\xb9urge\x33\x4f\x03"),
            (
                "dbus-send",
                b"\x48\xb8dbus-sen\x48\x33\x07\x0f\xb6\x4f\x08\x48\x83\xf1d",
            ),
            ("gtk-update-icon-cache", b"pdate-icon-cachegtk-update-icon-"),
            ("xdg-user-dirs-update", b"date\0\0\0\0\0\0\0\0\0\0\0\0xdg-user-dirs-up"),
        ];
        for (name, code) in made.into_iter().chain(compared) {
            let all = packages(&[("tool", &[&format!("/usr/bin/{name}")])]);
            let mut search = UseSearch::new(&all);
            search.read("/x", code).unwrap();
            assert_eq!(search.used(), named(&["tool"]), "{name}");
        }
    }
}
