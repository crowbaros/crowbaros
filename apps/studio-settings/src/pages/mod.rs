// SPDX-License-Identifier: MIT
//! Page registry, narrow [`SettingsPage`] contract, and injected OS [`Backends`].

pub(crate) mod about;
pub(crate) mod appearance;
pub(crate) mod bluetooth;
mod choices;
pub(crate) mod common;
pub(crate) mod date_time;
pub(crate) mod default_apps;
pub(crate) mod displays;
pub(crate) mod input;
pub(crate) mod mcp_servers;
pub(crate) mod network;
pub(crate) mod power;
pub(crate) mod remote_access;
pub(crate) mod sound;
pub(crate) mod storage;
pub(crate) mod wallpapers;
pub(crate) mod windows;

use crate::Settings;
use crate::bluetooth::{BluetoothBackend, SystemBluetoothBackend};
use crate::date_time::{ClockBackend, SystemClockBackend};
use crate::fulcrum::{FulcrumControl, SocketFulcrumControl};
use crate::network::{NetworkBackend, SystemNetworkBackend};
use crate::sound::{AudioBackend, SystemAudioBackend};
use crate::storage::{self as storage_info, StorageReport};
use crate::system_info::{self, SystemSummary};
use crate::theme::Palette;
use crowbar_actions::appearance::AppearancePaths;
use crowbar_actions::apps::FolderApps;
use crowbar_actions::fulcrum::{FulcrumBridge, SocketFulcrumBridge};
use crowbar_actions::idle_art::IdleArtPaths;
use crowbar_actions::input::InputPaths;
use crowbar_actions::power::PowerPaths;
use crowbar_protocol::settings::{
    LOCK_SCREEN_TAB, TIME_ZONE_PICKER, asks_for_lock_screen_tab, asks_for_time_zone_picker,
};
use gpui::{Context, Div, FocusHandle, ScrollHandle, Stateful, Window};
use std::sync::Arc;

pub(crate) type AppStarter =
    Arc<dyn Fn(&crowbar_actions::apps::AppsStartArgs) -> Result<(), crowbar_actions::ActionError> + Send + Sync>;
pub(crate) type StorageCollector = Arc<dyn Fn() -> Result<StorageReport, String> + Send + Sync>;
pub(crate) type SnapshotAction = Arc<dyn Fn(storage_info::Action, &str) -> Result<(), String> + Send + Sync>;
pub(crate) type SystemInfoCollector = Arc<dyn Fn() -> SystemSummary + Send + Sync>;

/// Injected OS ports used across Studio Settings pages.
pub(crate) struct Backends {
    pub(crate) watch_settings: bool,
    pub(crate) draw_pictures: bool,
    pub(crate) idle_paths: Result<IdleArtPaths, crowbar_actions::ActionError>,
    pub(crate) spelling_available: fn() -> bool,
    pub(crate) start_app: AppStarter,
    pub(crate) fulcrum: Arc<dyn FulcrumControl>,
    pub(crate) windows: Arc<dyn windows::DesktopSource>,
    pub(crate) settings_bridge: Arc<dyn FulcrumBridge>,
    pub(crate) network: Arc<dyn NetworkBackend>,
    pub(crate) mcp: mcp_servers::Backend,
    pub(crate) remote: Arc<dyn remote_access::RemoteBackend>,
    pub(crate) bluetooth: Arc<dyn BluetoothBackend>,
    pub(crate) audio: Arc<dyn AudioBackend>,
    pub(crate) clock: Arc<dyn ClockBackend>,
    pub(crate) collect_storage: StorageCollector,
    pub(crate) snapshot_action: SnapshotAction,
    pub(crate) collect_system_info: SystemInfoCollector,
    pub(crate) default_apps_paths: Result<FolderApps, crowbar_actions::ActionError>,
    pub(crate) person: String,
}

