// SPDX-License-Identifier: MIT
//! Shared GPUI shell primitives: the shell's actions and keys, its assets
//! and icons, and how each of its layers opens.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::borrow::Cow;

use crate::theme;

actions!(
    shell,
    [Next, Previous, Close, Unlock, SendMessage, PrevMonth, NextMonth]
);

pub(crate) const BAR_HEIGHT: f32 = 24.;
pub(crate) const DOCK_WIDTH: f32 = 260.;
pub(crate) const DOCK_HEIGHT: f32 = 48.;
pub(crate) const DOCK_LAYER_HEIGHT: f32 = 76.;

/// The layers Fulcrum treats apart from every other layer, by the name each
/// is opened with.
pub(crate) const AGENT_LAYER: &str = "agent";
pub(crate) const MARK_LAYER: &str = "mark";
pub(crate) const LOCK_LAYER: &str = "lock";
pub(crate) const CAPTURE_LAYER: &str = "capture";
pub(crate) const CAPTURE_NOTICE_LAYER: &str = "capture-notice";
pub(crate) const QUOTE_LAYER: &str = "global-quote";
pub(crate) const QUOTE_LANDING_LAYER: &str = "quote-landing";

pub(crate) fn layer_display_size(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    let display = window.display(cx)?;
    let scale = window.scale_factor();
    if scale.fract() != 0.
        && let Some(physical) = display.physical_size()
    {
        return Some(physical.to_pixels(scale).map(|side| side.floor()));
    }
    Some(display.bounds().size)
}

#[derive(Clone, Copy)]
pub(crate) struct LayerArea {
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl LayerArea {
    pub(crate) fn new(size: Size<Pixels>) -> Self {
        Self {
            width: size.width.into(),
            height: size.height.into(),
        }
    }

    pub(crate) fn width_inside(self, edge: f32, maximum: f32) -> f32 {
        (self.width - 2. * edge).clamp(1., maximum)
    }

    pub(crate) fn usable_height(self) -> f32 {
        (self.height - BAR_HEIGHT - DOCK_HEIGHT).max(0.)
    }

    pub(crate) fn rows(self, fixed: f32, stride: f32, limit: usize) -> usize {
        (((self.usable_height() - fixed) / stride) as usize).clamp(1, limit)
    }

    pub(crate) fn centered_top(self, panel_height: f32) -> f32 {
        let space = self.height - panel_height;
        ((space + BAR_HEIGHT - DOCK_HEIGHT) / 2.)
            .clamp(BAR_HEIGHT + 2., 56.)
            .min((space - 4.).max(0.))
    }
}

struct Tip(String, theme::Palette);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div()
            .px(px(9.))
            .py(px(5.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(px(6.))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(12.))
            .child(self.0.clone())
    }
}

