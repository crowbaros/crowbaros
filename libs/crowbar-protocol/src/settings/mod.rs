// SPDX-License-Identifier: MIT
//! Shared typed Settings page registry, deep-link URI parsing, and single-instance
//! navigation control socket contract for Studio Settings and Lever Settings,
//! which Software uses too.

use crate::launcher::{LEVER_SETTINGS_DESKTOP, STUDIO_SETTINGS_DESKTOP};
use crate::lever::project_settings_id;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::PathBuf;

/// Maximum encoded newline-terminated JSON request accepted on a Settings
/// single-instance control socket.
pub const MAX_CONTROL_REQUEST_BYTES: usize = crowbar_ipc::line::MAX_REQUEST;

/// Maximum encoded newline-terminated JSON reply written on a Settings
/// single-instance control socket.
pub const MAX_CONTROL_REPLY_BYTES: usize = crowbar_ipc::line::MAX_REQUEST;

const STUDIO_CONTROL_SOCKET_IN_RUNTIME_DIR: &str = "crowbar-studio-settings/socket";
const LEVER_CONTROL_SOCKET_IN_RUNTIME_DIR: &str = "crowbar-lever-settings/socket";
const SOFTWARE_CONTROL_SOCKET_IN_RUNTIME_DIR: &str = "crowbar-software/socket";

fn socket_path(relative: &str, runtime_dir: Option<OsString>, euid: u32) -> PathBuf {
    match runtime_dir.filter(|value| !value.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(relative),
        None => PathBuf::from(format!("/run/user/{euid}")).join(relative),
    }
}

/// Path of the socket on which the open Software window takes the link a
/// second start was given, for the current process. It speaks
/// [`ControlRequest`] and [`ControlReply`], as the Settings apps do.
pub fn software_control_socket_for_current_user() -> PathBuf {
    socket_path(
        SOFTWARE_CONTROL_SOCKET_IN_RUNTIME_DIR,
        std::env::var_os("XDG_RUNTIME_DIR"),
        crowbar_ipc::current_euid(),
    )
}

/// One of CrowbarOS's two native Settings applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsApp {
    StudioSettings,
    LeverSettings,
}

impl SettingsApp {
    /// URI scheme without `://` (for example `"crowbar-studio-settings"`).
    pub const fn scheme(self) -> &'static str {
        match self {
            Self::StudioSettings => "crowbar-studio-settings",
            Self::LeverSettings => "crowbar-lever-settings",
        }
    }

    /// URI prefix including `://`.
    pub const fn uri_prefix(self) -> &'static str {
        match self {
            Self::StudioSettings => "crowbar-studio-settings://",
            Self::LeverSettings => "crowbar-lever-settings://",
        }
    }

    /// Wayland app ID and `StartupWMClass`.
    pub const fn app_id(self) -> &'static str {
        match self {
            Self::StudioSettings => "com.crowbaros.StudioSettings",
            Self::LeverSettings => "com.crowbaros.LeverSettings",
        }
    }

    /// Desktop entry file name.
    pub const fn desktop_id(self) -> &'static str {
        match self {
            Self::StudioSettings => "com.crowbaros.StudioSettings.desktop",
            Self::LeverSettings => "com.crowbaros.LeverSettings.desktop",
        }
    }

    /// Full path to the installed desktop entry on Base.
    pub const fn desktop_path(self) -> &'static str {
        match self {
            Self::StudioSettings => STUDIO_SETTINGS_DESKTOP,
            Self::LeverSettings => LEVER_SETTINGS_DESKTOP,
        }
    }

    /// Human-readable application title.
    pub const fn title(self) -> &'static str {
        match self {
            Self::StudioSettings => "Studio Settings",
            Self::LeverSettings => "Lever Settings",
        }
    }

    /// Per-user single-instance control socket path under `runtime_dir` (when
    /// non-empty) or `/run/user/<euid>`.
    pub fn control_socket_path(self, runtime_dir: Option<OsString>, euid: u32) -> PathBuf {
        let relative = match self {
            Self::StudioSettings => STUDIO_CONTROL_SOCKET_IN_RUNTIME_DIR,
            Self::LeverSettings => LEVER_CONTROL_SOCKET_IN_RUNTIME_DIR,
        };
        socket_path(relative, runtime_dir, euid)
    }

    /// Per-user single-instance control socket path for the current process.
    pub fn control_socket_for_current_user(self) -> PathBuf {
        self.control_socket_path(std::env::var_os("XDG_RUNTIME_DIR"), crowbar_ipc::current_euid())
    }
}

