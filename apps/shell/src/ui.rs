// SPDX-License-Identifier: MIT
//! Shared GPUI shell primitives: the shell's actions and keys, its assets
//! and icons, and how each of its layers opens.

use crowbar_actions::time_format::{self, TimeFormat};
use crowbar_theme::{style::SurfaceStyle, typography::TextSize};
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
pub(crate) const DOCK_LABEL_LINE: f32 = 16.;

pub(crate) fn scroll_thumb(shown: f32, hidden: f32, offset: f32) -> Option<(f32, f32)> {
    if shown <= 0. || hidden <= 1. {
        return None;
    }
    let height = (shown * shown / (shown + hidden)).max(16.).min(shown);
    let along = (-offset / hidden).clamp(0., 1.);
    Some(((shown - height) * along, height))
}

#[derive(Clone, Copy)]
pub(crate) struct Edges {
    pub(crate) text: TextSize,
    pub(crate) bar: f32,
    pub(crate) dock: f32,
}

impl Edges {
    pub(crate) fn new(text: TextSize, style: SurfaceStyle) -> Self {
        Self {
            text,
            bar: style.bar_height.into(),
            dock: style.dock_height().into(),
        }
    }
}

impl From<theme::Palette> for Edges {
    fn from(p: theme::Palette) -> Self {
        Self::new(p.text_size(), p.style)
    }
}

#[cfg(test)]
impl From<TextSize> for Edges {
    fn from(text: TextSize) -> Self {
        Self::new(text, crowbar_theme::style::StyleSettings::default().resolve())
    }
}

/// The strip the bar reserves along the top of a display `width` wide: taller beside larger text,
/// and as designed on a cramped display.
pub(crate) fn bar_strip(edges: impl Into<Edges>, width: f32) -> f32 {
    let edges = edges.into();
    if width < CRAMPED_DISPLAY_BELOW {
        edges.bar
    } else {
        edges.text.grow(edges.bar)
    }
}

/// The width below which a display is cramped: too narrow to hold larger text in its bar, its
/// notification cards, its volume and brightness readout and its screenshot surfaces.
pub(crate) const CRAMPED_DISPLAY_BELOW: f32 = 600.;

/// `p` as the surfaces of a display `width` wide that follow that rule draw it: the person's
/// text size, or the default at most on a cramped display.
pub(crate) fn display_palette(mut p: crate::theme::Palette, width: f32) -> crate::theme::Palette {
    if width < CRAMPED_DISPLAY_BELOW {
        p.ui = p.ui.cramped(TextSize::DEFAULT);
    }
    p
}

/// The dock's layer, with room above the dock for one line of its label.
pub(crate) fn dock_layer_height(edges: impl Into<Edges>) -> f32 {
    let edges = edges.into();
    DOCK_LAYER_HEIGHT - DOCK_HEIGHT + edges.dock - DOCK_LABEL_LINE + edges.text.grow(DOCK_LABEL_LINE)
}

/// The layers Fulcrum treats apart from every other layer, by the name each
/// is opened with.
pub(crate) const AGENT_LAYER: &str = "agent";
pub(crate) const LAUNCHER_LAYER: &str = "launcher";
pub(crate) const MARK_LAYER: &str = "mark";
pub(crate) const LOCK_LAYER: &str = "lock";
pub(crate) const CAPTURE_LAYER: &str = "capture";
pub(crate) const CAPTURE_NOTICE_LAYER: &str = "capture-notice";
pub(crate) const CAPTURE_STATUS_LAYER: &str = "capture-status";
pub(crate) const CAPTURE_PINS_LAYER: &str = "capture-pins";
pub(crate) const RECORDING_CAMERA_LAYER: &str = "recording-camera";
pub(crate) const RECORDING_COUNTDOWN_LAYER: &str = "recording-countdown";
pub(crate) const RECORDING_FLOATING_MARK_LAYER: &str = "recording-floating-mark";
pub(crate) const RECORDING_MARK_LAYER: &str = "recording-mark";
pub(crate) const RECORDING_MENU_LAYER: &str = "recording-menu";
pub(crate) const NOTIFICATIONS_LAYER: &str = "notifications";
pub(crate) const QUOTE_LAYER: &str = "global-quote";
pub(crate) const QUOTE_LANDING_LAYER: &str = "quote-landing";