impl Backends {
    pub(crate) fn system() -> Self {
        Self {
            watch_settings: true,
            draw_pictures: true,
            idle_paths: IdleArtPaths::for_user(),
            spelling_available: || crowbar_spelling::Checker::load().is_ok(),
            start_app: Arc::new(|args| crowbar_actions::apps::start(args).map(drop)),
            fulcrum: Arc::new(SocketFulcrumControl::from_env()),
            windows: Arc::new(crowbar_actions::windows::SocketWindows::from_env()),
            settings_bridge: Arc::new(SocketFulcrumBridge::from_env()),
            network: Arc::new(SystemNetworkBackend::default()),
            mcp: Arc::new(mcp_servers::request),
            remote: Arc::new(remote_access::SystemRemoteBackend),
            bluetooth: Arc::new(SystemBluetoothBackend),
            audio: Arc::new(SystemAudioBackend),
            clock: Arc::new(SystemClockBackend::default()),
            collect_storage: Arc::new(storage_info::collect),
            snapshot_action: Arc::new(storage_info::Action::execute),
            collect_system_info: Arc::new(system_info::collect),
            default_apps_paths: FolderApps::for_user(),
            person: crowbar_ui::lock_screen::person_label(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageId {
    Appearance,
    Wallpapers,
    Displays,
    Windows,
    Network,
    RemoteAccess,
    Sound,
    Bluetooth,
    Input,
    Power,
    DateTime,
    DefaultApps,
    McpServers,
    About,
    Storage,
}

impl PageId {
    pub(crate) const ALL: [Self; 15] = [
        Self::Appearance,
        Self::Wallpapers,
        Self::Displays,
        Self::Windows,
        Self::Network,
        Self::RemoteAccess,
        Self::Sound,
        Self::Bluetooth,
        Self::Input,
        Self::Power,
        Self::DateTime,
        Self::DefaultApps,
        Self::McpServers,
        Self::About,
        Self::Storage,
    ];

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Wallpapers => 1,
            Self::Displays => 2,
            Self::Windows => 3,
            Self::Network => 4,
            Self::RemoteAccess => 5,
            Self::Sound => 6,
            Self::Bluetooth => 7,
            Self::Input => 8,
            Self::Power => 9,
            Self::DateTime => 10,
            Self::DefaultApps => 11,
            Self::McpServers => 12,
            Self::About => 13,
            Self::Storage => 14,
        }
    }

    pub(crate) fn icon(self) -> crowbar_ui::Icon {
        use crowbar_ui::Icon;
        match self {
            Self::Appearance => Icon::Palette,
            Self::Wallpapers => Icon::Image,
            Self::Displays => Icon::Display,
            Self::Windows => Icon::Columns,
            Self::Network => Icon::Wifi,
            Self::RemoteAccess => Icon::Link,
            Self::Sound => Icon::Volume,
            Self::Bluetooth => Icon::Bluetooth,
            Self::Input => Icon::Keyboard,
            Self::Power => Icon::Power,
            Self::DateTime => Icon::Clock,
            Self::DefaultApps => Icon::Apps,
            Self::McpServers => Icon::Terminal,
            Self::About => Icon::Info,
            Self::Storage => Icon::Drive,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Wallpapers => "Wallpapers",
            Self::Displays => "Displays",
            Self::Windows => "Windows",
            Self::Network => "Network",
            Self::RemoteAccess => "Remote Access",
            Self::Sound => "Sound",
            Self::Bluetooth => "Bluetooth",
            Self::Input => "Input",
            Self::Power => "Power",
            Self::DateTime => "Date & Time",
            Self::DefaultApps => "Default Apps",
            Self::McpServers => "MCP Servers",
            Self::About => "About",
            Self::Storage => "Storage",
        }
    }

    pub(crate) const fn to_protocol(self) -> crowbar_protocol::settings::StudioSettingsPage {
        use crowbar_protocol::settings::StudioSettingsPage;
        match self {
            Self::Appearance => StudioSettingsPage::Appearance,
            Self::Wallpapers => StudioSettingsPage::Wallpapers,
            Self::Displays => StudioSettingsPage::Displays,
            Self::Windows => StudioSettingsPage::Windows,
            Self::Network => StudioSettingsPage::Network,
            Self::RemoteAccess => StudioSettingsPage::RemoteAccess,
            Self::Sound => StudioSettingsPage::Sound,
            Self::Bluetooth => StudioSettingsPage::Bluetooth,
            Self::Input => StudioSettingsPage::Input,
            Self::Power => StudioSettingsPage::Power,
            Self::DateTime => StudioSettingsPage::DateTime,
            Self::DefaultApps => StudioSettingsPage::DefaultApps,
            Self::McpServers => StudioSettingsPage::McpServers,
            Self::About => StudioSettingsPage::About,
            Self::Storage => StudioSettingsPage::Storage,
        }
    }

    pub(crate) const fn from_protocol(page: crowbar_protocol::settings::StudioSettingsPage) -> Self {
        use crowbar_protocol::settings::StudioSettingsPage;
        match page {
            StudioSettingsPage::Appearance => Self::Appearance,
            StudioSettingsPage::Wallpapers => Self::Wallpapers,
            StudioSettingsPage::Displays => Self::Displays,
            StudioSettingsPage::Windows => Self::Windows,
            StudioSettingsPage::Network => Self::Network,
            StudioSettingsPage::RemoteAccess => Self::RemoteAccess,
            StudioSettingsPage::Sound => Self::Sound,
            StudioSettingsPage::Bluetooth => Self::Bluetooth,
            StudioSettingsPage::Input => Self::Input,
            StudioSettingsPage::Power => Self::Power,
            StudioSettingsPage::DateTime => Self::DateTime,
            StudioSettingsPage::DefaultApps => Self::DefaultApps,
            StudioSettingsPage::McpServers => Self::McpServers,
            StudioSettingsPage::About => Self::About,
            StudioSettingsPage::Storage => Self::Storage,
        }
    }

    pub(crate) fn from_arg(raw: &str) -> Option<Self> {
        crowbar_protocol::settings::parse_studio_settings_arg(raw).map(Self::from_protocol)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PagePart {
    TimeZonePicker,
    LockScreen,
}

impl PagePart {
    pub(crate) fn from_arg(raw: &str) -> Option<Self> {
        if asks_for_time_zone_picker(raw) {
            Some(Self::TimeZonePicker)
        } else {
            asks_for_lock_screen_tab(raw).then_some(Self::LockScreen)
        }
    }

    pub(crate) const fn uri(self) -> &'static str {
        match self {
            Self::TimeZonePicker => TIME_ZONE_PICKER.uri,
            Self::LockScreen => LOCK_SCREEN_TAB.uri,
        }
    }
}

/// Where on Wallpapers another page leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WallpaperSection {
    All,
    Generate,
}

/// Narrow contract every Studio Settings page implements for `main.rs` chrome.
pub(crate) trait SettingsPage {
    fn on_enter(&mut self, _cx: &mut Context<Settings>) {}
    fn on_leave(&mut self, _cx: &mut Context<Settings>) {}
    fn prepare_render(
        &mut self,
        _p: Palette,
        _window: &mut Window,
        _fallback: &FocusHandle,
        _cx: &mut Context<Settings>,
    ) {
    }
    /// Refreshes or reloads the page. Returns `true` when refresh started or succeeded.
    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool;
    /// Reverses the last change. Returns `true` when there was one.
    fn undo(&mut self, _cx: &mut Context<Settings>) -> bool {
        false
    }
    /// Whether the page shows its status and Refresh below the content.
    fn has_footer(&self) -> bool {
        true
    }
    fn can_refresh(&self) -> bool;
    fn keep_focus_on_refresh(&self, _window: &Window) -> bool {
        false
    }
    /// True while a change is under way that closing the window would cut off.
    fn blocks_close(&self) -> bool {
        false
    }
    fn footer_status(&self) -> String;
    /// What the page asks or says below the content instead of its status and Refresh.
    fn footer(&self, _p: Palette, _window: &Window, _cx: &Context<Settings>) -> Option<Stateful<Div>> {
        None
    }
    fn error(&self) -> Option<String>;
    fn close_choices(&mut self, _window: &mut Window, _cx: &mut Context<Settings>) -> bool {
        false
    }
    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.close_choices(window, cx)
    }
    fn clear_transient_status(&mut self) {}
    /// The page's own scroll position, for a page that draws only what is in view.
    fn scroll(&self) -> Option<&ScrollHandle> {
        None
    }
    /// A row that stays above the scrolling content.
    fn top_row(&self, _p: Palette, _window: &Window, _cx: &Context<Settings>) -> Option<Div> {
        None
    }
    /// Gives the keyboard a new place after the control it was on has gone.
    fn restore_focus(&mut self, _window: &mut Window, _cx: &mut Context<Settings>) {}
    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div;
}

/// Owns all page-scoped modules and dispatches narrow [`SettingsPage`] calls.
pub(crate) struct Pages {
    pub(crate) wallpapers: wallpapers::WallpapersPage,
    pub(crate) displays: displays::DisplaysPage,
    pub(crate) network: network::NetworkPage,
    pub(crate) remote_access: remote_access::RemoteAccessPage,
    pub(crate) sound: sound::SoundPage,
    pub(crate) bluetooth: bluetooth::BluetoothPage,
    pub(crate) input: input::InputPage,
    pub(crate) power: power::PowerPage,
    pub(crate) date_time: date_time::DateTimePage,
    pub(crate) windows: windows::WindowsPage,
    pub(crate) default_apps: default_apps::DefaultAppsPage,
    pub(crate) storage: storage::StoragePage,
    pub(crate) mcp_servers: mcp_servers::McpPage,
    pub(crate) about: about::AboutPage,
}

impl Pages {
    pub(crate) fn new(
        paths: AppearancePaths,
        backends: Backends,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
        let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
        let windows_paths = crowbar_actions::windows::placement::WindowsPaths::in_dir(paths.config_dir().to_path_buf());
        let start_app = Arc::clone(&backends.start_app);
        let appearance = appearance::AppearancePage::new(
            paths,
            backends.start_app,
            Arc::clone(&backends.settings_bridge),
            backends.draw_pictures,
            window,
            cx,
        );
        let lock_screen = wallpapers::LockScreen::new(backends.person, Arc::clone(&backends.settings_bridge), cx);
        Self {
            wallpapers: wallpapers::WallpapersPage::new(appearance, start_app, lock_screen, window, cx),
            displays: displays::DisplaysPage::new(backends.fulcrum, window, cx),
            windows: windows::WindowsPage::new(
                windows_paths,
                Arc::clone(&backends.settings_bridge),
                backends.windows,
                window,
                cx,
            ),
            network: network::NetworkPage::new(backends.network, window, cx),
            remote_access: remote_access::RemoteAccessPage::new(backends.remote, window, cx),
            sound: sound::SoundPage::new(backends.audio),
            bluetooth: bluetooth::BluetoothPage::new(backends.bluetooth, cx),
            input: input::InputPage::new(
                input_paths,
                Arc::clone(&backends.settings_bridge),
                backends.watch_settings,
                backends.spelling_available,
                cx,
            ),
            power: power::PowerPage::new(power_paths, backends.idle_paths, backends.settings_bridge, cx),
            date_time: date_time::DateTimePage::new(backends.clock, window, cx),
            default_apps: default_apps::DefaultAppsPage::new(backends.default_apps_paths, backends.watch_settings, cx),
            storage: storage::StoragePage::new(backends.collect_storage, backends.snapshot_action, cx),
            mcp_servers: mcp_servers::McpPage::new(backends.mcp, cx),
            about: about::AboutPage::new(backends.collect_system_info),
        }
    }

