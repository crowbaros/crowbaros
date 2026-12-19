// SPDX-License-Identifier: MIT

use super::{Draft, DraftInfo, DraftSummary, PICTURE_LIMIT, pictures::Asset};
use crate::{
    ActionError,
    appearance::{AppearancePaths, revision},
};
use crowbar_theme::{editing::ColorPlan, personalization::Accent, slugify, validate_slug};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "theme-drafts";
const MANIFEST: &str = "draft.json";
const VERSION: u32 = 1;
const MAX_MANIFEST: usize = 32 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema_version: u32,
    design: DraftInfo,
    #[serde(default, skip_serializing_if = "ColorPlan::is_empty")]
    plan: ColorPlan,
    assets: Vec<Asset>,
    original: Option<super::Original>,
}

impl Record {
    fn new(draft: &Draft, design: DraftInfo, assets: Vec<Asset>) -> Self {
        Self {
            schema_version: VERSION,
            design,
            assets,
            original: draft.original.clone(),
            plan: draft.plan.clone(),
        }
    }

    fn valid(&self, id: &str) -> bool {
        let info = &self.design;
        self.schema_version == VERSION
            && info.id == id
            && info.revision > 0
            && (!info.artwork
                || (super::artwork_id(id)
                    && info.revision == 1
                    && info.suggestion.is_none()
                    && info.pictures == 1
                    && self.assets.iter().all(Asset::is_returned)))
            && info
                .import
                .as_ref()
                .is_none_or(|report| !info.artwork && info.suggestion.is_none() && report.valid())
            && name_id(&info.name).is_ok()
            && (1..=8).contains(&info.samples.len())
            && info.pictures == self.assets.len()
            && info.pictures <= PICTURE_LIMIT
            && match info.selected {
                None => info.pictures == 0,
                Some(i) => i < info.pictures,
            }
    }

    fn summary(self) -> DraftSummary {
        let info = self.design;
        let colors = self.plan.palette(
            info.variant,
            info.study,
            info.accent,
            self.original.as_ref().map(super::Original::palette),
        );
        DraftSummary {
            info,
            result_accent: Accent::from_color(colors.accent),
            plan: self.plan,
            assets: self.assets,
            original: self.original,
        }
    }
}

impl DraftInfo {
    fn new(draft: &Draft, id: String, revision: u64, suggestion: Option<String>) -> Self {
        Self {
            id,
            revision,
            suggestion,
            artwork: false,
            import: draft.import.clone(),
            name: draft.name.trim().into(),
            variant: draft.variant,
            study: draft.study,
            accent: draft.accent,
            samples: draft.samples.clone(),
            selected: draft.selected(),
            pictures: draft.pictures.len(),
        }
    }
}

mod requests;
pub use requests::cancel_suggestions;
pub(super) use requests::publish;

pub(super) fn directory(paths: &AppearancePaths) -> Result<PathBuf, ActionError> {
    let root = paths.config_dir().join(DIRECTORY);
    crowbar_fs::refuse_symlink_ancestors(&root).map_err(revision::store_error)?;
    Ok(root)
}

pub(super) fn name_id(name: &str) -> Result<String, ActionError> {
    let name = name.trim();
    if name.contains("..") {
        return Err(ActionError::invalid_input("Remove consecutive dots."));
    }
    let slug = slugify(name);
    if name.len() > 80
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || validate_slug(&slug).is_err()
    {
        return Err(ActionError::invalid_input(
            "Use a name up to 80 bytes with letters or digits and no path separators.",
        ));
    }
    Ok(slug)
}