pub(crate) fn display_extent(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    let display = window.display(cx)?;
    let scale = window.scale_factor();
    if scale.fract() != 0.
        && let Some(physical) = display.physical_size()
    {
        return Some(physical.to_pixels(scale));
    }
    Some(display.bounds().size)
}

/// Does `then` once what the window draws now was given to the compositor to show, and the compositor
/// asked for the next. A scene may be drawn and not be presented.
pub(crate) fn once_shown(w: &Window, then: impl FnOnce(&mut App) + 'static) {
    once_shown_after(w, w.presentations(), then);
}

fn once_shown_after(w: &Window, before: usize, then: impl FnOnce(&mut App) + 'static) {
    w.on_next_frame(move |w, cx| {
        if w.presentations() > before {
            then(cx);
        } else {
            once_shown_after(w, before, then);
        }
    });
}

pub(crate) fn layer_display_size(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    let extent = display_extent(window, cx)?;
    Some(if window.scale_factor().fract() == 0. {
        extent
    } else {
        extent.map(|side| side.floor())
    })
}

#[derive(Clone, Copy)]
pub(crate) struct LayerArea {
    pub(crate) width: f32,
    pub(crate) height: f32,
    bar: f32,
    dock: f32,
}

impl LayerArea {
    pub(crate) fn new(size: Size<Pixels>) -> Self {
        Self {
            width: size.width.into(),
            height: size.height.into(),
            bar: BAR_HEIGHT,
            dock: DOCK_HEIGHT,
        }
    }

    pub(crate) fn between(mut self, edges: Edges) -> Self {
        self.bar = bar_strip(edges, self.width);
        self.dock = edges.dock;
        self
    }

    pub(crate) fn width_inside(self, edge: f32, maximum: f32) -> f32 {
        (self.width - 2. * edge).clamp(1., maximum)
    }

    pub(crate) fn usable_height(self) -> f32 {
        (self.height - self.bar - self.dock).max(0.)
    }

    pub(crate) fn rows(self, fixed: f32, stride: f32, limit: usize) -> usize {
        (((self.usable_height() - fixed) / stride) as usize).clamp(1, limit)
    }

