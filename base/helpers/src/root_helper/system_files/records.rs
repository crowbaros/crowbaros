use super::place::Identity;
use super::{Refusal, failed};
use crate::root_helper::private_store::{self, ENDING, NEW};
use crowbar_ipc::root_helper::{SystemFile, SystemFileMode, is_valid_app_name};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub(super) title: String,
    pub(super) version: String,
    pub(super) list_sha256: String,
    pub(super) files: Vec<SystemFile>,
    pub(super) bytes: u64,
}

impl Release {
    pub(super) fn named(&self) -> String {
        format!("{} {}", self.title, self.version)
    }

    pub(super) fn groups(&self) -> BTreeSet<&str> {
        let programs = self
            .files
            .iter()
            .filter(|file| file.mode == SystemFileMode::GroupProgram);
        programs.map(|file| file.group.as_str()).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum UnderWay {
    Installing {
        release: Release,
        was: Option<Identity>,
        new: Option<Identity>,
    },
    Removing {
        was: Option<Identity>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Kept {
    format: u32,
    pub(super) name: String,
    pub(super) folder: String,
    pub(super) release: Option<Release>,
    pub(super) under_way: Option<UnderWay>,
    pub(super) made_groups: BTreeSet<String>,
}

impl Kept {
    pub(super) fn new(name: &str, folder: &str) -> Self {
        Self {
            format: FORMAT,
            name: name.into(),
            folder: folder.into(),
            release: None,
            under_way: None,
            made_groups: BTreeSet::new(),
        }
    }

    pub(super) fn releases(&self) -> impl Iterator<Item = &Release> {
        let coming = match &self.under_way {
            Some(UnderWay::Installing { release, .. }) => Some(release),
            _ => None,
        };
        self.release.iter().chain(coming)
    }

    pub(super) fn release_in(&self, there: Option<Identity>) -> Option<&Release> {
        match &self.under_way {
            Some(UnderWay::Installing { release, new, .. }) if there.is_some() && there == *new => Some(release),
            _ => self.release.as_ref(),
        }
    }

    pub(super) fn is_its_own(&self, there: Identity) -> bool {
        let there = Some(there);
        match &self.under_way {
            Some(UnderWay::Installing { was, new, .. }) => there == *was || there == *new,
            Some(UnderWay::Removing { was }) => there == *was,
            None => true,
        }
    }

    pub(super) fn title(&self) -> &str {
        self.releases()
            .next()
            .map_or(self.name.as_str(), |release| &release.title)
    }
}

type Named = (String, Result<Kept, Refusal>);

#[derive(Clone, Debug)]
pub(super) struct Records {
    pub(super) folder: PathBuf,
    pub(super) owner: u32,
}

impl Records {
    fn unread(&self, name: &str, error: impl std::fmt::Display) -> Refusal {
        let file = self.folder.join(format!("{name}{ENDING}"));
        failed(&format!("The record {} cannot be read", file.display()), error)
    }

    pub(super) fn save(&self, kept: &Kept) -> io::Result<()> {
        private_store::save(&self.folder, self.owner, &kept.name, &serde_json::to_vec(kept)?)
    }

    pub(super) fn load(&self, name: &str) -> Result<Option<Kept>, Refusal> {
        if !is_valid_app_name(name) {
            return Ok(None);
        }
        let bytes = match private_store::read(&self.folder, name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            bytes => bytes.map_err(|error| self.unread(name, error))?,
        };
        let kept: Kept = serde_json::from_slice(&bytes).map_err(|error| self.unread(name, error))?;
        if kept.format == FORMAT && kept.name == name {
            Ok(Some(kept))
        } else {
            Err(self.unread(name, "it is no record of this version"))
        }
    }

    pub(super) fn every(&self) -> Result<Vec<Kept>, Refusal> {
        self.each()?.into_iter().map(|(_, kept)| kept).collect()
    }

    pub(super) fn each(&self) -> Result<Vec<Named>, Refusal> {
        let mut names = private_store::names(&self.folder, ENDING).map_err(|error| {
            failed(
                &format!("The records in {} cannot be read", self.folder.display()),
                error,
            )
        })?;
        names.sort();
        let load = |name: String| Some((self.load(&name).transpose()?, name));
        Ok(names
            .into_iter()
            .filter_map(load)
            .map(|(kept, name)| (name, kept))
            .collect())
    }

    pub(super) fn forget(&self, name: &str) -> io::Result<()> {
        std::fs::remove_file(self.folder.join(format!("{name}{ENDING}")))?;
        private_store::open(&self.folder, self.owner)?.sync_all()
    }

    pub(super) fn clear_unnamed(&self) -> io::Result<Vec<(String, io::Error)>> {
        private_store::open(&self.folder, self.owner)?;
        let clear = |name: String| {
            let error = std::fs::remove_file(self.folder.join(format!("{name}{NEW}"))).err()?;
            Some((name, error))
        };
        Ok(private_store::names(&self.folder, NEW)?
            .into_iter()
            .filter_map(clear)
            .collect())
    }
}