    pub(crate) fn active(&self, page: PageId) -> &dyn SettingsPage {
        match page {
            PageId::Appearance => &self.wallpapers.appearance,
            PageId::Wallpapers => &self.wallpapers,
            PageId::Displays => &self.displays,
            PageId::Windows => &self.windows,
            PageId::Network => &self.network,
            PageId::RemoteAccess => &self.remote_access,
            PageId::Sound => &self.sound,
            PageId::Bluetooth => &self.bluetooth,
            PageId::Input => &self.input,
            PageId::Power => &self.power,
            PageId::DateTime => &self.date_time,
            PageId::DefaultApps => &self.default_apps,
            PageId::McpServers => &self.mcp_servers,
            PageId::About => &self.about,
            PageId::Storage => &self.storage,
        }
    }

    pub(crate) fn active_mut(&mut self, page: PageId) -> &mut dyn SettingsPage {
        match page {
            PageId::Appearance => &mut self.wallpapers.appearance,
            PageId::Wallpapers => &mut self.wallpapers,
            PageId::Displays => &mut self.displays,
            PageId::Windows => &mut self.windows,
            PageId::Network => &mut self.network,
            PageId::RemoteAccess => &mut self.remote_access,
            PageId::Sound => &mut self.sound,
            PageId::Bluetooth => &mut self.bluetooth,
            PageId::Input => &mut self.input,
            PageId::Power => &mut self.power,
            PageId::DateTime => &mut self.date_time,
            PageId::DefaultApps => &mut self.default_apps,
            PageId::McpServers => &mut self.mcp_servers,
            PageId::About => &mut self.about,
            PageId::Storage => &mut self.storage,
        }
    }

