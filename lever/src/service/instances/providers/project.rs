use super::{Capabilities, ImageSelection};
use crate::log::{Event, Log};
use crate::service::wire::RequestOutcome;
use crowbar_protocol::lever::{
    CapabilityBackend, ProjectCapabilityPolicy, ProjectCapabilityQuery, ProjectCapabilityRule, ProjectCapabilityStatus,
};
use std::path::Path;

impl Capabilities<'_> {
    pub(in crate::service::instances) fn commit_project_capabilities(
        &mut self,
        peer: u64,
        projects: Vec<ProjectCapabilityPolicy>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut next = self.instances.settings().clone();
        next.project_capabilities = projects;
        if let Err(outcome) = self.save(next) {
            return outcome;
        }
        let _ = log.write(Event::Harness, "updated project capability limits");
        self.reply(peer)
    }

    pub(in crate::service::instances) fn project_image_status(
        &self,
        folder: String,
        query: &ProjectCapabilityQuery,
        matched: &[bool],
        effective: Option<ProjectCapabilityRule>,
    ) -> ProjectCapabilityStatus {
        let inherited = self
            .instances
            .settings()
            .project_capabilities
            .iter()
            .zip(matched)
            .filter(|(rule, applies)| **applies && Path::new(&rule.folder) != Path::new(&folder))
            .map(|(rule, _)| rule.clone())
            .collect();
        let (backend, id) = match query.instance.as_deref() {
            Some(id) => (Some(CapabilityBackend::Harness), Some(id)),
            None => (query.backend, query.provider.as_deref()),
        };
        let ImageSelection { route, model, reason } =
            self.image_selection(effective.as_ref(), backend, id, query.model.as_deref());
        ProjectCapabilityStatus {
            folder,
            inherited,
            state: route.availability(),
            resolved: self.resolved_image(route, model),
            reason,
            reason_code: route.reason(),
            effective,
        }
    }
}
