use super::super::{DefinitionPath, DefinitionScope, MAX_DEFINITION_BYTES, UpdateProject, is_definition_revision};
use super::{FleetDestination, FleetPair, LinkedProject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt::Write;

pub const MAX_SHARED_DEFINITIONS: usize = 16;
pub const DEFINITION_CHUNK_BYTES: usize = 16 * 1024;

pub fn definition_preview(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '⟦' {
            shown.push_str("⟦⟦");
        } else if ch == '\r' {
            shown.push_str("⟦CR⟧");
        } else if UpdateProject::unsafe_character(ch) && !matches!(ch, '\n' | '\t')
            || matches!(ch, '\u{00ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}')
        {
            let _ = write!(shown, "⟦U+{:04X}⟧", u32::from(ch));
        } else {
            shown.push(ch);
        }
    }
    shown
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedDefinition {
    pub path: DefinitionPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSelection {
    pub revision: String,
    pub definitions: Vec<SharedDefinition>,
}

impl HomeSelection {
    pub fn valid(&self) -> bool {
        let mut paths = BTreeSet::new();
        is_definition_revision(&self.revision)
            && (1..=MAX_SHARED_DEFINITIONS).contains(&self.definitions.len())
            && self.definitions.iter().all(|entry| {
                paths.insert(&entry.path) && entry.removed_at.as_deref().is_none_or(is_definition_revision)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeOffer {
    pub owner: FleetPair,
    pub route: String,
    pub selection: HomeSelection,
}

fn valid_token(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl HomeOffer {
    pub fn comes_from(&self, pair: &FleetPair) -> bool {
        self.owner == pair.reversed() && valid_token(&self.route) && self.selection.valid()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeFile {
    pub offer: HomeOffer,
    pub path: DefinitionPath,
}

impl HomeFile {
    pub fn entry(&self) -> Option<&SharedDefinition> {
        self.offer
            .selection
            .definitions
            .iter()
            .find(|entry| entry.path == self.path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "home", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetHomeCall {
    Inspect {},
    Read { file: Box<HomeFile>, offset: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "home", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetHomeReport {
    Offered(HomeOffer),
    Removed {
        file: HomeFile,
    },
    Text {
        file: HomeFile,
        offset: usize,
        text: String,
        more: bool,
    },
}

fn chunk_fits(offset: usize, bytes: usize, more: bool) -> bool {
    (1..=DEFINITION_CHUNK_BYTES).contains(&bytes)
        && offset.checked_add(bytes).is_some_and(|end| {
            end <= MAX_DEFINITION_BYTES && (!more || end < MAX_DEFINITION_BYTES && bytes >= DEFINITION_CHUNK_BYTES - 3)
        })
}

impl FleetHomeCall {
    pub fn accepts(&self, pair: &FleetPair, report: &FleetHomeReport) -> bool {
        let Self::Read { file, offset } = self else {
            return matches!(report, FleetHomeReport::Offered(offer) if offer.comes_from(pair));
        };
        let Some(entry) = file.entry().filter(|_| file.offer.comes_from(pair)) else {
            return false;
        };
        match report {
            FleetHomeReport::Removed { file: found } => {
                entry.removed_at.is_some() && *offset == 0 && found == file.as_ref()
            }
            FleetHomeReport::Text {
                file: found,
                offset: at,
                text,
                more,
            } => {
                entry.removed_at.is_none()
                    && found == file.as_ref()
                    && offset == at
                    && chunk_fits(*offset, text.len(), *more)
            }
            FleetHomeReport::Offered(_) => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewHome {
    pub destination: FleetDestination,
    pub file: HomeFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkedProject>,
}

impl ReviewHome {
    pub fn target(&self) -> Option<DefinitionPath> {
        if !self.file.offer.comes_from(&self.destination.pair) || self.file.entry().is_none() {
            return None;
        }
        match (self.file.path.scope(), &self.link) {
            (DefinitionScope::Project(source), Some(link))
                if link.destination.pair == self.destination.pair
                    && link.place.owner == self.destination.pair.peer.id
                    && link.place.project == *source =>
            {
                self.file.path.in_project(&link.local).ok()
            }
            (DefinitionScope::Project(_), _) | (_, Some(_)) => None,
            (_, None) => Some(self.file.path.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeReview {
    pub request: ReviewHome,
    pub confirmation: String,
    pub local_revision: Option<String>,
    pub local_text: Option<String>,
    pub incoming: Option<String>,
}

impl HomeReview {
    pub fn answers(&self, request: &ReviewHome) -> bool {
        self.request == *request
            && request.target().is_some()
            && valid_token(&self.confirmation)
            && self.local_revision.as_deref().is_none_or(is_definition_revision)
            && (self.local_text.is_none() || self.local_revision.is_some())
            && request
                .file
                .entry()
                .is_some_and(|entry| entry.removed_at.is_some() == self.incoming.is_none())
            && self
                .local_text
                .iter()
                .chain(&self.incoming)
                .all(|text| (1..=MAX_DEFINITION_BYTES).contains(&text.len()))
    }
}

#[cfg(kani)]
mod proofs {
    #[kani::proof]
    fn every_chunk_makes_bounded_progress_and_leaves_room_for_any_continuation() {
        let offset: usize = kani::any();
        let bytes: usize = kani::any();
        let more: bool = kani::any();
        let fits = offset < 65_536
            && if more {
                (16_381..=16_384).contains(&bytes) && bytes < 65_536 - offset
            } else {
                (1..=16_384).contains(&bytes) && bytes <= 65_536 - offset
            };
        assert_eq!(super::chunk_fits(offset, bytes, more), fits);
    }
}

#[cfg(test)]
mod tests;