    pub(crate) fn any_save_busy(&self) -> bool {
        PageId::ALL.iter().any(|&id| self.active(id).blocks_close())
    }
}

#[cfg(test)]
mod tests {
    use super::PageId;
    use crowbar_protocol::settings::{
        STUDIO_SETTINGS_PAGES, StudioSettingsPage, parse_studio_settings_arg, parse_studio_settings_uri,
    };

    #[test]
    fn page_ids_have_one_to_one_parity_with_shared_settings_registry() {
        assert_eq!(PageId::ALL.len(), STUDIO_SETTINGS_PAGES.len());
        assert_eq!(PageId::ALL.len(), StudioSettingsPage::ALL.len());
        for ((page, proto), entry) in PageId::ALL
            .iter()
            .zip(&StudioSettingsPage::ALL)
            .zip(&STUDIO_SETTINGS_PAGES)
        {
            assert_eq!(page.to_protocol(), *proto);
            assert_eq!(PageId::ALL[page.index()], *page);
            assert_eq!(PageId::from_protocol(*proto), *page);
            assert_eq!(page.label(), entry.title);
            assert_eq!(page.icon().name(), entry.icon);
            assert_eq!(PageId::from_arg(entry.uri), Some(*page));
            assert_eq!(PageId::from_arg(entry.slug), Some(*page));
            assert_eq!(parse_studio_settings_uri(entry.uri), Some(*proto));
            assert_eq!(parse_studio_settings_arg(entry.slug), Some(*proto));
        }
    }
}