/// Typed page identifiers for Studio Settings, matching `apps/studio-settings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StudioSettingsPage {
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

impl StudioSettingsPage {
    /// All Studio Settings pages in sidebar order.
    pub const ALL: [Self; 15] = [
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

    /// Canonical slug used in `--page <slug>` and `crowbar-studio-settings://<slug>`.
    pub const fn slug(self) -> &'static str {
        self.entry().slug
    }

    /// Canonical deep-link URI.
    pub const fn uri(self) -> &'static str {
        self.entry().uri
    }

    /// Registry metadata for this page.
    pub const fn entry(self) -> &'static SettingsPageEntry {
        match self {
            Self::Appearance => &STUDIO_SETTINGS_PAGES[0],
            Self::Wallpapers => &STUDIO_SETTINGS_PAGES[1],
            Self::Displays => &STUDIO_SETTINGS_PAGES[2],
            Self::Windows => &STUDIO_SETTINGS_PAGES[3],
            Self::Network => &STUDIO_SETTINGS_PAGES[4],
            Self::RemoteAccess => &STUDIO_SETTINGS_PAGES[5],
            Self::Sound => &STUDIO_SETTINGS_PAGES[6],
            Self::Bluetooth => &STUDIO_SETTINGS_PAGES[7],
            Self::Input => &STUDIO_SETTINGS_PAGES[8],
            Self::Power => &STUDIO_SETTINGS_PAGES[9],
            Self::DateTime => &STUDIO_SETTINGS_PAGES[10],
            Self::DefaultApps => &STUDIO_SETTINGS_PAGES[11],
            Self::McpServers => &STUDIO_SETTINGS_PAGES[12],
            Self::About => &STUDIO_SETTINGS_PAGES[13],
            Self::Storage => &STUDIO_SETTINGS_PAGES[14],
        }
    }
}

/// Typed page identifiers for Lever Settings, matching `apps/lever-settings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeverSettingsPage {
    Harnesses,
    Threads,
    Projects,
    General,
    Providers,
    Capabilities,
}

impl LeverSettingsPage {
    /// All Lever Settings pages in sidebar order.
    pub const ALL: [Self; 6] = [
        Self::Harnesses,
        Self::Threads,
        Self::Projects,
        Self::General,
        Self::Providers,
        Self::Capabilities,
    ];

    /// Canonical slug used in `--page <slug>` and `crowbar-lever-settings://<slug>`.
    pub const fn slug(self) -> &'static str {
        self.entry().slug
    }

    /// Canonical deep-link URI.
    pub const fn uri(self) -> &'static str {
        self.entry().uri
    }

    /// Registry metadata for this page.
    pub const fn entry(self) -> &'static SettingsPageEntry {
        match self {
            Self::Harnesses => &LEVER_SETTINGS_PAGES[0],
            Self::Threads => &LEVER_SETTINGS_PAGES[1],
            Self::Projects => &LEVER_SETTINGS_PAGES[2],
            Self::General => &LEVER_SETTINGS_PAGES[3],
            Self::Providers => &LEVER_SETTINGS_PAGES[4],
            Self::Capabilities => &LEVER_SETTINGS_PAGES[5],
        }
    }
}

/// Parsed Lever Settings target, including optional project deep-link ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeverSettingsTarget {
    pub page: LeverSettingsPage,
    pub project_id: Option<String>,
}

impl LeverSettingsTarget {
    /// Formats this target as its canonical `crowbar-lever-settings://` URI.
    pub fn uri(&self) -> String {
        match (self.page, self.project_id.as_deref()) {
            (LeverSettingsPage::Projects, Some(project_id)) => {
                format!("crowbar-lever-settings://projects/{project_id}")
            }
            (page, _) => page.uri().to_owned(),
        }
    }
}

/// Parsed deep-link destination for either Settings application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsDestination {
    Studio(StudioSettingsPage),
    Lever(LeverSettingsTarget),
}

/// One searchable Settings page entry in the shared registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsPageEntry {
    pub app: SettingsApp,
    pub slug: &'static str,
    pub title: &'static str,
    pub breadcrumb: &'static str,
    pub uri: &'static str,
    pub icon: &'static str,
    pub summary: &'static str,
    pub keywords: &'static [&'static str],
}

