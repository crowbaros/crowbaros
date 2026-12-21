// SPDX-License-Identifier: MIT
use super::{PlacementState, SocketWindows, WindowInfo, WindowsPort};
pub use crate::settings_model::windows::{
    AppRule, MAX_APP_OVERRIDES, Placement, WINDOWS_SCHEMA_VERSION, WindowUpdate, WindowsSettings,
};
use crate::settings_store::{self, StoreSpec};
use crate::{
    error::ActionError,
    fulcrum::{FulcrumBridge, FulcrumError, SocketFulcrumBridge},
    settings_model::windows::validate_app_id,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const WINDOWS_FILE_NAME: &str = "windows.json";

const WINDOWS_SPEC: StoreSpec = StoreSpec {
    title: "Window placement settings",
    noun: "window placement settings",
    temp_prefix: "windows",
    max_bytes: 64 * 1024,
    expected_schema: WINDOWS_SCHEMA_VERSION,
    write_denied_hint: None,
    save_failed_hint: None,
    lock_conflict_msg: "Another window placement save is in progress. Try again.",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsPaths {
    config_dir: PathBuf,
}

impl WindowsPaths {
    pub fn for_user() -> Result<Self, ActionError> {
        Ok(Self {
            config_dir: settings_store::user_crowbar_config_dir()?,
        })
    }
    pub fn in_dir(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }
    pub fn windows_path(&self) -> PathBuf {
        self.config_dir.join(WINDOWS_FILE_NAME)
    }
    pub fn lock_path(&self) -> PathBuf {
        self.config_dir.join("windows.lock")
    }
}

pub fn load_saved(paths: &WindowsPaths) -> Result<Option<WindowsSettings>, ActionError> {
    settings_store::load_bounded_json(
        &WINDOWS_SPEC,
        &paths.windows_path(),
        |settings: &WindowsSettings| settings.schema_version,
        WindowsSettings::validate,
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementGetArgs {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementSetArgs {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub app_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub mode: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub x_bp: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub y_bp: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub width_bp: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub height_bp: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub apply_size: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementCaptureArgs {
    pub window: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub app_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementResetArgs {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "settings_store::deserialize_some"
    )]
    pub app_id: Option<String>,
    #[serde(default)]
    pub all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementReport {
    pub settings: WindowsSettings,
    pub live: bool,
}

pub const GUIDE_ID: &str = "com.crowbaros.StudioSettings.PlacementGuide";

pub fn is_guide(app_id: &str) -> bool {
    app_id
        .strip_prefix(GUIDE_ID)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('.'))
}

pub fn supports_override(app_id: &str) -> bool {
    crowbar_protocol::settings_bridge::valid_app_id(app_id)
        && app_id != crowbar_protocol::settings::SettingsApp::LeverSettings.app_id()
        && !is_guide(app_id)
}

pub fn guide_id(target: Option<&str>) -> String {
    target.map_or_else(|| GUIDE_ID.to_owned(), |app| format!("{GUIDE_ID}.{app}"))
}

impl WindowUpdate {
    fn apply(&self, settings: &mut WindowsSettings) {
        match self {
            Self::Global(value) => settings.global = *value,
            Self::App(app, Some(rule)) => {
                settings.apps.insert(app.clone(), *rule);
            }
            Self::App(app, None) => {
                settings.apps.remove(app);
            }
            Self::ClearAll => *settings = WindowsSettings::default(),
        }
    }

    fn rollback(&self, previous: &WindowsSettings, bridge: &dyn FulcrumBridge) -> Result<(), FulcrumError> {
        match self {
            Self::Global(_) => bridge.update_window_placement(&Self::Global(previous.global)),
            Self::App(app, _) => {
                bridge.update_window_placement(&Self::App(app.clone(), previous.apps.get(app).copied()))
            }
            Self::ClearAll => previous
                .replay()
                .skip(1)
                .try_for_each(|update| bridge.update_window_placement(&update)),
        }
    }
}

impl WindowsSettings {
    pub fn replay(&self) -> impl Iterator<Item = WindowUpdate> + '_ {
        std::iter::once(WindowUpdate::ClearAll)
            .chain(self.global.map(|p| WindowUpdate::Global(Some(p))))
            .chain(
                self.apps
                    .iter()
                    .map(|(app, rule)| WindowUpdate::App(app.clone(), Some(*rule))),
            )
    }

    pub fn placement(&self, app: Option<&str>) -> Option<Placement> {
        match app {
            None => self.global,
            Some(app) => match self.apps.get(app) {
                Some(AppRule::Custom { placement }) => Some(*placement),
                _ => None,
            },
        }
    }
}

impl PlacementSetArgs {
    pub fn custom(app_id: Option<String>, placement: Placement) -> Self {
        Self {
            app_id,
            mode: Some("custom".into()),
            x_bp: Some(placement.x_bp),
            y_bp: Some(placement.y_bp),
            width_bp: Some(placement.width_bp),
            height_bp: Some(placement.height_bp),
            apply_size: Some(placement.apply_size),
        }
    }

    fn update(&self, current: &WindowsSettings) -> Result<WindowUpdate, ActionError> {
        if let Some(app) = &self.app_id {
            validate_app_id(app)?;
            if !supports_override(app) {
                return Err(ActionError::invalid_input(
                    "This window uses its own placement and cannot have an app override.",
                ));
            }
        }
        let rect = (self.x_bp, self.y_bp, self.width_bp, self.height_bp);
        let placement = match self.mode.as_deref().unwrap_or("custom") {
            "app_default" => {
                let app = self
                    .app_id
                    .as_ref()
                    .ok_or_else(|| ActionError::invalid_input("App default requires an app ID."))?;
                if rect != (None, None, None, None) || self.apply_size.is_some() {
                    return Err(ActionError::invalid_input(
                        "App default takes no rectangle or size switch.",
                    ));
                }
                return Ok(WindowUpdate::App(app.clone(), Some(AppRule::AppDefault {})));
            }
            "custom" => match rect {
                (Some(x_bp), Some(y_bp), Some(width_bp), Some(height_bp)) => Placement {
                    x_bp,
                    y_bp,
                    width_bp,
                    height_bp,
                    apply_size: self.apply_size.unwrap_or(true),
                },
                (None, None, None, None) if self.apply_size.is_some() => {
                    let mut saved = current.placement(self.app_id.as_deref()).ok_or_else(|| {
                        ActionError::invalid_input("Save a custom placement before changing Apply default size.")
                    })?;
                    saved.apply_size = self.apply_size.unwrap_or(true);
                    saved
                }
                _ => {
                    return Err(ActionError::invalid_input(
                        "Set x_bp, y_bp, width_bp and height_bp together.",
                    ));
                }
            },
            _ => return Err(ActionError::invalid_input("Choose custom or app_default.")),
        };
        placement.validate()?;
        Ok(match &self.app_id {
            Some(app) => WindowUpdate::App(app.clone(), Some(AppRule::Custom { placement })),
            None => WindowUpdate::Global(Some(placement)),
        })
    }
}

pub fn get(paths: &WindowsPaths) -> Result<PlacementReport, ActionError> {
    get_with(paths, &SocketFulcrumBridge::from_env())
}

pub fn get_with(paths: &WindowsPaths, bridge: &dyn FulcrumBridge) -> Result<PlacementReport, ActionError> {
    match bridge.load_window_placement() {
        Ok(settings) => {
            settings.validate()?;
            Ok(PlacementReport { settings, live: true })
        }
        Err(error) if error.is_unavailable_or_not_configured() => Ok(PlacementReport {
            settings: load_saved(paths)?.unwrap_or_default(),
            live: false,
        }),
        Err(error) => Err(error.into_action_error()),
    }
}

fn save(
    paths: &WindowsPaths,
    bridge: &dyn FulcrumBridge,
    change: impl FnOnce(&WindowsSettings) -> Result<WindowUpdate, ActionError>,
) -> Result<PlacementReport, ActionError> {
    let parent = paths.config_dir();
    let _lock = settings_store::open_and_acquire_lock(&WINDOWS_SPEC, parent, &paths.lock_path())?;
    let saved = load_saved(paths)?;
    let previous = match bridge.load_window_placement() {
        Ok(settings) => {
            settings.validate()?;
            Some(settings)
        }
        Err(FulcrumError::NotConfigured(_)) => None,
        Err(error) => return Err(error.into_action_error()),
    };
    let mut settings = previous.as_ref().or(saved.as_ref()).cloned().unwrap_or_default();
    let mut persisted = saved.unwrap_or_else(|| settings.clone());
    let update = change(&settings)?;
    update.apply(&mut settings);
    update.apply(&mut persisted);
    settings.validate()?;
    persisted.validate()?;
    let live = settings_store::commit_staged_json(
        &WINDOWS_SPEC,
        parent,
        &paths.windows_path(),
        &persisted,
        || {
            if previous.is_none() {
                return Ok(false);
            }
            bridge
                .update_window_placement(&update)
                .map(|()| true)
                .map_err(FulcrumError::into_action_error)
        },
        |_, error| {
            let Some(before) = previous.as_ref() else {
                return settings_store::write_error(&WINDOWS_SPEC, parent, error);
            };
            ActionError::io(match update.rollback(before, bridge) {
                Ok(()) => format!("Could not save window placement ({error}). Live settings were restored."),
                Err(rollback) => format!(
                    "Could not save window placement ({error}) or restore live settings ({}).",
                    rollback.message()
                ),
            })
        },
    )?;
    Ok(PlacementReport { settings, live })
}

pub fn set(paths: &WindowsPaths, args: &PlacementSetArgs) -> Result<PlacementReport, ActionError> {
    set_with(paths, args, &SocketFulcrumBridge::from_env())
}

pub fn set_with(
    paths: &WindowsPaths,
    args: &PlacementSetArgs,
    bridge: &dyn FulcrumBridge,
) -> Result<PlacementReport, ActionError> {
    save(paths, bridge, |current| args.update(current))
}

pub fn reset(paths: &WindowsPaths, args: &PlacementResetArgs) -> Result<PlacementReport, ActionError> {
    reset_with(paths, args, &SocketFulcrumBridge::from_env())
}

pub fn reset_with(
    paths: &WindowsPaths,
    args: &PlacementResetArgs,
    bridge: &dyn FulcrumBridge,
) -> Result<PlacementReport, ActionError> {
    let update = match (&args.app_id, args.all) {
        (Some(_), true) => {
            return Err(ActionError::invalid_input(
                "Choose either one app or all placement rules.",
            ));
        }
        (Some(app), false) => {
            validate_app_id(app)?;
            WindowUpdate::App(app.clone(), None)
        }
        (None, true) => WindowUpdate::ClearAll,
        (None, false) => WindowUpdate::Global(None),
    };
    save(paths, bridge, |_| Ok(update))
}

pub fn captured(window: &WindowInfo) -> Result<Placement, ActionError> {
    if !(super::MIN_WORKSPACE..=super::MAX_WORKSPACE).contains(&window.workspace) {
        return Err(ActionError::invalid_input("Choose a window on one of your workspaces."));
    }
    if window.minimized
        || window
            .geometry
            .is_some_and(|g| !matches!(g.state, PlacementState::Floating | PlacementState::Snapped))
    {
        return Err(ActionError::invalid_input(
            "Float or snap the window first, then save its placement.",
        ));
    }
    let g = window
        .geometry
        .ok_or_else(|| ActionError::unavailable("Fulcrum has no placement for this window."))?;
    let placement = Placement {
        x_bp: g.x_bp,
        y_bp: g.y_bp,
        width_bp: g.width_bp,
        height_bp: g.height_bp,
        apply_size: true,
    };
    placement.validate()?;
    Ok(placement)
}

pub fn capture(paths: &WindowsPaths, args: &PlacementCaptureArgs) -> Result<PlacementReport, ActionError> {
    capture_with(
        paths,
        args,
        &SocketWindows::from_env(),
        &SocketFulcrumBridge::from_env(),
    )
}

pub fn capture_with(
    paths: &WindowsPaths,
    args: &PlacementCaptureArgs,
    windows: &dyn WindowsPort,
    bridge: &dyn FulcrumBridge,
) -> Result<PlacementReport, ActionError> {
    super::validate_window_id(&args.window)?;
    let window = super::list(windows)?
        .windows
        .into_iter()
        .find(|w| w.id == args.window)
        .ok_or_else(|| ActionError::invalid_input("That window is no longer open."))?;
    if is_guide(&window.app_id) {
        return Err(ActionError::invalid_input("Save the guide from Studio Settings."));
    }
    if args.app_id.as_ref().is_some_and(|id| *id != window.app_id) {
        return Err(ActionError::invalid_input(
            "The selected window belongs to a different app.",
        ));
    }
    save_captured_with(paths, args.app_id.clone(), captured(&window)?, bridge)
}

/// Saves a measured outer frame without changing the target's size switch.
pub fn save_captured_with(
    paths: &WindowsPaths,
    app_id: Option<String>,
    mut frame: Placement,
    bridge: &dyn FulcrumBridge,
) -> Result<PlacementReport, ActionError> {
    save(paths, bridge, |current| {
        frame.apply_size = current.placement(app_id.as_deref()).is_none_or(|p| p.apply_size);
        PlacementSetArgs::custom(app_id, frame).update(current)
    })
}

#[cfg(test)]
mod tests;
