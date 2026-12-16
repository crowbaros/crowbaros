// SPDX-License-Identifier: MIT

use super::printable;
use crate::appearance::{
    AccentChange, AppearanceField, ChangeSource, CursorChange, FontChange, HistoryEntry, HistoryPage, HistoryResult,
    HistoryStatus, HistoryValues, IconChange, LookupStatus, WallpaperKind, WallpaperOrigin,
};
use crate::describe::ActionId;

fn timestamp(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map_or_else(
            || "Time unavailable".into(),
            |time| time.format("%F %T UTC").to_string(),
        )
}

fn font_field(field: AppearanceField) -> bool {
    matches!(field, AppearanceField::InterfaceFont | AppearanceField::MonospaceFont)
}

fn icon_field(field: AppearanceField) -> bool {
    matches!(
        field,
        AppearanceField::IconTreatment | AppearanceField::IconLock | AppearanceField::FolderColor
    )
}

fn cursor_field(field: AppearanceField) -> bool {
    matches!(field, AppearanceField::CursorFamily | AppearanceField::CursorSize)
}

fn fields(
    changes: &[AppearanceField],
    accents: &[AccentChange],
    fonts: &[FontChange],
    icons: &[IconChange],
    cursors: &[CursorChange],
) -> String {
    changes
        .iter()
        .filter(|field| **field != AppearanceField::Accent || accents.is_empty())
        .filter(|field| !font_field(**field) || fonts.is_empty())
        .filter(|field| !icon_field(**field) || icons.is_empty())
        .filter(|field| !cursor_field(**field) || cursors.is_empty())
        .map(|field| field.label().to_owned())
        .chain(accents.iter().map(|edit| printable(&edit.to_string())))
        .chain(fonts.iter().map(|edit| printable(&edit.to_string())))
        .chain(icons.iter().map(|edit| printable(&edit.to_string())))
        .chain(cursors.iter().map(|edit| printable(&edit.to_string())))
        .collect::<Vec<_>>()
        .join(", ")
}

fn choice(values: &HistoryValues, field: AppearanceField) -> String {
    let toggle = |enabled| if enabled { "on" } else { "off" };
    let value = match field {
        AppearanceField::Theme => &values.theme_id,
        AppearanceField::Visual(field) => field.value(values.visuals),
        AppearanceField::InterfaceFont => return values.typography.requested().interface.choice.to_string(),
        AppearanceField::MonospaceFont => return values.typography.requested().monospace.choice.to_string(),
        AppearanceField::IconTreatment => return format!("{:?}", values.icons.resolve(values.studio).treatment.choice),
        AppearanceField::FolderColor => return format!("{:?}", values.icons.resolve(values.studio).folder.choice),
        AppearanceField::IconLock => toggle(values.icons.locked.is_some()),
        AppearanceField::CursorFamily => return values.cursor.selection().family.to_string(),
        AppearanceField::CursorSize => return values.cursor.selection().size.to_string(),
        AppearanceField::Accent => {
            let mut explanation = values.accent.explanation();
            if let Some(local) = values.masked_accent() {
                explanation.push_str(" · ");
                explanation.push_str(&local);
            }
            return explanation;
        }
        AppearanceField::Wallpaper => {
            let Some(info) = &values.picture else {
                return values.wallpaper.slug().to_owned();
            };
            match info.origin {
                WallpaperOrigin::Personal => "personal picture",
                WallpaperOrigin::Bundled => values
                    .background
                    .as_deref()
                    .filter(|_| values.background_revision.as_ref() == Some(&info.revision))
                    .unwrap_or("bundled picture"),
                WallpaperOrigin::Ambiguous => "picture",
            }
        }
        AppearanceField::Studio => toggle(values.studio),
        AppearanceField::ReducedMotion => toggle(values.reduced_motion),
        AppearanceField::HighContrast => toggle(values.high_contrast),
    };
    printable(value)
}

fn changes(entry: &HistoryEntry) -> String {
    let mut items = Vec::new();
    if !entry.fields.contains(&AppearanceField::Theme) {
        items.push(printable(&entry.after.theme_id));
    }
    for &field in &entry.fields {
        if (font_field(field) && !entry.font_changes.is_empty())
            || (icon_field(field) && !entry.icon_changes.is_empty())
            || (cursor_field(field) && !entry.cursor_changes.is_empty())
        {
            continue;
        }
        if field == AppearanceField::Accent && !entry.accent_changes.is_empty() {
            items.extend(entry.accent_changes.iter().map(|edit| printable(&edit.to_string())));
            if entry.before.accent != entry.after.accent || entry.before.theme_accent != entry.after.theme_accent {
                items.push(format!("displayed {}", choice(&entry.after, field)));
            }
            continue;
        }
        let before = choice(&entry.before, field);
        let after = choice(&entry.after, field);
        let label = field.label();
        if before == after {
            items.push(format!("updated {label} ({after})"));
        } else {
            items.push(format!("{label} {before} → {after}"));
        }
    }
    items.extend(entry.font_changes.iter().map(|edit| printable(&edit.to_string())));
    items.extend(entry.icon_changes.iter().map(|edit| printable(&edit.to_string())));
    items.extend(entry.cursor_changes.iter().map(|edit| printable(&edit.to_string())));
    items.join(", ")
}

