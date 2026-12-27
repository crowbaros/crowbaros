// SPDX-License-Identifier: MIT

use crowbar_theme::icons::Treatment;

macro_rules! catalog {
    ($($symbol:ident => $name:literal,)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($symbol,)+
        }

        impl Icon {
            pub const ALL: &'static [Self] = &[$(Self::$symbol,)+];

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$symbol => $name,)+
                }
            }

            pub fn svg(self, treatment: Treatment) -> &'static [u8] {
                match self {
                    $(Self::$symbol => match treatment {
                        Treatment::Outline => include_bytes!(concat!("../assets/icons/outline/",$name,".svg")),
                        Treatment::Solid => include_bytes!(concat!("../assets/icons/solid/",$name,".svg")),
                        Treatment::Duotone => include_bytes!(concat!("../assets/icons/duotone/",$name,".svg")),
                    },)+
                }
            }
        }
    };
}

catalog! {
    Application => "application",
    Apps => "apps",
    Archive => "archive",
    ArrowDown => "arrow-down",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    ArrowUp => "arrow-up",
    Audio => "audio",
    Bluetooth => "bluetooth",
    BluetoothOff => "bluetooth-off",
    Brightness => "brightness",
    Browser => "browser",
    Calculator => "calculator",
    Camera => "camera",
    CameraOff => "camera-off",
    CapsLock => "caps-lock",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    Clock => "clock",
    Close => "close",
    Columns => "columns",
    Copy => "copy",
    Crop => "crop",
    Cut => "cut",
    Display => "display",
    Documents => "documents",
    Downloads => "downloads",
    Drive => "drive",
    Ellipse => "ellipse",
    Favorite => "favorite",
    File => "file",
    FileCode => "file-code",
    FileText => "file-text",
    Folder => "folder",
    FolderPlus => "folder-plus",
    Help => "help",
    Highlight => "highlight",
    Image => "image",
    Info => "info",
    Keyboard => "keyboard",
    Line => "line",
    Link => "link",
    List => "list",
    Lock => "lock",
    Microphone => "microphone",
    MicrophoneOff => "microphone-off",
    Minus => "minus",
    Monitor => "monitor",
    More => "more",
    Music => "music",
    Muted => "muted",
    Number => "number",
    OpenExternal => "open-external",
    Package => "package",
    Palette => "palette",
    PanelRight => "panel-right",
    Pause => "pause",
    Pencil => "pencil",
    Person => "person",
    Pictures => "pictures",
    Pin => "pin",
    Plus => "plus",
    Pointer => "pointer",
    Power => "power",
    Reboot => "reboot",
    Rectangle => "rectangle",
    Redact => "redact",
    Redo => "redo",
    Refresh => "refresh",
    Robot => "robot",
    Sample => "sample",
    Search => "search",
    Settings => "settings",
    Sort => "sort",
    Split => "split",
    Spotlight => "spotlight",
    Suspend => "suspend",
    Terminal => "terminal",
    Text => "text",
    Transfer => "transfer",
    Trash => "trash",
    Undo => "undo",
    Video => "video",
    Videos => "videos",
    Volume => "volume",
    Wifi => "wifi",
    WifiOff => "wifi-off",
}

impl Icon {
    /// The symbol of an app Base has, which it keeps whatever icon its launcher
    /// entry names: one of CrowbarOS's own ([`Self::native`]), Chromium or foot.
    pub fn base_app(desktop_id: &str) -> Option<Self> {
        match desktop_id {
            "chromium.desktop" => Some(Self::Browser),
            "foot.desktop" | "footclient.desktop" | "foot-server.desktop" => Some(Self::Terminal),
            id => Self::native(id),
        }
    }

    pub fn native(desktop_id: &str) -> Option<Self> {
        Some(match desktop_id {
            "com.crowbaros.StudioSettings.desktop" | "com.crowbaros.LeverSettings.desktop" => Self::Settings,
            "com.crowbaros.Files.desktop" => Self::Folder,
            "com.crowbaros.Calc.desktop" => Self::Calculator,
            "com.crowbaros.Editor.desktop" => Self::Pencil,
            "com.crowbaros.Monitor.desktop" => Self::Monitor,
            "com.crowbaros.Software.desktop" => Self::Package,
            "com.crowbaros.ThemeStudio.desktop" => Self::Palette,
            "com.crowbaros.Transfer.desktop" => Self::Transfer,
            "com.crowbaros.Viewer.desktop" => Self::Image,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconPalette {
    pub treatment: Treatment,
    pub folder: u32,
    /// Whether an icon pack draws the apps that are not CrowbarOS's own.
    pub packed: bool,
}
