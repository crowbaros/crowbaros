//! The person's default terminal: the app `mimeapps.list` names for
//! [`TERMINAL_HANDLER`], or foot, which Base
//! ships.

use super::types::DesktopEntry;

/// The MIME type whose default app is the person's terminal.
pub const TERMINAL_HANDLER: &str = "x-scheme-handler/terminal";

/// The MIME type whose default app is the person's web browser.
const BROWSER_HANDLER: &str = "x-scheme-handler/https";

/// The terminal started when `mimeapps.list` names none that is installed.
pub const FALLBACK_TERMINAL: &str = "foot.desktop";

/// The person's `mimeapps.list`, as a path below their home.
pub const PERSONAL_MIMEAPPS: &str = ".config/mimeapps.list";

/// The system's `mimeapps.list`, which the person's overrides.
pub const SYSTEM_MIMEAPPS: &str = "/etc/xdg/mimeapps.list";

const DEFAULTS: &str = "[Default Applications]";

pub(crate) const ADDED: &str = "[Added Associations]";

pub(crate) const REMOVED: &str = "[Removed Associations]";

fn group_lines<'a>(text: &'a str, group: &str) -> impl Iterator<Item = (&'a str, Option<(&'a str, &'a str)>)> {
    let mut in_group = false;
    text.split_inclusive('\n').map(move |raw| {
        let line = raw.trim();
        let entry = if line.starts_with('[') && line.ends_with(']') {
            in_group = line == group;
            None
        } else if in_group {
            line.split_once('=').map(|(key, value)| (key.trim(), value))
        } else {
            None
        };
        (raw, entry)
    })
}

/// The desktop entry IDs a `mimeapps.list` names as the default apps for
/// `mime`, in its order.
pub fn default_apps_for<'a>(mimeapps: &'a str, mime: &str) -> Vec<&'a str> {
    let last = group_lines(mimeapps, DEFAULTS)
        .filter_map(|(_, entry)| entry)
        .filter(|(key, _)| *key == mime)
        .last();
    last.map_or_default(|(_, value)| ids(value).collect())
}

fn ids(value: &str) -> impl Iterator<Item = &str> {
    value.split(';').map(str::trim).filter(|id| !id.is_empty())
}

pub(crate) fn associations<'a>(mimeapps: &'a str, group: &str) -> impl Iterator<Item = (&'a str, &'a str)> {
    group_lines(mimeapps, group)
        .filter_map(|(_, entry)| entry)
        .flat_map(|(mime, value)| ids(value).map(move |id| (mime, id)))
}

pub(crate) fn set_defaults(text: &str, mimes: &[&str], id: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len());
    let mut insert = None;
    for (raw, entry) in group_lines(text, DEFAULTS) {
        if entry.is_some_and(|(key, _)| mimes.contains(&key)) {
            continue;
        }
        out.push_str(raw);
        if raw.trim() == DEFAULTS && insert.is_none() {
            if !out.ends_with('\n') {
                out.push_str(newline);
            }
            insert = Some(out.len());
        }
    }
    let at = insert.unwrap_or_else(|| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        out.push_str(DEFAULTS);
        out.push_str(newline);
        out.len()
    });
    let entries: String = mimes.iter().map(|mime| format!("{mime}={id}{newline}")).collect();
    out.insert_str(at, &entries);
    out
}

/// The terminal to start among the installed `entries`: the first default
/// that the person's `mimeapps.list` names and then the system's, or
/// [`FALLBACK_TERMINAL`] when none of them is installed.
pub fn default_terminal<'a>(
    personal_mimeapps: Option<&str>,
    system_mimeapps: Option<&str>,
    entries: &'a [DesktopEntry],
) -> Option<&'a DesktopEntry> {
    default_app(TERMINAL_HANDLER, personal_mimeapps, system_mimeapps, entries)
        .or_else(|| entries.iter().find(|entry| entry.id == FALLBACK_TERMINAL))
}

/// The web browser to start among the installed `entries`: the first default
/// that the person's `mimeapps.list` names and then the system's.
pub fn default_browser<'a>(
    personal_mimeapps: Option<&str>,
    system_mimeapps: Option<&str>,
    entries: &'a [DesktopEntry],
) -> Option<&'a DesktopEntry> {
    default_app(BROWSER_HANDLER, personal_mimeapps, system_mimeapps, entries)
}

