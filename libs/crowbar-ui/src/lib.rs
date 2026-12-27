// SPDX-License-Identifier: MIT
//! Shared CrowbarOS GPUI UI library: typography, live theme following,
//! text editing (`TextBuffer` / `TextInput`), `DraftGuard`, `FocusPool`,
//! optional `gpui-component` theme synchronization, standard primitives matching `DESIGN.md`,
//! and the harnesses' marks.

pub use crowbar_theme;

mod backdrop;
pub mod color_picker;
pub mod compact;
#[cfg(feature = "gpui-component")]
pub mod component_input;
pub mod components;
mod cursors;
mod desktop;
pub mod draft;
pub mod focus;
pub mod harness_marks;
mod icons;
pub mod lock_screen;
pub mod quote;
pub mod scroll;
pub mod settings_navigation;
mod size;
pub mod spelling;
pub mod text_buffer;
pub mod text_input;
pub mod theme;
pub mod time_format;
#[cfg(any(test, feature = "test-support"))]
pub mod tree_check;
mod typography;

pub use backdrop::{SampleWallpaper, ground_fill, placed_picture, render_wallpaper, veil_layer};
pub use color_picker::{ColorPick, ColorPicker};
#[cfg(feature = "gpui-component")]
pub use component_input::component_input;
pub use components::{
    ButtonLabel, ButtonVariant, Titlebar, WindowControlFocus, WindowControls, action_button, action_chip, badge,
    bind_activate, button, card, confirm_bar, divider, is_activate_key, prompt_bar, section_header, sidebar,
    status_footer, titlebar, titlebar_height, toggle_pill, window_controls,
};
pub use cursors::CursorShape;
pub use desktop::{artwork_title, desktop_scene, styled_desktop_scene, wallpaper_desktop_scene, wallpaper_title};
pub use draft::DraftGuard;
pub use focus::FocusPool;
pub use icons::{Icon, IconPalette};
pub use settings_navigation::SettingsNavigation;
pub use size::file_size;
pub use text_buffer::{OverflowPolicy, TextBuffer, TextBufferMode};
pub use text_input::{TextInput, TextInputEvent, TextInputStyle, bind_text_input_keys};
pub use theme::{
    ThemeWatcher, UiPalette, load_user_active_theme, spawn_theme_watcher, spawn_theme_watcher_with, wallpaper_label,
    watch_user_palette, watch_user_theme, watch_user_wallpaper, with_user_theme,
};
#[cfg(feature = "gpui-component")]
pub use theme::{sync_component_theme, watch_component_theme};
#[cfg(any(test, feature = "test-support"))]
pub use tree_check::{
    TreeControl, TreeIssue, TreeReport, assert_window_omits, assert_window_tree, audit_tree, capture_window_tree,
    check_window_tree,
};

use std::{borrow::Cow, path::PathBuf};
pub use typography::{Families, FontBook, FontFiles, FontRole, FontState, NoFont, Typeface};

/// What [`choose_path`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathChoice {
    File,
    Folder,
}

/// Ask the desktop for one local file. Cancellation yields no selection.
pub fn choose_file(
    label: &'static str,
    cx: &gpui::App,
) -> impl Future<Output = Result<Option<PathBuf>, &'static str>> + use<> {
    choose_path(PathChoice::File, label, cx)
}

/// Ask the desktop for any number of local files. Cancellation yields none.
pub fn choose_files(
    label: &'static str,
    cx: &gpui::App,
) -> impl Future<Output = Result<Vec<PathBuf>, &'static str>> + use<> {
    let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(label.into()),
    });
    async move {
        match picker.await {
            Ok(Ok(Some(paths))) if paths.iter().all(|path| path.is_absolute()) => Ok(paths),
            Ok(Ok(None)) => Ok(Vec::new()),
            _ => Err("Could not choose files. Try again or drop them here."),
        }
    }
}

/// Ask the desktop for one local file or folder. Cancellation yields no selection.
pub fn choose_path(
    choice: PathChoice,
    label: &'static str,
    cx: &gpui::App,
) -> impl Future<Output = Result<Option<PathBuf>, &'static str>> + use<> {
    let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: choice == PathChoice::File,
        directories: choice == PathChoice::Folder,
        multiple: false,
        prompt: Some(label.into()),
    });
    async move {
        match picker.await {
            Ok(Ok(Some(mut paths))) if paths.len() == 1 && paths[0].is_absolute() => Ok(paths.pop()),
            Ok(Ok(None)) => Ok(None),
            _ => Err(match choice {
                PathChoice::File => "Could not choose a file. Try again or open it from Files.",
                PathChoice::Folder => "Could not choose a folder. Try again or enter its path.",
            }),
        }
    }
}