pub(crate) fn hint(d: Stateful<Div>, label: String, p: theme::Palette) -> Stateful<Div> {
    d.tooltip(move |_, cx| cx.new(|_| Tip(label.clone(), p)).into())
}

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Some(Cow::Borrowed(match path {
            "apps" => include_bytes!("../assets/apps.svg"),
            "files" => include_bytes!("../assets/files.svg"),
            "browser" => include_bytes!("../assets/browser.svg"),
            "terminal" => include_bytes!("../assets/terminal.svg"),
            "palette" => include_bytes!("../assets/palette.svg"),
            "settings" => include_bytes!("../assets/settings.svg"),
            "gear" => include_bytes!("../assets/gear.svg"),
            "volume" => include_bytes!("../assets/volume.svg"),
            "muted" => include_bytes!("../assets/muted.svg"),
            "brightness" => include_bytes!("../assets/brightness.svg"),
            "microphone" => include_bytes!("../assets/microphone.svg"),
            "wifi" => include_bytes!("../assets/wifi.svg"),
            "bluetooth" => include_bytes!("../assets/bluetooth.svg"),
            "power" => include_bytes!("../assets/power.svg"),
            "suspend" => include_bytes!("../assets/suspend.svg"),
            "reboot" => include_bytes!("../assets/reboot.svg"),
            "lock" => include_bytes!("../assets/lock.svg"),
            "application" => include_bytes!("../assets/application.svg"),
            "display" => include_bytes!("../assets/display.svg"),
            "search" => include_bytes!("../assets/search.svg"),
            "close" => include_bytes!("../assets/close.svg"),
            "arrow" => include_bytes!("../assets/arrow.svg"),
            "user" => include_bytes!("../assets/user.svg"),
            "copy" => include_bytes!("../assets/copy.svg"),
            "clipboard" => include_bytes!("../assets/clipboard.svg"),
            "paperclip" => include_bytes!("../assets/paperclip.svg"),
            "file" => include_bytes!("../assets/file.svg"),
            "image" => include_bytes!("../assets/image.svg"),
            "quote" => include_bytes!("../assets/quote.svg"),
            "line" => include_bytes!("../assets/line.svg"),
            "ellipse" => include_bytes!("../assets/ellipse.svg"),
            "rectangle" => include_bytes!("../assets/rectangle.svg"),
            "highlight" => include_bytes!("../assets/highlight.svg"),
            "number" => include_bytes!("../assets/number.svg"),
            "redact" => include_bytes!("../assets/redact.svg"),
            "text" => include_bytes!("../assets/text.svg"),
            "crop" => include_bytes!("../assets/crop.svg"),
            "cut" => include_bytes!("../assets/cut.svg"),
            "sample" => include_bytes!("../assets/sample.svg"),
            "spotlight" => include_bytes!("../assets/spotlight.svg"),
            "reply" => include_bytes!("../assets/reply.svg"),
            "undo" => include_bytes!("../assets/undo.svg"),
            "redo" => include_bytes!("../assets/redo.svg"),
            "pencil" => include_bytes!("../assets/pencil.svg"),
            "more" => include_bytes!("../assets/more.svg"),
            "check" => include_bytes!("../assets/check.svg"),
            "wrap" => include_bytes!("../assets/wrap.svg"),
            "shield" => include_bytes!("../assets/shield.svg"),
            "shield-off" => include_bytes!("../assets/shield-off.svg"),
            "shield-root" => include_bytes!("../assets/shield-root.svg"),
            "chevron-left" => include_bytes!("../assets/chevron-left.svg"),
            "chevron-right" => include_bytes!("../assets/chevron-right.svg"),
            "chevron-down" => include_bytes!("../assets/chevron-down.svg"),
            "chevron-up" => include_bytes!("../assets/chevron-up.svg"),
            "plus" => include_bytes!("../assets/plus.svg"),
            "arrow-up" => include_bytes!("../assets/arrow-up.svg"),
            "stop" => include_bytes!("../assets/stop.svg"),
            "pop-out" => include_bytes!("../assets/pop-out.svg"),
            "dock-right" => include_bytes!("../assets/dock-right.svg"),
            "folder" => include_bytes!("../assets/folder.svg"),
            "folder-plus" => include_bytes!("../assets/folder-plus.svg"),
            "new-thread" => include_bytes!("../assets/new-thread.svg"),
            "alert" => include_bytes!("../assets/alert.svg"),
            "pointer" => include_bytes!("../assets/pointer.svg"),
            "clock" => include_bytes!("../assets/clock.svg"),
            "swap" => include_bytes!("../assets/swap.svg"),
            "robot" => include_bytes!("../assets/robot.svg"),
            "mark-micro" => include_bytes!("../assets/mark-micro.png"),
            "mark-dark" => include_bytes!("../assets/mark-dark.png"),
            "mark-frost" => include_bytes!("../assets/mark-frost.png"),
            "logo-horizontal-primary" => include_bytes!("../assets/logo-horizontal-primary.png"),
            "logo-horizontal-frost" => include_bytes!("../assets/logo-horizontal-frost.png"),
            _ => return Ok(crowbar_ui::harness_marks::load(path).map(Cow::Borrowed)),
        })))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub(crate) fn icon(name: &'static str, color: u32, size: f32) -> Svg {
    svg().path(name).size(px(size)).text_color(rgb(color))
}

pub(crate) use crowbar_theme::store::shell_asset_path as asset;

pub(crate) fn palette_keycap(label: &'static str, p: theme::Palette) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .font(p.interface.font())
        .text_size(p.interface.px(10.5))
        .font_weight(p.interface.emphasis())
        .text_color(rgb(p.text))
        .child(label)
}

pub(crate) fn layer(
    name: &str,
    kind: Layer,
    anchor: Anchor,
    width: f32,
    height: f32,
    zone: Option<f32>,
    keyboard: KeyboardInteractivity,
) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        app_id: Some("com.crowbaros.Shell".into()),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(width), px(height)),
        ))),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: format!("crowbaros-{name}"),
            layer: kind,
            anchor,
            exclusive_zone: zone.map(px),
            margin: None,
            keyboard_interactivity: keyboard,
            ..Default::default()
        }),
        // Override GPUI's 30fps default for unfocused/low-power windows so shell layers never throttle.
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        ..Default::default()
    }
}

pub(crate) fn with_margin(mut options: WindowOptions, margin: (Pixels, Pixels, Pixels, Pixels)) -> WindowOptions {
    if let WindowKind::LayerShell(ref mut shell) = options.kind {
        shell.margin = Some(margin);
    }
    options
}

