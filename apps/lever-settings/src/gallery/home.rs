use super::{BackendError, GalleryBackend, GalleryHome};
use crate::backend::home::{Answer, Pending, Query, Source};
use crowbar_protocol::lever::{
    AgentHomeReply, DefinitionKind, DefinitionPath, FleetDestination, FleetMachine, FleetPair, HomeOffer, HomeReview,
    HomeSelection, LinkedProject, MachineId, ProjectPlace, SharedDefinition,
};

fn source(local: Option<String>) -> Result<Source, BackendError> {
    let pair = FleetPair {
        local: FleetMachine {
            id: MachineId("A".repeat(43)),
            name: "Studio".into(),
        },
        peer: FleetMachine {
            id: MachineId("B".repeat(43)),
            name: "Notebook".into(),
        },
        pairing: "C".repeat(43),
    };
    let address = "127.0.0.1:7123".parse().map_err(|_| unavailable())?;
    let link = local.map(|local| LinkedProject {
        local,
        destination: FleetDestination {
            pair: pair.clone(),
            address,
        },
        place: ProjectPlace {
            owner: pair.peer.id.clone(),
            project: "tide".into(),
            folder: "/projects/tide".into(),
            identity: "folder".into(),
        },
        name: "Tide".into(),
    });
    Ok(Source { pair, link })
}

fn unavailable() -> BackendError {
    BackendError::Refused {
        code: "refused".into(),
        message: "The saved definition changed. Review it again.".into(),
    }
}

impl GalleryBackend {
    pub(super) fn home_query(&self, query: Query) -> Result<Answer, BackendError> {
        match query {
            Query::Machines(local) => Ok(Answer::Machines(vec![source(local)?])),
            Query::Inspect(source, address) => {
                let mut definitions = Vec::new();
                for (raw, removed) in [
                    ("global/instructions/style.md", false),
                    ("global/roles/style.md", false),
                    ("global/teams/style.json", false),
                    ("project/tide/instructions/project.md", false),
                    ("project/tide/instructions/check.md", false),
                    ("project/tide/instructions/old.md", true),
                    ("project/tide/project.json", false),
                    ("project/tide/skills/check/SKILL.md", false),
                ] {
                    definitions.push(SharedDefinition {
                        path: DefinitionPath::try_from(raw.to_owned()).map_err(|_| unavailable())?,
                        removed_at: removed.then(|| "d".repeat(40)),
                    });
                }
                let offer = HomeOffer {
                    owner: source.pair.reversed(),
                    route: "R".repeat(43),
                    selection: HomeSelection {
                        revision: "e".repeat(40),
                        definitions,
                    },
                };
                Ok(Answer::Files(source.definitions(address, &offer)))
            }
            Query::Compare(request) => {
                let target = request.target().ok_or_else(unavailable)?;
                let incoming = match target.name() {
                    "project" if target.kind() == DefinitionKind::Project => {
                        Some(r#"{"name":"Book","icon":"pencil","pinned":true}"#.into())
                    }
                    "project" => Some("List the fixes first. Include a link to each issue.".into()),
                    "check" if target.kind() == DefinitionKind::Skill => {
                        Some("---\nname: check\ndescription: Review the release notes.\n---\nCheck each link.".into())
                    }
                    "check" => Some(
                        "Check the release notes before publishing.\r\nUse the literal text \"\\r\" in examples."
                            .into(),
                    ),
                    "style" if target.kind() == DefinitionKind::Role => Some("Check the references.".into()),
                    "style" if target.kind() == DefinitionKind::Team => {
                        Some(r#"{"members":[{"role":"style"}]}"#.into())
                    }
                    "style" => Some("Keep each paragraph short.".into()),
                    _ => None,
                };
                let (local_revision, local_text) = {
                    let saved = self.home.lock().map_err(|_| unavailable())?;
                    let revision = saved.0.len().checked_sub(1).map(GalleryHome::revision);
                    (revision, saved.at(&target, saved.0.len()).map(str::to_owned))
                };
                let expected = local_text.as_ref().and(local_revision.clone());
                let review = HomeReview {
                    request: *request,
                    confirmation: "T".repeat(43),
                    local_revision,
                    local_text,
                    incoming: incoming.clone(),
                };
                let home = self.home.clone();
                let save = Box::new(move || {
                    let mut home = home.lock().map_err(|_| unavailable())?;
                    match home.change(target, expected.as_deref(), incoming) {
                        Some(AgentHomeReply::Saved { revision, .. }) => Ok(revision),
                        _ => Err(unavailable()),
                    }
                });
                Ok(Answer::Compared(Box::new(Pending { review, save })))
            }
        }
    }
}
