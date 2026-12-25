// SPDX-License-Identifier: MIT

use crate::appearance::hex;
use crowbar_theme::store::releases::Remote;
use sha1_smol::Sha1;

pub(super) const NO_LICENSE: &str = "No license";

/// The name Git gives to a file with these contents.
pub(super) fn blob_id(bytes: &[u8]) -> String {
    let mut id = Sha1::from(format!("blob {}\0", bytes.len()));
    id.update(bytes);
    id.digest().to_string()
}

/// Where an Omarchy theme came from, as its credits keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sourced<'a> {
    /// The GitHub project, as `OWNER/REPO`.
    pub project: &'a str,
    /// The first digits of the commit.
    pub commit: &'a str,
    pub license: &'a str,
}

/// The source at the start of [credits](crowbar_theme::Theme::credits). Another address further on
/// is only something the theme's author wrote.
pub fn sourced(credits: &str) -> Option<Sourced<'_>> {
    let mut parts = credits.strip_prefix("Omarchy · ")?.split(" · ");
    let project = parts.next()?.strip_prefix("github.com/")?;
    Remote::github_project(&format!("https://github.com/{project}"))?;
    Some(Sourced {
        project,
        commit: parts.next().filter(|commit| hex(commit, 12))?,
        license: parts.next().filter(|license| !license.is_empty())?,
    })
}

/// Whether [credits](crowbar_theme::Theme::credits) say that the theme came without a license.
pub fn lacks_license(credits: &str) -> bool {
    sourced(credits).is_some_and(|source| source.license == NO_LICENSE)
}
