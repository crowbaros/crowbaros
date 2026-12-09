// SPDX-License-Identifier: MIT
//! The reader of the text WirePlumber's `wpctl status` prints.
//!
//! [`read`] takes that text and gives back its sections and their rows. It
//! runs no process and changes no setting. Which rows a caller takes, and what
//! it does with them, is the caller's own.

#[cfg(test)]
mod tests;

/// A tree of `wpctl status`, named by the heading it is printed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTree {
    Audio,
    Video,
    Settings,
}

impl StatusTree {
    fn from_heading(line: &str) -> Option<Self> {
        match line.trim() {
            "Audio" => Some(Self::Audio),
            "Video" => Some(Self::Video),
            "Settings" => Some(Self::Settings),
            _ => None,
        }
    }
}

/// A list inside a tree, named by its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusList {
    Devices,
    Sinks,
    Sources,
    Filters,
    Streams,
}

impl StatusList {
    fn from_label(stripped: &str) -> Option<Self> {
        [
            ("Devices:", Self::Devices),
            ("Sinks:", Self::Sinks),
            ("Sources:", Self::Sources),
            ("Filters:", Self::Filters),
            ("Streams:", Self::Streams),
        ]
        .into_iter()
        .find_map(|(label, list)| stripped.starts_with(label).then_some(list))
    }
}

/// The rows from one heading or label to the next, in the order of the text.
///
/// A heading opens a section with no list, and each label under it opens a
/// section of that tree with the list the label names.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusSection<'a> {
    pub tree: StatusTree,
    pub list: Option<StatusList>,
    pub rows: Vec<StatusRow<'a>>,
}

/// A row of the form `id. name`, with `[vol: ...]` after the name where
/// WirePlumber prints one, and `*` before the ID where the row is the default.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusRow<'a> {
    pub is_default: bool,
    /// `None` where the text before the first `.` is not a number.
    pub id: Option<u32>,
    pub name: &'a str,
    /// `None` where the row has no `[vol:`.
    pub volume: Option<StatusVolume>,
}

/// What a row's `[vol: ...]` holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusVolume {
    /// The number as printed, where `1.0` is 100 percent, neither clamped nor
    /// checked. `None` where no number follows `[vol:`.
    pub level: Option<f32>,
    pub muted: bool,
}

/// Reads the sections of `wpctl status` and the rows of each.
///
/// Lines before the first heading belong to no section and are left out, as
/// is a line that is neither a heading, a label, nor a row with a name.
pub fn read(text: &str) -> Vec<StatusSection<'_>> {
    let mut sections: Vec<StatusSection<'_>> = Vec::new();
    for line in text.lines() {
        if let Some(tree) = StatusTree::from_heading(line) {
            sections.push(StatusSection {
                tree,
                list: None,
                rows: Vec::new(),
            });
            continue;
        }
        let Some(section) = sections.last_mut() else {
            continue;
        };
        let stripped = strip_tree_prefix(line);
        if let Some(list) = StatusList::from_label(stripped) {
            let tree = section.tree;
            sections.push(StatusSection {
                tree,
                list: Some(list),
                rows: Vec::new(),
            });
        } else if let Some(row) = read_row(stripped) {
            section.rows.push(row);
        }
    }
    sections
}

fn strip_tree_prefix(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '├' | '└' | '─' | '|' | '-' | '`'))
}

fn read_row(stripped: &str) -> Option<StatusRow<'_>> {
    let (is_default, rest) = match stripped.strip_prefix('*') {
        Some(after_star) => (true, after_star.trim_start()),
        None => (false, stripped),
    };
    let (id, after_id) = rest.split_once('.')?;
    let after_id = after_id.trim();
    let (name, volume) = match after_id.rsplit_once("[vol:") {
        Some((name, volume)) => (name.trim(), Some(read_volume(volume))),
        None => (after_id, None),
    };
    if name.is_empty() {
        return None;
    }
    Some(StatusRow {
        is_default,
        id: id.trim().parse().ok(),
        name,
        volume,
    })
}

fn read_volume(after_label: &str) -> StatusVolume {
    let inner = after_label.trim().trim_end_matches(']').trim();
    StatusVolume {
        level: inner.split_whitespace().next().and_then(|number| number.parse().ok()),
        muted: inner.contains("MUTED"),
    }
}