fn record(root: &Path, id: &str) -> Result<Record, ActionError> {
    validate_slug(id).map_err(|_| ActionError::invalid_input("Invalid draft ID."))?;
    if let Some(idea) = requests::find(root, id) {
        return idea;
    }
    let file = root.join(id).join(MANIFEST);
    crowbar_fs::refuse_symlink_ancestors(&file).map_err(revision::store_error)?;
    let invalid = || ActionError::corrupt_state("This draft is damaged or uses an unsupported format.");
    let bytes = crowbar_fs::read_regular_bounded(&file, MAX_MANIFEST as u64).map_err(|err| match err {
        crowbar_fs::ReadError::NotFound(_) => ActionError::unavailable("Draft not found."),
        crowbar_fs::ReadError::PermissionDenied(_) => {
            ActionError::permission_denied("No permission to read this draft.")
        }
        crowbar_fs::ReadError::Io(_) => ActionError::io("Could not read this draft. Try again."),
        crowbar_fs::ReadError::TooLarge { .. } | crowbar_fs::ReadError::NotRegularFile => invalid(),
    })?;
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !record.valid(id) || record.design.suggestion.is_some() {
        return Err(invalid());
    }
    Ok(record)
}

fn entries(root: &Path) -> Result<impl Iterator<Item = Record> + '_, ActionError> {
    let entries = match fs::read_dir(root) {
        Ok(dir) => Some(dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(revision::store_error(e)),
    };
    Ok(entries.into_iter().flatten().flatten().flat_map(|entry| {
        let name = entry.file_name();
        let id = name.to_str().unwrap_or_default();
        requests::list(root, id).unwrap_or_else(|| record(root, id).into_iter().collect())
    }))
}

/// Read saved choices and the resulting swatch without opening the pictures.
pub fn summaries(paths: &AppearancePaths) -> Result<Vec<DraftSummary>, ActionError> {
    let mut designs: Vec<_> = entries(&directory(paths)?)?.map(Record::summary).collect();
    designs.sort_by_cached_key(|row| (row.info.name.to_lowercase(), row.info.id.clone()));
    Ok(designs)
}

pub(super) fn check_current(paths: &AppearancePaths, expected: &DraftSummary) -> Result<(), ActionError> {
    let current = record(&directory(paths)?, &expected.info.id)?;
    if current.summary() != *expected {
        return Err(ActionError::conflict("This draft changed. Reopen it or save a copy."));
    }
    Ok(())
}

fn check_name(paths: &AppearancePaths, root: &Path, draft: &Draft, slug: &str) -> Result<(), ActionError> {
    if draft.saved.as_ref().is_some_and(|row| slugify(&row.info.name) == slug) {
        return Ok(());
    }
    if paths.theme_store().get_theme(slug).is_some() {
        return Err(ActionError::conflict("Name already used."));
    }
    for other in entries(root)?.map(|record| record.design) {
        if Some(other.id.as_str()) == draft.id() {
            continue;
        }
        if slugify(&other.name) == slug {
            return Err(ActionError::conflict("Name already used."));
        }
        if other.id == slug {
            return Err(ActionError::conflict(format!("Name reserved by “{}”.", other.name)));
        }
    }
    Ok(())
}

pub(in crate::appearance) fn summary(paths: &AppearancePaths, id: &str) -> Result<DraftSummary, ActionError> {
    Ok(record(&directory(paths)?, id)?.summary())
}

/// Reopen a private design without applying it or reading the active appearance.
pub fn open_draft(paths: &AppearancePaths, id: &str) -> Result<Draft, ActionError> {
    open_record(paths, summary(paths, id)?)
}

pub(super) fn open_record(paths: &AppearancePaths, row: DraftSummary) -> Result<Draft, ActionError> {
    let info = &row.info;
    let dir = directory(paths)?.join(&info.id);
    let pictures = row
        .assets
        .iter()
        .enumerate()
        .map(|(i, asset)| asset.open(&dir, i))
        .collect::<Result<_, _>>();
    check_current(paths, &row)?;
    Ok(Draft {
        original: row.original.clone(),
        import: info.import.clone(),
        plan: row.plan.clone(),
        name: info.name.clone(),
        variant: info.variant,
        study: info.study,
        accent: info.accent,
        samples: info.samples.clone(),
        selected: info.selected.unwrap_or(0),
        pictures: pictures?,
        pending_artwork: info.artwork,
        saved: Some(Box::new(row)),
    })
}

