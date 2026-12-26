// SPDX-License-Identifier: MIT
//! What went wrong, in words for the person. What a program printed is kept
//! for **Details**.

use crowbar_actions::root_helper::UPDATE_THE_SYSTEM_FIRST;

const LOG_SHOWN: usize = 16_384;

pub(super) const DISK_IS_FULL: &str = "The disk is full. Free some space, then try again.";
const NOT_DOWNLOADED: &str = "A download from Void failed. Check the network, then try again.";
const BREAKS_ANOTHER: &str =
    "It would break another package, so it was stopped. Which one is under Details. Try again later.";
const LIST_IS_UNREADABLE: &str = "Void's list of packages can't be read. Try again in a while.";
const IN_USE: &str = "Another program is changing the system's packages. Try again when it is done.";
const UPDATE_FIRST: &str = "The system has to be updated first. Open Updates to do that, then try again.";
const IS_BEHIND: &str = "The system has to be updated first. Open Updates to do that, then try again. If nothing waits there, try again later.";
const IS_REPLACED: &str = "Void has replaced a file that this needs. Try again later.";
const SOMETHING_ELSE: &str = "What the system said is under Details. Try again in a while.";

const CONFLICTS: &str = "due to conflicting packages";
const FULL: [&str; 2] = ["No space left on device", "insufficient disk space"];
const OF_XBPS: [(&str, &[&str]); 5] = [
    (UPDATE_FIRST, &["package must be updated, please run"]),
    (IN_USE, &["failed to lock file"]),
    (
        BREAKS_ANOTHER,
        &["due to unresolved dependencies", "due to unresolved shlibs", CONFLICTS],
    ),
    (
        NOT_DOWNLOADED,
        &[
            "failed to fetch",
            "failed to download",
            "hash is not valid",
            "signature is not valid",
        ],
    ),
    (
        LIST_IS_UNREADABLE,
        &[
            "failed to open repo",
            "failed to read repository",
            "failed to read index",
        ],
    ),
];
const XBPS_IS_ON_HOLD: &str = "on hold";

/// Why the system's part of an act failed, where `error` is what a program
/// such as XBPS printed. `None` for an error that is a sentence already.
pub fn of_the_system(error: &str) -> Option<&'static str> {
    let has = |signs: &[&str]| signs.iter().any(|sign| error.contains(sign));
    if has(&FULL) {
        return Some(DISK_IS_FULL);
    }
    if !is_printed(error) {
        return None;
    }
    if !is_of_xbps(error) || has(&[XBPS_IS_ON_HOLD]) {
        return Some(SOMETHING_ELSE);
    }
    let known = OF_XBPS.iter().find(|(_, signs)| has(signs));
    Some(known.map_or(SOMETHING_ELSE, |(words, _)| words))
}

/// [`of_the_system`] for an act that installs packages and leaves the others as
/// they are. A system that is behind Void stops one that needs newer packages
/// than are installed. An install loads Void's list of packages first, so a
/// file that list names and Void does not have was replaced a moment ago.
pub fn of_an_install(error: &str) -> Option<&'static str> {
    if error.starts_with(UPDATE_THE_SYSTEM_FIRST) {
        return Some(IS_BEHIND);
    }
    let is_replaced = |line: &str| line.contains("failed to download") && line.contains("': Not Found");
    let known = of_the_system(error)?;
    Some(match known {
        BREAKS_ANOTHER if !error.contains(CONFLICTS) => IS_BEHIND,
        NOT_DOWNLOADED if error.lines().any(is_replaced) => IS_REPLACED,
        _ => known,
    })
}

/// Whether these words send the person to Updates.
pub fn leads_to_updates(why: &str) -> bool {
    why.contains(UPDATE_FIRST)
}

fn is_of_xbps(error: &str) -> bool {
    let program = error.split(' ').next().unwrap_or_default();
    program.rsplit('/').next().is_some_and(|name| name.starts_with("xbps-"))
}

fn is_printed(error: &str) -> bool {
    error.starts_with('/') || error.starts_with("xbps-")
}

/// Why something failed, for a page that has **Details**: [`of_the_system`],
/// else [`said`].
pub fn why(error: &str, fallback: &str) -> String {
    of_the_system(error).map_or_else(|| said(error, fallback), str::to_owned)
}

/// The first line of an error that is a sentence already, or `fallback` for
/// none, for what a program printed and for one that holds an address.
pub fn said(words: &str, fallback: &str) -> String {
    words
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains("://") && !is_printed(line))
        .unwrap_or(fallback)
        .to_owned()
}

/// The end of what a job printed, as **Details** shows it.
pub fn printed(log: &str) -> String {
    let plain: String = log
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    let mut from = plain.len().saturating_sub(LOG_SHOWN);
    while !plain.is_char_boundary(from) {
        from += 1;
    }
    plain[from..].to_owned()
}