pub(super) fn page(page: &HistoryPage) -> String {
    let mut lines = Vec::new();
    let mut flags = String::new();
    if let Some(lookup) = &page.lookup {
        let mut what = if lookup.agent {
            flags.push_str(" --agent");
            "Agent edits".to_string()
        } else {
            "appearances".to_string()
        };
        if let Some(date) = &lookup.on {
            let date = printable(date);
            what.push_str(&format!(" on {date}"));
            flags.push_str(&format!(" --on {date}"));
        }
        if let Some(time) = &lookup.at {
            let time = printable(time);
            what.push_str(&format!(" at {time}"));
            flags.push_str(&format!(" --at {time}"));
        }
        match lookup.status {
            LookupStatus::Missing => {
                return format!(
                    "No saved {what}. History keeps the latest 30 changes and pinned entries unless removed."
                );
            }
            LookupStatus::End => return format!("No older {what} in this range."),
            LookupStatus::Choose => {
                lines.push(format!("{} matching {what}. Which revision do you mean?", lookup.total))
            }
            LookupStatus::Single => lines.push(format!("One match for {what}.")),
        }
        lines.push(format!(
            "Current revision {}. Times are local.",
            lookup.current_revision
        ));
    } else if page.entries.is_empty() {
        return "No saved appearances in this range.".to_string();
    }
    for entry in &page.entries {
        let pin = if entry.pinned { " (pinned)" } else { "" };
        let actor = if entry.from_agent { "Agent " } else { "" };
        let source = match entry.source {
            ChangeSource::Appearance => "appearance",
            ChangeSource::Theme => "theme",
            ChangeSource::Wallpaper => "wallpaper",
            ChangeSource::Restore => "restore",
            ChangeSource::Undo => "undo",
            ChangeSource::Reset => "reset",
        };
        let time = if page.lookup.is_some() {
            entry.local_time.map_or_else(
                || "Time unavailable".into(),
                |time| time.format("%F %T %:z").to_string(),
            )
        } else {
            timestamp(entry.unix_seconds)
        };
        lines.push(format!(
            "{}{pin}\t{time}\t{actor}{source}\t{}",
            entry.revision,
            changes(entry)
        ));
    }
    if let Some(before) = page.next_before {
        lines.push(format!(
            "Older changes\n  crowbar appearance history{flags} --before {before}"
        ));
    }
    lines.join("\n")
}

pub(super) fn outcome(id: ActionId, result: &HistoryResult) -> String {
    let source = result.source_revision;
    let active = &result.appearance;
    let revision = active.revision;
    let changed = fields(
        &result.fields,
        &result.accent_changes,
        &result.font_changes,
        &result.icon_changes,
        &result.cursor_changes,
    );
    let overlaps = fields(
        &result.conflicts,
        &result.accent_conflicts,
        &result.font_conflicts,
        &result.icon_conflicts,
        &result.cursor_conflicts,
    );
    let mut lines = Vec::new();
    match result.status {
        HistoryStatus::NeedsDecision => {
            lines.push(format!(
                "Nothing changed. Later edits overlap revision {source} in {overlaps}."
            ));
            lines.push("Compare the changes with 'crowbar appearance history'.".to_string());
            if !changed.is_empty() {
                lines.push(format!("You can undo {changed} separately."));
            }
            lines.push(format!(
                "Keep the later edits\n  crowbar theme undo {source} --overlap keep --expected-revision {revision}"
            ));
            lines.push(format!(
                "Undo the overlapping fields too\n  crowbar theme undo {source} --overlap replace --expected-revision {revision}"
            ));
        }
        HistoryStatus::Applied => {
            if id == ActionId::ThemeUndo {
                lines.push(format!(
                    "Undid {changed} from revision {source}. Saved revision {revision}."
                ));
            } else {
                lines.push(format!(
                    "Restored revision {source} as revision {revision}. Changed {changed}."
                ));
            }
        }
        HistoryStatus::Unchanged => lines.push(format!("No changes. Revision {revision} remains active.")),
    }
    if result.status != HistoryStatus::NeedsDecision && !overlaps.is_empty() {
        lines.push(format!("Kept later edits. Skipped {overlaps}."));
    }
    let wallpaper = active
        .selected_background
        .as_deref()
        .unwrap_or(match active.wallpaper_origin {
            WallpaperKind::BuiltIn => active.wallpaper.slug(),
            WallpaperKind::Bundled => "bundled picture",
            WallpaperKind::Personal => "personal picture",
            WallpaperKind::Ambiguous => "picture",
        });
    lines.push(format!(
        "Active theme: {}. Wallpaper: {}.",
        printable(&active.theme_id),
        printable(wallpaper)
    ));
    for warning in &result.warnings {
        lines.push(format!("Warning: {}", printable(warning)));
    }
    lines.join("\n")
}
