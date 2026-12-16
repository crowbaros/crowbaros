// SPDX-License-Identifier: MIT

mod publish;

use super::{AppearancePaths, revision};
use crate::ActionError;
use crowbar_theme::{
    SCHEMA_VERSION, Theme, ThemeStore,
    store::releases::{INDEX, Release, choice_id},
    validate_slug,
    validation::{LocalCatalog, resolve_package},
};
use publish::Staging;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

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

fn folder(path: &Path) -> Result<BTreeMap<String, Vec<u8>>, ActionError> {
    let invalid = || ActionError::invalid_input("Choose a theme folder containing only a regular theme.json.");
    let root = if path.ends_with("theme.json") && !path.is_dir() {
        path.parent().ok_or_else(invalid)?
    } else {
        path
    };
    if !root.is_absolute()
        || crowbar_fs::refuse_symlink_ancestors(root).is_err()
        || fs::read_dir(root).map_err(|_| invalid())?.take(2).count() != 1
    {
        return Err(invalid());
    }
    let (file, meta) = crowbar_fs::open_regular_beneath_nofollow(root, Path::new("theme.json"), Some(256 * 1024))
        .map_err(|_| invalid())?;
    if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(meta.len() + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid());
    }
    Ok(BTreeMap::from([("theme.json".into(), bytes)]))
}

fn content_digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut digest = Sha256::new();
    for (name, bytes) in files {
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name.as_bytes());
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
    format!("{:x}", digest.finalize())
}

/// Inspect or install a release without changing the saved appearance.
pub fn install(
    paths: &AppearancePaths,
    args: &ThemeInstallArgs,
    cancelled: &dyn Fn() -> bool,
) -> Result<InstallReport, ActionError> {
    let store = paths.theme_store();
    let files = folder(Path::new(&args.source))?;
    let sha256 = content_digest(&files);
    if args.sha256.as_ref().is_some_and(|pin| pin != &sha256) {
        return Err(ActionError::conflict("The SHA-256 digest does not match the release."));
    }
    let resolved =
        resolve_package(&files, &LocalCatalog::new()).map_err(|e| ActionError::invalid_input(e.to_string()))?;
    let report = resolved.report;
    let id = args.alias.as_ref().unwrap_or(&report.id).clone();
    validate_slug(&id).map_err(|_| ActionError::invalid_input("Choose a valid catalog ID."))?;
    let mut variants = BTreeMap::new();
    for (key, variant) in resolved.variants {
        let choice = choice_id(&id, &key, &report.default_variant);
        let name = if key == report.default_variant {
            resolved.name.clone()
        } else {
            format!("{} · {key}", resolved.name)
        };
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
                backgrounds: Vec::new(),
                root_dir: None,
                builtin: false,
            },
        );
    }
    let release = Release {
        family: report.id,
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
        let mut staged: BTreeMap<PathBuf, _> = files
            .into_iter()
            .map(|(name, bytes)| (Path::new("source").join(name), bytes))
            .collect();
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