    pub(crate) fn centered_top(self, panel_height: f32) -> f32 {
        let space = self.height - panel_height;
        ((space + self.bar - self.dock) / 2.)
            .clamp(self.bar + 2., (self.bar + 2.).max(56.))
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
            "terminal" => include_bytes!("../assets/terminal.svg"),
            "gear" => include_bytes!("../assets/gear.svg"),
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
            "file-diff" => include_bytes!("../assets/file-diff.svg"),
            "image" => include_bytes!("../assets/image.svg"),
            "quote" => include_bytes!("../assets/quote.svg"),
            "reply" => include_bytes!("../assets/reply.svg"),
            "ask-side" => include_bytes!("../assets/ask-side.svg"),
            "pencil" => include_bytes!("../assets/pencil.svg"),
            "link" => include_bytes!("../assets/link.svg"),
            "more" => include_bytes!("../assets/more.svg"),
            "check" => include_bytes!("../assets/check.svg"),
            "wrap" => include_bytes!("../assets/wrap.svg"),
            "shield" => include_bytes!("../assets/shield.svg"),
            "shield-off" => include_bytes!("../assets/shield-off.svg"),
            "shield-root" => include_bytes!("../assets/shield-root.svg"),
            "chevron-left" => include_bytes!("../assets/chevron-left.svg"),
            "chevron-right" => include_bytes!("../assets/chevron-right.svg"),
            "chevron-down" => include_bytes!("../assets/chevron-down.svg"),
            "chevron-up" => crowbar_ui::Icon::ChevronUp.svg(crowbar_theme::icons::Treatment::Outline),
            "arrow-up" => include_bytes!("../assets/arrow-up.svg"),
            "play" => include_bytes!("../assets/play.svg"),
            "stop" => include_bytes!("../assets/stop.svg"),
            "pop-out" => include_bytes!("../assets/pop-out.svg"),
            "dock-right" => include_bytes!("../assets/dock-right.svg"),
            "folder" => include_bytes!("../assets/folder.svg"),
            "folder-plus" => include_bytes!("../assets/folder-plus.svg"),
            "plus" => crowbar_ui::Icon::Plus.svg(crowbar_theme::icons::Treatment::Outline),
            "video" => crowbar_ui::Icon::Video.svg(crowbar_theme::icons::Treatment::Outline),
            "refresh" => crowbar_ui::Icon::Refresh.svg(crowbar_theme::icons::Treatment::Outline),
            "new-thread" => include_bytes!("../assets/new-thread.svg"),
            "alert" => include_bytes!("../assets/alert.svg"),
            "pointer" => include_bytes!("../assets/pointer.svg"),
            "clock" => include_bytes!("../assets/clock.svg"),
            "eye" => include_bytes!("../assets/eye.svg"),
            "eye-off" => include_bytes!("../assets/eye-off.svg"),
            "swap" => include_bytes!("../assets/swap.svg"),
            "robot" => include_bytes!("../assets/robot.svg"),
            "brain" => include_bytes!("../assets/brain.svg"),
            "minimize" => include_bytes!("../assets/minimize.svg"),
            "wrench" => include_bytes!("../assets/wrench.svg"),
            "mark-micro" => include_bytes!("../assets/mark-micro.png"),
            "mark-dark" => include_bytes!("../assets/mark-dark.png"),
            "logo-horizontal-primary" => include_bytes!("../assets/logo-horizontal-primary.png"),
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
        KeyBinding::new("ctrl-n", Next, Some("Launcher")),
        KeyBinding::new("ctrl-p", Previous, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("ThemeSwitcher")),
        KeyBinding::new("escape", Close, Some("QuickSettings")),
        KeyBinding::new("escape", Close, Some("Calendar")),
        KeyBinding::new("escape", Close, Some("DockMenu")),
        KeyBinding::new("escape", Close, Some("AgentWindowMenu")),
        KeyBinding::new("escape", Close, Some("Yolo")),
        KeyBinding::new("escape", Close, Some("Workspaces")),
        KeyBinding::new("escape", Close, Some("RecordingMenu")),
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
            "RecordingMenu",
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
        AGENT_LAYER, CAPTURE_LAYER, CAPTURE_NOTICE_LAYER, CAPTURE_PINS_LAYER, CAPTURE_STATUS_LAYER, LAUNCHER_LAYER,
        LOCK_LAYER, MARK_LAYER, NOTIFICATIONS_LAYER, QUOTE_LANDING_LAYER, QUOTE_LAYER, RECORDING_CAMERA_LAYER,
        RECORDING_COUNTDOWN_LAYER, RECORDING_FLOATING_MARK_LAYER, RECORDING_MARK_LAYER, RECORDING_MENU_LAYER, layer,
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
            ("launcher", LAUNCHER_LAYER),
            ("mark", MARK_LAYER),
            ("lock", LOCK_LAYER),
            ("capture", CAPTURE_LAYER),
            ("capture_notice", CAPTURE_NOTICE_LAYER),
            ("capture_status", CAPTURE_STATUS_LAYER),
            ("capture_pins", CAPTURE_PINS_LAYER),
            ("notifications", NOTIFICATIONS_LAYER),
            ("recording_camera", RECORDING_CAMERA_LAYER),
            ("recording_countdown", RECORDING_COUNTDOWN_LAYER),
            ("recording_floating_mark", RECORDING_FLOATING_MARK_LAYER),
            ("recording_mark", RECORDING_MARK_LAYER),
            ("recording_menu", RECORDING_MENU_LAYER),
            ("quote", QUOTE_LAYER),
            ("quote_landing", QUOTE_LANDING_LAYER),
        ]
        .into_iter()
        .map(|(key, name)| (key.to_string(), namespace(name)))
        .collect();
        assert_eq!(opened, known);
    }
}

