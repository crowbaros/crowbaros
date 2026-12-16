// SPDX-License-Identifier: MIT

mod archive;
mod download;
mod family;
mod package;
mod publish;

use super::{AppearancePaths, revision};
use crate::ActionError;
pub use archive::{MAX_ARCHIVE_BYTES, ThemeArchive, ThemePackagesPort};
use crowbar_theme::{
    SCHEMA_VERSION, Theme, ThemeStore,
    store::releases::{INDEX, Release, Remote, choice_id},
    validate_slug,
};
pub use download::{DownloadReport, ThemeDownloadArgs, download};
use package::Package;
use publish::Staging;
use serde::{Deserialize, Deserializer, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeInstallArgs {
    pub source: String,
    #[serde(default, deserialize_with = "optional", skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, deserialize_with = "optional", skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub review: bool,
}

fn optional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct InstallReport {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub sha256: String,
    pub variants: BTreeMap<String, String>,
    pub warnings: usize,
    pub installed: bool,
}

impl InstallReport {
    pub fn message(&self) -> String {
        let action = if self.installed { "Installed" } else { "Checked" };
        let version = self.version.as_deref().unwrap_or("v1");
        let choices = self.variants.values().cloned().collect::<Vec<_>>().join(", ");
        format!(
            "{action} {} ({version}). Desktop unchanged.\nCatalog IDs: {choices}\nReadability warnings: {}\nSHA-256: {}",
            self.name.escape_debug(),
            self.warnings,
            self.sha256
        )
    }
}

fn check_ids(store: &ThemeStore, release: &Release) -> Result<(), ActionError> {
    let catalog = store.list_themes();
    for theme in release.variants.values() {
        let id = &theme.id;
        if catalog.iter().any(|t| t.id == *id)
            || store.release_source(id).is_some()
            || [
                store.user_themes_dir(),
                store.releases_dir(),
                store.system_dir().to_owned(),
            ]
            .iter()
            .any(|dir| !matches!(dir.join(id).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
        {
            return Err(ActionError::conflict(format!(
                "The ID {id} is taken. Choose another ID with --as."
            )));
        }
    }
    Ok(())
}

fn verify_digest(expected: Option<&str>, digest: &str) -> Result<(), ActionError> {
    if expected.is_some_and(|pin| pin != digest) {
        return Err(ActionError::conflict("The SHA-256 digest does not match the release."));
    }
    Ok(())
}

/// Inspect or install a release without changing the saved appearance.
pub fn install(
    paths: &AppearancePaths,
    args: &ThemeInstallArgs,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<InstallReport, ActionError> {
    if args.sha256.as_ref().is_some_and(|pin| !super::hex(pin, 64)) {
        return Err(ActionError::invalid_input(
            "Use a SHA-256 digest of 64 lowercase hex digits.",
        ));
    }
    if args.alias.as_ref().is_some_and(|id| validate_slug(id).is_err()) {
        return Err(ActionError::invalid_input("Choose a valid catalog ID."));
    }
    let store = paths.theme_store();
    let path = Path::new(&args.source);
    let mut remote = None;
    let (package, sha256) = if super::hex(&args.source, 64) {
        let (pin, archive) = download::cached(paths, &args.source)?;
        verify_digest(args.sha256.as_deref(), &pin.sha256)?;
        let unpacked = archive::unpack(&archive, Some(&pin.sha256), Some(&pin), port, cancelled)?;
        remote = Some(Remote {
            repository: pin.repository,
            revision: pin.revision,
        });
        unpacked
    } else if !path.is_absolute() || args.source.contains('\0') {
        return Err(ActionError::invalid_input(
            "Choose an absolute local theme path or a download ID.",
        ));
    } else if path.is_file() && !path.ends_with("theme.json") {
        archive::unpack(
            &archive::read_archive(path)?,
            args.sha256.as_deref(),
            None,
            port,
            cancelled,
        )?
    } else {
        let package = Package::folder(path)?;
        let digest = package.digest();
        verify_digest(args.sha256.as_deref(), &digest)?;
        (package, digest)
    };
    let (mut resolved, parents) = family::resolve(&store, &package)?;
    let mut staged = family::retain_art(&mut resolved)?;
    let report = resolved.report;
    let id = args.alias.as_ref().unwrap_or(&report.id).clone();
    let mut variants = BTreeMap::new();
    for (key, variant) in resolved.variants {
        let choice = choice_id(&id, &key, &report.default_variant);
        let name = if key == report.default_variant {
            resolved.name.clone()
        } else {
            format!("{} · {key}", resolved.name)
        };
        let mut backgrounds = variant
            .wallpapers
            .iter()
            .map(|wallpaper| {
                resolved
                    .wallpapers
                    .get(wallpaper)
                    .map(|art| art.file.clone())
                    .ok_or_else(|| ActionError::invalid_input("Missing wallpaper."))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(start) = variant
            .default_wallpaper
            .as_ref()
            .and_then(|default| variant.wallpapers.iter().position(|id| id == default))
        {
            backgrounds.rotate_left(start);
        }
        variants.insert(
            key,
            Theme {
                schema_version: SCHEMA_VERSION,
                id: choice,
                name,
                author: resolved.attribution.author.clone().unwrap_or_default(),
                credits: resolved.attribution.credits.clone(),
                appearance: variant.appearance,
                colors: variant.colors,
                backgrounds,
                root_dir: None,
                builtin: false,
            },
        );
    }
    let release = Release {
        family: report.id,
        remote,
        content_sha256: package.digest(),
        parents,
        version: report.version,
        sha256,
        default_variant: report.default_variant,
        variants,
    };
    if !release.valid_for(&id) {
        return Err(ActionError::invalid_input(
            "Allow 64 characters for each catalog ID and 128 bytes for each variant name.",
        ));
    }
    check_ids(&store, &release)?;
    if !args.review {
        staged.extend(
            package
                .files
                .into_iter()
                .chain(package.notices)
                .map(|(name, bytes)| (Path::new("source").join(name), bytes)),
        );
        let index = serde_json::to_vec(&release).map_err(|_| ActionError::internal("Cannot encode the release."))?;
        staged.insert(INDEX.into(), index);
        let staging = Staging::prepare(&store.releases_dir(), staged)?;
        let _writer = revision::lock(paths)?;
        check_ids(&store, &release)?;
        staging.publish(&id, cancelled)?;
    }
    Ok(InstallReport {
        id,
        name: resolved.name,
        version: release.version,
        sha256: release.sha256,
        variants: release
            .variants
            .into_iter()
            .map(|(key, theme)| (key, theme.id))
            .collect(),
        warnings: report.warnings.len(),
        installed: !args.review,
    })
}