/// Save a complete private copy. The caller keeps the working draft if saving fails.
pub fn save_draft(paths: &AppearancePaths, draft: &Draft) -> Result<Draft, ActionError> {
    save_before_publish(paths, draft, || Ok(()))
}

pub(super) fn save_before_publish(
    paths: &AppearancePaths,
    draft: &Draft,
    before_publish: impl FnOnce() -> Result<(), ActionError>,
) -> Result<Draft, ActionError> {
    if let Some(row) = draft.saved() {
        row.info.require_kept()?;
    }
    save_kept(paths, draft, before_publish)
}

pub(super) fn save_kept(
    paths: &AppearancePaths,
    draft: &Draft,
    before_publish: impl FnOnce() -> Result<(), ActionError>,
) -> Result<Draft, ActionError> {
    let name = draft.name.trim();
    let slug = name_id(name)?;
    let next = draft
        .revision()
        .checked_add(1)
        .ok_or_else(|| ActionError::conflict("Draft revision limit reached."))?;
    let info = DraftInfo::new(draft, draft.id().unwrap_or(&slug).to_owned(), next, None);
    write(paths, draft, info, before_publish)
}

pub(super) fn stage_artwork(
    paths: &AppearancePaths,
    draft: &Draft,
    before_publish: impl FnOnce() -> Result<(), ActionError>,
) -> Result<DraftInfo, ActionError> {
    let mut info = DraftInfo::new(draft, String::new(), 1, None);
    info.artwork = true;
    write(paths, draft, info, before_publish)?
        .saved
        .map(|row| row.info)
        .ok_or_else(|| ActionError::internal("Missing draft identity."))
}

fn write(
    paths: &AppearancePaths,
    draft: &Draft,
    mut info: DraftInfo,
    before_publish: impl FnOnce() -> Result<(), ActionError>,
) -> Result<Draft, ActionError> {
    let root = directory(paths)?;
    crowbar_fs::ensure_dir(&root, 0o700).map_err(revision::store_error)?;
    let staging = tempfile::Builder::new()
        .prefix(".draft-")
        .rand_bytes(24)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&root)
        .map_err(revision::store_error)?;
    if info.artwork {
        use sha2::{Digest, Sha256};
        let random = staging.path().file_name().unwrap_or_default().as_encoded_bytes();
        info.id = format!("art-{}", &format!("{:x}", Sha256::digest(random))[..24]);
    }
    let target = root.join(&info.id);
    let mut saved = draft.clone();
    let assets = saved
        .pictures
        .iter_mut()
        .enumerate()
        .map(|(i, picture)| picture.stage(staging.path(), &target, i))
        .collect::<Result<_, _>>()?;
    let _lock = revision::lock(paths)?;
    draft.check_saved(paths)?;
    if let Some(expected) = draft.saved().filter(|row| row.info.artwork) {
        verify_artwork(&target, expected)?;
    }
    if info.artwork {
        info.name = artwork_name(paths, &root)?;
    }
    check_name(paths, &root, draft, &slugify(&info.name))?;
    let record = Record::new(&saved, info, assets);
    let bytes = serde_json::to_vec_pretty(&record).map_err(|_| ActionError::internal("Could not encode the draft."))?;
    if bytes.len() > MAX_MANIFEST {
        return Err(ActionError::invalid_input(
            "The draft is too large. Shorten the picture names.",
        ));
    }
    crowbar_fs::write_private_atomic(&staging.path().join(MANIFEST), &bytes).map_err(revision::store_error)?;
    let replace = draft.saved().is_some_and(|row| row.info.suggestion.is_none());
    let flags = if replace {
        RenameFlags::EXCHANGE
    } else {
        RenameFlags::NOREPLACE
    };
    before_publish()?;
    renameat_with(CWD, staging.path(), CWD, &target, flags).map_err(|e| {
        if e == rustix::io::Errno::EXIST {
            ActionError::conflict("Name already used.")
        } else {
            revision::store_error(e.into())
        }
    })?;
    if !replace {
        let _ = staging.keep();
    }
    let _ = crowbar_fs::sync_parent_dir(&target);
    Ok(Draft {
        name: record.design.name.clone(),
        pending_artwork: record.design.artwork,
        saved: Some(Box::new(record.summary())),
        ..saved
    })
}

