// SPDX-License-Identifier: MIT

use crate::{
    describe::ActionId,
    packs::{FontsReport, IconPacksReport, Offer, PackChange, font_title},
};

fn offers(lines: &mut Vec<String>, offers: &[Offer]) {
    for offer in offers.iter().filter(|offer| !offer.installed) {
        let size = offer.bytes as f64 / f64::from(1 << 20);
        lines.push(format!(
            "  {} · {} · {size:.1} MiB · {} · {}",
            offer.id, offer.name, offer.license, offer.source
        ));
    }
}

pub(super) fn fonts(report: &FontsReport) -> String {
    let mut lines = Vec::new();
    for (heading, families) in [
        ("Interface fonts", &report.interface),
        ("Monospace fonts", &report.monospace),
    ] {
        lines.push(heading.to_owned());
        lines.extend(families.iter().map(|family| {
            let title = font_title(family.name.as_str());
            let known = if title == family.name.as_str() {
                String::new()
            } else {
                format!(" · {title}")
            };
            let symbols = if family.symbols && known.is_empty() {
                " · Nerd Font"
            } else {
                ""
            };
            format!("  {}{known}{symbols}", family.name)
        }));
    }
    lines.push("Available to install".into());
    offers(&mut lines, &report.available);
    lines.join("\n")
}

pub(super) fn icon_packs(report: &IconPacksReport) -> String {
    let mut lines = vec!["Installed icon packs".to_owned()];
    lines.extend(
        report
            .installed
            .iter()
            .map(|pack| format!("  {} · {}", pack.id, pack.name.escape_debug())),
    );
    lines.push("Available to install".into());
    offers(&mut lines, &report.available);
    lines.join("\n")
}

pub(super) fn change(id: ActionId, change: &PackChange) -> String {
    let names = change.names.join(", ");
    let listed = |files: &[String]| {
        let files: Vec<_> = files.iter().map(|file| file.escape_debug().to_string()).collect();
        files.join(", ")
    };
    let left_out = match change.refused.len() {
        0 => String::new(),
        1 => format!(" Left out {}, which is not a font.", listed(&change.refused)),
        _ => format!(" Left out {}, which are not fonts.", listed(&change.refused)),
    };
    let unread = match change.unread.len() {
        0 => String::new(),
        _ => format!(" Could not read {}.", listed(&change.unread)),
    };
    let kept = match change.kept.len() {
        0 => String::new(),
        1 => format!(" {} was changed since it was added, so it stays.", listed(&change.kept)),
        _ => format!(
            " {} were changed since they were added, so they stay.",
            listed(&change.kept)
        ),
    };
    let done = match (id, change.changed) {
        (ActionId::FontsRemove | ActionId::IconPacksRemove, true) => format!("Removed {names}."),
        (ActionId::FontsRemove, false) if !change.kept.is_empty() => format!("{names} is still installed."),
        (ActionId::FontsRemove | ActionId::IconPacksRemove, false) => {
            format!("{names} was not installed through CrowbarOS. Nothing changed.")
        }
        (_, true) => format!("Installed {names}. Choose it with crowbar appearance set."),
        (_, false) => format!("{names} is already installed."),
    };
    done + &left_out + &unread + &kept
}
