// SPDX-License-Identifier: MIT

use crate::UiPalette;
use crowbar_theme::{
    contrast_ratio, ensure_contrast,
    icons::{FolderColor, ResolvedIcons, Treatment},
    mix,
};
use gpui::{Svg, prelude::*, px, rgb, svg};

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
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    Audio => "audio",
    Bluetooth => "bluetooth",
    BluetoothOff => "bluetooth-off",
    Brightness => "brightness",
    Browser => "browser",
    Calculator => "calculator",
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
    List => "list",
    Lock => "lock",
    Microphone => "microphone",
    MicrophoneOff => "microphone-off",
    Monitor => "monitor",
    More => "more",
    Music => "music",
    Muted => "muted",
    Number => "number",
    OpenExternal => "open-external",
    Package => "package",
    Palette => "palette",
    PanelRight => "panel-right",
    Pencil => "pencil",
    Pictures => "pictures",
    Pin => "pin",
    Plus => "plus",
    Pointer => "pointer",
    Power => "power",
    Reboot => "reboot",
    Rectangle => "rectangle",
    Redact => "redact",
    Redo => "redo",
    Sample => "sample",
    Search => "search",
    Settings => "settings",
    Sort => "sort",
    Split => "split",
    Spotlight => "spotlight",
    Suspend => "suspend",
    Terminal => "terminal",
    Text => "text",
    Trash => "trash",
    Undo => "undo",
    Video => "video",
    Videos => "videos",
    Volume => "volume",
    Wifi => "wifi",
    WifiOff => "wifi-off",
}

impl Icon {
    pub fn native(desktop_id: &str) -> Option<Self> {
        Some(match desktop_id {
            "com.crowbaros.StudioSettings.desktop" | "com.crowbaros.LeverSettings.desktop" => Self::Settings,
            "com.crowbaros.Files.desktop" => Self::Folder,
            "com.crowbaros.Calc.desktop" => Self::Calculator,
            "com.crowbaros.Editor.desktop" => Self::Pencil,
            "com.crowbaros.Monitor.desktop" => Self::Monitor,
            "com.crowbaros.Software.desktop" => Self::Package,
            "com.crowbaros.ThemeStudio.desktop" => Self::Palette,
            "com.crowbaros.Viewer.desktop" => Self::Image,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconPalette {
    pub treatment: Treatment,
    pub folder: u32,
}

impl UiPalette {
    pub fn with_icons(mut self, icons: ResolvedIcons) -> Self {
        self.icons = IconPalette {
            treatment: icons.treatment.value,
            folder: self.folder_ink(icons.folder.value),
        };
        self
    }

    pub fn icon(self, glyph: Icon, ink: u32, size: f32) -> Svg {
        svg()
            .data(glyph.svg(self.icons.treatment))
            .size(px(size))
            .text_color(rgb(ink))
    }

    pub fn folder_ink(self, choice: FolderColor) -> u32 {
        let pair = |light, dark| if self.is_dark { dark } else { light };
        let ink = match choice {
            FolderColor::Accent => self.accent,
            FolderColor::Blue => pair(0x215ebc, 0x75b5ff),
            FolderColor::Teal => pair(0x00705e, 0x53d4bc),
            FolderColor::Gold => pair(0x925900, 0xf5be60),
            FolderColor::Rose => pair(0xb83260, 0xff8baa),
            FolderColor::Violet => pair(0x7142bf, 0xc4a0ff),
            FolderColor::Neutral => self.text,
        };
        let surfaces = [self.canvas, self.surface, self.surface_elevated]
            .map(|bg| [bg, mix(bg, self.focus, f64::from(self.selection_bg() & 255) / 255.)]);
        let surfaces = surfaces.as_flattened();
        let corrected = surfaces.iter().fold(ink, |fg, &bg| ensure_contrast(fg, bg, 3.25));
        if surfaces.iter().all(|&bg| contrast_ratio(corrected, bg) >= 3.) {
            corrected
        } else {
            self.text
        }
    }
}