impl SettingsPageEntry {
    /// Breadcrumb and keyword summary shown in launcher rows.
    pub fn subtitle(&self) -> String {
        format!("{} · {}", self.breadcrumb, self.summary)
    }

    /// Space-separated search aliases covering curated keywords and app context.
    pub fn aliases_text(&self) -> String {
        let mut out = String::new();
        for keyword in self.keywords {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(keyword);
        }
        out
    }
}

/// All Studio Settings pages in sidebar order.
pub const STUDIO_SETTINGS_PAGES: [SettingsPageEntry; 15] = [
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "appearance",
        title: "Appearance",
        breadcrumb: "Studio Settings › Appearance",
        uri: "crowbar-studio-settings://appearance",
        icon: "palette",
        summary: "Theme, style, font, icons",
        keywords: &[
            "theme",
            "font",
            "style",
            "dark mode",
            "light mode",
            "icons",
            "cursor",
            "accent",
            "typography",
            "contrast",
            "motion",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "wallpapers",
        title: "Wallpapers",
        breadcrumb: "Studio Settings › Wallpapers",
        uri: "crowbar-studio-settings://wallpapers",
        icon: "image",
        summary: "Browse, generate, fit, dim",
        keywords: &[
            "wallpaper",
            "background",
            "desktop picture",
            "photo",
            "solid color",
            "gradient",
            "generate wallpaper",
            "dim",
            "tint",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "displays",
        title: "Displays",
        breadcrumb: "Studio Settings › Displays",
        uri: "crowbar-studio-settings://displays",
        icon: "display",
        summary: "Resolution, scale, layout",
        keywords: &[
            "monitor",
            "screen",
            "resolution",
            "refresh rate",
            "hz",
            "scale",
            "fractional",
            "layout",
            "orientation",
            "arrangement",
            "display",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "windows",
        title: "Windows",
        breadcrumb: "Studio Settings › Windows",
        uri: "crowbar-studio-settings://windows",
        icon: "columns",
        summary: "Opening place, size, and stacking",
        keywords: &[
            "windows",
            "window",
            "placement",
            "opening",
            "size",
            "position",
            "stacking",
            "stagger",
            "app override",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "network",
        title: "Network",
        breadcrumb: "Studio Settings › Network",
        uri: "crowbar-studio-settings://network",
        icon: "wifi",
        summary: "Wi-Fi, Ethernet, IP, DNS",
        keywords: &[
            "wifi", "wi-fi", "wireless", "ethernet", "ip", "dns", "proxy", "vpn", "internet", "ssid",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "remote-access",
        title: "Remote Access",
        breadcrumb: "Studio Settings › Remote Access",
        uri: "crowbar-studio-settings://remote-access",
        icon: "link",
        summary: "Tailscale, pair a phone, revoke access",
        keywords: &[
            "Tailscale",
            "pair device",
            "phone",
            "qr code",
            "https",
            "revoke",
            "read-only",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "sound",
        title: "Sound",
        breadcrumb: "Studio Settings › Sound",
        uri: "crowbar-studio-settings://sound",
        icon: "volume",
        summary: "Volume, speakers, microphone",
        keywords: &[
            "audio",
            "volume",
            "speaker",
            "speakers",
            "microphone",
            "mic",
            "output",
            "input",
            "mute",
            "pipewire",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "bluetooth",
        title: "Bluetooth",
        breadcrumb: "Studio Settings › Bluetooth",
        uri: "crowbar-studio-settings://bluetooth",
        icon: "bluetooth",
        summary: "Headphones, pairing, wireless",
        keywords: &["headphones", "pairing", "pair", "wireless", "devices", "earbuds", "bt"],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "input",
        title: "Input",
        breadcrumb: "Studio Settings › Input",
        uri: "crowbar-studio-settings://input",
        icon: "keyboard",
        summary: "Keyboard, mouse, touchpad, spelling",
        keywords: &[
            "keyboard",
            "mouse",
            "touchpad",
            "scroll",
            "natural scrolling",
            "layout",
            "spelling",
            "dictionary",
            "pointer",
            "repeat",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "power",
        title: "Power",
        breadcrumb: "Studio Settings › Power",
        uri: "crowbar-studio-settings://power",
        icon: "power",
        summary: "Screen lock, suspend, screensaver",
        keywords: &[
            "battery",
            "sleep",
            "idle",
            "suspend",
            "screen off",
            "screensaver",
            "screen saver",
            "wake on mouse",
            "lock",
            "lid",
            "timeout",
            "energy",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "date-time",
        title: "Date & Time",
        breadcrumb: "Studio Settings › Date & Time",
        uri: "crowbar-studio-settings://date-time",
        icon: "clock",
        summary: "Time zone, clock sync",
        keywords: &["date", "time", "clock", "sync", "ntp", "utc"],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "default-apps",
        title: "Default Apps",
        breadcrumb: "Studio Settings › Default Apps",
        uri: "crowbar-studio-settings://default-apps",
        icon: "apps",
        summary: "Browser, terminal, editor, files",
        keywords: &[
            "browser",
            "terminal",
            "editor",
            "file manager",
            "mime",
            "handlers",
            "associations",
            "default",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "mcp-servers",
        title: "MCP Servers",
        breadcrumb: "Studio Settings › MCP Servers",
        uri: "crowbar-studio-settings://mcp-servers",
        icon: "terminal",
        summary: "Share tools across harnesses",
        keywords: &["agent", "lever", "model context protocol", "tools", "server", "harness"],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "about",
        title: "About",
        breadcrumb: "Studio Settings › About",
        uri: "crowbar-studio-settings://about",
        icon: "info",
        summary: "System, hardware, kernel, version",
        keywords: &[
            "system",
            "version",
            "hardware",
            "cpu",
            "memory",
            "ram",
            "kernel",
            "os",
            "crowbaros",
            "host",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::StudioSettings,
        slug: "storage",
        title: "Storage",
        breadcrumb: "Studio Settings › Storage",
        uri: "crowbar-studio-settings://storage",
        icon: "drive",
        summary: "Disks, snapshots, space, mounts",
        keywords: &[
            "disk",
            "drive",
            "snapshots",
            "snapshot",
            "btrfs",
            "space",
            "mount",
            "volume",
            "restore",
        ],
    },
];

/// All 6 Lever Settings pages in sidebar order.
pub const LEVER_SETTINGS_PAGES: [SettingsPageEntry; 6] = [
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "harnesses",
        title: "Harnesses",
        breadcrumb: "Lever Settings › Harnesses",
        uri: "crowbar-lever-settings://harnesses",
        icon: "terminal",
        summary: "OpenCode, Codex, Claude, Pi",
        keywords: &[
            "agent",
            "lever",
            "harness",
            "opencode",
            "codex",
            "claude",
            "pi",
            "antigravity",
            "cli",
            "sign in",
            "install",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "threads",
        title: "Threads",
        breadcrumb: "Lever Settings › Threads",
        uri: "crowbar-lever-settings://threads",
        icon: "list",
        summary: "Defaults, models, delegation, team",
        keywords: &[
            "agent",
            "lever",
            "thread",
            "model",
            "effort",
            "mode",
            "delegation",
            "team",
            "titles",
            "access",
            "ask first",
            "full access",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "projects",
        title: "Projects",
        breadcrumb: "Lever Settings › Projects",
        uri: "crowbar-lever-settings://projects",
        icon: "folder",
        summary: "Folders, project defaults, actions",
        keywords: &[
            "agent",
            "lever",
            "project",
            "folder",
            "workspace",
            "defaults",
            "setup",
            "copy",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "general",
        title: "General",
        breadcrumb: "Lever Settings › General",
        uri: "crowbar-lever-settings://general",
        icon: "panel-right",
        summary: "Agent drawer, surface, width",
        keywords: &[
            "agent", "lever", "drawer", "surface", "width", "sidebar", "popped", "window",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "providers",
        title: "Providers",
        breadcrumb: "Lever Settings › Providers",
        uri: "crowbar-lever-settings://providers",
        icon: "lock",
        summary: "API keys, endpoints, models",
        keywords: &[
            "agent", "lever", "provider", "api key", "keyring", "openai", "gemini", "google", "model", "endpoint",
            "base url",
        ],
    },
    SettingsPageEntry {
        app: SettingsApp::LeverSettings,
        slug: "capabilities",
        title: "Capabilities",
        breadcrumb: "Lever Settings › Capabilities",
        uri: "crowbar-lever-settings://capabilities",
        icon: "image",
        summary: "Image generation, specialized models",
        keywords: &[
            "agent",
            "lever",
            "capability",
            "image generation",
            "specialized",
            "models",
            "routing",
            "picture",
            "artwork",
        ],
    },
];

/// The launcher's way to the time zone picker on the Date & Time page.
pub const TIME_ZONE_PICKER: SettingsPageEntry = SettingsPageEntry {
    app: SettingsApp::StudioSettings,
    slug: "time-zone",
    title: "Time Zone",
    breadcrumb: "Studio Settings › Date & Time",
    uri: "crowbar-studio-settings://time-zone",
    icon: "clock",
    summary: "Choose by city or country",
    keywords: &["timezone", "time zone", "zone", "travel", "city", "clock"],
};

/// The launcher's way to the Lock Screen tab on the Wallpapers page.
pub const LOCK_SCREEN_TAB: SettingsPageEntry = SettingsPageEntry {
    app: SettingsApp::StudioSettings,
    slug: "lock-screen",
    title: "Lock Screen Layout",
    breadcrumb: "Studio Settings › Wallpapers",
    uri: "crowbar-studio-settings://lock-screen",
    icon: "image",
    summary: "Preview, wallpaper, dim, tint",
    keywords: &["lock", "lock screen", "layout", "sign in", "login"],
};

/// What the launcher leads to besides whole pages.
pub const SETTINGS_PAGE_PARTS: [SettingsPageEntry; 2] = [TIME_ZONE_PICKER, LOCK_SCREEN_TAB];

/// Every Settings page entry across both Studio Settings and Lever Settings.
pub const ALL_SETTINGS_PAGES: [SettingsPageEntry; 21] = [
    STUDIO_SETTINGS_PAGES[0],
    STUDIO_SETTINGS_PAGES[1],
    STUDIO_SETTINGS_PAGES[2],
    STUDIO_SETTINGS_PAGES[3],
    STUDIO_SETTINGS_PAGES[4],
    STUDIO_SETTINGS_PAGES[5],
    STUDIO_SETTINGS_PAGES[6],
    STUDIO_SETTINGS_PAGES[7],
    STUDIO_SETTINGS_PAGES[8],
    STUDIO_SETTINGS_PAGES[9],
    STUDIO_SETTINGS_PAGES[10],
    STUDIO_SETTINGS_PAGES[11],
    STUDIO_SETTINGS_PAGES[12],
    STUDIO_SETTINGS_PAGES[13],
    STUDIO_SETTINGS_PAGES[14],
    LEVER_SETTINGS_PAGES[0],
    LEVER_SETTINGS_PAGES[1],
    LEVER_SETTINGS_PAGES[2],
    LEVER_SETTINGS_PAGES[3],
    LEVER_SETTINGS_PAGES[4],
    LEVER_SETTINGS_PAGES[5],
];

fn has_control_chars(raw: &str) -> bool {
    raw.bytes().any(|b| b.is_ascii_control())
}

fn strip_scheme_prefix<'a>(raw: &'a str, scheme: &str) -> Option<&'a str> {
    if has_control_chars(raw) {
        return None;
    }
    let trimmed = raw.trim();
    let (found, rest) = trimmed.split_once("://")?;
    found.eq_ignore_ascii_case(scheme).then_some(rest)
}

fn parse_studio_slug(raw: &str) -> Option<StudioSettingsPage> {
    if has_control_chars(raw) || raw.contains('/') || raw.contains('\\') {
        return None;
    }
    match raw.to_ascii_lowercase().as_str() {
        "appearance" => Some(StudioSettingsPage::Appearance),
        "wallpapers" | "wallpaper" | "lock-screen" => Some(StudioSettingsPage::Wallpapers),
        "displays" | "display" => Some(StudioSettingsPage::Displays),
        "windows" | "window" => Some(StudioSettingsPage::Windows),
        "network" => Some(StudioSettingsPage::Network),
        "remote-access" => Some(StudioSettingsPage::RemoteAccess),
        "sound" | "audio" => Some(StudioSettingsPage::Sound),
        "bluetooth" => Some(StudioSettingsPage::Bluetooth),
        "input" => Some(StudioSettingsPage::Input),
        "power" => Some(StudioSettingsPage::Power),
        "date-time" | "date_time" | "datetime" | "time-zone" => Some(StudioSettingsPage::DateTime),
        "default-apps" | "default_apps" | "defaultapps" => Some(StudioSettingsPage::DefaultApps),
        "mcp-servers" | "mcp" => Some(StudioSettingsPage::McpServers),
        "about" => Some(StudioSettingsPage::About),
        "storage" => Some(StudioSettingsPage::Storage),
        _ => None,
    }
}

/// Parses a `crowbar-studio-settings://<slug>` deep-link URI.
pub fn parse_studio_settings_uri(raw: &str) -> Option<StudioSettingsPage> {
    let rest = strip_scheme_prefix(raw, SettingsApp::StudioSettings.scheme())?;
    let slug = rest.trim_end_matches('/');
    parse_studio_slug(slug)
}

/// Parses either a `crowbar-studio-settings://<slug>` URI or a bare page slug.
pub fn parse_studio_settings_arg(raw: &str) -> Option<StudioSettingsPage> {
    if has_control_chars(raw) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        parse_studio_settings_uri(trimmed)
    } else {
        parse_studio_slug(trimmed.trim_matches('/'))
    }
}

/// Whether `raw`, a deep link or a bare slug, asks for the time zone picker
/// and not only the Date & Time page it is on.
pub fn asks_for_time_zone_picker(raw: &str) -> bool {
    asks_for(raw, &TIME_ZONE_PICKER)
}

/// Whether `raw`, a deep link or a bare slug, asks for the Lock Screen tab and
/// not only the Wallpapers page it is on.
pub fn asks_for_lock_screen_tab(raw: &str) -> bool {
    asks_for(raw, &LOCK_SCREEN_TAB)
}

fn asks_for(raw: &str, part: &SettingsPageEntry) -> bool {
    let slug = strip_scheme_prefix(raw, SettingsApp::StudioSettings.scheme()).unwrap_or(raw);
    parse_studio_settings_arg(raw).is_some() && slug.trim().trim_matches('/').eq_ignore_ascii_case(part.slug)
}

fn parse_lever_path(raw: &str) -> Option<LeverSettingsTarget> {
    if has_control_chars(raw) || raw.contains('\\') {
        return None;
    }
    let cleaned = raw.trim_matches('/');
    if let Some(project_id) = project_settings_id(cleaned) {
        return Some(LeverSettingsTarget {
            page: LeverSettingsPage::Projects,
            project_id: Some(project_id.to_owned()),
        });
    }
    if cleaned.contains('/') {
        return None;
    }
    let page = match cleaned.to_ascii_lowercase().as_str() {
        "harnesses" | "harness" => LeverSettingsPage::Harnesses,
        "threads" | "thread" => LeverSettingsPage::Threads,
        "projects" => LeverSettingsPage::Projects,
        "general" => LeverSettingsPage::General,
        "providers" | "provider" => LeverSettingsPage::Providers,
        "capabilities" | "capability" => LeverSettingsPage::Capabilities,
        _ => return None,
    };
    Some(LeverSettingsTarget { page, project_id: None })
}

/// Parses a `crowbar-lever-settings://<slug>` or `crowbar-lever-settings://projects/<id>` URI.
pub fn parse_lever_settings_uri(raw: &str) -> Option<LeverSettingsTarget> {
    let rest = strip_scheme_prefix(raw, SettingsApp::LeverSettings.scheme())?;
    if rest.starts_with('/') {
        return None;
    }
    parse_lever_path(rest)
}

/// Builds a validated `crowbar-lever-settings://projects/<id>` deep-link URI.
pub fn lever_project_uri(project_id: &str) -> Option<String> {
    let path = format!("projects/{project_id}");
    let id = project_settings_id(&path)?;
    Some(format!("{}projects/{id}", SettingsApp::LeverSettings.uri_prefix()))
}

/// Parses either a `crowbar-lever-settings://...` URI or a bare page slug / `projects/<id>`.
pub fn parse_lever_settings_arg(raw: &str) -> Option<LeverSettingsTarget> {
    if has_control_chars(raw) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        parse_lever_settings_uri(trimmed)
    } else {
        parse_lever_path(trimmed)
    }
}

/// Parses a deep-link URI for either Studio Settings or Lever Settings.
pub fn parse_settings_uri(raw: &str) -> Option<SettingsDestination> {
    if let Some(page) = parse_studio_settings_uri(raw) {
        return Some(SettingsDestination::Studio(page));
    }
    parse_lever_settings_uri(raw).map(SettingsDestination::Lever)
}

/// Returns whether `raw` uses either CrowbarOS Settings URI scheme (regardless
/// of whether its page slug is valid).
pub fn is_settings_uri_scheme(raw: &str) -> bool {
    let Some((scheme, _)) = raw.trim().split_once(':') else {
        return false;
    };
    scheme.eq_ignore_ascii_case(SettingsApp::StudioSettings.scheme())
        || scheme.eq_ignore_ascii_case(SettingsApp::LeverSettings.scheme())
}

/// One request sent over a Settings app's single-instance control socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlRequest {
    Navigate {
        /// Optional canonical URI or slug to navigate to; `None` focuses the
        /// existing window without changing pages.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
}

/// Outcome of handling a [`ControlRequest::Navigate`] in a running Settings instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavigateOutcome {
    /// Focused the window and switched to the requested page (or kept the
    /// current page when no target was given).
    Navigated,
    /// Focused the window, but kept the current page or raised the unsaved-draft
    /// guard rather than discarding edits or interrupting an active save.
    BlockedByDraft,
}

/// One reply returned over a Settings app's single-instance control socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ControlReply {
    Ok { outcome: NavigateOutcome },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn only_its_own_link_asks_for_a_part_of_a_page_and_it_leads_to_the_page_it_is_on() {
        type Asks = fn(&str) -> bool;
        let parts: [(SettingsPageEntry, StudioSettingsPage, Asks); 2] = [
            (
                TIME_ZONE_PICKER,
                StudioSettingsPage::DateTime,
                asks_for_time_zone_picker,
            ),
            (
                LOCK_SCREEN_TAB,
                StudioSettingsPage::Wallpapers,
                asks_for_lock_screen_tab,
            ),
        ];
        assert_eq!(parts.map(|(part, ..)| part), SETTINGS_PAGE_PARTS);
        for (part, page, asks) in parts {
            let slug = part.slug;
            let shouted = format!("{}/", part.uri.to_ascii_uppercase());
            for raw in [part.uri, slug, &shouted] {
                assert_eq!(parse_studio_settings_arg(raw), Some(page), "{raw}");
                assert!(asks(raw), "{raw}");
            }
            for entry in ALL_SETTINGS_PAGES.iter().chain(&SETTINGS_PAGE_PARTS) {
                assert_eq!(asks(entry.uri), *entry == part, "{}", entry.uri);
            }
            for raw in [
                String::new(),
                format!("crowbar-lever-settings://{slug}"),
                format!("crowbar-studio-settings://{slug}/x"),
                format!("{slug}\n"),
            ] {
                assert!(!asks(&raw), "{raw:?}");
            }
        }
    }

    #[test]
    fn registry_entries_are_unique_complete_and_roundtrip() {
        assert_eq!(STUDIO_SETTINGS_PAGES.len(), StudioSettingsPage::ALL.len());
        assert_eq!(LEVER_SETTINGS_PAGES.len(), LeverSettingsPage::ALL.len());
        assert_eq!(
            ALL_SETTINGS_PAGES.len(),
            STUDIO_SETTINGS_PAGES.len() + LEVER_SETTINGS_PAGES.len()
        );

        let mut uris = BTreeSet::new();
        let mut studio_slugs = BTreeSet::new();
        for (page, entry) in StudioSettingsPage::ALL.iter().zip(&STUDIO_SETTINGS_PAGES) {
            assert_eq!(page.entry(), entry);
            assert_eq!(entry.app, SettingsApp::StudioSettings);
            assert!(uris.insert(entry.uri), "duplicate URI {}", entry.uri);
            assert!(studio_slugs.insert(entry.slug), "duplicate slug {}", entry.slug);
            assert!(!entry.title.is_empty());
            assert!(entry.breadcrumb.starts_with("Studio Settings › "));
            assert!(!entry.icon.is_empty());
            assert!(!entry.summary.is_empty());
            assert!(!entry.keywords.is_empty());
            assert_eq!(parse_studio_settings_uri(entry.uri), Some(*page));
            assert_eq!(parse_studio_settings_arg(entry.uri), Some(*page));
            assert_eq!(parse_studio_settings_arg(entry.slug), Some(*page));
            assert_eq!(parse_settings_uri(entry.uri), Some(SettingsDestination::Studio(*page)));
        }

        let mut lever_slugs = BTreeSet::new();
        for (page, entry) in LeverSettingsPage::ALL.iter().zip(&LEVER_SETTINGS_PAGES) {
            assert_eq!(page.entry(), entry);
            assert_eq!(entry.app, SettingsApp::LeverSettings);
            assert!(uris.insert(entry.uri), "duplicate URI {}", entry.uri);
            assert!(lever_slugs.insert(entry.slug), "duplicate slug {}", entry.slug);
            assert!(!entry.title.is_empty());
            assert!(entry.breadcrumb.starts_with("Lever Settings › "));
            assert!(!entry.icon.is_empty());
            assert!(!entry.summary.is_empty());
            assert!(!entry.keywords.is_empty());
            let expected = LeverSettingsTarget {
                page: *page,
                project_id: None,
            };
            assert_eq!(parse_lever_settings_uri(entry.uri), Some(expected.clone()));
            assert_eq!(parse_lever_settings_arg(entry.uri), Some(expected.clone()));
            assert_eq!(parse_lever_settings_arg(entry.slug), Some(expected.clone()));
            assert_eq!(
                parse_settings_uri(entry.uri),
                Some(SettingsDestination::Lever(expected))
            );
        }
    }

    #[test]
    fn studio_settings_parser_accepts_aliases_and_rejects_bad_inputs() {
        assert_eq!(
            parse_studio_settings_uri("CROWBAR-STUDIO-SETTINGS://DISPLAYS/"),
            Some(StudioSettingsPage::Displays)
        );
        assert_eq!(
            parse_studio_settings_arg("default_apps"),
            Some(StudioSettingsPage::DefaultApps)
        );
        assert_eq!(
            parse_studio_settings_arg("defaultapps"),
            Some(StudioSettingsPage::DefaultApps)
        );
        assert_eq!(parse_studio_settings_arg("display"), Some(StudioSettingsPage::Displays));
        assert_eq!(parse_studio_settings_arg("audio"), Some(StudioSettingsPage::Sound));

        for invalid in [
            "",
            "   ",
            "bogus",
            "crowbar-studio-settings://",
            "crowbar-studio-settings://bogus",
            "crowbar-studio-settings://displays/extra",
            "crowbar-studio-settings://displays/../about",
            "crowbar-studio-settings:///displays",
            "crowbar-lever-settings://harnesses",
            "https://example.org",
            "displays\n",
        ] {
            assert_eq!(parse_studio_settings_uri(invalid), None, "uri: {invalid:?}");
            assert_eq!(parse_studio_settings_arg(invalid), None, "arg: {invalid:?}");
        }
    }

    #[test]
    fn lever_settings_parser_handles_project_deep_links_and_rejects_traversal() {
        let project = parse_lever_settings_uri("crowbar-lever-settings://projects/p-123").unwrap();
        assert_eq!(
            project,
            LeverSettingsTarget {
                page: LeverSettingsPage::Projects,
                project_id: Some("p-123".into()),
            }
        );
        assert_eq!(project.uri(), "crowbar-lever-settings://projects/p-123");

        assert_eq!(
            parse_lever_settings_arg("projects/p-456"),
            Some(LeverSettingsTarget {
                page: LeverSettingsPage::Projects,
                project_id: Some("p-456".into()),
            })
        );

        for invalid in [
            "",
            "bogus",
            "crowbar-lever-settings://",
            "crowbar-lever-settings:///harnesses",
            "crowbar-lever-settings://projects/../General",
            "crowbar-lever-settings://projects/a/b",
            "crowbar-studio-settings://displays",
            "harnesses\0",
        ] {
            assert_eq!(parse_lever_settings_uri(invalid), None, "uri: {invalid:?}");
            assert_eq!(parse_lever_settings_arg(invalid), None, "arg: {invalid:?}");
        }
    }

    #[test]
    fn control_socket_path_uses_runtime_dir_or_uid_fallback() {
        assert_eq!(
            SettingsApp::StudioSettings.control_socket_path(Some(OsString::from("/run/user/1003")), 1003),
            PathBuf::from("/run/user/1003/crowbar-studio-settings/socket")
        );
        assert_eq!(
            socket_path(SOFTWARE_CONTROL_SOCKET_IN_RUNTIME_DIR, None, 1003),
            PathBuf::from("/run/user/1003/crowbar-software/socket")
        );
        assert_eq!(
            SettingsApp::LeverSettings.control_socket_path(None, 1003),
            PathBuf::from("/run/user/1003/crowbar-lever-settings/socket")
        );
        assert_eq!(
            SettingsApp::LeverSettings.control_socket_path(Some(OsString::new()), 1003),
            PathBuf::from("/run/user/1003/crowbar-lever-settings/socket")
        );
    }
}
