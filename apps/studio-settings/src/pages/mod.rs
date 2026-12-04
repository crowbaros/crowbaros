// SPDX-License-Identifier: MIT
//! Page registry, narrow [`SettingsPage`] contract, and injected OS [`Backends`].

pub mod about;
pub mod appearance;
pub mod bluetooth;
pub mod common;
pub mod default_apps;
pub mod displays;
pub mod input;
pub mod network;
pub mod power;
pub mod sound;
pub mod storage;

use crate::Settings;
use crate::bluetooth::{BluetoothBackend, SystemBluetoothBackend};
use crate::default_apps::DefaultAppsPaths;
use crate::fulcrum::{FulcrumControl, SocketFulcrumControl};
use crate::network::{NetworkBackend, SystemNetworkBackend};
use crate::session;
use crate::sound::{AudioBackend, SystemAudioBackend};
use crate::storage::{self as storage_info, StorageReport};
use crate::system_info::{self, SystemSummary};
use crate::theme::Palette;
use crowbar_actions::appearance::{AppearancePaths, Motion};
use crowbar_actions::fulcrum::{FulcrumBridge, SocketFulcrumBridge};
use crowbar_actions::input::InputPaths;
use crowbar_actions::power::PowerPaths;
use gpui::{Context, Div, Window};
use std::sync::Arc;

pub type MotionConnector = Arc<dyn Fn() -> Result<Box<dyn Motion>, String> + Send + Sync>;
pub type StorageCollector = Arc<dyn Fn() -> Result<StorageReport, String> + Send + Sync>;
pub type SystemInfoCollector = Arc<dyn Fn() -> SystemSummary + Send + Sync>;

/// Injected OS ports used across Studio Settings pages.
pub struct Backends {
    pub fulcrum: Arc<dyn FulcrumControl>,
    pub settings_bridge: Arc<dyn FulcrumBridge>,
    pub network: Arc<dyn NetworkBackend>,
    pub bluetooth: Arc<dyn BluetoothBackend>,
    pub audio: Arc<dyn AudioBackend>,
    pub motion_connect: MotionConnector,
    pub collect_storage: StorageCollector,
    pub collect_system_info: SystemInfoCollector,
    pub default_apps_paths: DefaultAppsPaths,
}

