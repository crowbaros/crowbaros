// SPDX-License-Identifier: MIT

mod archive;
mod download;
mod family;
mod package;
mod publish;
mod review;
mod update;

use super::{AppearancePaths, revision};
use crate::ActionError;
pub use archive::{MAX_ARCHIVE_BYTES, ThemeArchive};
use crowbar_theme::{
    SCHEMA_VERSION, Theme, ThemeStore,
    store::releases::{INDEX, Release, Remote, choice_id},
    validate_slug,
};
pub use download::{DownloadReport, ThemeDownloadArgs, download};
use package::Package;
use publish::{Publication, Staging};
pub use review::{LocalReview, install_reviewed, review_local};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};
pub use update::{Edition, Operation, ThemeUpdateArgs, UpdateReport, update};

/// Only installers link the archive reader. No entry is extracted to a filesystem path.
pub trait ThemePackagesPort {
    fn fetch(&self, origin: &ThemeDownloadArgs) -> Result<Box<dyn Read>, ActionError>;
    fn read_archive(&self, bytes: &[u8], into: &mut ThemeArchive<'_>) -> Result<(), ActionError>;
}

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

fn taken(store: &ThemeStore) -> impl Fn(&str) -> bool {
    let ids: BTreeSet<_> = store.library().into_iter().map(|entry| entry.theme.id).collect();
    let own = store.user_themes_dir();
    move |id| ids.contains(id) || occupied(&own, id) || installed_or_shipped(store, id)
}

fn occupied(dir: &Path, id: &str) -> bool {
    !matches!(dir.join(id).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn installed_or_shipped(store: &ThemeStore, id: &str) -> bool {
    store.release_source(id).is_some() || occupied(&store.releases_dir(), id) || occupied(store.system_dir(), id)
}

fn check_ids(store: &ThemeStore, release: &Release) -> Result<(), ActionError> {
    let in_use = taken(store);
    if let Some(id) = release.variants.values().map(|t| &t.id).find(|id| in_use(id)) {
        return Err(ActionError::conflict(format!(
            "The ID {id} is taken. Choose another ID with --as."
        )));
    }
    Ok(())
}

fn display_name(name: &str, key: &str, default: &str, alternative: Option<&str>) -> String {
    let suffix = match alternative {
        Some(id) => id,
        None if key != default => key,
        None => return name.to_owned(),
    };
    let end = name.floor_char_boundary(128usize.saturating_sub(" · ".len() + suffix.len()));
    format!("{} · {suffix}", name[..end].trim_end())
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
    let prepared = prepare(paths, args, port, cancelled)?;
    prepared.finish(paths, args.review, cancelled)
}

struct Prepared {
    id: String,
    name: String,
    release: Release,
    staged: BTreeMap<PathBuf, Vec<u8>>,
    warnings: usize,
}

fn prepare(
    paths: &AppearancePaths,
    args: &ThemeInstallArgs,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Prepared, ActionError> {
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
    let (package, archive_digest) = if super::hex(&args.source, 64) {
        let (pin, archive) = download::cached(paths, &args.source)?;
        verify_digest(args.sha256.as_deref(), &pin.sha256)?;
        remote = Some(Remote {
            repository: pin.repository,
            revision: pin.revision,
        });
        let package = archive::unpack(&archive, remote.as_ref(), port, cancelled)?;
        (package, Some(pin.sha256))
    } else if !path.is_absolute() || args.source.contains('\0') {
        return Err(ActionError::invalid_input(
            "Choose an absolute local theme path or a download ID.",
        ));
    } else if path.is_file() && !path.ends_with("theme.json") {
        let (bytes, digest) = archive::read_archive(path, args.sha256.as_deref())?;
        (archive::unpack(&bytes, None, port, cancelled)?, Some(digest))
    } else {
        (Package::folder(path)?, None)
    };
    let content_sha256 = package.digest();
    let sha256 = if let Some(digest) = archive_digest {
        digest
    } else {
        verify_digest(args.sha256.as_deref(), &content_sha256)?;
        content_sha256.clone()
    };
    let (mut resolved, parents) = family::resolve(&store, &package)?;
    let mut staged = family::retain_art(&mut resolved)?;
    let report = resolved.report;
    let id = args.alias.as_ref().unwrap_or(&report.id).clone();
    let mut variants = BTreeMap::new();
    for (key, variant) in resolved.variants {
        let choice = choice_id(&id, &key, &report.default_variant);
        let name = display_name(
            &resolved.name,
            &key,
            &report.default_variant,
            (id != report.id).then_some(&choice),
        );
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
                original: None,
            },
        );
    }
    let release = Release {
        family: report.id,
        remote,
        content_sha256,
        parents,
        version: report.version,
        sha256,
        default_variant: report.default_variant,
        variants,
    };
    staged.extend(
        package
            .files
            .into_iter()
            .chain(package.notices)
            .map(|(name, bytes)| (Path::new("source").join(name), bytes)),
    );
    Ok(Prepared {
        id,
        name: resolved.name,
        release,
        staged,
        warnings: report.warnings.len(),
    })
}

impl Prepared {
    fn index(&self) -> Result<Vec<u8>, ActionError> {
        self.release.index(&self.id).ok_or_else(|| {
            ActionError::invalid_input("Allow 64 characters for each catalog ID and 128 bytes for each variant name.")
        })
    }

    fn finish(
        mut self,
        paths: &AppearancePaths,
        review: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<InstallReport, ActionError> {
        let index = self.index()?;
        let store = paths.theme_store();
        check_ids(&store, &self.release)?;
        if !review {
            self.staged.insert(INDEX.into(), index);
            let staging = Staging::prepare(&store.releases_dir(), self.staged)?;
            let _writer = revision::lock(paths)?;
            check_ids(&store, &self.release)?;
            family::check_parents(&store, &self.release.parents)?;
            if let Publication::Taken = staging.publish(&self.id, cancelled)? {
                return Err(ActionError::conflict("This name is taken. Choose another ID."));
            }
        }
        Ok(InstallReport {
            id: self.id,
            name: self.name,
            version: self.release.version,
            sha256: self.release.sha256,
            variants: self
                .release
                .variants
                .into_iter()
                .map(|(key, theme)| (key, theme.id))
                .collect(),
            warnings: self.warnings,
            installed: !review,
        })
    }
}
