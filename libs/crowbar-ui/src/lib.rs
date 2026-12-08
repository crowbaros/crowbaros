// SPDX-License-Identifier: MIT
//! Shared CrowbarOS GPUI UI library: typography, live theme following,
//! text editing (`TextBuffer` / `TextInput`), `DraftGuard`, `FocusPool`,
//! optional `gpui-component` theme synchronization, standard primitives matching `DESIGN.md`,
//! and the harnesses' marks.

pub use crowbar_theme;

#[cfg(feature = "gpui-component")]
pub mod component_input;
pub mod components;
pub mod draft;
pub mod focus;
pub mod harness_marks;
pub mod text_buffer;
pub mod text_input;
pub mod theme;
pub mod tree_check;

#[cfg(feature = "gpui-component")]
pub use component_input::component_input;
pub use components::{
    ButtonVariant, action_button, action_chip, badge, bind_activate, button, card, confirm_bar, divider,
    is_activate_key, prompt_bar, section_header, sidebar, status_footer, swatch_strip, titlebar,
};
pub use draft::DraftGuard;
pub use focus::FocusPool;
pub use text_buffer::{OverflowPolicy, TextBuffer, TextBufferMode};
pub use text_input::{TextInput, TextInputEvent, TextInputState, TextInputStyle, bind_text_input_keys};
pub use theme::{
    DEFAULT_WATCH_INTERVAL, ThemeWatcher, UiPalette, load_user_active_theme, load_user_palette, spawn_theme_watcher,
    spawn_theme_watcher_with, watch_user_palette, watch_user_theme,
};
#[cfg(feature = "gpui-component")]
pub use theme::{sync_component_theme, watch_component_theme};
pub use tree_check::{TreeControl, TreeIssue, TreeReport, audit_tree};
#[cfg(any(test, feature = "test-support"))]
pub use tree_check::{assert_window_tree, capture_window_tree, check_window_tree};

use std::borrow::Cow;

/// Primary UI font family (bundled static Manrope weights 400, 600, 700).
pub const FONT_UI: &str = "Manrope";

/// Technical monospace font family (bundled IBM Plex Mono Regular).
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

/// Load the bundled CrowbarOS static fonts (Manrope Regular/SemiBold/Bold and
/// IBM Plex Mono Regular) into the GPUI text system.
pub fn load_fonts(cx: &mut gpui::App) {
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(include_bytes!("../fonts/Manrope-Regular.ttf")),
            Cow::Borrowed(include_bytes!("../fonts/Manrope-SemiBold.ttf")),
            Cow::Borrowed(include_bytes!("../fonts/Manrope-Bold.ttf")),
            Cow::Borrowed(include_bytes!("../fonts/IBMPlexMono-Regular.ttf")),
        ])
        .expect("bundled CrowbarOS fonts must load");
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
