// SPDX-License-Identifier: MIT
use super::{StagedDocument, StagedGoal, StagedImage, StagedQuote, UnsentThreadDraft};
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
#[serde(deny_unknown_fields)]
pub(crate) struct SecretLabel {
    pub(crate) id: u64,
    pub(crate) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Submission {
    pub(crate) key: Option<String>,
    pub(crate) owner: String,
    pub(crate) text: String,
    pub(crate) quotes: Vec<u64>,
    pub(crate) images: Vec<u64>,
    pub(crate) documents: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) secrets: Vec<u64>,
    #[serde(default)]
    pub(crate) delegate: Option<TurnDelegate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) goal: Option<crowbar_protocol::lever::GoalWork>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinkedDraft {
    pub(crate) local: String,
    pub(crate) pairing: String,
    pub(crate) place: crowbar_protocol::lever::ProjectPlace,
    pub(crate) thread: Option<String>,
    pub(crate) text: String,
    pub(crate) require_images: bool,
    pub(crate) submitted: Option<LinkedSubmission>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinkedSubmission {
    pub(crate) key: String,
    pub(crate) expected: crowbar_protocol::lever::ProjectStart,
}

impl LinkedDraft {
    pub(in crate::agent::controller) fn has_content(&self) -> bool {
        self.submitted.is_some() || self.require_images || !self.text.is_empty()
    }

    pub(crate) fn belongs_to(&self, link: &crowbar_protocol::lever::LinkedProject) -> bool {
        self.local == link.local && self.place == link.place && self.pairing == link.destination.pair.pairing
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DraftArchive {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) linked: Vec<LinkedDraft>,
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
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) secrets: HashMap<String, Vec<SecretLabel>>,
    #[serde(default)]
    pub(crate) delegates: HashMap<String, TurnDelegate>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) goals: HashMap<String, StagedGoal>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) workspaces: HashMap<String, DraftWorkspace>,
    pub(crate) pending: Option<Submission>,
    pub(crate) last_draft: u64,
    pub(crate) last_quote: u64,
    pub(crate) last_image: u64,
    pub(crate) last_document: u64,
    #[serde(default)]
    pub(crate) last_secret: u64,
}

impl DraftArchive {
    pub(crate) fn key(&self) -> Option<&str> {
        self.pending.as_ref()?.key.as_deref()
    }

    pub(crate) fn valid(&self) -> bool {
        if [
            self.last_draft,
            self.last_quote,
            self.last_image,
            self.last_document,
            self.last_secret,
        ]
        .contains(&u64::MAX)
        {
            return false;
        }
        let mut linked = HashSet::new();
        let mut keys = HashSet::new();
        keys.extend(self.key());
        for draft in &self.linked {
            let place = &draft.place;
            if [
                &draft.local,
                &draft.pairing,
                &place.owner.0,
                &place.project,
                &place.folder,
                &place.identity,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
                || draft
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.trim().is_empty() || t.len() > 128 || draft.require_images)
                || !linked.insert((
                    &draft.local,
                    &draft.pairing,
                    &place.owner,
                    &place.project,
                    &place.identity,
                    &draft.thread,
                ))
                || draft.text.len() > 16 * 1024
                || draft.submitted.as_ref().is_some_and(|s| {
                    draft.text.trim().is_empty()
                        || s.key.len() != 32
                        || !s.key.bytes().all(|b| b.is_ascii_hexdigit())
                        || !keys.insert(s.key.as_str())
                })
            {
                return false;
            }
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
        for owner in self.followups.keys() {
            if owner.is_empty() || owner.starts_with("draft:") || !owners.insert(owner) {
                return false;
            }
        }
        let valid_work = |work: &crowbar_protocol::lever::GoalWork| {
            !work.goal.trim().is_empty()
                && work.goal.len() <= 128
                && !work.goal.contains(char::is_control)
                && (1..=i64::MAX as u64).contains(&work.expected_revision)
        };
        if let Some(pending) = &self.pending
            && (!owners.contains(&pending.owner)
                || pending.goal.is_some() != self.followups.contains_key(&pending.owner)
                || pending.goal.as_ref().is_some_and(|work| !valid_work(work))
                || !self
                    .key()
                    .is_some_and(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return false;
        }
        for (thread, goal) in &self.goals {
            if !self.followups.contains_key(thread)
                || self.rechecks.contains_key(thread)
                || goal.project.trim().is_empty()
                || goal.project.len() > 128
                || goal.project.contains(char::is_control)
                || !valid_work(&goal.work)
                || goal.title.chars().count() > 120
                || goal.title.contains(char::is_control)
            {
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
        let mut ids = HashSet::new();
        for (owner, labels) in &self.secrets {
            let mut names = HashSet::new();
            if !owners.contains(owner)
                || !(1..=crowbar_protocol::lever::MAX_SECRET_FIELDS).contains(&labels.len())
                || !labels.iter().all(|label| {
                    (1..=self.last_secret).contains(&label.id)
                        && ids.insert(label.id)
                        && names.insert(&label.name)
                        && crowbar_protocol::lever::valid_attached_secret_name(&label.name)
                        && !crate::agent::private_paste::contains_key(&label.name)
                })
            {
                return false;
            }
        }
        if let Some(sent) = &self.pending
            && sent.secrets.iter().any(|id| !(1..=self.last_secret).contains(id))
        {
            return false;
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
