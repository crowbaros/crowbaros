use super::{DefinitionKind, DefinitionPath, Oid, Path, Result, checkout, history, invalid, refused};
use crowbar_protocol::lever::{
    DefinitionContext, ROLE_EXAMPLES, RoleOffer, RoleRequirement, TEAM_EXAMPLES, TeamDefinition, TeamOffer,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct RoleRead {
    pub context: DefinitionContext,
    pub name: String,
}

#[derive(Default)]
pub(crate) struct Roster {
    pub revision: Option<String>,
    paths: BTreeMap<DefinitionPath, Oid>,
    roles: BTreeMap<DefinitionPath, Result<(RoleRequirement, Option<String>)>>,
    teams: BTreeMap<DefinitionPath, Result<TeamDefinition>>,
}

impl Roster {
    pub(crate) fn read(home: Option<&Path>, requested: Option<&[RoleRead]>) -> Result<Self> {
        let Some(home) = home else { return Ok(Self::default()) };
        let Some(repo) = checkout::open(home, false)? else {
            return Ok(Self::default());
        };
        let head = history::head(&repo)?;
        let mut paths = history::catalog(head.as_ref())?;
        paths.retain(|path, _| matches!(path.kind(), DefinitionKind::Role | DefinitionKind::Team));
        let mut wanted = BTreeSet::new();
        for role in requested.into_iter().flatten() {
            let sources = role.context.resolve(&paths).map_err(invalid)?;
            if let Some(source) = sources
                .into_iter()
                .find(|source| source.selected.kind() == DefinitionKind::Role && source.selected.name() == role.name)
            {
                wanted.insert(source.selected);
            }
        }
        let mut roles = BTreeMap::new();
        let mut teams = BTreeMap::new();
        for (path, id) in &paths {
            if path.kind() == DefinitionKind::Team {
                let read =
                    history::read_blob(&repo, path, *id).and_then(|text| TeamDefinition::read(&text).map_err(invalid));
                teams.insert(path.clone(), read);
                continue;
            }
            if requested.is_some() && !wanted.contains(path) {
                continue;
            }
            let read = history::read_blob(&repo, path, *id).and_then(|text| {
                let requires = RoleRequirement::read(&text).map_err(invalid)?;
                Ok((requires, requested.is_some().then_some(text)))
            });
            roles.insert(path.clone(), read);
        }
        Ok(Self {
            revision: head.map(|commit| commit.id().to_string()),
            paths,
            roles,
            teams,
        })
    }

    pub(crate) fn offers(&self, context: &DefinitionContext) -> Result<Vec<RoleOffer>> {
        let mut offers = BTreeMap::new();
        for &(name, text) in ROLE_EXAMPLES {
            offers.insert(
                name.to_owned(),
                RoleOffer {
                    name: name.into(),
                    source: None,
                    blob: None,
                    requires: RoleRequirement::read(text).map_err(invalid)?,
                    problem: None,
                },
            );
        }
        for source in context.resolve(&self.paths).map_err(invalid)? {
            if source.selected.kind() != DefinitionKind::Role {
                continue;
            }
            let name = source.selected.name().to_owned();
            let (requires, problem) = match self.roles.get(&source.selected) {
                Some(Ok((requires, _))) => (*requires, None),
                Some(Err(error)) => (RoleRequirement::None, Some(error.message.clone())),
                None => (RoleRequirement::None, Some("Check this role again.".into())),
            };
            offers.insert(
                name.clone(),
                RoleOffer {
                    name,
                    blob: self.paths.get(&source.selected).map(ToString::to_string),
                    source: Some(source),
                    requires,
                    problem,
                },
            );
        }
        Ok(offers.into_values().collect())
    }

    pub(crate) fn teams(&self, context: &DefinitionContext) -> Result<Vec<TeamOffer>> {
        let mut teams = BTreeMap::new();
        for &(name, text) in TEAM_EXAMPLES {
            teams.insert(
                name.to_owned(),
                TeamOffer {
                    name: name.into(),
                    source: None,
                    blob: None,
                    members: TeamDefinition::read(text).map_err(invalid)?.members,
                    problem: None,
                },
            );
        }
        for source in context.resolve(&self.paths).map_err(invalid)? {
            if source.selected.kind() != DefinitionKind::Team {
                continue;
            }
            let name = source.selected.name().to_owned();
            let (members, problem) = match self.teams.get(&source.selected) {
                Some(Ok(team)) => (team.members.clone(), None),
                Some(Err(error)) => (Vec::new(), Some(error.message.clone())),
                None => (Vec::new(), Some("Check this team again.".into())),
            };
            teams.insert(
                name.clone(),
                TeamOffer {
                    name,
                    blob: self.paths.get(&source.selected).map(ToString::to_string),
                    source: Some(source),
                    members,
                    problem,
                },
            );
        }
        Ok(teams.into_values().collect())
    }

    pub(crate) fn resolve(&self, role: &RoleRead) -> Result<(RoleOffer, String)> {
        let missing = || {
            refused(format!(
                "Role {} is unavailable here. Check the available roles.",
                role.name
            ))
        };
        let offer = self
            .offers(&role.context)?
            .into_iter()
            .find(|item| item.name == role.name)
            .ok_or_else(missing)?;
        if let Some(reason) = &offer.problem {
            return Err(refused(format!("Check {}. {reason}", offer.source_label())));
        }
        let text = match &offer.source {
            Some(source) => self
                .roles
                .get(&source.selected)
                .and_then(|read| read.as_ref().ok()?.1.clone()),
            None => ROLE_EXAMPLES
                .iter()
                .find(|(name, _)| *name == role.name)
                .map(|(_, text)| text.to_string()),
        }
        .ok_or_else(missing)?;
        Ok((offer, text))
    }
}
