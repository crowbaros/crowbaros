use super::{Service, wire};
use crowbar_protocol::lever::{AgentHomeRequest, DefinitionPath, ErrorCode, HomeReview, ReviewHome};

pub(super) const UNLINKED: &str =
    "Choose the saved link to this project and pairing. Check both projects before reviewing the definition.";

impl Service {
    pub(super) fn home_target(&self, request: &ReviewHome) -> Option<DefinitionPath> {
        let path = request.target()?;
        if let Some(link) = &request.link {
            let record = self.recorded();
            if !record.project_links(Some(&link.local)).ok()?.contains(link)
                || record.launch_project(Some(&link.local), None).ok()?.id != link.local
            {
                return None;
            }
        }
        Some(path)
    }

    pub(super) fn apply_home(&mut self, peer: u64, review: HomeReview) -> wire::RequestOutcome {
        let Some(path) = self.home_target(&review.request) else {
            return wire::error_outcome(ErrorCode::Refused, UNLINKED);
        };
        if !self.can_send_to_peer(&path)
            || review
                .incoming
                .as_deref()
                .is_some_and(|text| !self.secret_files().public_definition(&path, text))
        {
            return wire::error_outcome(ErrorCode::Refused, "Keep private values out of shared definitions.");
        }
        let expected = review.local_text.and(review.local_revision);
        let request = match (review.incoming, expected) {
            (Some(text), expected) => AgentHomeRequest::Edit { path, expected, text },
            (None, Some(expected)) => AgentHomeRequest::Remove { path, expected },
            (None, None) => return wire::error_outcome(ErrorCode::Refused, "This definition is already absent."),
        };
        self.agent_home(peer, request)
    }
}
