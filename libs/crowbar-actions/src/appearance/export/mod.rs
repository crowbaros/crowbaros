// SPDX-License-Identifier: MIT
//! Review and export an independent theme without reading desktop preferences.

mod destination;
mod source;
#[cfg(test)]
mod tests;

use super::{AppearancePaths, drafts::DraftSummary};
use crate::ActionError;
use crowbar_theme::validation::{Attribution, Exclusion, PortableBundle, WallpaperChoice};
use destination::Destination;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
pub use source::{credit_error, name_error};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeExportArgs {
    #[serde(deserialize_with = "source_object")]
    pub source: ExportSource,
    pub destination: PathBuf,
    #[serde(default, deserialize_with = "confirmation", skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ExportSource {
    Draft {
        draft: String,
        expected_revision: u64,
        author: String,
        license: String,
        #[serde(default)]
        include_generated: bool,
    },
    Bundle {
        bundle: PathBuf,
        #[serde(default)]
        parents: Vec<PathBuf>,
        #[serde(default)]
        include: Vec<String>,
    },
    Legacy {
        bundle: PathBuf,
        author: String,
        license: String,
    },
}

fn source_object<'de, D: Deserializer<'de>>(d: D) -> Result<ExportSource, D::Error> {
    let fields = Map::<String, Value>::deserialize(d)?;
    ExportSource::deserialize(Value::Object(fields)).map_err(|_| {
        de::Error::custom("Choose a saved draft with revision, public author and license, or a local bundle.")
    })
}

fn confirmation<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Included {
    pub id: String,
    pub file: String,
    pub bytes: usize,
    pub attribution: Attribution,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExportReport {
    pub id: String,
    pub name: String,
    pub version: String,
    pub default_variant: String,
    pub attribution: Attribution,
    pub variants: Vec<WallpaperChoice>,
    pub included: Vec<Included>,
    pub notices: Vec<String>,
    pub excluded: Vec<Exclusion>,
    pub review: String,
    pub written: bool,
}

#[derive(Deserialize)]
struct Header {
    id: String,
    name: String,
    version: String,
    default_variant: String,
    #[serde(flatten)]
    attribution: Attribution,
}

fn invalid_manifest(_: serde_json::Error) -> ActionError {
    ActionError::internal("Could not prepare the portable theme.")
}

impl ExportReport {
    fn new(copy: &mut PortableBundle) -> Result<Self, ActionError> {
        let header: Header = serde_json::from_value(copy.manifest.clone()).map_err(invalid_manifest)?;
        let mut included = Vec::new();
        if let Some(entries) = copy.manifest["wallpapers"].as_object() {
            for (id, entry) in entries {
                let file: String = serde_json::from_value(entry["file"].clone()).map_err(invalid_manifest)?;
                let bytes = copy
                    .wallpapers
                    .get(&file)
                    .ok_or_else(|| ActionError::internal("Missing portable artwork."))?
                    .len();
                included.push(Included {
                    id: id.clone(),
                    file,
                    bytes,
                    attribution: serde_json::from_value(entry.clone()).map_err(invalid_manifest)?,
                });
            }
        }
        Ok(Self {
            id: header.id,
            name: header.name,
            version: header.version,
            default_variant: header.default_variant,
            attribution: header.attribution,
            included,
            notices: copy.notices.keys().cloned().collect(),
            excluded: std::mem::take(&mut copy.excluded),
            variants: std::mem::take(&mut copy.choices),
            review: String::new(),
            written: false,
        })
    }
}

/// Preview the choices, or write a new folder if the supplied review still matches.
pub fn export(paths: &AppearancePaths, args: &ThemeExportArgs) -> Result<ExportReport, ActionError> {
    run(paths, args, None)
}

/// Bind a Studio export to the exact design last opened or saved by this window.
pub fn export_saved(
    paths: &AppearancePaths,
    args: &ThemeExportArgs,
    opened: &DraftSummary,
) -> Result<ExportReport, ActionError> {
    if !matches!(args.source, ExportSource::Draft { .. }) {
        return Err(ActionError::invalid_input("Choose the open draft."));
    }
    run(paths, args, Some(opened))
}

fn run(
    paths: &AppearancePaths,
    args: &ThemeExportArgs,
    opened: Option<&DraftSummary>,
) -> Result<ExportReport, ActionError> {
    if let Some(key) = &args.confirm
        && (key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    {
        return Err(ActionError::invalid_input("Use the review code from theme export."));
    }
    let destination = Destination::inspect(paths, &args.destination, &args.source)?;
    let mut digest = Sha256::new();
    let mut copy = args.source.prepare(paths, opened, &mut digest)?;
    let mut report = ExportReport::new(&mut copy)?;
    let inputs = (
        &args.source,
        &args.destination,
        destination.identity(),
        &report,
        &copy.manifest,
        &copy.notices,
    );
    digest.update(serde_json::to_vec(&inputs).map_err(invalid_manifest)?);
    for bytes in copy.wallpapers.values() {
        digest.update(Sha256::digest(bytes));
    }
    report.review = format!("{:x}", digest.finalize());
    if let Some(confirm) = &args.confirm {
        if *confirm != report.review {
            return Err(ActionError::conflict("The export changed. Review it again."));
        }
        destination.publish(&copy)?;
        report.written = true;
    }
    Ok(report)
}