fn artwork_name(paths: &AppearancePaths, root: &Path) -> Result<String, ActionError> {
    let mut taken: std::collections::BTreeSet<_> =
        paths.theme_store().list_themes().into_iter().map(|t| t.id).collect();
    for row in entries(root)? {
        taken.insert(row.design.id);
        taken.insert(slugify(&row.design.name));
    }
    (1..=taken.len() + 1)
        .map(|i| {
            if i == 1 {
                "Agent artwork".to_owned()
            } else {
                format!("Agent artwork {i}")
            }
        })
        .find(|name| !taken.contains(&slugify(name)))
        .ok_or_else(|| ActionError::conflict("Choose another draft name."))
}

fn verify_artwork(target: &Path, expected: &DraftSummary) -> Result<(), ActionError> {
    let [asset] = expected.assets.as_slice() else {
        return Err(ActionError::conflict("Choose a single artwork trial."));
    };
    asset.verified_bytes(target, 0)?;
    let only = |dir: &Path, names: &[&str]| -> Result<(), ActionError> {
        for file in fs::read_dir(dir).map_err(revision::store_error)? {
            let name = file.map_err(revision::store_error)?.file_name();
            if !names.iter().any(|n| name == *n) {
                return Err(ActionError::conflict("The artwork folder contains other files."));
            }
        }
        Ok(())
    };
    only(target, &[MANIFEST, "0"])?;
    only(&target.join("0"), &[asset.name.as_str()])
}

pub(super) fn discard(paths: &AppearancePaths, expected: &DraftSummary) -> Result<(), ActionError> {
    let root = directory(paths)?;
    let target = root.join(&expected.info.id);
    let staging = tempfile::Builder::new()
        .prefix(".discard-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&root)
        .map_err(revision::store_error)?;
    {
        let _lock = revision::lock(paths)?;
        check_current(paths, expected)?;
        verify_artwork(&target, expected)?;
        fs::rename(&target, staging.path().join("artwork")).map_err(revision::store_error)?;
        let _ = crowbar_fs::sync_parent_dir(&target);
    }
    staging.close().map_err(revision::store_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::{
        drafts::PictureUse,
        tests::{ONE_BLUE_PIXEL_PNG, ONE_ORANGE_PIXEL_PNG},
    };

    #[test]
    fn a_concurrent_picture_replacement_is_a_revision_conflict_and_not_a_damaged_draft() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
        let image = dir.path().join("Sky.png");
        fs::write(&image, ONE_BLUE_PIXEL_PNG).unwrap();
        let mut draft = Draft::blank();
        draft.name = "Dawn".into();
        draft.picture(&image, PictureUse::Study).unwrap();
        let mut writer = save_draft(&paths, &draft).unwrap();
        let root = directory(&paths).unwrap();
        let opened = record(&root, "dawn").unwrap().summary();
        fs::write(&image, ONE_ORANGE_PIXEL_PNG).unwrap();
        writer.picture(&image, PictureUse::Study).unwrap();
        let newer = save_draft(&paths, &writer).unwrap();
        let error = open_record(&paths, opened).unwrap_err();
        assert_eq!(error.kind, crate::ErrorKind::Conflict);
        let current = open_draft(&paths, "dawn").unwrap();
        assert_eq!(current.revision(), 2);
        assert_eq!(current.pictures()[0].preview(), newer.pictures()[0].preview());

        fs::write(root.join("dawn/0/Sky.png"), ONE_BLUE_PIXEL_PNG).unwrap();
        assert_eq!(
            open_draft(&paths, "dawn").unwrap_err().kind,
            crate::ErrorKind::CorruptState
        );
    }
}
