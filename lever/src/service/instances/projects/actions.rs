use super::{CheckedCopy, Folder, FolderRules, LaunchCallerFolder, resolve};
use crate::project::actions::{ProjectRow, SetupGrant};
use crate::project::copies;
use crowbar_protocol::lever::{CopyFolder, ProjectCopy, ProjectInfo};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(in crate::service) struct ActionFolders {
    pub(in crate::service) source: Option<LaunchCallerFolder>,
    pub(in crate::service) reserved: Vec<Folder>,
    pub(in crate::service) rules: Option<FolderRules>,
    pub(in crate::service) targets: Vec<CopyFolder>,
    pub(in crate::service) copy: Option<Box<ProjectCopy>>,
    pub(in crate::service) grants: Vec<SetupGrant>,
    pub(in crate::service) rows: Vec<ProjectRow>,
}

#[derive(Default, Clone)]
pub(in crate::service) struct CheckedActions {
    pub(in crate::service) source: Vec<Folder>,
    pub(in crate::service) primary: Vec<Folder>,
    pub(in crate::service) destination: Option<Vec<Folder>>,
    pub(in crate::service) instances: Option<Vec<String>>,
    pub(in crate::service) projects: Vec<ProjectInfo>,
}

impl ActionFolders {
    pub(super) fn verify(self, home: &Path, check_settings: impl FnOnce() -> bool) -> Option<CheckedActions> {
        let mut matches = vec![false; self.rules.as_ref().map_or(0, |f| f.rules.len())];
        let rules = self.rules.as_ref().map_or_else(Vec::new, |r| {
            r.rules.iter().map(|rule| PathBuf::from(&rule.folder)).collect()
        });
        let mut check = |path: PathBuf, process, copy: Option<&CheckedCopy>| {
            let mut resolved = resolve(Some(path), &rules, true, process)?;
            let folders = resolved.launch_folders(home, &self.reserved, copy, &rules)?.session;
            for (applies, here) in matches.iter_mut().zip(resolved.matches) {
                *applies |= here;
            }
            Some(folders)
        };
        let person = self.source.is_none();
        let source = match self.source {
            Some(source) => check(source.cwd, source.process, source.copy.as_ref())?,
            None => Vec::new(),
        };
        let mut primary = Vec::new();
        let mut destination = None;
        let destination_copy = self.copy.map(|copy| (copy, true));
        for target in self.targets {
            let copy = destination_copy.as_ref().filter(|(copy, _)| copy.working == target);
            let folders = check(target.path.clone().into(), None, copy)?;
            if target.identity != folders.first()?.identity || copies::verify(&target).is_err() {
                return None;
            }
            if primary.is_empty() {
                primary.clone_from(&folders);
            }
            destination = Some(folders);
        }
        if !self.grants.iter().all(SetupGrant::verified) {
            return None;
        }
        let projects: Vec<ProjectInfo> = self
            .rows
            .into_iter()
            .map(|row| row.project.inspect(row.count, row.copies, person))
            .collect::<Result<_, _>>()
            .ok()?;
        if !person && self.rules.as_ref().is_some_and(|rules| !rules.rules.is_empty()) {
            for copy in projects.iter().flat_map(|project| &project.copies) {
                check(copy.path.clone().into(), None, None)?;
            }
        }
        let instances = self.rules.and_then(|rules| rules.launch_instances(&matches));
        if (!person || !primary.is_empty()) && !check_settings() {
            return None;
        }
        Some(CheckedActions {
            source,
            primary,
            destination,
            instances,
            projects,
        })
    }
}