/// Primary UI font family (bundled static Manrope weights 400, 600, 700).
pub const FONT_UI: &str = "Manrope";

/// Technical monospace font family (bundled IBM Plex Mono weights 400, 600, 700).
pub const FONT_MONO: &str = "IBM Plex Mono";

/// Typography scale from `DESIGN.md` (in logical pixels).
pub const TEXT_TITLE: f32 = 28.0;
pub const TEXT_SECTION: f32 = 14.0;
pub const TEXT_BODY: f32 = 13.0;
pub const TEXT_LABEL: f32 = 13.0;
pub const TEXT_SUPPORTING: f32 = 12.0;
pub const TEXT_TECHNICAL: f32 = 11.0;
pub const TEXT_SELECTION_LABEL: f32 = 10.0;

/// Standard control border radius (`DESIGN.md`: `rounded.control`).
pub const RADIUS_CONTROL: f32 = 10.0;

/// Standard card border radius (`DESIGN.md`: `rounded.theme-card`).
pub const RADIUS_CARD: f32 = 12.0;

/// Standard inset preview / badge border radius (`DESIGN.md`: `rounded.theme-preview`).
pub const RADIUS_PREVIEW: f32 = 6.0;

/// Standard native window titlebar height in logical pixels (`DESIGN.md`).
pub const TITLEBAR_HEIGHT: f32 = 48.0;

/// Standard native sidebar width in logical pixels (`DESIGN.md`).
pub const SIDEBAR_WIDTH: f32 = 176.0;

/// The bundled Manrope Regular font as TrueType bytes, for a renderer that
/// does not draw through the GPUI text system [`load_fonts`] fills.
pub const MANROPE_REGULAR_TTF: &[u8] = include_bytes!("../fonts/Manrope-Regular.ttf");

/// Register each bundled face independently. GPUI resolves missing families
/// from the local font stack, including Base's DejaVu Sans.
pub fn load_fonts(cx: &mut gpui::App) {
    for face in [
        MANROPE_REGULAR_TTF,
        include_bytes!("../fonts/Manrope-SemiBold.ttf"),
        include_bytes!("../fonts/Manrope-Bold.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Regular.ttf"),
        include_bytes!("../fonts/IBMPlexMono-SemiBold.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Bold.ttf"),
    ] {
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(face)]);
    }
}

/// Wrap BGRA8 pixel bytes directly into a GPUI [`gpui::RenderImage`].
pub fn render_image_from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<std::sync::Arc<gpui::RenderImage>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))?;
    if bgra.len() != expected_len {
        return None;
    }
    let image = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
        image,
    )])))
}

/// Convert RGBA8 pixel bytes into a GPUI [`gpui::RenderImage`] (BGRA pixel order).
pub fn render_image_from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<std::sync::Arc<gpui::RenderImage>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))?;
    if rgba.len() != expected_len {
        return None;
    }
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    render_image_from_bgra(width, height, rgba)
}

/// Quit the GPUI application automatically once its last window closes.
pub fn quit_on_last_window(cx: &mut gpui::App) {
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// Standard native CrowbarOS app bootstrap: loads bundled fonts and installs quit-on-last-window.
pub fn bootstrap_app(cx: &mut gpui::App) {
    load_fonts(cx);
    quit_on_last_window(cx);
}

/// Standard `gpui-component` app bootstrap: initializes `gpui_component`, loads bundled fonts,
/// and installs quit-on-last-window.
#[cfg(feature = "gpui-component")]
pub fn bootstrap_component_app(cx: &mut gpui::App) {
    gpui_component::init(cx);
    bootstrap_app(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_image_from_rgba_and_bgra_reject_invalid_buffers_and_preserve_order() {
        assert!(render_image_from_rgba(0, 1, vec![]).is_none());
        assert!(render_image_from_rgba(2, 2, vec![0; 12]).is_none());
        assert!(render_image_from_bgra(0, 1, vec![]).is_none());
        assert!(render_image_from_bgra(2, 2, vec![0; 12]).is_none());
        let from_rgba = render_image_from_rgba(2, 1, vec![10, 20, 30, 255, 40, 50, 60, 200]).unwrap();
        let from_bgra = render_image_from_bgra(2, 1, vec![30, 20, 10, 255, 60, 50, 40, 200]).unwrap();
        assert_eq!(
            from_rgba.size(0),
            gpui::size(gpui::DevicePixels(2), gpui::DevicePixels(1))
        );
        assert_eq!(from_bgra.size(0), from_rgba.size(0));
        assert_eq!(from_bgra.as_bytes(0), from_rgba.as_bytes(0));
    }
}