#[cfg(test)]
pub(crate) mod text_sizes {
    use crate::{model::Model, theme::Palette};
    use crowbar_theme::typography::TextSize;
    use crowbar_ui::TreeReport;
    use gpui::{Entity, Font, Role, TestAppContext, TextRun, VisualTestContext};

    pub(crate) const WALK: [u8; 3] = [11, 13, 20];

    pub(crate) fn set(model: &Entity<Model>, pixels: u8, cx: &mut TestAppContext) -> Palette {
        let palette = model.update(cx, |m, cx| {
            let catalog = m
                .themes
                .get_or_insert_with(|| crate::theme_catalog::fallback(true, None).saved.catalog);
            catalog.active.text_size = TextSize::new(pixels).unwrap();
            cx.refresh_windows();
            m.palette()
        });
        cx.run_until_parked();
        palette
    }

    pub(crate) fn line(size: gpui::Pixels) -> gpui::Pixels {
        (size * std::f32::consts::GOLDEN_RATIO).round()
    }

    pub(crate) fn grows(measures: &[f64]) -> bool {
        (measures[1] - measures[0]).abs() < 0.5 && measures[2] > measures[1] + 0.5
    }

    pub(crate) fn grows_unless_cramped(measures: &[f64], display_width: f32) -> bool {
        if display_width < super::CRAMPED_DISPLAY_BELOW {
            (measures[1] - measures[0]).abs() < 0.5 && (measures[2] - measures[1]).abs() < 0.5
        } else {
            grows(measures)
        }
    }

    pub(crate) fn shaped(win: &mut VisualTestContext, label: &str, font: Font, size: gpui::Pixels) -> f64 {
        win.update(|w, _| {
            let run = TextRun {
                font,
                len: label.len(),
                ..Default::default()
            };
            let line = w.text_system().shape_line(label.to_owned().into(), size, &[run], None);
            f64::from(f32::from(line.width()) * w.scale_factor())
        })
    }

    pub(crate) fn assert_apart(win: &mut VisualTestContext, report: &TreeReport, roles: &[Role]) {
        let (size, scale) = win.update(|w, _| (w.viewport_size(), f64::from(w.scale_factor())));
        let (width, height) = (
            f64::from(f32::from(size.width)) * scale,
            f64::from(f32::from(size.height)) * scale,
        );
        let shown: Vec<_> = report
            .controls
            .iter()
            .filter(|c| roles.contains(&c.role) && !c.hidden)
            .filter_map(|c| c.bounds.map(|bounds| (c, bounds)))
            .collect();
        let slack = 0.5;
        for (index, (control, a)) in shown.iter().enumerate() {
            assert!(
                a.x0 >= -slack && a.y0 >= -slack && a.x1 <= width + slack && a.y1 <= height + slack,
                "{control:?} leaves {size:?}"
            );
            for (other, b) in &shown[..index] {
                let apart =
                    a.x0 >= b.x1 - slack || a.x1 <= b.x0 + slack || a.y0 >= b.y1 - slack || a.y1 <= b.y0 + slack;
                let holds = |outer: &gpui::accesskit::Rect, inner: &gpui::accesskit::Rect| {
                    outer.x0 <= inner.x0 + slack
                        && outer.y0 <= inner.y0 + slack
                        && outer.x1 >= inner.x1 - slack
                        && outer.y1 >= inner.y1 - slack
                };
                assert!(apart || holds(a, b) || holds(b, a), "{control:?} crosses {other:?}");
            }
        }
    }
}

pub(crate) struct ClockDisplay {
    pub(crate) bar: String,
    pub(crate) lock_time: String,
    pub(crate) lock_date: String,
}

impl ClockDisplay {
    pub(crate) fn now(format: TimeFormat) -> Self {
        Self::at(format, chrono::Local::now().naive_local())
    }

    pub(crate) fn at(format: TimeFormat, now: chrono::NaiveDateTime) -> Self {
        let time = time_format::clock(format, &now);
        Self {
            bar: format!("{} · {time}", now.format("%a, %b %-d")),
            lock_time: time,
            lock_date: now.format("%A, %B %-d").to_string(),
        }
    }
}
