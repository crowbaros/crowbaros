// SPDX-License-Identifier: MIT
//! Unified appearance module: theme preferences & palettes, installed theme
//! catalog watcher, bounded custom wallpaper watcher, and Quick Theme Switcher.

pub(crate) mod catalog;
pub(crate) mod switcher;
pub(crate) mod theme;
pub(crate) mod wallpaper;

pub(crate) use catalog::{ThemeCatalog, watch as watch_themes};
pub(crate) use switcher::{ThemeSwitcher, toggle as toggle_theme_switcher};
pub(crate) use theme::{Palette, Preferences, Theme, Wallpaper};
pub(crate) use wallpaper::{CustomWallpaper, watch as watch_wallpaper};
