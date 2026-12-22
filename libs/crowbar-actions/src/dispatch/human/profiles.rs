// SPDX-License-Identifier: MIT

use super::{ActionId, Value, printable};
use crate::appearance::profiles::{Comparison, Library, Summary};

fn label(profile: &Summary) -> String {
    format!(
        "{} · {} · {} · {}",
        printable(&profile.name),
        printable(&profile.theme_name),
        profile.variant,
        profile.style()
    )
}

pub(super) fn format(id: ActionId, output: &Value) -> Option<String> {
    let mut lines = Vec::new();
    match id {
        ActionId::ProfileList => {
            let library: Library = serde_json::from_value(output.clone()).ok()?;
            lines.push(format!("Desktop revision {}", library.revision));
            if library.profiles.is_empty() {
                lines.push("No saved appearance profiles.".into());
            }
            lines.extend(library.profiles.iter().map(label));
        }
        ActionId::ProfileSave => lines.push(format!(
            "Saved {}",
            label(&serde_json::from_value(output.clone()).ok()?)
        )),
        ActionId::ProfileCompare => {
            let comparison: Comparison = serde_json::from_value(output.clone()).ok()?;
            for side in [&comparison.from, &comparison.to] {
                lines.push(label(&side.summary));
                if let Some(old) = &side.renamed_from {
                    lines.push(format!("  Theme renamed from {}", printable(old)));
                }
                if let Some(reason) = &side.unavailable {
                    lines.push(format!("  Unavailable · {}", printable(reason)));
                }
                if let Some(review) = &side.review {
                    lines.push(format!("  Review code {review}"));
                }
            }
            if comparison.differences.is_empty()
                && comparison.from.unavailable.is_none()
                && comparison.to.unavailable.is_none()
            {
                lines.push("No differences.".into());
            }
            for change in comparison.differences {
                lines.push(format!(
                    "{} · {} → {}",
                    change.label,
                    printable(&change.from),
                    printable(&change.to)
                ));
            }
        }
        _ => return None,
    }
    Some(lines.join("\n"))
}
