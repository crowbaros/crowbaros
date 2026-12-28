mod packs;
mod record;
mod remote;
mod system_copy;
mod time_zone;
mod transfer;
mod updates;

use crate::appearance::library::{
    ArtworkResult, ContrastReport, ImportReport, ThemeDeletion, ThemeDetails, ThemeOrigin, ThemeReceipt,
    marketplace::MarketplacePage,
};
use crate::bluetooth::BluetoothSnapshot;
use crate::displays::{DisplayConfigured, DisplayDecided, DisplayList};

use crate::appearance::{
    AppReport, Appearance, LockScreenAppearance, ThemeEntry, ThemeList, TrialCanceled, TrialInfo, WallpaperList,
};
use crate::apps::{self, AppList, AppStartResult};
use crate::describe::ActionId;
use crate::diagnostics::CoreCopy;
use crate::idle_art::IdleArtState;
use crate::input::Input;
use crate::network::{LinkState, NetworkSnapshot, WifiState};
use crate::packs::{FontsReport, IconPacksReport, PackChange};
use crate::power::{self, Power, PowerActResult};
use crate::services::{self, Service, ServiceAct, ServiceActResult, ServiceList};
use crate::snapshots::{SnapshotChange, SnapshotInventory};
use crate::software::{INCOMPLETE_RESULTS, SoftwarePackage, SoftwareResult, SoftwareSearchResult};
use crate::sound::SoundSnapshot;
use crate::text::{printable, size as size_of};
use crate::theme::ValidationReport;
use crate::vendor_apps::{
    HeldBy, VendorAppCheckResult, VendorAppCheckStatus, VendorAppDetails, VendorAppDiscardResult,
    VendorAppInstallResult, VendorAppList, VendorAppNextResult, VendorAppRemoveResult, VendorAppSaveResult,
    VendorAppSystemProgram, VendorAppUpdateResult,
    recipe::{Entry, TakenFrom, paragraphs},
};
use crate::windows::placement::{AppRule, Placement, PlacementReport};
use crate::windows::{
    WindowCloseAnswer, WindowFocused, WindowList, WindowMinimized, WindowMoved, WindowUnminimized, WorkspaceShown,
};
use serde_json::Value;
use std::fmt::Write;

fn placement_report(report: PlacementReport) -> String {
    let rectangle = |p: Placement| {
        format!(
            "left {} bp, top {} bp, {} × {} bp ({})",
            p.x_bp,
            p.y_bp,
            p.width_bp,
            p.height_bp,
            if p.apply_size {
                "position and size"
            } else {
                "position only"
            }
        )
    };
    let mut text = if report.live {
        "Live via Fulcrum"
    } else {
        "Saved locally"
    }
    .to_owned();
    let default = report
        .settings
        .global
        .map_or_else(|| "CrowbarOS default".into(), rectangle);
    let _ = write!(text, "\nGlobal: {default}");
    for (app_id, rule) in report.settings.apps {
        let value = match rule {
            AppRule::Custom { placement } => rectangle(placement),
            AppRule::AppDefault {} => "App default".into(),
        };
        let _ = write!(text, "\n{app_id}: {value}");
    }
    text
}

fn saved_theme(receipt: &ThemeReceipt) -> String {
    let mut text = format!(
        "Saved {} ({}) · {} · version {}. Desktop unchanged.",
        receipt.name.escape_debug(),
        receipt.id,
        receipt.appearance.label(),
        receipt.version
    );
    for (index, name) in receipt.backgrounds.iter().enumerate() {
        let _ = write!(text, "\n{index}  {}", name.escape_debug());
    }
    if let Some(report) = &receipt.import {
        for (title, detail) in report.rows() {
            let _ = write!(text, "\n{title} · {detail}");
        }
    }
    if let Some(left) = receipt.import.as_ref().and_then(ImportReport::wallpapers_left) {
        let _ = write!(
            text,
            "\nNot downloaded · {}, {} MB. Download them with this theme open in Theme Studio, or delete it and import it again with --all-wallpapers.",
            counted(left.count as u64, "wallpaper"),
            left.bytes.div_ceil(1_000_000)
        );
    }
    text.push_str(&contrast(&receipt.contrast));
    text
}