/// The keys the shell's layers take, each in its own context.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("down", Next, Some("ClipboardPicker")),
        KeyBinding::new("up", Previous, Some("ClipboardPicker")),
        KeyBinding::new("escape", Close, Some("ClipboardPicker")),
        KeyBinding::new("escape", Close, Some("GlobalQuote")),
        KeyBinding::new("down", Next, Some("Launcher")),
        KeyBinding::new("up", Previous, Some("Launcher")),
        KeyBinding::new("tab", Next, Some("Launcher")),
        KeyBinding::new("shift-tab", Previous, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("ThemeSwitcher")),
        KeyBinding::new("escape", Close, Some("QuickSettings")),
        KeyBinding::new("escape", Close, Some("Calendar")),
        KeyBinding::new("escape", Close, Some("DockMenu")),
        KeyBinding::new("escape", Close, Some("AgentWindowMenu")),
        KeyBinding::new("escape", Close, Some("Yolo")),
        KeyBinding::new("escape", Close, Some("Workspaces")),
        KeyBinding::new("left", PrevMonth, Some("Calendar")),
        KeyBinding::new("right", NextMonth, Some("Calendar")),
        KeyBinding::new("enter", Unlock, Some("Lock")),
        KeyBinding::new("enter", SendMessage, Some("AgentSurface && !Composer && !WritingInput")),
        KeyBinding::new("tab", Next, Some("AgentSurface")),
        KeyBinding::new("shift-tab", Previous, Some("AgentSurface")),
    ]
}

#[cfg(test)]
mod key_tests {
    use super::{Close, key_bindings};
    use gpui::{KeyContext, Keystroke};

    #[test]
    fn escape_binds_close_for_popovers_with_action_bindings() {
        let escape = [Keystroke::parse("escape").unwrap()];
        for context in [
            "ClipboardPicker",
            "GlobalQuote",
            "Launcher",
            "ThemeSwitcher",
            "QuickSettings",
            "Calendar",
            "DockMenu",
            "AgentWindowMenu",
            "Yolo",
            "Workspaces",
        ] {
            let contexts = [KeyContext::parse(context).unwrap()];
            let closes = key_bindings().iter().any(|binding| {
                binding.match_keystrokes(&escape) == Some(false)
                    && binding.predicate().is_some_and(|p| p.eval(&contexts))
                    && binding.action().partial_eq(&Close)
            });
            assert!(closes, "Escape does not close {context}");
        }
    }
}

#[cfg(test)]
mod layer_tests {
    use super::{
        AGENT_LAYER, CAPTURE_LAYER, CAPTURE_NOTICE_LAYER, LOCK_LAYER, MARK_LAYER, QUOTE_LANDING_LAYER, QUOTE_LAYER,
        layer,
    };
    use gpui::{
        WindowKind,
        layer_shell::{Anchor, KeyboardInteractivity, Layer},
    };
    use std::collections::BTreeMap;

    fn namespace(name: &str) -> String {
        let options = layer(
            name,
            Layer::Overlay,
            Anchor::TOP,
            0.,
            0.,
            None,
            KeyboardInteractivity::None,
        );
        match options.kind {
            WindowKind::LayerShell(shell) => shell.namespace,
            _ => panic!("{name} does not open as a layer"),
        }
    }

    #[test]
    fn the_layers_fulcrum_treats_apart_open_with_the_names_it_knows() {
        let known: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/shell-layers/namespaces.json"
        )))
        .unwrap();
        let opened: BTreeMap<String, String> = [
            ("agent", AGENT_LAYER),
            ("mark", MARK_LAYER),
            ("lock", LOCK_LAYER),
            ("capture", CAPTURE_LAYER),
            ("capture_notice", CAPTURE_NOTICE_LAYER),
            ("quote", QUOTE_LAYER),
            ("quote_landing", QUOTE_LANDING_LAYER),
        ]
        .into_iter()
        .map(|(key, name)| (key.to_string(), namespace(name)))
        .collect();
        assert_eq!(opened, known);
    }
}

pub(crate) struct ClockDisplay {
    pub(crate) bar: String,
    pub(crate) lock_time: String,
    pub(crate) lock_date: String,
}

impl ClockDisplay {
    pub(crate) fn now() -> Self {
        let now = chrono::Local::now();
        Self {
            bar: now.format("%a, %b %-d · %H:%M").to_string(),
            lock_time: now.format("%H:%M").to_string(),
            lock_date: now.format("%A, %B %-d").to_string(),
        }
    }
}
