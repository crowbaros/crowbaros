// SPDX-License-Identifier: MIT
use super::{StagedDocument, StagedImage, StagedQuote, UnsentThreadDraft};
use crate::agent::types::SendWorkspace;
use crowbar_protocol::lever::{CreateProjectCopy, LaunchWorkspace, ProjectCopy, TurnDelegate};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecheckDraft {
    pub(crate) task: String,
    pub(crate) original: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Submission {
    pub(crate) key: Option<String>,
    pub(crate) owner: String,
    pub(crate) text: String,
    pub(crate) quotes: Vec<u64>,
    pub(crate) images: Vec<u64>,
    pub(crate) documents: Vec<u64>,
    #[serde(default)]
    pub(crate) delegate: Option<TurnDelegate>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DraftArchive {
    #[serde(default)]
    pub(crate) history: super::DrawerHistory,
    pub(crate) active: Option<String>,
    pub(crate) listed: bool,
    pub(crate) drafts: Vec<UnsentThreadDraft>,
    pub(crate) followups: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) rechecks: HashMap<String, RecheckDraft>,
    pub(crate) quotes: HashMap<String, Vec<StagedQuote>>,
    pub(crate) images: HashMap<String, Vec<StagedImage>>,
    pub(crate) documents: HashMap<String, Vec<StagedDocument>>,
    #[serde(default)]
    pub(crate) delegates: HashMap<String, TurnDelegate>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) workspaces: HashMap<String, DraftWorkspace>,
    pub(crate) pending: Option<Submission>,
    pub(crate) last_draft: u64,
    pub(crate) last_quote: u64,
    pub(crate) last_image: u64,
    pub(crate) last_document: u64,
}

impl DraftArchive {
    pub(crate) fn key(&self) -> Option<&str> {
        self.pending.as_ref()?.key.as_deref()
    }

    pub(crate) fn valid(&self) -> bool {
        if [self.last_draft, self.last_quote, self.last_image, self.last_document].contains(&u64::MAX) {
            return false;
        }
        let mut owners = HashSet::new();
        for draft in &self.drafts {
            if draft.conversation && (draft.project.is_none() || draft.side.is_some())
                || !owners.insert(&draft.id)
                || !draft
                    .id
                    .strip_prefix("draft:")
                    .and_then(|id| id.parse::<u64>().ok())
                    .is_some_and(|n| (1..=self.last_draft).contains(&n))
            {
                return false;
            }
        }
        if self
            .active
            .as_ref()
            .is_some_and(|key| self.listed || !owners.contains(key))
        {
            return false;
        }
        if let Some(pending) = &self.pending
            && (!owners.contains(&pending.owner)
                || !self
                    .key()
                    .is_some_and(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return false;
        }
        for owner in self.followups.keys() {
            if owner.is_empty() || owner.starts_with("draft:") || !owners.insert(owner) {
                return false;
            }
        }
        for (thread, recheck) in &self.rechecks {
            if recheck.task.trim().is_empty()
                || recheck.original.trim().is_empty()
                || self.followups.get(thread).is_none_or(|text| text.trim().is_empty())
            {
                return false;
            }
        }
        let mut quotes = HashSet::new();
        let mut images = HashSet::new();
        let mut documents = HashSet::new();
        for (key, cards) in &self.quotes {
            if !owners.contains(key)
                || !cards
                    .iter()
                    .all(|card| (1..=self.last_quote).contains(&card.id) && quotes.insert(card.id))
            {
                return false;
            }
        }
        let quoted = self.quotes.values().flatten().flat_map(|q| &q.images);
        self.images.keys().all(|key| owners.contains(key))
            && self
                .images
                .values()
                .flatten()
                .chain(quoted)
                .all(|img| (1..=self.last_image).contains(&img.id) && images.insert(img.id))
            && self.documents.iter().all(|(key, docs)| {
                owners.contains(key)
                    && docs
                        .iter()
                        .all(|doc| (1..=self.last_document).contains(&doc.id) && documents.insert(doc.id))
            })
            && self
                .delegates
                .iter()
                .all(|(key, delegate)| owners.contains(key) && delegate.is_valid())
            && self.workspaces.keys().all(|key| owners.contains(key))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DraftWorkspace {
    pub(crate) project: String,
    pub(crate) folder: String,
    pub(crate) place: DraftPlace,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum DraftPlace {
    Folder,
    Copying(CreateProjectCopy),
    Failed { request: CreateProjectCopy, reason: String },
    Copy(Box<ProjectCopy>),
}

impl DraftWorkspace {
    pub(crate) fn path(&self) -> &str {
        match &self.place {
            DraftPlace::Copy(copy) => &copy.working.path,
            _ => &self.folder,
        }
    }

    pub(crate) fn blocker(&self) -> Option<&'static str> {
        match self.place {
            DraftPlace::Folder | DraftPlace::Copy(_) => None,
            DraftPlace::Copying(_) => Some("Wait for the copy, or cancel it and choose another folder"),
            DraftPlace::Failed { .. } => Some("Choose where to work first"),
        }
    }

    pub(crate) fn for_send(&self) -> Option<SendWorkspace> {
        let workspace = match &self.place {
            DraftPlace::Folder => LaunchWorkspace::Root { folder: None },
            DraftPlace::Copy(copy) => LaunchWorkspace::ExistingCopy {
                id: Some(copy.id.clone()),
                path: None,
            },
            DraftPlace::Copying(_) | DraftPlace::Failed { .. } => return None,
        };
        Some(SendWorkspace {
            folder: self.folder.clone(),
            workspace,
        })
    }

    pub(crate) fn copying(&self) -> Option<&CreateProjectCopy> {
        match &self.place {
            DraftPlace::Copying(request) => Some(request),
            _ => None,
        }
    }

    pub(crate) fn fail(&mut self, reason: String) {
        if let DraftPlace::Copying(request) = &self.place {
            self.place = DraftPlace::Failed {
                request: request.clone(),
                reason,
            };
        }
    }
}