fn counted(count: u64, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn span(minutes: u64) -> String {
    match minutes {
        0..60 => counted(minutes, "minute"),
        60..2880 => counted(minutes / 60, "hour"),
        _ => counted(minutes / 1440, "day"),
    }
}

fn marketplace(page: &MarketplacePage) -> String {
    let mut lines: Vec<_> = page
        .warning
        .iter()
        .map(|warning| match page.age_minutes {
            Some(minutes) => format!("{warning} This list is {} old.", span(minutes)),
            None => format!("{warning} This list is older."),
        })
        .collect();
    if page.themes.is_empty() {
        lines.push("No theme matches.".to_owned());
    }
    for theme in &page.themes {
        let mut line = format!(
            "{}  {} by {} ({})",
            theme.slug,
            theme.name,
            theme.author,
            theme.appearance.label()
        );
        if theme.featured {
            line.push_str(" · Featured");
        }
        if let Some(id) = &theme.library_id {
            let _ = write!(line, " · In the library as {id}");
        }
        lines.push(line);
    }
    if let Some(offset) = page.next_offset {
        lines.push(format!("{} themes in all. More: add --offset {offset}", page.total));
    }
    lines.join("\n")
}

fn contrast(report: &ContrastReport) -> String {
    if report.failing == 0 {
        return String::new();
    }
    let pairs = if report.failing == 1 { "pair" } else { "pairs" };
    let mut text = format!(
        "\nBelow target · {} {pairs} · {} after correction",
        report.failing, report.remaining
    );
    for pair in &report.pairs {
        let row = if pair.selected { "selected " } else { "" };
        let _ = write!(
            text,
            "\n{} on {row}{} · {:.2}:1 (target {:.1}:1)",
            pair.foreground, pair.background, pair.ratio, pair.minimum
        );
    }
    text
}

fn listed(theme: &ThemeEntry) -> String {
    let mut text = format!(
        "{}  {} ({}, {})",
        theme.id,
        theme.name.escape_debug(),
        theme.appearance.label(),
        match theme.origin {
            ThemeOrigin::Shipped => "shipped",
            ThemeOrigin::Installed => "installed",
            ThemeOrigin::Personal => "personal",
        }
    );
    for (marked, label) in [
        (theme.modified, "Modified"),
        (theme.hidden, "Deleted"),
        (theme.favorite == Some(true), "Favorite"),
    ] {
        if marked {
            let _ = write!(text, " · {label}");
        }
    }
    if let Some(rank) = theme.recent_rank {
        let _ = write!(text, " · Recent {rank}");
    }
    text
}

fn details(theme: &ThemeDetails) -> String {
    let mut text = format!("{}\nversion: {}", listed(&theme.entry), theme.entry.version);
    if !theme.author.is_empty() {
        let _ = write!(text, "\nauthor: {}", theme.author.escape_debug());
    }
    if let Some(credits) = &theme.credits {
        let _ = write!(text, "\ncredits: {}", credits.escape_debug());
    }
    for (index, name) in theme.entry.backgrounds.iter().enumerate() {
        let _ = write!(text, "\n{index}  {}", name.escape_debug());
    }
    for (role, color) in &theme.roles {
        let after = color.correction.map_or_else(String::new, |value| format!(" → {value}"));
        let _ = write!(
            text,
            "\n{}  {}{after} · {}",
            role.label(),
            color.value,
            color.link.label()
        );
    }
    text.push_str(&contrast(&theme.contrast));
    text
}

fn wallpaper_list(list: &WallpaperList) -> String {
    let mut lines = Vec::new();
    for entry in &list.wallpapers {
        let mark = if list.shown.as_ref() == Some(&entry.wallpaper) {
            "* "
        } else {
            "  "
        };
        let mut line = format!("{mark}{}", entry.wallpaper.escape_debug());
        if !entry.themes.is_empty() {
            let _ = write!(line, "  {}", entry.themes.join(", ").escape_debug());
        }
        if list.lock_screen.as_ref() == Some(&entry.wallpaper) {
            line.push_str("  (lock screen)");
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn lock_wallpaper(shown: &LockScreenAppearance, origin: &Value) -> Vec<String> {
    let mut lines = vec![
        format!("lock-wallpaper: {}", shown.wallpaper),
        format!("lock-wallpaper-origin: {}", origin.as_str().unwrap_or_default()),
        format!(
            "lock-wallpaper-choice: {}",
            shown.wallpaper_choice.as_deref().unwrap_or("none").escape_debug()
        ),
        format!("lock-fit: {}", shown.wallpaper_adjustments.fit.label()),
        format!("lock-dim: {}%", shown.wallpaper_adjustments.dim.percent()),
        format!("lock-tint: {}", shown.wallpaper_adjustments.tint),
    ];
    let revision = shown.wallpaper_revision.as_ref();
    lines.extend(revision.map(|revision| format!("lock-wallpaper-revision: {revision}")));
    lines
}

fn preview(info: &TrialInfo) -> String {
    let picture = if info.keeps_photo {
        "your photo".to_owned()
    } else {
        info.background
            .as_deref()
            .unwrap_or("built-in wallpaper")
            .escape_debug()
            .to_string()
    };
    format!(
        "Trying {} with {} for up to {} seconds (saved revision {}, preview {}).\nKeep with crowbar theme apply {} --trial {}\nCancel with crowbar theme cancel {}",
        info.theme_id,
        picture,
        info.expires_in_seconds,
        info.base_revision,
        info.sequence,
        info.theme_id,
        info.trial_id,
        info.trial_id
    )
}

/// Format an action's typed JSON output for a person at a terminal.
pub fn format_human(id: ActionId, output: &Value) -> String {
    match id {
        ActionId::ViewerInfo
        | ActionId::ViewerFrame
        | ActionId::ViewerPage
        | ActionId::ViewerText
        | ActionId::ViewerOpen
        | ActionId::ViewerCompare
        | ActionId::ViewerJump => serde_json::to_string_pretty(output).unwrap_or_default(),
        ActionId::GitClone => format!("Cloned into {}", output["destination"].as_str().unwrap_or_default()),
        ActionId::AppearanceGet
        | ActionId::AppearanceSet
        | ActionId::AppearanceReset
        | ActionId::AppearanceUndo
        | ActionId::ThemeApply
        | ActionId::WallpaperSet
        | ActionId::WallpaperPin
        | ActionId::WallpaperFollow
        | ActionId::WallpaperAdjust
        | ActionId::WallpaperNext => {
            if let Ok(app) = serde_json::from_value::<Appearance>(output.clone()) {
                let mut lines = vec![
                    format!("revision: {}", app.revision),
                    format!("theme: {} ({})", app.theme_id, app.appearance.label()),
                    format!("theme-changed: {}", app.theme_changed),
                    format!("accent: {}", app.accent),
                    format!(
                        "background: {}",
                        app.background.as_deref().unwrap_or("none").escape_debug()
                    ),
                    format!(
                        "selected-background: {}",
                        app.selected_background.as_deref().unwrap_or("none").escape_debug()
                    ),
                    format!("wallpaper: {}", app.wallpaper),
                    format!(
                        "wallpaper-origin: {}",
                        output["wallpaper_origin"].as_str().unwrap_or_default()
                    ),
                    format!("wallpaper-pinned: {}", app.wallpaper_pinned),
                    format!(
                        "wallpaper-choice: {}",
                        app.wallpaper_choice.as_deref().unwrap_or("none").escape_debug()
                    ),
                    format!("wallpaper-fit: {}", app.wallpaper_adjustments.fit.label()),
                    format!("wallpaper-dim: {}%", app.wallpaper_adjustments.dim.percent()),
                    format!("wallpaper-tint: {}", app.wallpaper_adjustments.tint),
                    format!("lock-layout: {}", app.lock_screen.layout),
                    format!("lock-card-timeout: {}", app.lock_screen.card_timeout.label()),
                    format!("lock-card-reveal: {}", app.lock_screen.card_reveal.label()),
                    format!("lock-clock-dim: {}%", app.lock_screen.clock_dim.percent()),
                    format!("lock-hide-clock: {}", app.lock_screen.hide_clock),
                    format!("lock-follows-desktop: {}", app.lock_screen.follows_desktop),
                    format!("interface-font: {}", app.typography.interface),
                    format!("monospace-font: {}", app.typography.monospace),
                    format!("text-size: {}", app.text_size),
                    format!("icon-treatment: {}", app.icons.treatment),
                    format!("folder-color: {}", app.icons.folder),
                    format!("app-icons: {}", app.icons.apps),
                    format!("cursor-family: {}", app.cursor.family),
                    format!("cursor-size: {}", app.cursor.size),
                    format!("reduced-motion: {}", app.reduced_motion),
                    format!("can-undo: {}", app.can_undo),
                    format!("changed-by-agent: {}", app.changed_by_agent),
                    format!("automation-paused: {}", app.automation_paused),
                ];
                if !app.lock_screen.follows_desktop {
                    lines.extend(lock_wallpaper(
                        &app.lock_screen,
                        &output["lock_screen"]["wallpaper_origin"],
                    ));
                }
                lines.extend(
                    app.apps
                        .iter()
                        .map(|(terminal, support)| format!("{}: {}", terminal.label(), support.description())),
                );
                if app.contrast_adjusted {
                    lines.push("Low contrast. Display colors adjusted for readability. The theme is unchanged.".into());
                }
                lines.extend(
                    crowbar_theme::style::StyleField::ALL
                        .map(|field| format!("{}: {}", field.label(), field.value(app.visuals))),
                );
                if let Some(revision) = app.background_revision {
                    lines.push(format!("background-revision: {revision}"));
                }
                if let Some(revision) = app.wallpaper_revision {
                    lines.push(format!("wallpaper-revision: {revision}"));
                }
                if let Ok(info) = serde_json::from_value::<TrialInfo>(output["trial"].clone()) {
                    lines.push(preview(&info));
                }
                if app.custom_wallpaper {
                    lines.push("custom-wallpaper: true".to_string());
                }
                if let Some(warnings) = output.get("warnings").and_then(Value::as_array) {
                    for warning in warnings.iter().filter_map(Value::as_str) {
                        lines.push(format!("warning: {}", warning.escape_debug()));
                    }
                }
                if let Some(change) = output["lock_screen_change"].as_str() {
                    lines.push(change.to_owned());
                }
                if let Ok(report) = serde_json::from_value::<AppReport>(output["applications"].clone())
                    && let Some(notice) = report.restart_notice()
                {
                    lines.push(notice);
                }
                lines.join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::WallpaperList => serde_json::from_value::<WallpaperList>(output.clone())
            .map_or_else(|_| output.to_string(), |list| wallpaper_list(&list)),
        ActionId::WallpaperAdd => {
            let id = output["wallpaper"].as_str().unwrap_or_default().escape_debug();
            format!("Added {id}. Desktop unchanged.\nShow it with crowbar wallpaper set \"{id}\".")
        }
        ActionId::WallpaperRemove => format!(
            "Moved {} to the Trash.",
            output["wallpaper"].as_str().unwrap_or_default().escape_debug()
        ),
        ActionId::ThemePreview => serde_json::from_value::<TrialInfo>(output.clone())
            .map_or_else(|_| output.to_string(), |info| preview(&info)),
        ActionId::ThemeCancel => serde_json::from_value::<TrialCanceled>(output.clone()).map_or_else(
            |_| output.to_string(),
            |canceled| format!("Preview canceled. Showing saved revision {}.", canceled.revision),
        ),
        ActionId::AppearanceSync => {
            serde_json::from_value::<AppReport>(output.clone()).map_or_else(|_| output.to_string(), AppReport::summary)
        }
        ActionId::ThemeFavorite => serde_json::from_value::<crate::appearance::FavoriteResult>(output.clone())
            .map_or_else(
                |_| output.to_string(),
                |mark| {
                    if mark.favorite {
                        format!("Added {} to favorites.", mark.id)
                    } else {
                        format!("Removed {} from favorites.", mark.id)
                    }
                },
            ),
        ActionId::ThemeCreate | ActionId::ThemeEdit => serde_json::from_value::<ThemeReceipt>(output.clone())
            .map_or_else(|_| output.to_string(), |receipt| saved_theme(&receipt)),
        ActionId::ThemeShow => serde_json::from_value::<ThemeDetails>(output.clone())
            .map_or_else(|_| output.to_string(), |theme| details(&theme)),
        ActionId::ThemeReset | ActionId::ThemeRestore => serde_json::from_value::<ThemeEntry>(output.clone())
            .map_or_else(
                |_| output.to_string(),
                |theme| format!("{}\nversion: {}", listed(&theme), theme.version),
            ),
        ActionId::ThemeDelete => serde_json::from_value::<ThemeDeletion>(output.clone()).map_or_else(
            |_| output.to_string(),
            |deleted| {
                let desktop = deleted.desktop_theme.map_or_else(
                    || "Desktop unchanged.".to_owned(),
                    |theme| format!("The desktop now shows {theme}."),
                );
                let back = if deleted.hidden {
                    format!(" Bring it back with crowbar theme restore {}.", deleted.id)
                } else {
                    String::new()
                };
                let mut lines = vec![format!("Deleted {}. {desktop}{back}", deleted.id)];
                lines.extend(
                    deleted
                        .warnings
                        .iter()
                        .map(|warning| format!("warning: {}", warning.escape_debug())),
                );
                lines.extend(deleted.applications.and_then(AppReport::restart_notice));
                lines.join("\n")
            },
        ),
        ActionId::ThemeArtwork => serde_json::from_value::<ArtworkResult>(output.clone())
            .map_or_else(|_| output.to_string(), |result| result.message()),
        ActionId::FontsList => serde_json::from_value::<FontsReport>(output.clone())
            .map_or_else(|_| output.to_string(), |report| packs::fonts(&report)),
        ActionId::IconPacksList => serde_json::from_value::<IconPacksReport>(output.clone())
            .map_or_else(|_| output.to_string(), |report| packs::icon_packs(&report)),
        ActionId::FontsInstall
        | ActionId::FontsAdd
        | ActionId::FontsRemove
        | ActionId::IconPacksInstall
        | ActionId::IconPacksRemove => serde_json::from_value::<PackChange>(output.clone())
            .map_or_else(|_| output.to_string(), |change| packs::change(id, &change)),
        ActionId::ThemeDownload => serde_json::from_value::<crate::appearance::install::DownloadReport>(output.clone())
            .map_or_else(
                |_| output.to_string(),
                |report| {
                    format!(
                        "Downloaded {} bytes. Review with crowbar theme install --download {} --review",
                        report.bytes, report.download
                    )
                },
            ),
        ActionId::ThemeUpdate => serde_json::from_value::<crate::appearance::install::UpdateReport>(output.clone())
            .map_or_else(|_| output.to_string(), |report| report.message()),
        ActionId::ThemeInstall => serde_json::from_value::<crate::appearance::install::InstallReport>(output.clone())
            .map_or_else(|_| output.to_string(), |report| report.message()),
        ActionId::ThemeExport => serde_json::from_value::<crate::appearance::export::ExportReport>(output.clone())
            .map_or_else(|_| output.to_string(), |report| export_summary(&report)),
        ActionId::ThemeMarketplace => serde_json::from_value::<MarketplacePage>(output.clone())
            .map_or_else(|_| output.to_string(), |page| marketplace(&page)),
        ActionId::ThemeList => match serde_json::from_value::<ThemeList>(output.clone()) {
            Ok(page) => {
                let mut lines = vec![format!(
                    "Active theme: {} (revision {})",
                    page.active.theme_id, page.active.revision
                )];
                for theme in page.themes {
                    lines.push(listed(&theme));
                    lines.extend(
                        theme
                            .backgrounds
                            .iter()
                            .map(|name| format!("  {}", name.escape_debug())),
                    );
                }
                if let Some(offset) = page.next_offset {
                    lines.push(format!("More themes: crowbar theme list --offset {offset}"));
                }
                lines.join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::ThemeValidate => match serde_json::from_value::<ValidationReport>(output.clone()) {
            Ok(report) => {
                let version = report.version.map_or_else(String::new, |v| format!("@{v}"));
                let mut lines = vec![
                    format!("Valid theme {}{version} (schema v{})", report.id, report.schema_version),
                    format!(
                        "variants: {} (default {})",
                        report.variants.join(", "),
                        report.default_variant
                    ),
                ];
                if let Some(parent) = report.extends {
                    lines.push(format!("parent: {parent}"));
                }
                for warning in report.warnings {
                    let ratio = (warning.ratio * 1_000.).floor() / 1_000.;
                    lines.push(format!(
                        "warning: {} on {} measures {:.3}:1 (minimum {}:1)",
                        warning.path, warning.against, ratio, warning.minimum
                    ));
                }
                for restriction in report.export_restrictions {
                    lines.push(format!("export: {restriction}"));
                }
                lines.join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::DefaultAppsGet | ActionId::DefaultAppsSet => {
            let Ok(defaults) = serde_json::from_value::<crate::default_apps::DefaultApps>(output.clone()) else {
                return serde_json::to_string_pretty(output).unwrap_or_default();
            };
            let mut lines = Vec::new();
            for category in defaults.categories {
                lines.push(format!(
                    "{}  {}",
                    category.category.label(),
                    printable(&category.current_label())
                ));
                for app in category.candidates {
                    lines.push(format!("  {}  {}", printable(&app.id), printable(&app.name)));
                }
            }
            lines.join("\n")
        }
        ActionId::AppsList => {
            if let Ok(list) = serde_json::from_value::<AppList>(output.clone()) {
                if list.apps.is_empty() {
                    "No startable apps found.".to_string()
                } else {
                    list.apps
                        .iter()
                        .map(|app| {
                            if app.mime_types.is_empty() {
                                format!("{}\t{}", app.id, app.name)
                            } else {
                                format!("{}\t{}\t{}", app.id, app.name, app.mime_types.join(", "))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::AppsOpenFolder => {
            if let Ok(opened) = serde_json::from_value::<apps::OpenFolderResult>(output.clone()) {
                let name = match opened.app {
                    apps::FolderApp::Files => "Files",
                    apps::FolderApp::Terminal => "the terminal",
                };
                let workspace = if opened.started_for == apps::StartFor::Agent {
                    " in this thread's Agent's workspace"
                } else {
                    ""
                };
                format!("Opened {} with {name}{workspace}.", opened.path)
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::AppsStart => {
            if let Ok(started) = serde_json::from_value::<AppStartResult>(output.clone()) {
                match started.started_for {
                    apps::StartFor::Agent => {
                        format!(
                            "Started {} ({}) in this thread's Agent's workspace.",
                            started.name, started.id
                        )
                    }
                    apps::StartFor::Person => format!("Started {} ({}).", started.name, started.id),
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::RemoteEnable => "Remote access is on. Run crowbar remote pair to pair a device.".into(),
        ActionId::RemoteDisable => "Remote access is off.".into(),
        ActionId::RemoteStatus => remote::status(output),
        ActionId::RemotePair => remote::pair(output),
        ActionId::RemoteDevices => remote::devices(output),
        ActionId::RemoteRevoke => "Revoked this device’s access.".into(),
        ActionId::RemoteName => "Saved the machine name.".into(),
        ActionId::RecordStart => record::started(output),
        ActionId::RecordStop => record::saved(output),
        ActionId::RecordStatus | ActionId::RecordPause | ActionId::RecordResume => record::status(output),
        ActionId::RecordDiscard => "Moved the recording to the Trash.".into(),
        ActionId::SystemCopyCreate => system_copy::created(output),
        ActionId::SystemCopyList => system_copy::list(output),
        ActionId::SystemCopyRun => system_copy::ran(output),
        ActionId::SystemCopyChanges => system_copy::changes(output),
        ActionId::SystemCopyApply => system_copy::applied(output),
        ActionId::SystemCopyUndo => system_copy::undone(output),
        ActionId::SystemCopyApplied => system_copy::records(output),
        ActionId::SystemCopyDiscard => format!("Discarded system copy {}.", output["id"].as_str().unwrap_or_default()),
        ActionId::TimeZoneGet => time_zone::current(output),
        ActionId::TimeZoneSet => time_zone::changed(output),
        ActionId::TimeZoneList => time_zone::list(output),
        ActionId::ClockStatus => time_zone::clock(output),
        ActionId::ZoneSuggestionsGet | ActionId::ZoneSuggestionsSet => {
            format!("Suggest a time zone on a network in another one: {}", output["enabled"])
        }
        ActionId::TransferStatus => transfer::status(output),
        ActionId::TransferSet => transfer::config(output),
        ActionId::TransferDevices => transfer::devices(output),
        ActionId::TransferSend => format!(
            "Started transfer {}",
            output["id"].as_str().unwrap_or_default().escape_debug()
        ),
        ActionId::SpellingGet | ActionId::SpellingSet => format!("Check spelling as I type: {}", output["enabled"]),
        ActionId::TimeFormatGet | ActionId::TimeFormatSet => {
            format!("Times show in {}.", output["format"].as_str().unwrap_or_default())
        }
        ActionId::SpellingAdd => "The word is in your personal dictionary.".to_owned(),
        ActionId::SpellingRemove => "The word is absent from your personal dictionary.".to_owned(),
        ActionId::InputGet | ActionId::InputSet => {
            if let Ok(cfg) = serde_json::from_value::<Input>(output.clone()) {
                [
                    format!("layout: {}", cfg.layout),
                    format!("repeat-rate: {} keys/s", cfg.repeat_rate),
                    format!("repeat-delay: {} ms", cfg.repeat_delay),
                    format!("pointer-speed: {:+}", cfg.pointer_speed),
                    format!("natural-scroll: {}", cfg.natural_scroll),
                    format!("live: {}", cfg.live),
                ]
                .join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::SoundGet | ActionId::SoundSet => serde_json::from_value::<SoundSnapshot>(output.clone())
            .map_or_else(|_| output.to_string(), |state| format_sound(&state)),
        ActionId::BluetoothGet
        | ActionId::BluetoothSet
        | ActionId::BluetoothScan
        | ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => serde_json::from_value::<BluetoothSnapshot>(output.clone())
            .map_or_else(|_| output.to_string(), |state| format_bluetooth(id, &state)),
        ActionId::NetworkGet
        | ActionId::NetworkSet
        | ActionId::NetworkScan
        | ActionId::NetworkConnect
        | ActionId::NetworkDisconnect
        | ActionId::NetworkForget => serde_json::from_value::<NetworkSnapshot>(output.clone())
            .map_or_else(|_| output.to_string(), |state| format_network(&state)),
        ActionId::DisplaysList => serde_json::from_value::<DisplayList>(output.clone()).map_or_else(
            |_| serde_json::to_string_pretty(output).unwrap_or_default(),
            |list| format_displays(&list),
        ),
        ActionId::DisplaysConfigure => serde_json::from_value::<DisplayConfigured>(output.clone()).map_or_else(
            |_| serde_json::to_string_pretty(output).unwrap_or_default(),
            |done| format_configured(&done),
        ),
        ActionId::DisplaysKeep | ActionId::DisplaysRevert => serde_json::from_value::<DisplayDecided>(output.clone())
            .map_or_else(
                |_| serde_json::to_string_pretty(output).unwrap_or_default(),
                |done| {
                    let name = printable(&done.name);
                    if done.kept {
                        format!("{name} keeps its new mode.")
                    } else {
                        format!("That trial on {name} has ended.")
                    }
                },
            ),
        ActionId::PowerGet | ActionId::PowerSet => {
            if let Ok(cfg) = serde_json::from_value::<Power>(output.clone()) {
                [
                    format!(
                        "lock-after: {} ({}s)",
                        power::format_timeout(cfg.lock_after_secs),
                        cfg.lock_after_secs
                    ),
                    format!(
                        "suspend-after: {} ({}s)",
                        power::format_timeout(cfg.suspend_after_secs),
                        cfg.suspend_after_secs
                    ),
                    format!("live: {}", cfg.live),
                ]
                .join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::PowerLock => "Locked.".to_string(),
        ActionId::IdleArtGet | ActionId::IdleArtSet | ActionId::IdleArtDisable => {
            if let Ok(state) = serde_json::from_value::<IdleArtState>(output.clone()) {
                [
                    format!("enabled: {}", state.settings.enabled),
                    format!("installed: {}", state.installed),
                    format!("wake_on_mouse: {}", state.settings.wake_on_mouse),
                    format!("profile: {:?}", state.settings.profile).to_lowercase(),
                    format!("fixed: {}", state.settings.fixed),
                    format!("gentle: {}", state.settings.gentle),
                    format!("dim: {}", state.settings.dim),
                    format!("natural: {}", state.settings.natural),
                ]
                .join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::SnapshotsList => {
            if let Ok(inv) = serde_json::from_value::<SnapshotInventory>(output.clone()) {
                let mut lines = Vec::new();
                if let Some(pending) = &inv.pending {
                    lines.push(format!("pending: {pending}"));
                }
                if inv.snapshots.is_empty() {
                    lines.push("No system snapshots yet.".to_string());
                } else {
                    for snap in &inv.snapshots {
                        let size = snap
                            .exclusive_bytes
                            .map_or_else(|| "size unavailable".to_string(), |n| format!("{n} bytes exclusive"));
                        lines.push(format!("{}\t{}\t{size}", snap.label, snap.created));
                    }
                }
                lines.join("\n")
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => {
            match serde_json::from_value::<PowerActResult>(output.clone()) {
                Ok(res) if res.action == "restart" => "Restarting.".to_string(),
                Ok(res) if res.action == "off" => "Powering off.".to_string(),
                Ok(res) if res.action == "sleep" => "Awake again.".to_string(),
                _ => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => {
            match serde_json::from_value::<SnapshotChange>(output.clone()) {
                Ok(res) if res.action == "create" => format!("Created snapshot '{}'.", res.label),
                Ok(res) if res.action == "restore" => format!(
                    "Snapshot '{}' is staged: the system files return to it at the next boot.",
                    res.label
                ),
                _ => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::SoftwareSearch => match serde_json::from_value::<SoftwareSearchResult>(output.clone()) {
            Ok(res) => format_software_search(&res),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::SoftwareShow => match serde_json::from_value::<SoftwarePackage>(output.clone()) {
            Ok(pkg) => format_software_show(&pkg),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::SoftwareInstall | ActionId::SoftwareRemove | ActionId::SoftwareUpdate => {
            if let Ok(res) = serde_json::from_value::<SoftwareResult>(output.clone()) {
                match res.action.as_str() {
                    "install" => format!("Installed: {}", res.packages.join(", ")),
                    "remove" => format!("Removed: {}", res.packages.join(", ")),
                    "update" => "System updates applied.".to_string(),
                    other => format!("Completed software {other}."),
                }
            } else {
                serde_json::to_string_pretty(output).unwrap_or_default()
            }
        }
        ActionId::SoftwareCheck | ActionId::SoftwareUpdateEverything | ActionId::SoftwareProgress => {
            updates::format(id, output).unwrap_or_else(|| serde_json::to_string_pretty(output).unwrap_or_default())
        }
        ActionId::ServicesList => match serde_json::from_value::<ServiceList>(output.clone()) {
            Ok(list) => {
                let width = list.services.iter().map(|s| s.name.len()).max().unwrap_or(0);
                list.services
                    .iter()
                    .map(|s| {
                        let kept = if s.kept_up.is_some() { "\tkept up" } else { "" };
                        format!("{:<width$}\t{}{kept}", s.name, printable(&services::describe_state(s)))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::ServicesShow => match serde_json::from_value::<Service>(output.clone()) {
            Ok(s) => {
                let mut lines = vec![
                    format!("{}: {}", s.name, printable(&services::describe_state(&s))),
                    format!("pid: {}", s.pid.map_or_else(|| "none".to_string(), |p| p.to_string())),
                    format!(
                        "at boot: {}",
                        match s.normally_up {
                            Some(true) => "up",
                            Some(false) => "down",
                            None => "unknown",
                        }
                    ),
                ];
                if let Some(what) = &s.kept_up {
                    lines.push(format!(
                        "kept up: {what}; services stop, services restart and services disable refuse it"
                    ));
                }
                lines.join("\n")
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::ServicesStart
        | ActionId::ServicesStop
        | ActionId::ServicesRestart
        | ActionId::ServicesEnable
        | ActionId::ServicesDisable => {
            let did = |res: &ServiceActResult| {
                Some(match ServiceAct::named(&res.action)? {
                    ServiceAct::Start => format!("Started {}.", res.service),
                    ServiceAct::Stop => format!("Stopped {}.", res.service),
                    ServiceAct::Restart => format!("Restarted {}.", res.service),
                    ServiceAct::Enable => format!("Turned on {}. It starts with the machine.", res.service),
                    ServiceAct::Disable => format!("Turned off {}. It no longer starts with the machine.", res.service),
                })
            };
            let res = serde_json::from_value::<ServiceActResult>(output.clone()).ok();
            res.as_ref()
                .and_then(did)
                .unwrap_or_else(|| serde_json::to_string_pretty(output).unwrap_or_default())
        }
        ActionId::DiagnosticsCore => match serde_json::from_value::<CoreCopy>(output.clone()) {
            Ok(copy) => format!(
                "Copied {}, which {} dumped, to {} ({} bytes).",
                copy.core, copy.program, copy.path, copy.bytes
            ),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsList => match serde_json::from_value::<WindowList>(output.clone()) {
            Ok(list) => format_window_list(&list),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WorkspacesShow => match serde_json::from_value::<WorkspaceShown>(output.clone()) {
            Ok(shown) => format!("Workspace {} shows.", shown.workspace),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsMove => match serde_json::from_value::<WindowMoved>(output.clone()) {
            Ok(moved) => format!("Moved {} to workspace {}.", moved.window, moved.workspace),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsFocus => match serde_json::from_value::<WindowFocused>(output.clone()) {
            Ok(focused) => format!("{} has the keyboard.", focused.window),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsClose => match serde_json::from_value::<WindowCloseAnswer>(output.clone()) {
            Ok(answer) => format_close(&answer),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsMinimize => match serde_json::from_value::<WindowMinimized>(output.clone()) {
            Ok(minimized) => format!("{} minimized.", minimized.window),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsUnminimize => match serde_json::from_value::<WindowUnminimized>(output.clone()) {
            Ok(unminimized) => format!("{} unminimized.", unminimized.window),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::WindowsPlacementGet
        | ActionId::WindowsPlacementSet
        | ActionId::WindowsPlacementCapture
        | ActionId::WindowsPlacementReset => match serde_json::from_value::<PlacementReport>(output.clone()) {
            Ok(report) => placement_report(report),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsList => match serde_json::from_value::<VendorAppList>(output.clone()) {
            Ok(list) => format_vendor_app_list(&list),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsShow => match serde_json::from_value::<VendorAppDetails>(output.clone()) {
            Ok(details) => format_vendor_app_show(&details),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsSave => match serde_json::from_value::<VendorAppSaveResult>(output.clone()) {
            Ok(saved) => format_vendor_app_save(&saved),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsInstall | ActionId::VendorAppsAddWebsite => {
            match serde_json::from_value::<VendorAppInstallResult>(output.clone()) {
                Ok(res) => {
                    let mut said = match res.version.as_ref().or(res.release.as_ref()) {
                        Some(which) => format!("Installed {} ({}).", printable(&res.name), printable(which)),
                        None => format!("Installed {}.", printable(&res.name)),
                    };
                    if let Some(next) = &res.next {
                        let name = printable(&res.name);
                        let _ = write!(
                            said,
                            "\n{} Run `crowbar vendor-apps next {name} --begin`.",
                            printable(&next.says)
                        );
                    }
                    said
                }
                Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
            }
        }
        ActionId::VendorAppsRemove => match serde_json::from_value::<VendorAppRemoveResult>(output.clone()) {
            Ok(res) => format!("Removed {}.", printable(&res.name)),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsNext => match serde_json::from_value::<VendorAppNextResult>(output.clone()) {
            Ok(VendorAppNextResult { name, done: true, .. }) => {
                format!("{} has nothing left to do.", printable(&name))
            }
            Ok(VendorAppNextResult { link: Some(link), .. }) => format!("Go on at {}", printable(&link)),
            Ok(VendorAppNextResult { name, .. }) => format!(
                "{0} has one step left. Run `crowbar vendor-apps next {0} --begin`.",
                printable(&name)
            ),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsDiscard => match serde_json::from_value::<VendorAppDiscardResult>(output.clone()) {
            Ok(res) => format!("Moved your recipe {} to the Trash.", printable(&res.path)),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsUpdate => match serde_json::from_value::<VendorAppUpdateResult>(output.clone()) {
            Ok(res) => {
                if res.results.is_empty() {
                    NO_VENDOR_APP_GETS_UPDATES.to_string()
                } else {
                    res.results
                        .iter()
                        .map(|item| match &item.message {
                            Some(msg) => printable(msg),
                            None => format!("{}: {}", printable(&item.name), printable(&item.status)),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
        ActionId::VendorAppsCheck => match serde_json::from_value::<VendorAppCheckResult>(output.clone()) {
            Ok(res) => format_vendor_app_check(&res),
            Err(_) => serde_json::to_string_pretty(output).unwrap_or_default(),
        },
    }
}

const NO_VENDOR_APP_GETS_UPDATES: &str = "No vendor apps that get updates are installed.";

fn format_vendor_app_check(res: &VendorAppCheckResult) -> String {
    if res.results.is_empty() {
        return NO_VENDOR_APP_GETS_UPDATES.to_string();
    }
    res.results
        .iter()
        .map(|item| {
            let name = printable(&item.name);
            let mut line = match (item.status, &item.release) {
                (VendorAppCheckStatus::Available, Some(release)) => match &item.version {
                    Some(version) => format!(
                        "{name}: {} is available; {} is installed.",
                        printable(release),
                        printable(version)
                    ),
                    None => format!("{name}: {} is available.", printable(release)),
                },
                (VendorAppCheckStatus::UpToDate, _) => format!("{name} is up to date."),
                (VendorAppCheckStatus::UpdatesItself, _) => format!("{name} updates itself."),
                (VendorAppCheckStatus::NothingToUpdate, _) => {
                    format!("{name} is a website, so there is nothing to update.")
                }
                (VendorAppCheckStatus::WithSystem, _) => {
                    format!("{name} comes from Void's packages, so it updates with the system.")
                }
                (VendorAppCheckStatus::Unreachable, _) => format!(
                    "{name}: its vendor could not be reached: {}",
                    printable(item.message.as_deref().unwrap_or("no answer"))
                ),
                _ => format!(
                    "{name}: not checked: {}",
                    printable(
                        item.message
                            .as_deref()
                            .unwrap_or("its latest release could not be looked up")
                    )
                ),
            };
            if !item.running.is_empty() {
                let _ = write!(
                    line,
                    " It is running now (process {}).",
                    item.running
                        .iter()
                        .map(|p| p.pid.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_close(answer: &WindowCloseAnswer) -> String {
    match (answer.closed, &answer.dialog) {
        (true, _) => format!("{} closed.", answer.window),
        (false, Some(dialog)) => format!(
            "{} is still open: its app opened {dialog}, which may ask something, such as whether to save.",
            answer.window
        ),
        (false, None) => format!(
            "{} is still open: its app may be asking something in the window, such as whether to save.",
            answer.window
        ),
    }
}

fn named(title: &str, description: &str) -> String {
    if description.is_empty() {
        printable(title)
    } else {
        format!("{}: {}", printable(title), printable(description))
    }
}

fn format_vendor_app_list(list: &VendorAppList) -> String {
    let mut lines = Vec::new();
    if list.apps.is_empty() {
        lines.push("No vendor apps known.".to_string());
    } else {
        let rows: Vec<[String; 4]> = list
            .apps
            .iter()
            .map(|app| {
                let state = if app.setup_unfinished {
                    "setup unfinished".to_string()
                } else if app.installed {
                    match (&app.version, &app.version_error) {
                        (Some(v), _) => format!("installed ({})", printable(v)),
                        (None, Some(err)) => format!("installed (no version: {})", printable(err)),
                        (None, None) => "installed".to_string(),
                    }
                } else if app.files_are_missing() {
                    "files missing".to_string()
                } else {
                    "available".to_string()
                };
                let mut src = app.source.clone();
                if app.needs_root {
                    src.push_str(", root");
                }
                [printable(&app.name), state, src, named(&app.title, &app.description)]
            })
            .collect();
        let w0 = rows.iter().map(|r| r[0].chars().count()).max().unwrap_or(0);
        let w1 = rows.iter().map(|r| r[1].chars().count()).max().unwrap_or(0);
        let w2 = rows.iter().map(|r| r[2].chars().count()).max().unwrap_or(0);
        for [name, state, src, desc] in rows {
            lines.push(
                format!("{name:<w0$}  {state:<w1$}  {src:<w2$}  {desc}")
                    .trim_end()
                    .to_string(),
            );
        }
    }
    for warning in &list.warnings {
        lines.push(format!("warning: {}", printable(warning)));
    }
    lines.join("\n")
}

fn taken_from(whose: &str, from: &TakenFrom) -> Vec<String> {
    let package = from.package.as_ref();
    let package = package.map(|package| format!("{} of {}/{}", package.name, package.suite, package.component));
    let redirects = (!from.redirects.is_empty()).then(|| from.redirects.join(", "));
    let places = [
        ("from", Some(from.address.clone())),
        ("package", package),
        ("checksum-from", from.checksum.clone()),
        ("latest-from", from.latest.clone()),
        ("file", from.file.clone()),
        ("redirects", redirects),
    ];
    let said = places.into_iter().filter_map(|(key, place)| Some((key, place?)));
    said.map(|(key, place)| format!("{whose}{key}: {}", printable(&place)))
        .collect()
}

fn format_vendor_app_show(details: &VendorAppDetails) -> String {
    let mut lines = vec![
        format!("name: {}", printable(&details.name)),
        format!("title: {}", printable(&details.title)),
    ];
    if !details.description.is_empty() {
        lines.push(format!("description: {}", printable(&details.description)));
    }
    if let Some(group) = details.group {
        lines.push(format!("group: {}", group.label()));
    }
    for (key, value) in [("maker", &details.maker), ("homepage", &details.homepage)] {
        if let Some(value) = value {
            lines.push(format!("{key}: {}", printable(value)));
        }
    }
    for paragraph in details.about.iter().flat_map(|about| paragraphs(about)) {
        lines.push(format!("about: {}", printable(&paragraph)));
    }
    for note in &details.notes {
        lines.push(format!("note: {}", printable(note)));
    }
    lines.push(format!("source: {}", printable(&details.source)));
    if details.replaces_shipped {
        lines.push("replaces-shipped: true".to_string());
    }
    if let Some(format) = &details.format {
        lines.push(format!("format: {}", printable(format)));
    }
    if let Some(address) = &details.address {
        lines.push(format!("web-app: {}", printable(address)));
    } else if let Some(origin) = &details.origin {
        lines.push(format!("origin: {}", printable(origin)));
    }
    if let Some(from) = &details.taken_from {
        lines.extend(taken_from("", from));
    }
    if let Some(held) = &details.held {
        let why = match held.why {
            HeldBy::RecipeChanged => "its recipe changed since it was installed",
            HeldBy::RecipeNotNoted => "its recipe was not noted when it was installed",
            HeldBy::ReleaseMoved => "its release names a file in another place than when it was installed",
        };
        lines.push(format!("held: {why}, so no update takes it"));
        lines.extend(taken_from("again-", &held.taken_from));
    }
    lines.extend(details.commands.iter().map(|line| format!("runs: {}", printable(line))));
    if !details.commands_added.is_empty() {
        lines.push(format!(
            "adds-commands: {}",
            printable(&details.commands_added.join(", "))
        ));
    }
    let entry = details
        .toml
        .as_deref()
        .and_then(|toml| Entry::parse(&details.name, toml).ok());
    if let Some(recipe) = entry.as_ref().and_then(Entry::download) {
        for (name, value) in &recipe.version_env {
            lines.push(format!("version-env: {}", printable(&format!("{name}={value}"))));
        }
    }
    if let Some(updates_itself) = details.updates_itself {
        lines.push(format!("updates-itself: {updates_itself}"));
    }
    lines.push(format!("needs-root: {}", details.needs_root));
    if details.installed {
        let ver = match (&details.version, &details.version_error) {
            (Some(v), _) => format!("yes ({})", printable(v)),
            (None, Some(err)) => format!("yes (no version: {})", printable(err)),
            (None, None) => "yes".to_string(),
        };
        lines.push(format!("installed: {ver}"));
    } else if details.files_are_missing() {
        lines.push("installed: no (its files are missing)".to_string());
    } else {
        lines.push("installed: no".to_string());
    }
    for process in &details.running {
        lines.push(format!("running: {}  {}", process.pid, printable(&process.command)));
    }
    if let Some(setup) = &details.setup {
        if setup.unfinished {
            lines.push("setup: unfinished".to_string());
        }
        for (key, names) in [
            ("services", &setup.services),
            ("services-off", &setup.services_off),
            ("turns-off", &setup.turns_off),
            ("needed-by", &setup.needed_by),
        ] {
            if !names.is_empty() {
                lines.push(format!("{key}: {}", names.join(", ")));
            }
        }
        if let Some(stays) = &setup.stays {
            lines.push(format!("stays: {}", printable(stays)));
        }
    }
    if let Some(next) = &details.next {
        lines.push(format!("next: {}. {}", printable(&next.label), printable(&next.says)));
    }
    if let Some(path) = &details.recipe_path {
        lines.push(format!("recipe: {}", printable(path)));
    }
    if let Some(error) = &details.recipe_error {
        lines.push(format!("recipe-error: {}", printable(error)));
    }
    if !details.root_packages.is_empty() {
        lines.push(format!("root-packages: {}", details.root_packages.join(", ")));
    }
    for cmd in &details.root_install {
        lines.push(format!(
            "root-install: {} (in {})",
            printable(&cmd.argv.join(" ")),
            printable(&cmd.cwd)
        ));
    }
    for cmd in &details.root_remove {
        lines.push(format!(
            "root-remove: {} (in {})",
            printable(&cmd.argv.join(" ")),
            printable(&cmd.cwd)
        ));
    }
    if let Some(system) = &details.system {
        let facts = [
            ("system-folder", system.folder.clone()),
            ("system-release", system.release.clone()),
            ("system-files", system.files.map(|files| files.to_string())),
            (
                "system-groups",
                Some(system.groups.join(", ")).filter(|groups| !groups.is_empty()),
            ),
            ("system-in-place", system.in_place.clone()),
            ("system-changing", system.changing.then(|| "true".to_string())),
            ("system-error", system.error.clone()),
        ];
        for (key, value) in facts {
            if let Some(value) = value {
                lines.push(format!("{key}: {}", printable(&value)));
            }
        }
        for VendorAppSystemProgram { path, mode, group } in &system.programs {
            lines.push(format!(
                "system-program: {}",
                printable(&format!("{path} ({mode}, {group})"))
            ));
        }
    }
    for (key, packages) in [
        ("missing-packages", &details.missing_packages),
        ("removes-packages", &details.removes_packages),
    ] {
        if !packages.is_empty() {
            lines.push(format!("{key}: {}", packages.join(", ")));
        }
    }
    for (key, error) in [
        ("removes-packages-error", &details.removes_packages_error),
        ("trash-error", &details.trash_error),
    ] {
        if let Some(error) = error {
            lines.push(format!("{key}: {}", printable(error)));
        }
    }
    for kept in &details.keeps {
        let size = kept.bytes.map_or_default(|bytes| format!("  {}", size_of(bytes)));
        let used_by = match &kept.used_by[..] {
            [] => String::new(),
            others => format!("  stays, used by {}", printable(&others.join(", "))),
        };
        lines.push(format!("keeps: ~/{}{size}{used_by}", printable(&kept.path)));
    }
    if let Some(holds) = &details.holds {
        lines.push(format!("holds: {}", printable(holds)));
    }
    for path in &details.work {
        lines.push(format!("your-work: ~/{}", printable(path)));
    }
    if let Some(latest) = &details.latest {
        let size = latest.bytes.map_or_default(|bytes| format!(", {}", size_of(bytes)));
        lines.push(format!(
            "latest: {}{size}, checked by {}",
            printable(&latest.release),
            printable(&latest.checksum_source)
        ));
    }
    if let Some(error) = &details.latest_error {
        lines.push(format!("latest-error: {}", printable(error)));
    }
    lines.join("\n")
}

fn format_vendor_app_save(saved: &VendorAppSaveResult) -> String {
    let mut lines = vec![format!(
        "Saved recipe {} to {}.",
        printable(&saved.name),
        printable(&saved.path)
    )];
    if saved.replaces_shipped {
        lines.push("This recipe takes the place of CrowbarOS's shipped recipe of the same name.".to_string());
    }
    if let Some(rel) = &saved.checked_release {
        let checksum = match (&rel.sha512, &rel.sha256) {
            (Some(hex), _) => format!("sha512 {}", printable(hex)),
            (None, Some(hex)) => format!("sha256 {}", printable(hex)),
            (None, None) => "no checksum".to_string(),
        };
        lines.push(format!(
            "Verified release {} ({}, {checksum}).",
            printable(&rel.release),
            printable(&rel.asset),
        ));
    }
    lines.join("\n")
}

fn format_sound(state: &SoundSnapshot) -> String {
    let mut lines = Vec::new();
    for (label, devices) in [("Outputs", &state.outputs), ("Inputs", &state.inputs)] {
        if devices.is_empty() {
            lines.push(format!("{label}: none"));
            continue;
        }
        lines.push(format!("{label}:"));
        for device in devices {
            let default = if device.is_default { " · default" } else { "" };
            let mute = if device.muted { "muted" } else { "unmuted" };
            lines.push(format!(
                "  {}  {} · {}% · {mute}{default}",
                device.id,
                printable(&device.name),
                device.volume_percent
            ));
        }
    }
    lines.join("\n")
}

fn format_bluetooth(id: ActionId, state: &BluetoothSnapshot) -> String {
    let Some(adapter) = &state.adapter else {
        return "No Bluetooth adapter was found.".into();
    };
    let mut lines = vec![format!(
        "Bluetooth {} · {} {}",
        if adapter.powered { "on" } else { "off" },
        printable(&adapter.name),
        printable(&adapter.address)
    )];
    if adapter.scanning {
        lines.push(if id == ActionId::BluetoothScan {
            "This scan is over. Another program is still scanning.".into()
        } else {
            "A program is scanning for devices.".into()
        });
    }
    if state.devices.is_empty() {
        lines.push("Devices: none".into());
        return lines.join("\n");
    }
    lines.push("Devices:".into());
    for device in &state.devices {
        let paired = if device.paired { "paired" } else { "not paired" };
        let connected = if device.connected { "connected" } else { "not connected" };
        let signal = device
            .signal_dbm
            .map_or_else(String::new, |dbm| format!(" · {dbm} dBm"));
        let battery = device
            .battery_percent
            .map_or_else(String::new, |level| format!(" · {level}% battery"));
        lines.push(format!(
            "  {}  {} · {paired} · {connected}{signal}{battery}",
            printable(&device.address),
            printable(&device.name)
        ));
    }
    lines.join("\n")
}

fn format_network(state: &NetworkSnapshot) -> String {
    let mut lines = Vec::new();
    if state.ethernet.is_empty() {
        lines.push("Ethernet: no adapter".to_owned());
    }
    for link in &state.ethernet {
        let mut parts = vec![
            match link.state {
                LinkState::Up => "connected",
                LinkState::Down => "disconnected",
                LinkState::Unknown => "unknown",
            }
            .to_owned(),
        ];
        parts.extend(link.addresses.iter().map(|address| printable(address)));
        parts.extend(link.mac.iter().map(|mac| format!("MAC {}", printable(mac))));
        lines.push(format!("Ethernet {}: {}", printable(&link.name), parts.join(" · ")));
    }
    let station = match &state.wifi {
        WifiState::Unavailable { reason } => {
            lines.push(format!("Wi-Fi: unavailable · {}", printable(reason)));
            return lines.join("\n");
        }
        WifiState::Available(station) => station,
    };
    let mut parts = vec![match (&station.connected_ssid, station.joining()) {
        _ if !station.powered => "off".to_owned(),
        (Some(ssid), _) => format!("connected to {}", printable(ssid)),
        (None, Some(network)) => format!("joining {}", printable(&network.ssid)),
        (None, None) => "not connected".to_owned(),
    }];
    parts.extend(station.addresses.iter().map(|address| printable(address)));
    if station.scanning {
        parts.push("scanning".to_owned());
    }
    lines.push(format!("Wi-Fi {}: {}", printable(&station.adapter), parts.join(" · ")));
    if station.powered && station.networks.is_empty() {
        lines.push("  No networks in range.".to_owned());
    }
    for network in &station.networks {
        let mut parts = vec![printable(network.security.as_str())];
        parts.extend(network.signal_dbm.map(|dbm| format!("{dbm} dBm")));
        if network.connected {
            parts.push("connected".to_owned());
        }
        if network.joining {
            parts.push("joining".to_owned());
        }
        if network.known {
            parts.push("saved".to_owned());
        }
        lines.push(format!("  {}  {}", printable(&network.ssid), parts.join(" · ")));
    }
    lines.join("\n")
}

fn hertz(refresh: i32) -> String {
    format!("{}", f64::from(refresh) / 1000.)
}

fn format_displays(list: &DisplayList) -> String {
    if list.displays.is_empty() {
        return "No displays are connected.".to_string();
    }
    list.displays
        .iter()
        .map(|display| {
            let modes: Vec<_> = display
                .modes
                .iter()
                .map(|mode| format!("{}x{}@{}", mode.width, mode.height, hertz(mode.refresh)))
                .collect();
            format!(
                "{}  {}\n  mode: {}x{}@{}\n  scale: {}%\n  place: {},{} covering {}x{}\n  modes: {}",
                printable(&display.name),
                printable(&display.identity),
                display.width,
                display.height,
                hertz(display.refresh),
                display.scale_percent,
                display.x,
                display.y,
                display.logical_width,
                display.logical_height,
                modes.join(" ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_configured(done: &DisplayConfigured) -> String {
    let name = printable(&done.name);
    match &done.trial {
        Some(trial) => format!(
            "{name} is trying the new mode. Seconds left: {}\nKeep it:    crowbar displays keep {name} {trial_id}\nEnd it now: crowbar displays revert {name} {trial_id}",
            trial.expires_in_seconds,
            trial_id = printable(&trial.trial_id)
        ),
        None if done.changed => format!("{name} is set."),
        None => format!("{name} already has these settings."),
    }
}

/// A table of windows for a person: the workspace that shows, then one row
/// per window, with `*` marking the one that has the keyboard.
pub(super) fn format_window_list(list: &WindowList) -> String {
    let mut lines = vec![format!("Workspace {} shows.", list.workspace)];
    if list.windows.is_empty() {
        lines.push("No windows.".to_string());
        return lines.join("\n");
    }
    let header = ["ID", "WORKSPACE", "DISPLAY", "STATE", "APP", "TITLE"];
    let rows: Vec<[String; 6]> = list
        .windows
        .iter()
        .map(|w| {
            [
                printable(&w.id),
                if w.workspace == crate::windows::AGENT_WORKSPACE {
                    "agent".to_string()
                } else {
                    w.workspace.to_string()
                },
                w.display.as_deref().map_or_else(|| "-".to_string(), printable),
                if w.minimized {
                    "minimized".to_string()
                } else {
                    "-".to_string()
                },
                if w.app_id.is_empty() {
                    "-".to_string()
                } else {
                    printable(&w.app_id)
                },
                printable(&w.title),
            ]
        })
        .collect();
    let mut widths = header.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |mark: &str, cells: [&str; 6]| {
        let mut out = String::from(mark);
        for (i, cell) in cells.iter().enumerate() {
            out.push_str(cell);
            if i + 1 < cells.len() {
                out.push_str(&" ".repeat(widths[i] - cell.chars().count() + 2));
            }
        }
        out.trim_end().to_string()
    };
    lines.push(line("  ", header));
    for (window, row) in list.windows.iter().zip(&rows) {
        let mark = if window.focused { "* " } else { "  " };
        lines.push(line(mark, [&row[0], &row[1], &row[2], &row[3], &row[4], &row[5]]));
    }
    lines.join("\n")
}

fn format_software_search(res: &SoftwareSearchResult) -> String {
    let rows: Vec<[String; 3]> = res
        .packages
        .iter()
        .map(|hit| {
            let id = format!("{}-{}", printable(&hit.name), printable(&hit.version));
            let state = match &hit.installed_version {
                Some(v) if v == &hit.version => "installed".to_string(),
                Some(v) => format!("installed {}", printable(v)),
                None => "available".to_string(),
            };
            let apps = hit.app.iter().map(|app| &app.name).chain(&hit.other_apps);
            let apps: Vec<String> = apps.map(|name| printable(name)).collect();
            let known_as = if apps.is_empty() {
                String::new()
            } else {
                format!(" · {}", apps.join(", "))
            };
            [id, state, printable(&hit.description) + &known_as]
        })
        .collect();
    let id_w = rows.iter().map(|r| r[0].chars().count()).max().unwrap_or(0);
    let st_w = rows.iter().map(|r| r[1].chars().count()).max().unwrap_or(0);
    let mut lines: Vec<String> = rows
        .iter()
        .map(|[id, state, desc]| format!("{id:<id_w$}\t{state:<st_w$}\t{desc}").trim_end().to_string())
        .collect();
    if res.total == 0 {
        lines.push(if res.incomplete {
            "No matches in the repositories that answered.".into()
        } else if res.query.is_empty() {
            "No packages found.".into()
        } else {
            format!("No packages matching '{}'.", printable(&res.query))
        });
    }
    if res.truncated {
        lines.push(format!("Showing {} of {} matches.", res.packages.len(), res.total));
    }
    if res.incomplete {
        lines.push(INCOMPLETE_RESULTS.into());
    }
    lines.join("\n")
}

fn format_software_show(pkg: &SoftwarePackage) -> String {
    let mut lines = vec![
        format!("name: {}", printable(&pkg.name)),
        format!("version: {}", printable(&pkg.version)),
    ];
    if !pkg.description.is_empty() {
        lines.push(format!("description: {}", printable(&pkg.description)));
    }
    let installed_line = match &pkg.installed_version {
        Some(v) => format!("installed: yes ({})", printable(v)),
        None if pkg.installed => "installed: yes".to_string(),
        None => "installed: no".to_string(),
    };
    lines.push(installed_line);
    for (label, value) in [
        ("installed-size", pkg.installed_size.as_deref()),
        ("download-size", pkg.download_size.as_deref()),
        ("license", pkg.license.as_deref()),
        ("homepage", pkg.homepage.as_deref()),
        ("repository", pkg.repository.as_deref()),
        ("architecture", pkg.architecture.as_deref()),
    ] {
        if let Some(val) = value {
            lines.push(format!("{label}: {}", printable(val)));
        }
    }
    for app in pkg.app.as_deref().into_iter().chain(&pkg.other_apps) {
        let icon = app.icon.as_ref().map(|icon| icon.display().to_string());
        let parts = [
            Some(app.name.clone()),
            Some(app.line.clone()),
            Some(app.categories.join(", ")),
            icon,
        ];
        let said: Vec<String> = parts
            .iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .map(|part| printable(part))
            .collect();
        lines.push(format!("app: {}", said.join(" · ")));
    }
    if pkg.incomplete {
        lines.push(INCOMPLETE_RESULTS.into());
    }
    lines.join("\n")
}

fn export_summary(report: &crate::appearance::export::ExportReport) -> String {
    let credit = |a: &crowbar_theme::validation::Attribution| {
        [&a.author, &a.credits, &a.license]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let status = if report.written { "Exported" } else { "Review" };
    let mut lines = vec![
        format!(
            "{status} “{}” · {} {} · default {}",
            report.name, report.id, report.version, report.default_variant
        ),
        credit(&report.attribution),
    ];
    for art in &report.included {
        lines.push(format!(
            "Include {} · {} bytes · {}",
            art.file,
            art.bytes,
            credit(&art.attribution)
        ));
    }
    for omission in &report.excluded {
        lines.push(format!("Exclude {} · {}", omission.item, omission.reason));
    }
    for file in &report.notices {
        lines.push(format!("Include license notice · {file}"));
    }
    for choice in &report.variants {
        let default = choice.default.as_deref().unwrap_or("canvas");
        let label = match &choice.original {
            Some(id) if choice.original != choice.default => format!("replace {id} with {default}"),
            _ => format!("default {default}"),
        };
        let mut line = format!("{} · {label}", choice.variant);
        if choice.wallpapers.len() > 1 {
            line.push_str(" · order ");
            line.push_str(&choice.wallpapers.join(", "));
        }
        lines.push(line);
    }
    if !report.written {
        lines.push(format!(
            "Nothing written. Check permission to share the design and artwork. Repeat with --confirm {}",
            report.review
        ));
    }
    lines.join("\n")
}
