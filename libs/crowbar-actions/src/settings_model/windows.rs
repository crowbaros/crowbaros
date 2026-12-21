// SPDX-License-Identifier: MIT

use crate::error::ActionError;
use crowbar_protocol::settings_bridge::{ClearWindowPlacement, ConfigureWindowApp, ConfigureWindowDefault, Request};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const WINDOWS_SCHEMA_VERSION: u32 = 1;
pub(crate) const BASIS_POINTS_MAX: u16 = 10_000;
pub const MAX_APP_OVERRIDES: usize = 128;

pub const GUIDE_ID: &str = "com.crowbaros.StudioSettings.PlacementGuide";

pub fn is_guide(app_id: &str) -> bool {
    app_id
        .strip_prefix(GUIDE_ID)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('.'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub x_bp: u16,
    pub y_bp: u16,
    pub width_bp: u16,
    pub height_bp: u16,
    #[serde(default = "default_apply_size")]
    pub apply_size: bool,
}

fn default_apply_size() -> bool {
    true
}

impl Placement {
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.x_bp > BASIS_POINTS_MAX
            || self.y_bp > BASIS_POINTS_MAX
            || self.width_bp == 0
            || self.height_bp == 0
            || self.width_bp > BASIS_POINTS_MAX
            || self.height_bp > BASIS_POINTS_MAX
            || u32::from(self.x_bp) + u32::from(self.width_bp) > u32::from(BASIS_POINTS_MAX)
            || u32::from(self.y_bp) + u32::from(self.height_bp) > u32::from(BASIS_POINTS_MAX)
        {
            return Err(ActionError::invalid_input(
                "Window placement fractions must be in 0..=10000 with a positive rectangle inside the usable area.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppRule {
    Custom { placement: Placement },
    AppDefault {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsSettings {
    pub schema_version: u32,
    #[serde(default)]
    pub global: Option<Placement>,
    #[serde(default)]
    pub apps: BTreeMap<String, AppRule>,
}

impl Default for WindowsSettings {
    fn default() -> Self {
        Self {
            schema_version: WINDOWS_SCHEMA_VERSION,
            global: None,
            apps: BTreeMap::new(),
        }
    }
}

impl WindowsSettings {
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != WINDOWS_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Unsupported windows schema {} (expected {}).",
                self.schema_version, WINDOWS_SCHEMA_VERSION
            )));
        }
        if self.apps.len() > MAX_APP_OVERRIDES {
            return Err(ActionError::invalid_input(format!(
                "Window placement supports at most {MAX_APP_OVERRIDES} app overrides."
            )));
        }
        if let Some(global) = &self.global {
            global.validate()?;
        }
        for (app_id, rule) in &self.apps {
            validate_app_id(app_id)?;
            if let AppRule::Custom { placement } = rule {
                placement.validate()?;
            }
        }
        Ok(())
    }
}

pub(crate) fn validate_app_id(app_id: &str) -> Result<(), ActionError> {
    if !crowbar_protocol::settings_bridge::valid_app_id(app_id) {
        return Err(ActionError::invalid_input(
            "Window app_id must be 1..=255 printable ASCII characters without quotes or backslashes.",
        ));
    }
    if app_id == crowbar_protocol::settings::SettingsApp::LeverSettings.app_id() || is_guide(app_id) {
        return Err(ActionError::invalid_input(
            "This window uses its own placement and cannot have an app override.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowUpdate {
    Global(Option<Placement>),
    App(String, Option<AppRule>),
    ClearAll,
}

impl WindowUpdate {
    pub fn request(&self) -> Request {
        match self {
            Self::Global(value) => Request::ConfigureWindowDefault(ConfigureWindowDefault {
                clear: Some(value.is_none()),
                x_bp: value.map(|p| p.x_bp),
                y_bp: value.map(|p| p.y_bp),
                width_bp: value.map(|p| p.width_bp),
                height_bp: value.map(|p| p.height_bp),
                apply_size: value.map(|p| p.apply_size),
            }),
            Self::App(app, Some(rule)) => {
                let (mode, value) = match rule {
                    AppRule::Custom { placement } => ("custom", Some(*placement)),
                    AppRule::AppDefault {} => ("app_default", None),
                };
                Request::ConfigureWindowApp(ConfigureWindowApp {
                    app_id: app.clone(),
                    mode: mode.into(),
                    x_bp: value.map(|p| p.x_bp),
                    y_bp: value.map(|p| p.y_bp),
                    width_bp: value.map(|p| p.width_bp),
                    height_bp: value.map(|p| p.height_bp),
                    apply_size: value.map(|p| p.apply_size),
                })
            }
            Self::App(app, None) => Request::ClearWindowPlacement(ClearWindowPlacement {
                app_id: Some(app.clone()),
                all: Some(false),
            }),
            Self::ClearAll => Request::ClearWindowPlacement(ClearWindowPlacement {
                app_id: None,
                all: Some(true),
            }),
        }
    }
}
