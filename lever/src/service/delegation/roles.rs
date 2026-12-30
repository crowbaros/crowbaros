use super::{DelegateGroup, ProjectCheck, RequestOutcome, Service, refused, storage};
use crate::agent_home::{RoleRead, Roster};
use crate::store::ResolvedRole;

impl Service {
    pub(in crate::service) fn role_reads(&self, request: &DelegateGroup) -> Result<Vec<RoleRead>, RequestOutcome> {
        let project = self.recorded().delegation_project(&request.thread).map_err(storage)?;
        Ok(request
            .assignments
            .iter()
            .filter_map(|choice| {
                Some(RoleRead {
                    name: choice.role.clone()?,
                    context: self.definition_context(&choice.instance, project.clone()),
                })
            })
            .collect())
    }

    pub(in crate::service) fn read_roles(
        &mut self,
        peer: u64,
        request: DelegateGroup,
        bridge: Option<(
            Box<super::super::decode::MainCaller>,
            Box<super::super::mcp_tools::RoleCall>,
        )>,
    ) -> RequestOutcome {
        let reads = match self.role_reads(&request) {
            Ok(reads) => reads,
            Err(outcome) => return outcome,
        };
        self.check_project_folders(
            peer,
            ProjectCheck::ReadRoles {
                reads,
                request: Box::new(request),
                bridge,
            },
        )
    }

    pub(in crate::service) fn apply_roles(
        &mut self,
        request: &mut DelegateGroup,
        roster: &Roster,
    ) -> Result<(), RequestOutcome> {
        for read in self.role_reads(request)? {
            let (offer, text) = roster.resolve(&read).map_err(|error| refused(&error.message))?;
            if !super::super::requests::task_scope(
                self.secret_files(),
                &request.thread,
                &serde_json::Value::String(text.clone()),
            ) {
                return Err(refused("Keep private input and shares out of roles."));
            }
            let revision = offer.source.as_ref().and(roster.revision.clone());
            request.roles.push(ResolvedRole {
                offer,
                revision,
                text,
                context: read.context,
            });
        }
        super::super::decode::validate_group(request)
    }
}
