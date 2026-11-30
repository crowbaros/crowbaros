//! A vendor's apt repository, as Debian lays one out. Its index for one
//! architecture, `dists/<suite>/<component>/binary-<arch>/Packages`, names
//! each version of each package it holds, the file under the repository,
//! and the file's SHA-256. The release is the package's latest version
//! there, or the one `origin.tag` names.

use std::cmp::Ordering;

use super::{Asset, Release};
use crate::fetch;
use crate::recipe::Recipe;

/// The release of the recipe's package for `machine`, the key `assets`
/// names this machine's Debian architecture by.
pub fn release(recipe: &Recipe, machine: &str) -> Result<Release, String> {
    let origin = &recipe.origin;
    let need = |value: &Option<String>, key: &str| {
        value
            .clone()
            .ok_or_else(|| format!("`origin.apt` needs `origin.{key}`"))
    };
    let repository = need(&origin.apt, "apt")?.trim_end_matches('/').to_string();
    let (suite, component, package) = (
        need(&origin.suite, "suite")?,
        need(&origin.component, "component")?,
        need(&origin.package, "package")?,
    );
    let architecture = recipe.asset(machine)?;
    let index = format!("dists/{suite}/{component}/binary-{architecture}/Packages");
    let address = format!("{repository}/{index}");
    let text = fetch::text_under(&address, "text/plain", &repository)?;
    let stanza = choose(&text, &package, architecture, origin.tag.as_deref()).map_err(|e| format!("{address}: {e}"))?;
    let file = stanza
        .filename
        .rsplit('/')
        .next()
        .unwrap_or(&stanza.filename)
        .to_string();
    Ok(Release {
        tag: stanza.version,
        origin: format!("{repository}, {suite}/{component}, package {package}"),
        assets: vec![Asset {
            name: file,
            key: Some(architecture.to_string()),
            url: format!("{repository}/{}", stanza.filename),
            digest: Some(format!("sha256:{}", stanza.sha256)),
        }],
    })
}

/// One package's entry in the index: the fields the command reads.
#[derive(Debug, PartialEq, Eq)]
struct Stanza {
    architecture: String,
    version: String,
    filename: String,
    sha256: String,
}

/// Splits a deb822 control file into paragraphs, separated by blank lines
/// (whether LF or CRLF, and allowing whitespace-only separators).
fn paragraphs(text: &str) -> Vec<Vec<&str>> {
    let mut out = Vec::new();
    let mut current = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Reads a single deb822 field by ASCII case-insensitive name, refusing
/// duplicate occurrences in the same stanza.
fn field<'a>(lines: &[&'a str], key: &str) -> Result<Option<&'a str>, String> {
    let mut found = None;
    for line in lines {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.eq_ignore_ascii_case(key) {
            if found.is_some() {
                return Err(format!("lists {key} more than once"));
            }
            found = Some(v.trim());
        }
    }
    Ok(found)
}

