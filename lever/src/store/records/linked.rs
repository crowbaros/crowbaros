use crate::project::{Folder, FolderFingerprint};
use crowbar_protocol::lever::{FleetPair, LinkedTurn, ProjectPlace, ProjectVisit};
use sha2::{Digest, Sha256};

pub(crate) struct LinkedSearch {
    pub(crate) hits: Vec<(String, Option<LinkedTurn>)>,
    pub(crate) next: Option<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct LinkedMessage {
    pub(in crate::store) operation: [u8; 32],
    pub(in crate::store) digest: Option<[u8; 32]>,
    pub(in crate::store) destination: [u8; 32],
    pub(in crate::store) key: String,
    pub(crate) place: ProjectPlace,
    pub(crate) revision: u64,
    pub(crate) require_images: bool,
}

impl LinkedMessage {
    pub(crate) fn new(pair: &FleetPair, place: &ProjectPlace, visit: &ProjectVisit, revision: u64) -> Option<Self> {
        let key = visit.key()?;
        let operation = Sha256::digest(serde_json::to_vec(&(&pair.local.id, &pair.peer.id, &pair.pairing, key)).ok()?);
        let digest = match visit {
            ProjectVisit::Resolve { .. } => None,
            _ => Some(Sha256::digest(serde_json::to_vec(visit).ok()?).into()),
        };
        Some(Self {
            operation: operation.into(),
            destination: Sha256::digest(serde_json::to_vec(place).ok()?).into(),
            digest,
            key: key.to_owned(),
            place: place.clone(),
            revision,
            require_images: matches!(
                visit,
                ProjectVisit::Launch {
                    require_images: true,
                    ..
                }
            ),
        })
    }

    pub(crate) fn matches(&self, folders: &[Folder]) -> bool {
        folders.first().is_some_and(|f| f.path == self.place.folder) && Self::identity(folders) == self.place.identity
    }

    pub(crate) fn identity(folders: &[Folder]) -> String {
        format!("{:x}", Sha256::digest(FolderFingerprint::checked(folders).0))
    }
}
