// SPDX-License-Identifier: MIT

mod inventory;
mod report;

use super::{
    ActionError, AppearancePaths, Package, Prepared, Publication, Release, Staging, ThemeInstallArgs,
    ThemePackagesPort, ThemeStore, family, installed_or_shipped, optional, prepare, revision, taken,
};
use crate::appearance::hex;
use crowbar_theme::{
    store::{
        ThemeOrigin,
        releases::{INDEX, Installation, ReleaseRef, VERSIONS},
    },
    validate_slug,
};
use inventory::Inventory;
pub use report::{Edition, Operation, UpdateReport};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeUpdateArgs {
    pub id: String,
    #[serde(default, deserialize_with = "optional", skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    #[serde(default, deserialize_with = "optional", skip_serializing_if = "Option::is_none")]
    pub accept: Option<String>,
}

fn digest(value: &impl Serialize) -> Result<String, ActionError> {
    let bytes = serde_json::to_vec(value).map_err(|_| ActionError::internal("Cannot identify the release."))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn changed() -> ActionError {
    ActionError::conflict("The release or your settings changed. Review again.")
}

fn keeps_edits(store: &ThemeStore, previous: Option<&Release>, id: &str) -> bool {
    previous.is_some_and(|release| release.variants.values().any(|theme| theme.id == id))
        && store
            .library_theme(id)
            .is_some_and(|entry| entry.origin == ThemeOrigin::Personal)
        && !installed_or_shipped(store, id)
}

fn collisions(store: &ThemeStore, installed: &Installation, previous: Option<&Release>, new: &Release) -> Vec<String> {
    let taken = taken(store);
    new.variants
        .values()
        .map(|theme| &theme.id)
        .filter(|id| {
            if installed.release.variants.values().any(|kept| kept.id == **id) {
                let beneath = store.original_theme(id);
                beneath.is_none_or(|theme| theme.root_dir.as_ref() != Some(&installed.root))
            } else {
                taken(id) && !keeps_edits(store, previous, id)
            }
        })
        .map(|id| format!("The ID {id} is in use by another design. Install separately."))
        .collect()
}

struct Candidate {
    reference: ReleaseRef,
    release: Release,
    files: Inventory,
    staging: Option<Prepared>,
}

impl Candidate {
    fn from_package(
        paths: &AppearancePaths,
        id: &str,
        source: &str,
        port: Option<&dyn ThemePackagesPort>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, ActionError> {
        let input = ThemeInstallArgs {
            source: source.to_owned(),
            alias: Some(id.to_owned()),
            sha256: None,
            review: true,
        };
        let mut item = prepare(paths, &input, port, cancelled)?;
        let index = item.index()?;
        let files = Inventory::staged(&item)?;
        let digest = item.release.index_digest(id).ok_or_else(changed)?;
        let reference = files.reference(digest, &item.release, false)?;
        item.staged.insert(INDEX.into(), index);
        Ok(Self {
            reference,
            release: item.release.clone(),
            files,
            staging: Some(item),
        })
    }

    fn retained(store: &ThemeStore, id: &str, reference: &ReleaseRef) -> Result<Self, ActionError> {
        let (root, release) = reference.read(store, id).ok_or_else(changed)?;
        let files = Inventory::verified(&root, &release, reference)?;
        Ok(Self {
            reference: reference.clone(),
            release,
            files,
            staging: None,
        })
    }
}

impl ThemeUpdateArgs {
    /// Review a manifest chosen from the local file picker.
    pub fn local(id: String, path: &Path) -> Result<Self, ActionError> {
        Ok(Self {
            id,
            proposal: Some(super::review::local_source(path)?),
            accept: None,
        })
    }

    fn operation(&self) -> Result<Operation, ActionError> {
        if validate_slug(&self.id).is_err() || self.accept.as_ref().is_some_and(|s| !hex(s, 64)) {
            return Err(ActionError::invalid_input(
                "Choose an installed family ID and an exact review code.",
            ));
        }
        match self.proposal.as_deref() {
            None if self.accept.is_none() => Ok(Operation::Inspect),
            Some("pin") => Ok(Operation::Pin),
            Some("unpin") => Ok(Operation::Unpin),
            Some("rollback") => Ok(Operation::Rollback),
            Some(source) if hex(source, 64) || Path::new(source).is_absolute() && !source.contains('\0') => {
                Ok(Operation::Update)
            }
            _ => Err(ActionError::invalid_input(
                "Choose a local package, download ID, pin, unpin or rollback.",
            )),
        }
    }
}

/// Compare or confirm one catalog decision, leaving activation to a separate Apply.
pub fn update(
    paths: &AppearancePaths,
    args: &ThemeUpdateArgs,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<UpdateReport, ActionError> {
    let operation = args.operation()?;
    let store = paths.theme_store();
    let id = &args.id;
    let installed = store
        .installation(id)
        .ok_or_else(|| ActionError::invalid_input("Choose an installed family ID with an intact release record."))?;
    let selection = &installed.selection;
    let current = &installed.release;
    let previous = selection.previous.as_ref().and_then(|item| item.read(&store, id));
    let earlier = previous.as_ref().map(|(_, release)| release);
    let mut report = UpdateReport {
        id: id.clone(),
        operation,
        current: current.into(),
        previous: earlier.map(Into::into),
        proposed: None,
        pinned: selection.pinned,
        changes: Vec::new(),
        missing: Vec::new(),
        conflicts: Vec::new(),
        review: None,
        accepted: false,
    };
    if operation == Operation::Inspect {
        if selection.previous.is_some() && previous.is_none() {
            report
                .missing
                .push("The previous release record is unavailable.".into());
        }
        return Ok(report);
    }
    let saved = store.display_appearance().map_err(revision::store_error)?;
    let before = Inventory::read(&installed.root, current)?;
    let original = installed.root == store.releases_dir().join(id);
    let active = before.reference(installed.index.clone(), current, original)?;
    if selection.current.as_ref().is_some_and(|item| *item != active) {
        return Err(changed());
    }
    let mut next = selection.clone();
    next.generation = selection.generation.checked_add(1).ok_or_else(changed)?;
    next.current = Some(active.clone());
    let mut candidate = match operation {
        Operation::Update => Some(Candidate::from_package(
            paths,
            id,
            args.proposal.as_deref().ok_or_else(changed)?,
            port,
            cancelled,
        )?),
        Operation::Rollback => {
            if let Some(reference) = &selection.previous {
                Some(Candidate::retained(&store, id, reference)?)
            } else {
                report.conflicts.push("There is no earlier release to restore.".into());
                None
            }
        }
        Operation::Pin | Operation::Unpin => {
            next.pinned = operation == Operation::Pin;
            if next.pinned == selection.pinned {
                report.conflicts.push("The pin already has that setting.".into());
            }
            report.changes.push(if next.pinned {
                "Keep this release until you unpin it.".into()
            } else {
                "Allow reviewed changes to this release.".into()
            });
            None
        }
        Operation::Inspect => unreachable!(),
    };
    if let Some(item) = &candidate {
        report.compare(current, &item.release, &before, &item.files);
        report
            .conflicts
            .extend(collisions(&store, &installed, earlier, &item.release));
        for theme in item.release.variants.values() {
            let modified = store.library_theme(&theme.id).is_some_and(|entry| entry.modified);
            if modified || keeps_edits(&store, earlier, &theme.id) {
                report.changes.push(format!(
                    "{} · Your edits stay. Reset the theme to use the release as it is.",
                    theme.id
                ));
            }
        }
        if let Some(prepared) = &item.staging {
            if prepared.release.parents.iter().any(|pin| &pin.id == id) {
                report
                    .conflicts
                    .push("A replacement cannot depend on the release it replaces.".into());
            }
            if prepared.warnings != 0 {
                report
                    .changes
                    .push(format!("Readability warnings · {}", prepared.warnings));
            }
        }
        report.carry_choices(&saved, current, &item.release, &mut next);
        next.previous = Some(active.clone());
        next.current = Some(item.reference.clone());
    }
    if report.conflicts.is_empty() {
        report.review = Some(digest(&(&report, selection, &next, saved.revision()))?);
    }
    let Some(code) = &args.accept else { return Ok(report) };
    if report.review.as_ref() != Some(code) {
        return Err(changed());
    }
    let versions = store.releases_dir().join(id).join(VERSIONS);
    let staging = candidate
        .as_mut()
        .and_then(|item| item.staging.take())
        .map(|prepared| Staging::prepare(&versions, prepared.staged))
        .transpose()?;
    let writer = revision::lock_at(paths, Some(saved.revision()))?;
    if store.installation(id).as_ref() != Some(&installed) {
        return Err(changed());
    }
    Inventory::verified(&installed.root, current, &active)?;
    if let Some(item) = candidate {
        if !collisions(&store, &installed, earlier, &item.release).is_empty() {
            return Err(changed());
        }
        if let Some(staging) = staging {
            family::check_parents(&store, &item.release.parents)?;
            if let Publication::Taken = staging.publish(&item.reference.index, cancelled)? {
                Candidate::retained(&store, id, &item.reference)?;
            }
        } else {
            Candidate::retained(&store, id, &item.reference)?;
        }
    }
    if cancelled() {
        return Err(ActionError::conflict("Cancelled before changing the library."));
    }
    next.publish(&writer, id, &installed).map_err(revision::store_error)?;
    report.accepted = true;
    report.pinned = next.pinned;
    report.review = None;
    Ok(report)
}