/// The entry for `package` built for `architecture`, or for every one
/// (`all`): its latest version, or the one whose full version or upstream
/// version (without epoch and Debian revision) is `tag` (preferring an
/// exact full-version match when present).
fn choose(text: &str, package: &str, architecture: &str, tag: Option<&str>) -> Result<Stanza, String> {
    let mut candidates: Vec<Stanza> = Vec::new();
    for paragraph in paragraphs(text) {
        let Some(pkg) = field(&paragraph, "Package").map_err(|e| format!("an entry {e}"))? else {
            continue;
        };
        if pkg != package {
            continue;
        }
        let Some(arch) = field(&paragraph, "Architecture").map_err(|e| format!("its entry for {package} {e}"))? else {
            continue;
        };
        if arch != architecture && arch != "all" {
            continue;
        }
        let version = field(&paragraph, "Version")
            .map_err(|e| format!("its entry for {package} {e}"))?
            .ok_or_else(|| format!("its entry for {package} lacks a Version, a Filename, or a SHA256"))?;
        check_version(version).map_err(|e| format!("its entry for {package}: {e}"))?;
        if tag.is_some_and(|tag| version != tag && upstream(version) != tag) {
            continue;
        }
        let (Some(filename), Some(sha256)) = (
            field(&paragraph, "Filename").map_err(|e| format!("its entry for {package} {e}"))?,
            field(&paragraph, "SHA256").map_err(|e| format!("its entry for {package} {e}"))?,
        ) else {
            return Err(format!(
                "its entry for {package} lacks a Version, a Filename, or a SHA256"
            ));
        };
        check_filename(filename).map_err(|e| format!("its entry for {package}: {e}"))?;
        let sha256 = crate::checksum::sha256_hex(sha256)
            .ok_or_else(|| format!("its entry for {package} {version} gives no SHA-256"))?;
        candidates.push(Stanza {
            architecture: arch.to_string(),
            version: version.to_string(),
            filename: filename.to_string(),
            sha256,
        });
    }
    if let Some(tag) = tag
        && candidates.iter().any(|s| s.version == tag)
    {
        candidates.retain(|s| s.version == tag);
    }
    // Check for conflicting duplicates across all matching stanzas,
    // regardless of the order they appear in the index.
    for (i, a) in candidates.iter().enumerate() {
        for b in &candidates[i + 1..] {
            if compare(&a.version, &b.version) == Ordering::Equal
                && a.architecture == b.architecture
                && (a.filename != b.filename || a.sha256 != b.sha256)
            {
                return Err(format!(
                    "it lists {package} {} more than once with conflicting files or SHA-256",
                    a.version
                ));
            }
        }
    }
    let mut best: Option<Stanza> = None;
    for candidate in candidates {
        match &best {
            None => best = Some(candidate),
            Some(had) => match compare(&candidate.version, &had.version) {
                Ordering::Greater => best = Some(candidate),
                Ordering::Less => {}
                Ordering::Equal => {
                    if had.architecture == "all" && candidate.architecture != "all" {
                        best = Some(candidate);
                    }
                }
            },
        }
    }
    best.ok_or_else(|| match tag {
        Some(tag) => format!("it lists no {package} {tag} for {architecture}"),
        None => format!("it lists no {package} for {architecture}"),
    })
}

/// The version as the app itself says it: without the epoch before `:`, or
/// the Debian revision after the last `-`. `158.0.8127.88` from
/// `158.0.8127.88-1`.
fn upstream(version: &str) -> &str {
    let version = version.split_once(':').map_or(version, |(_, rest)| rest);
    version.rsplit_once('-').map_or(version, |(upstream, _)| upstream)
}

/// A version as Debian writes one: an optional epoch of digits, then an
/// upstream version that starts with a digit, and an optional non-empty
/// revision, with nothing that would change a path or an address.
fn check_version(version: &str) -> Result<(), String> {
    let rest = match version.split_once(':') {
        Some((epoch, rest))
            if !epoch.is_empty() && epoch.chars().all(|c| c.is_ascii_digit()) && epoch.parse::<u64>().is_ok() =>
        {
            rest
        }
        Some(_) => return Err(format!("{version:?} is not a version")),
        None => version,
    };
    let (upstream, revision) = match rest.rsplit_once('-') {
        Some((up, rev)) => (up, Some(rev)),
        None => (rest, None),
    };
    let upstream_ok = !upstream.is_empty()
        && upstream.starts_with(|c: char| c.is_ascii_digit())
        && upstream
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+~-".contains(c));
    let revision_ok = match revision {
        None => true,
        Some(rev) => !rev.is_empty() && rev.chars().all(|c| c.is_ascii_alphanumeric() || ".+~".contains(c)),
    };
    if upstream_ok && revision_ok && version.len() <= 128 {
        Ok(())
    } else {
        Err(format!("{version:?} is not a version"))
    }
}