impl Backends {
    pub fn system() -> Self {
        Self {
            fulcrum: Arc::new(SocketFulcrumControl::from_env()),
            settings_bridge: Arc::new(SocketFulcrumBridge::from_env()),
            network: Arc::new(SystemNetworkBackend),
            bluetooth: Arc::new(SystemBluetoothBackend),
            audio: Arc::new(SystemAudioBackend),
            motion_connect: Arc::new(|| session::Session::connect().map(|s| Box::new(s) as Box<dyn Motion>)),
            collect_storage: Arc::new(storage_info::collect),
            collect_system_info: Arc::new(system_info::collect),
            default_apps_paths: DefaultAppsPaths::for_user(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageId {
    Appearance,
    Displays,
    Network,
    Sound,
    Bluetooth,
    Input,
    Power,
    DefaultApps,
    About,
    Storage,
}

impl PageId {
    pub const ALL: [Self; 10] = [
        Self::Appearance,
        Self::Displays,
        Self::Network,
        Self::Sound,
        Self::Bluetooth,
        Self::Input,
        Self::Power,
        Self::DefaultApps,
        Self::About,
        Self::Storage,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Displays => 1,
            Self::Network => 2,
            Self::Sound => 3,
            Self::Bluetooth => 4,
            Self::Input => 5,
            Self::Power => 6,
            Self::DefaultApps => 7,
            Self::About => 8,
            Self::Storage => 9,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Displays => "Displays",
            Self::Network => "Network",
            Self::Sound => "Sound",
            Self::Bluetooth => "Bluetooth",
            Self::Input => "Input",
            Self::Power => "Power",
            Self::DefaultApps => "Default Apps",
            Self::About => "About",
            Self::Storage => "Storage",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterMode {
    SaveUndo,
    Refresh,
}

/// Narrow contract every Studio Settings page implements for `main.rs` chrome.
pub trait SettingsPage {
    fn on_enter(&mut self, _cx: &mut Context<Settings>) {}
    fn on_leave(&mut self, _cx: &mut Context<Settings>) {}
    fn prepare_render(&mut self, _p: Palette, _cx: &mut Context<Settings>) {}
    /// Refreshes or reloads the page. Returns `true` when refresh started or succeeded.
    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool;
    fn dirty(&self) -> bool {
        false
    }
    fn has_unsaved_edits(&self) -> bool {
        self.dirty()
    }
    /// Starts saving or applying draft changes. Returns `true` when a save started.
    fn save(&mut self, _cx: &mut Context<Settings>) -> bool {
        false
    }
    /// Resets unsaved draft changes. Returns `true` when the page actually undid edits.
    fn undo(&mut self, _cx: &mut Context<Settings>) -> bool {
        false
    }
    fn footer_mode(&self) -> FooterMode {
        FooterMode::Refresh
    }
    fn primary_label(&self) -> &'static str {
        "Save changes"
    }
    fn can_primary(&self) -> bool {
        false
    }
    fn can_refresh(&self) -> bool;
    /// True while a persisting write or live apply is in flight and should block closing.
    fn blocks_close(&self) -> bool {
        false
    }
    fn reload_label(&self) -> &'static str {
        "Refresh"
    }
    fn footer_status(&self) -> String;
    fn error(&self) -> Option<String>;
    fn cancel_escape(&mut self, _window: &mut Window, _cx: &mut Context<Settings>) -> bool {
        false
    }
    fn clear_transient_status(&mut self) {}
    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div;
}

/// Owns all page-scoped modules and dispatches narrow [`SettingsPage`] calls.
pub struct Pages {
    pub appearance: appearance::AppearancePage,
    pub displays: displays::DisplaysPage,
    pub network: network::NetworkPage,
    pub sound: sound::SoundPage,
    pub bluetooth: bluetooth::BluetoothPage,
    pub input: input::InputPage,
    pub power: power::PowerPage,
    pub default_apps: default_apps::DefaultAppsPage,
    pub storage: storage::StoragePage,
    pub about: about::AboutPage,
}

impl Pages {
    pub fn new(paths: AppearancePaths, backends: Backends, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
        let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
        Self {
            appearance: appearance::AppearancePage::new(paths, backends.motion_connect, cx),
            displays: displays::DisplaysPage::new(backends.fulcrum, cx),
            network: network::NetworkPage::new(backends.network, window, cx),
            sound: sound::SoundPage::new(backends.audio, cx),
            bluetooth: bluetooth::BluetoothPage::new(backends.bluetooth, cx),
            input: input::InputPage::new(input_paths, Arc::clone(&backends.settings_bridge), cx),
            power: power::PowerPage::new(power_paths, backends.settings_bridge, cx),
            default_apps: default_apps::DefaultAppsPage::new(backends.default_apps_paths, cx),
            storage: storage::StoragePage::new(backends.collect_storage, cx),
            about: about::AboutPage::new(backends.collect_system_info, cx),
        }
    }

    pub fn active(&self, page: PageId) -> &dyn SettingsPage {
        match page {
            PageId::Appearance => &self.appearance,
            PageId::Displays => &self.displays,
            PageId::Network => &self.network,
            PageId::Sound => &self.sound,
            PageId::Bluetooth => &self.bluetooth,
            PageId::Input => &self.input,
            PageId::Power => &self.power,
            PageId::DefaultApps => &self.default_apps,
            PageId::About => &self.about,
            PageId::Storage => &self.storage,
        }
    }

    pub fn active_mut(&mut self, page: PageId) -> &mut dyn SettingsPage {
        match page {
            PageId::Appearance => &mut self.appearance,
            PageId::Displays => &mut self.displays,
            PageId::Network => &mut self.network,
            PageId::Sound => &mut self.sound,
            PageId::Bluetooth => &mut self.bluetooth,
            PageId::Input => &mut self.input,
            PageId::Power => &mut self.power,
            PageId::DefaultApps => &mut self.default_apps,
            PageId::About => &mut self.about,
            PageId::Storage => &mut self.storage,
        }
    }

    pub fn has_unsaved_edits(&self) -> bool {
        PageId::ALL.iter().any(|&id| self.active(id).has_unsaved_edits())
    }

    pub fn any_save_busy(&self) -> bool {
        PageId::ALL.iter().any(|&id| self.active(id).blocks_close())
    }
}