fn default_app<'a>(
    mime: &str,
    personal_mimeapps: Option<&str>,
    system_mimeapps: Option<&str>,
    entries: &'a [DesktopEntry],
) -> Option<&'a DesktopEntry> {
    [personal_mimeapps, system_mimeapps]
        .into_iter()
        .flatten()
        .flat_map(|text| default_apps_for(text, mime))
        .find_map(|id| entries.iter().find(|entry| entry.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(id: &str) -> DesktopEntry {
        DesktopEntry {
            id: id.into(),
            name: id.trim_end_matches(".desktop").into(),
            description: String::new(),
            path: PathBuf::from("/usr/share/applications").join(id),
            wm_class: String::new(),
            keywords: String::new(),
            icon_name: String::new(),
            mime_types: Vec::new(),
            takes_files: false,
            categories: Vec::new(),
            actions: Vec::new(),
        }
    }

    const GHOSTTY: &str = "com.mitchellh.ghostty.desktop";

    fn chosen(personal: Option<&str>, system: Option<&str>, installed: &[&str]) -> Option<String> {
        let entries: Vec<_> = installed.iter().map(|id| entry(id)).collect();
        default_terminal(personal, system, &entries).map(|e| e.id.clone())
    }

    #[test]
    fn the_terminal_the_person_chose_is_started() {
        let personal = format!("[Default Applications]\n{TERMINAL_HANDLER}={GHOSTTY}\n");
        assert_eq!(
            chosen(Some(&personal), None, &[FALLBACK_TERMINAL, GHOSTTY]),
            Some(GHOSTTY.into())
        );
    }

    #[test]
    fn with_no_terminal_chosen_foot_is_started() {
        let browser = "[Default Applications]\nx-scheme-handler/https=chromium.desktop\n";
        assert_eq!(
            chosen(Some(browser), None, &[FALLBACK_TERMINAL, GHOSTTY]),
            Some(FALLBACK_TERMINAL.into())
        );
        assert_eq!(
            chosen(None, None, &[FALLBACK_TERMINAL, GHOSTTY]),
            Some(FALLBACK_TERMINAL.into())
        );
    }

    #[test]
    fn a_chosen_terminal_that_was_removed_gives_way_to_foot() {
        let personal = format!("[Default Applications]\n{TERMINAL_HANDLER}={GHOSTTY}\n");
        assert_eq!(
            chosen(Some(&personal), None, &[FALLBACK_TERMINAL]),
            Some(FALLBACK_TERMINAL.into())
        );
    }

    #[test]
    fn the_persons_choice_comes_before_the_systems() {
        let personal = format!("[Default Applications]\n{TERMINAL_HANDLER}={GHOSTTY}\n");
        let system = format!("[Default Applications]\n{TERMINAL_HANDLER}=kitty.desktop\n");
        let installed = [FALLBACK_TERMINAL, GHOSTTY, "kitty.desktop"];
        assert_eq!(chosen(Some(&personal), Some(&system), &installed), Some(GHOSTTY.into()));
        assert_eq!(chosen(None, Some(&system), &installed), Some("kitty.desktop".into()));
    }

    #[test]
    fn only_the_default_applications_section_names_a_default() {
        let personal = format!(
            "[Added Associations]\n{TERMINAL_HANDLER}={GHOSTTY}\n\n[Default Applications]\ntext/plain=foot.desktop\n"
        );
        assert_eq!(
            chosen(Some(&personal), None, &[FALLBACK_TERMINAL, GHOSTTY]),
            Some(FALLBACK_TERMINAL.into())
        );
    }

    #[test]
    fn the_first_installed_of_several_defaults_is_started() {
        let personal = format!("[Default Applications]\n{TERMINAL_HANDLER}=gone.desktop;{GHOSTTY};\n");
        assert_eq!(
            chosen(Some(&personal), None, &[FALLBACK_TERMINAL, GHOSTTY]),
            Some(GHOSTTY.into())
        );
    }

    #[test]
    fn with_no_terminal_installed_there_is_none_to_start() {
        assert_eq!(chosen(None, None, &[]), None);
    }

    #[test]
    fn the_browser_is_the_persons_choice_then_the_systems_among_those_installed() {
        const CHROME: &str = "google-chrome.desktop";
        const CHROMIUM: &str = "chromium.desktop";
        let chosen = |personal: Option<&str>, installed: &[&str]| {
            let entries: Vec<_> = installed.iter().map(|id| entry(id)).collect();
            let list = |id: &str| format!("[Default Applications]\n{BROWSER_HANDLER}={id}\n");
            let personal = personal.map(list);
            default_browser(personal.as_deref(), Some(&list(CHROMIUM)), &entries).map(|e| e.id.clone())
        };
        assert_eq!(chosen(Some(CHROME), &[CHROMIUM, CHROME]), Some(CHROME.into()));
        assert_eq!(chosen(None, &[CHROMIUM, CHROME]), Some(CHROMIUM.into()));
        assert_eq!(chosen(Some(CHROME), &[CHROMIUM]), Some(CHROMIUM.into()));
        assert_eq!(chosen(Some(CHROME), &[FALLBACK_TERMINAL]), None);
    }
}