/// A file under the repository: plain parts, none `.` or `..`, ending in
/// `.deb`, with nothing that would change the address asked.
fn check_filename(filename: &str) -> Result<(), String> {
    let plain = filename.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || "._+~-".contains(c))
    });
    if plain && filename.ends_with(".deb") {
        Ok(())
    } else {
        Err(format!("{filename:?} is not a package's file under the repository"))
    }
}

/// Two versions in Debian's order: by epoch, then upstream version, then
/// revision, each compared as dpkg does.
pub(crate) fn compare(a: &str, b: &str) -> Ordering {
    let split = |v: &str| {
        let (epoch, rest) = v.split_once(':').unwrap_or(("0", v));
        let (upstream, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
        (
            epoch.parse::<u64>().unwrap_or(0),
            upstream.to_string(),
            revision.to_string(),
        )
    };
    let (ea, ua, ra) = split(a);
    let (eb, ub, rb) = split(b);
    ea.cmp(&eb)
        .then_with(|| compare_part(&ua, &ub))
        .then_with(|| compare_part(&ra, &rb))
}

/// dpkg's comparison of one part: runs of non-digits by character, where
/// `~` comes before everything, even the end, and letters before other
/// characters; then runs of digits by number; in turn.
fn compare_part(a: &str, b: &str) -> Ordering {
    let order = |c: Option<u8>| -> i32 {
        match c {
            Some(b'~') => -1,
            None => 0,
            Some(c) if c.is_ascii_digit() => 0,
            Some(c) if c.is_ascii_alphabetic() => i32::from(c),
            Some(c) => i32::from(c) + 256,
        }
    };
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let (x, y) = (order(a.get(i).copied()), order(b.get(j).copied()));
            if x != y {
                return x.cmp(&y);
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        let mut first = Ordering::Equal;
        while i < a.len() && a[i].is_ascii_digit() && j < b.len() && b[j].is_ascii_digit() {
            if first == Ordering::Equal {
                first = a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
        if i < a.len() && a[i].is_ascii_digit() {
            return Ordering::Greater;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            return Ordering::Less;
        }
        if first != Ordering::Equal {
            return first;
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA_A: &str = "bfc59aca45f510afe6986b9115d068a9e92dbc90cbff30225f5a67a1e85a0bae";
    const SHA_B: &str = "67de4ffe6aae59d0757601e2163cdac63f9f1539e11ace4a0af4301bc066d03d";

    /// An index laid out as Google's for Chrome is: one entry for each
    /// channel, with a multi-line field between.
    fn index(stable: &str) -> String {
        format!(
            "Package: google-chrome-beta\nVersion: 159.0.8154.33-1\nArchitecture: amd64\n\
             Depends: ca-certificates,\n libasound2\nFilename: pool/main/g/google-chrome-beta/google-chrome-beta_159.0.8154.33-1_amd64.deb\n\
             SHA256: {SHA_B}\n\n\
             Package: google-chrome-stable\nVersion: {stable}\nArchitecture: amd64\n\
             Description: The web browser from Google\n SHA256: not this one\n\
             Filename: pool/main/g/google-chrome-stable/google-chrome-stable_{stable}_amd64.deb\n\
             Size: 151738380\nSHA256: {SHA_A}\nSHA1: 5129001f4a0bbcdc865381a2e003c80bf8e5aa19\n"
        )
    }

    #[test]
    fn the_package_s_entry_gives_its_file_and_its_sha256() {
        let stanza = choose(&index("158.0.8127.88-1"), "google-chrome-stable", "amd64", None).unwrap();
        assert_eq!(stanza.version, "158.0.8127.88-1");
        assert_eq!(
            stanza.filename,
            "pool/main/g/google-chrome-stable/google-chrome-stable_158.0.8127.88-1_amd64.deb"
        );
        assert_eq!(stanza.sha256, SHA_A);
        let error = choose(&index("1.0-1"), "google-chrome-stable", "arm64", None).unwrap_err();
        assert!(error.contains("lists no google-chrome-stable for arm64"), "{error}");
        assert!(choose(&index("1.0-1"), "google-chrome", "amd64", None).is_err());
    }

    #[test]
    fn the_latest_version_is_taken_in_debian_s_order_or_the_one_the_tag_names() {
        let entry = |version: &str, sha: &str| {
            format!(
                "Package: code\nVersion: {version}\nArchitecture: amd64\nFilename: pool/code_{version}_amd64.deb\nSHA256: {sha}\n"
            )
        };
        let text = [
            entry("1.9.0-1", SHA_A),
            entry("1.10.0-1", SHA_B),
            entry("1.10.0~rc1-1", SHA_A),
        ]
        .join("\n");
        let latest = choose(&text, "code", "amd64", None).unwrap();
        assert_eq!((latest.version.as_str(), latest.sha256.as_str()), ("1.10.0-1", SHA_B));
        let pinned = choose(&text, "code", "amd64", Some("1.9.0")).unwrap();
        assert_eq!(pinned.version, "1.9.0-1");
        assert!(
            choose(&text, "code", "amd64", Some("2.0.0"))
                .unwrap_err()
                .contains("no code 2.0.0")
        );
    }

    #[test]
    fn debian_s_order_is_dpkg_s() {
        for (a, b) in [
            ("1.10", "1.9"),
            ("1.0", "1.0~rc1"),
            ("1.0a", "1.0"),
            ("1:0.1", "9.9"),
            ("2.0-2", "2.0-1"),
            ("1.0+b1", "1.0"),
            ("158.0.8127.88-1", "158.0.8127.9-1"),
            ("1.010", "1.9"),
        ] {
            assert_eq!(compare(a, b), Ordering::Greater, "{a} > {b}");
            assert_eq!(compare(b, a), Ordering::Less, "{b} < {a}");
        }
        assert_eq!(compare("1.01", "1.1"), Ordering::Equal);
        assert_eq!(compare("0:1.0-1", "1.0-1"), Ordering::Equal);
    }

    #[test]
    fn the_app_s_version_is_the_upstream_one() {
        assert_eq!(upstream("158.0.8127.88-1"), "158.0.8127.88");
        assert_eq!(upstream("1:2.3-4-5"), "2.3-4");
        assert_eq!(upstream("1.2.3"), "1.2.3");
    }

    #[test]
    fn an_entry_that_could_reach_out_of_the_repository_or_names_no_sha256_is_refused() {
        for (field, bad, what) in [
            ("Filename: pool/", "Filename: ../../", "not a package's file"),
            ("Filename: pool/", "Filename: /", "not a package's file"),
            ("_amd64.deb\n", "_amd64.deb?x=1\n", "not a package's file"),
            ("Version: 158", "Version: v158", "not a version"),
            (&format!("SHA256: {SHA_A}"), "SHA256: 1234", "no SHA-256"),
        ] {
            let text = index("158.0.8127.88-1");
            let at = text.find("Package: google-chrome-stable").unwrap();
            let (head, tail) = text.split_at(at);
            let tail = tail.replacen(field, bad, 1);
            let error = choose(&format!("{head}{tail}"), "google-chrome-stable", "amd64", None).unwrap_err();
            assert!(error.contains(what), "{bad}: {error}");
        }
        let missing = index("1.0-1").replace(&format!("SHA256: {SHA_A}\n"), "");
        assert!(
            choose(&missing, "google-chrome-stable", "amd64", None)
                .unwrap_err()
                .contains("lacks")
        );
        for bad in ["1.0-", "99999999999999999999999999:1.0-1", ":1.0-1", "1:"] {
            assert!(check_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn crlf_whitespace_separators_and_mixed_case_fields_are_read() {
        let crlf = format!(
            "package: google-chrome-beta\r\nversion: 159.0-1\r\narchitecture: amd64\r\n\
             filename: pool/beta.deb\r\nsha256: {SHA_B}\r\n   \r\n\
             PACKAGE: google-chrome-stable\r\nVersion: 158.0.8127.88-2\r\n\
             ArChItEcTuRe: amd64\r\nFileName: pool/stable.deb\r\nSha256: {SHA_A}\r\n"
        );
        let stanza = choose(&crlf, "google-chrome-stable", "amd64", None).unwrap();
        assert_eq!(stanza.version, "158.0.8127.88-2");
        assert_eq!(stanza.filename, "pool/stable.deb");
        assert_eq!(stanza.sha256, SHA_A);
    }

    #[test]
    fn duplicate_conflicting_fields_or_stanzas_are_refused_and_exact_arch_wins_over_all() {
        let dup_field = format!(
            "Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_A}\nSHA256: {SHA_B}\n"
        );
        assert!(
            choose(&dup_field, "app", "amd64", None)
                .unwrap_err()
                .contains("more than once")
        );

        let conflicting = format!(
            "Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_A}\n\n\
             Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_B}\n"
        );
        assert!(
            choose(&conflicting, "app", "amd64", None)
                .unwrap_err()
                .contains("conflicting")
        );

        let all_and_arch = format!(
            "Package: app\nVersion: 1.0-1\nArchitecture: all\nFilename: pool/all.deb\nSHA256: {SHA_A}\n\n\
             Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/amd64.deb\nSHA256: {SHA_B}\n"
        );
        let chosen = choose(&all_and_arch, "app", "amd64", None).unwrap();
        assert_eq!(
            (chosen.filename.as_str(), chosen.sha256.as_str()),
            ("pool/amd64.deb", SHA_B)
        );
    }

    #[test]
    fn full_debian_version_pin_picks_that_revision_and_ignores_other_broken_entries() {
        let text = format!(
            "Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/app_1.0-1.deb\nSHA256: {SHA_A}\n\n\
             Package: app\nVersion: 1.0-2\nArchitecture: amd64\nFilename: pool/app_1.0-2.deb\nSHA256: {SHA_B}\n\n\
             Package: app\nVersion: 2.0-1\nArchitecture: amd64\nFilename: ../bad.deb\nSHA256: nope\n"
        );
        let rev1 = choose(&text, "app", "amd64", Some("1.0-1")).unwrap();
        assert_eq!((rev1.version.as_str(), rev1.sha256.as_str()), ("1.0-1", SHA_A));
        let rev2 = choose(&text, "app", "amd64", Some("1.0")).unwrap();
        assert_eq!((rev2.version.as_str(), rev2.sha256.as_str()), ("1.0-2", SHA_B));

        // Exact full-version match `1.0-1` must win over `1.0-1-2` (whose upstream is `1.0-1`).
        let hyphenated = format!(
            "Package: app\nVersion: 1.0-1-2\nArchitecture: amd64\nFilename: pool/b.deb\nSHA256: {SHA_B}\n\n\
             Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_A}\n"
        );
        let exact = choose(&hyphenated, "app", "amd64", Some("1.0-1")).unwrap();
        assert_eq!((exact.version.as_str(), exact.sha256.as_str()), ("1.0-1", SHA_A));

        // Conflicting duplicates must be caught even when a higher version comes first.
        let ordered = format!(
            "Package: app\nVersion: 2.0-1\nArchitecture: amd64\nFilename: pool/2.deb\nSHA256: {SHA_A}\n\n\
             Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_A}\n\n\
             Package: app\nVersion: 1.0-1\nArchitecture: amd64\nFilename: pool/a.deb\nSHA256: {SHA_B}\n"
        );
        assert!(
            choose(&ordered, "app", "amd64", None)
                .unwrap_err()
                .contains("conflicting")
        );
    }
}
