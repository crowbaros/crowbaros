// SPDX-License-Identifier: MIT

use crowbar_protocol::lever::{
    CapabilityAvailability, CapabilityStatus, CapabilityTarget, DEFAULT_PROVIDER_SECRET_NAME,
    ImageGenerationStatusWire, ProviderConfig, ProviderKeyStatus, ProviderKind,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProviderDestination {
    Page(super::PageId),
    Project(String),
    Existing(String),
    New(ProviderKind),
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProviderSettingsState {
    pub(crate) status: CapabilityStatus,
    pub(crate) selected_id: Option<String>,
    pub(crate) draft: Option<ProviderConfig>,
    pub(crate) draft_base: Option<ProviderConfig>,
    pub(crate) secret_pending: bool,
    pub(crate) secret_clear: bool,
    pub(crate) connected: bool,
    pub(crate) saving: bool,
    updated_while_saving: bool,
    pub(crate) error: Option<String>,
}

impl Default for ProviderSettingsState {
    fn default() -> Self {
        Self {
            status: CapabilityStatus {
                project_capabilities: vec![],
                image_generation: ImageGenerationStatusWire {
                    state: CapabilityAvailability::Unavailable,
                    configured: CapabilityTarget::Auto,
                    resolved: None,
                    reason: None,
                    reason_code: None,
                    providers: Vec::new(),
                    harnesses: Vec::new(),
                },
                settings_error: None,
            },
            selected_id: None,
            draft: None,
            draft_base: None,
            secret_pending: false,
            secret_clear: false,
            connected: false,
            saving: false,
            updated_while_saving: false,
            error: None,
        }
    }
}

impl ProviderSettingsState {
    pub(crate) fn begin_change(&mut self) {
        self.saving = true;
        self.updated_while_saving = false;
    }

    pub(crate) fn finish_change(&mut self, reply: Option<CapabilityStatus>) {
        self.saving = false;
        if self.connected
            && !self.updated_while_saving
            && let Some(snapshot) = reply
        {
            self.apply_status(snapshot);
        }
    }

    pub(crate) fn apply_status(&mut self, status: CapabilityStatus) {
        self.updated_while_saving = self.saving;
        let dirty = self.draft_is_dirty();
        self.connected = true;
        self.error = status.settings_error.clone();
        self.status = status;
        if self.conflict() || self.locked() || self.error.is_some() {
            self.secret_pending = false;
            self.secret_clear = false;
        }
        if !dirty || !self.draft_is_dirty() {
            self.reset_draft();
        }
    }

    pub(crate) fn locked(&self) -> bool {
        self.selected_status()
            .is_some_and(|p| p.key_status == ProviderKeyStatus::Locked)
    }

    pub(crate) fn conflict(&self) -> bool {
        if self.draft_base.is_none() {
            return self
                .draft
                .as_ref()
                .is_some_and(|draft| self.status.image_generation.providers.iter().any(|p| p.id == draft.id));
        }
        self.draft_base != self.selected()
    }

    pub(crate) fn navigate(&mut self, target: ProviderDestination) {
        match target {
            ProviderDestination::New(kind) => self.begin_new(kind),
            ProviderDestination::Existing(id) => self.select(Some(id)),
            _ => self.reset_draft(),
        }
    }

    pub(crate) fn selected(&self) -> Option<ProviderConfig> {
        self.selected_status().map(Self::from_wire)
    }

    pub(crate) fn from_wire(provider: &crowbar_protocol::lever::ProviderStatusWire) -> ProviderConfig {
        ProviderConfig {
            id: provider.id.clone(),
            kind: provider.kind,
            name: provider.name.clone(),
            base_url: Some(provider.base_url.clone()),
            api_key_secret: provider.api_key_secret.clone(),
            default_model: Some(provider.default_model.clone()),
            models: provider.models.clone(),
            enabled: provider.enabled,
            allow_insecure_http: provider.allow_insecure_http,
        }
    }

    pub(crate) fn selected_status(&self) -> Option<&crowbar_protocol::lever::ProviderStatusWire> {
        self.selected_id.as_deref().and_then(|id| {
            self.status
                .image_generation
                .providers
                .iter()
                .find(|provider| provider.id == id)
        })
    }

    pub(crate) fn draft_is_dirty(&self) -> bool {
        self.draft.as_ref() != self.draft_base.as_ref() || self.secret_pending || self.secret_clear
    }

    pub(crate) fn reset_draft(&mut self) {
        if self.selected_status().is_none() {
            self.selected_id = self.status.image_generation.providers.first().map(|p| p.id.clone());
        }
        self.select(self.selected_id.clone());
    }

    pub(crate) fn select(&mut self, id: Option<String>) {
        self.selected_id = id;
        self.draft = self.selected();
        self.draft_base = self.draft.clone();
        self.secret_pending = false;
        self.secret_clear = false;
    }

    pub(crate) fn begin_new(&mut self, kind: ProviderKind) {
        let base_id = kind.as_str();
        let mut id = base_id.to_string();
        let mut suffix = 2;
        while self
            .status
            .image_generation
            .providers
            .iter()
            .any(|provider| provider.id == id)
        {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        self.selected_id = None;
        self.draft_base = None;
        self.secret_pending = false;
        self.secret_clear = false;
        self.draft = Some(ProviderConfig {
            id,
            kind,
            name: kind.label().into(),
            base_url: Some(kind.default_base_url().into()),
            api_key_secret: Some(DEFAULT_PROVIDER_SECRET_NAME.into()),
            default_model: Some(kind.default_model().into()),
            models: vec![],
            enabled: true,
            allow_insecure_http: false,
        });
    }
}
