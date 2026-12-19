use super::{Capabilities, describe_route};
use crate::log::{Event, Log};
use crate::service::wire::RequestOutcome;
use crowbar_protocol::lever::{
    BackendReadiness, CapabilityBackend, CapabilityTarget, ProjectCapabilityPolicy, ProjectCapabilityQuery,
    ProjectCapabilityRule, ProjectCapabilityStatus, Route, resolve_image_route,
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
    ) -> ProjectCapabilityStatus {
        let settings = self.instances.settings();
        let configured = &settings.capabilities.image_generation;
        let applicable = settings
            .project_capabilities
            .iter()
            .zip(matched)
            .filter_map(|(rule, applies)| applies.then_some(rule));
        let effective = ProjectCapabilityRule::effective(applicable.clone().map(|rule| &rule.image_generation));
        let inherited = applicable
            .filter(|rule| Path::new(&rule.folder) != Path::new(&folder))
            .cloned()
            .collect();
        let request = query
            .provider
            .as_deref()
            .map(|id| (CapabilityBackend::Provider, id))
            .or_else(|| query.instance.as_deref().map(|id| (CapabilityBackend::Harness, id)));
        let (route, model) = resolve_image_route(
            configured,
            effective.as_ref(),
            request,
            query.model.as_deref(),
            &self.image_candidates(),
        );
        let reason = match route {
            Route::Off if !matches!(configured, CapabilityTarget::Off) => {
                Some("The folder limits turn image generation off.".into())
            }
            Route::NoBackend if effective.is_some() => Some("No allowed Provider or harness is ready.".into()),
            Route::NotReady(CapabilityBackend::Harness, _, BackendReadiness::NotCapable) if query.model.is_some() => {
                Some("Choose a Provider to request an image Model.".into())
            }
            _ => describe_route(&route, settings),
        };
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
