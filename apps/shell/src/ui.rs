// SPDX-License-Identifier: MIT
//! Shared GPUI shell primitives, global `Model`, and the `ActivePopover`
//! coordinator that replaces cross-calling `close_*` paths between overlays.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::{
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use crate::{
    agent, appearance, calendar, catalog, chrome, clipboard_picker, compositor, drawer, events, launcher,
    launcher_client, lock, notifications, quick_settings, unlock,
};

actions!(
    shell,
    [Next, Previous, Open, Close, Unlock, SendMessage, PrevMonth, NextMonth]
);

pub const BAR_HEIGHT: f32 = 24.;
pub const DOCK_WIDTH: f32 = 260.;
pub const DOCK_HEIGHT: f32 = 48.;
pub const DOCK_LAYER_HEIGHT: f32 = 76.;

pub struct Assets;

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
            "lock" => include_bytes!("../assets/lock.svg"),
            "application" => include_bytes!("../assets/application.svg"),
            "display" => include_bytes!("../assets/display.svg"),
            "search" => include_bytes!("../assets/search.svg"),
            "close" => include_bytes!("../assets/close.svg"),
            "arrow" => include_bytes!("../assets/arrow.svg"),
            "user" => include_bytes!("../assets/user.svg"),
            "copy" => include_bytes!("../assets/copy.svg"),
            "clipboard" => include_bytes!("../assets/clipboard.svg"),
            "check" => include_bytes!("../assets/check.svg"),
            "wrap" => include_bytes!("../assets/wrap.svg"),
            "shield-off" => include_bytes!("../assets/shield-off.svg"),
            "shield-root" => include_bytes!("../assets/shield-root.svg"),
            "chevron-left" => include_bytes!("../assets/chevron-left.svg"),
            "chevron-right" => include_bytes!("../assets/chevron-right.svg"),
            "chevron-down" => include_bytes!("../assets/chevron-down.svg"),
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
            "harness-claude-code" => include_bytes!("../assets/harness-claude-code.svg"),
            "harness-opencode" => include_bytes!("../assets/harness-opencode.svg"),
            "mark-micro" => include_bytes!("../assets/mark-micro.png"),
            "mark-dark" => include_bytes!("../assets/mark-dark.png"),
            "mark-frost" => include_bytes!("../assets/mark-frost.png"),
            "logo-horizontal-primary" => include_bytes!("../assets/logo-horizontal-primary.png"),
            "logo-horizontal-frost" => include_bytes!("../assets/logo-horizontal-frost.png"),
            _ => return Ok(None),
        })))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn icon(name: &'static str, color: u32, size: f32) -> Svg {
    svg().path(name).size(px(size)).text_color(rgb(color))
}

/// An app's icon: the shell's own for one of Base's apps, in `color`; the
/// one its entry names, in its own colours; or the generic one.
pub fn app_icon(app: &catalog::AppEntry, icons: &Icons, color: u32, size: f32) -> AnyElement {
    if let Some(name) = app.builtin_icon() {
        return icon(name, color, size).into_any_element();
    }
    match icons.get(&app.icon_name) {
        Some((_, image)) => img(image.clone()).size(px(size)).into_any_element(),
        None => icon("application", color, size).into_any_element(),
    }
}

/// The icons launcher entries name, each with the pixels it was made from,
/// by the `Icon=` value that names it.
pub type Icons = HashMap<String, (Arc<Vec<u8>>, Arc<RenderImage>)>;

/// The image for straight RGBA pixels `ICON_EDGE` on a side.
fn icon_image(rgba: &[u8]) -> Arc<RenderImage> {
    let edge = launcher_client::ICON_EDGE as u32;
    let mut bgra = rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let pixels = image::RgbaImage::from_raw(edge, edge, bgra).expect("the client checked each icon's size");
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

/// Takes the icons of a new catalog, keeping each image whose pixels have
/// not changed. Returns the images no longer used, to be dropped.
pub fn next_icons(current: &mut Icons, new: HashMap<String, Arc<Vec<u8>>>) -> Vec<Arc<RenderImage>> {
    let mut old = std::mem::take(current);
    let mut gone = Vec::new();
    for (name, rgba) in new {
        let image = match old.remove(&name) {
            Some((was, image)) if was == rgba => image,
            Some((_, image)) => {
                gone.push(image);
                icon_image(&rgba)
            }
            None => icon_image(&rgba),
        };
        current.insert(name, (rgba, image));
    }
    gone.extend(old.into_values().map(|(_, image)| image));
    gone
}

pub fn asset(name: &str) -> PathBuf {
    let installed = PathBuf::from("/usr/share/crowbaros-shell").join(name);
    if installed.exists() {
        installed
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets").join(name)
    }
}

pub fn palette_keycap(label: &'static str, p: appearance::Palette) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.text))
        .child(label)
}

pub fn layer(
    name: &str,
    kind: Layer,
    anchor: Anchor,
    width: f32,
    height: f32,
    zone: Option<f32>,
    keyboard: KeyboardInteractivity,
) -> WindowOptions {
    layer_with_margin(name, kind, anchor, width, height, zone, None, keyboard)
}

#[allow(clippy::too_many_arguments)]
pub fn layer_with_margin(
    name: &str,
    kind: Layer,
    anchor: Anchor,
    width: f32,
    height: f32,
    zone: Option<f32>,
    margin: Option<(Pixels, Pixels, Pixels, Pixels)>,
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
            margin,
            keyboard_interactivity: keyboard,
            ..Default::default()
        }),
        // GPUI holds an unfocused window, or one in low power, to 30 frames
        // a second by default. The shell's layers draw every frame they ask for.
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        ..Default::default()
    }
}

/// The keys the shell's layers take, each in its own context.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

/// The shell's own keys, each in the key context it acts in.
fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", Close, Some("Screenshot")),
        KeyBinding::new("enter", Open, Some("Screenshot")),
        KeyBinding::new("down", Next, Some("ClipboardPicker")),
        KeyBinding::new("up", Previous, Some("ClipboardPicker")),
        KeyBinding::new("enter", Open, Some("ClipboardPicker")),
        KeyBinding::new("escape", Close, Some("ClipboardPicker")),
        KeyBinding::new("down", Next, Some("Launcher")),
        KeyBinding::new("up", Previous, Some("Launcher")),
        KeyBinding::new("tab", Next, Some("Launcher")),
        KeyBinding::new("shift-tab", Previous, Some("Launcher")),
        KeyBinding::new("enter", Open, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("Launcher")),
        KeyBinding::new("escape", Close, Some("ThemeSwitcher")),
        KeyBinding::new("escape", Close, Some("QuickSettings")),
        KeyBinding::new("escape", Close, Some("Calendar")),
        KeyBinding::new("escape", Close, Some("DockMenu")),
        KeyBinding::new("left", PrevMonth, Some("Calendar")),
        KeyBinding::new("right", NextMonth, Some("Calendar")),
        KeyBinding::new("enter", Unlock, Some("Lock")),
        KeyBinding::new("enter", SendMessage, Some("AgentSurface && !Composer")),
        KeyBinding::new("tab", Next, Some("AgentSurface")),
        KeyBinding::new("shift-tab", Previous, Some("AgentSurface")),
    ]
}

#[cfg(test)]
mod key_tests {
    use super::{Close, key_bindings};
    use gpui::{KeyContext, Keystroke};

    #[test]
    fn escape_closes_each_popover_that_takes_the_keyboard() {
        let escape = [Keystroke::parse("escape").unwrap()];
        for context in [
            "Screenshot",
            "ClipboardPicker",
            "Launcher",
            "ThemeSwitcher",
            "QuickSettings",
            "Calendar",
            "DockMenu",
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

pub struct ClockDisplay {
    pub bar: String,
    pub lock_time: String,
    pub lock_date: String,
}

impl ClockDisplay {
    pub fn now() -> Self {
        let now = chrono::Local::now();
        Self {
            bar: now.format("%a, %b %-d · %H:%M").to_string(),
            lock_time: now.format("%H:%M").to_string(),
            lock_date: now.format("%A, %B %-d").to_string(),
        }
    }
}

/// Exclusive shell modal popovers coordinated so at most one is open at a time.
#[derive(Clone, Copy)]
pub enum ActivePopover {
    Screenshot(WindowHandle<crate::screenshot::Overlay>),
    Launcher(WindowHandle<launcher::Launcher>),
    QuickSettings(WindowHandle<quick_settings::QuickSettingsPopover>),
    Calendar(WindowHandle<calendar::CalendarPopover>),
    ThemeSwitcher(WindowHandle<appearance::ThemeSwitcher>),
    Picker(WindowHandle<clipboard_picker::Picker>),
    WindowMenu(WindowHandle<crate::agent_workspaces::WindowMenu>),
    DockMenu(WindowHandle<chrome::DockMenu>),
}

impl ActivePopover {
    /// Closes the popover window through its own view `close` method, returning
    /// `true` if the window handle was still live.
    pub fn close(self, cx: &mut App) -> bool {
        match self {
            ActivePopover::Screenshot(w) => w.update(cx, |v, w, cx| v.close(w, cx)).is_ok(),
            ActivePopover::Launcher(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::QuickSettings(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::Calendar(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::ThemeSwitcher(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::Picker(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::WindowMenu(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
            ActivePopover::DockMenu(w) => w.update(cx, |view, w, cx| view.close(w, cx)).is_ok(),
        }
    }

    fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// Closes an active popover slot without clearing it before the view's own
/// `close` runs (so views that guard their `open=false` log on `is_*_open()`
/// still observe the open handle). If the window handle was already gone,
/// clears the stale slot.
fn close_popover_slot<C, T: Copy>(
    cx: &mut C,
    read: impl FnOnce(&C) -> Option<T>,
    close: impl FnOnce(T, &mut C) -> bool,
    clear_if: impl FnOnce(T, &mut C),
) {
    let Some(popover) = read(cx) else {
        return;
    };
    if !close(popover, cx) {
        clear_if(popover, cx);
    }
}

/// Closes whichever modal popover is currently open, if any.
pub fn close_active_popover(model: &Entity<Model>, cx: &mut App) {
    close_popover_slot(
        cx,
        |cx| model.read(cx).active_popover,
        |popover, cx| popover.close(cx),
        |popover, cx| clear_active_popover_if(model, |p| p.same_kind(popover), cx),
    );
}

/// Clears `active_popover` only when the stored handle still matches `predicate`.
pub fn clear_active_popover_if(model: &Entity<Model>, predicate: impl FnOnce(ActivePopover) -> bool, cx: &mut App) {
    model.update(cx, |m, _| {
        if m.active_popover.is_some_and(predicate) {
            m.active_popover = None;
        }
    });
}

pub struct Model {
    pub snapshot: compositor::Snapshot,
    pub displays: Vec<String>,
    pub preferences: appearance::Preferences,
    pub themes: Option<appearance::ThemeCatalog>,
    pub wallpaper: Option<Arc<RenderImage>>,
    pub screenshot_notice: Option<WindowHandle<crate::screenshot::Notice>>,
    pub pending_screenshot: Option<Task<()>>,
    pub active_popover: Option<ActivePopover>,
    pub osd: Option<WindowHandle<quick_settings::OsdOverlay>>,
    pub quick_status: quick_settings::QuickStatus,
    pub osd_state: Option<quick_settings::OsdState>,
    pub osd_seq: u64,
    /// An app's notifications, as cards, and the layer that draws them.
    pub notifications: notifications::Cards,
    pub notify_window: Option<(WindowHandle<notifications::CardsView>, notifications::Place)>,
    /// The link to the person's notification service, if the shell has one.
    pub notify_link: Option<notifications::Link>,
    pub timer: calendar::QuickTimer,
    pub lock: Option<WindowHandle<lock::LockScreen>>,
    /// The Agent's surface, while it is up.
    pub agent_window: Option<WindowHandle<drawer::AgentSurface>>,
    /// Where the Agent's surface shows, and how wide.
    pub drawer_place: drawer::DrawerPlace,
    /// Where the place is kept between one summon and the next.
    pub drawer_place_keeper: drawer::PlaceKeeper,
    /// True while a background poll of `drawer.json` is already running.
    pub drawer_place_polling: Arc<std::sync::atomic::AtomicBool>,
    /// The floating Agent mark shown over a fullscreen window.
    pub mark_overlay: Option<(WindowHandle<chrome::MarkOverlay>, String)>,
    /// Monotonic sequence number for clearing transient `share_take` highlights on the bar mark.
    pub share_take_seq: u64,
    /// Unified MVU controller for the Agent's surface and mark.
    pub agent: agent::AgentController,
    pub agent_tx: Option<agent::CommandSender>,
    pub agent_view: Arc<Mutex<agent::AgentViewSnapshot>>,
    pub apps: Vec<catalog::AppEntry>,
    /// What the dock holds: the person's pins and the apps that run.
    pub dock: crate::dock::Dock,
    /// Where the dock's pins are kept between one start and the next.
    pub dock_keeper: crate::dock::Keeper,
    /// Apps started from the dock whose window has not come yet, each with
    /// when it was started and how many windows it had then.
    pub dock_launching: HashMap<String, (std::time::Instant, usize)>,
    /// The app whose menu in the dock is open.
    pub dock_menu_for: Option<String>,
    /// The icons the apps' entries name, drawn by Base's launcher service.
    pub icons: Icons,
    pub tx: events::Sender,
    pub compositor: compositor::CompositorClient,
    pub launcher_client: launcher_client::LauncherClient,
    pub unlock_client: unlock::UnlockClient,
    pub clock: String,
    pub lock_time: String,
    pub lock_date: String,
    pub person: String,
}

impl Model {
    /// The shell's state as it starts: nothing open, and the clock read once.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        preferences: appearance::Preferences,
        agent: agent::AgentController,
        agent_tx: Option<agent::CommandSender>,
        agent_view: Arc<Mutex<agent::AgentViewSnapshot>>,
        tx: events::Sender,
        compositor: compositor::CompositorClient,
        launcher_client: launcher_client::LauncherClient,
        unlock_client: unlock::UnlockClient,
        notify_link: Option<notifications::Link>,
    ) -> Self {
        let now = ClockDisplay::now();
        Self {
            snapshot: Default::default(),
            displays: Vec::new(),
            wallpaper: None,
            preferences,
            themes: None,
            screenshot_notice: None,
            pending_screenshot: None,
            active_popover: None,
            osd: None,
            quick_status: quick_settings::QuickStatus::default(),
            osd_state: None,
            osd_seq: 0,
            notifications: notifications::Cards::default(),
            notify_window: None,
            notify_link,
            timer: calendar::QuickTimer::default(),
            lock: None,
            agent_window: None,
            drawer_place: drawer::DrawerPlace::default(),
            drawer_place_keeper: drawer::PlaceKeeper::Nowhere,
            drawer_place_polling: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            mark_overlay: None,
            share_take_seq: 0,
            agent,
            agent_tx,
            agent_view,
            apps: catalog::discover(),
            dock: Default::default(),
            dock_keeper: Default::default(),
            dock_launching: HashMap::new(),
            dock_menu_for: None,
            icons: Default::default(),
            tx,
            compositor,
            launcher_client,
            unlock_client,
            clock: now.bar,
            lock_time: now.lock_time,
            lock_date: now.lock_date,
            person: lock::person_label(),
        }
    }

    pub fn palette(&self) -> appearance::Palette {
        self.themes
            .as_ref()
            .map(|t| appearance::Palette::from_colors(&t.active.colors))
            .unwrap_or_else(|| appearance::Palette::for_preferences(&self.preferences))
    }

    pub fn is_launcher_open(&self) -> bool {
        matches!(self.active_popover, Some(ActivePopover::Launcher(_)))
    }

    pub fn is_quick_settings_open(&self) -> bool {
        matches!(self.active_popover, Some(ActivePopover::QuickSettings(_)))
    }

    pub fn is_calendar_open(&self) -> bool {
        matches!(self.active_popover, Some(ActivePopover::Calendar(_)))
    }

    pub fn is_theme_switcher_open(&self) -> bool {
        matches!(self.active_popover, Some(ActivePopover::ThemeSwitcher(_)))
    }

    pub fn is_picker_open(&self) -> bool {
        matches!(self.active_popover, Some(ActivePopover::Picker(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Icons, close_popover_slot, next_icons};
    use crate::launcher_client::ICON_EDGE;
    use std::{collections::HashMap, sync::Arc};

    #[test]
    fn an_icon_is_made_once_and_dropped_when_it_changes_or_goes() {
        let pixels = |v: u8| Arc::new(vec![v; ICON_EDGE * ICON_EDGE * 4]);
        let mut icons = Icons::new();
        let catalog = |list: &[(&str, u8)]| -> HashMap<String, Arc<Vec<u8>>> {
            list.iter().map(|(name, v)| (name.to_string(), pixels(*v))).collect()
        };
        assert!(next_icons(&mut icons, catalog(&[("a", 1), ("b", 2)])).is_empty());
        let (a, b) = (icons["a"].1.clone(), icons["b"].1.clone());
        // The same pixels, read again: the same images.
        assert!(next_icons(&mut icons, catalog(&[("a", 1), ("b", 2)])).is_empty());
        assert!(Arc::ptr_eq(&icons["a"].1, &a));
        let gone = next_icons(&mut icons, catalog(&[("a", 3)]));
        assert_eq!(gone.len(), 2);
        assert!(gone.iter().any(|g| Arc::ptr_eq(g, &a)) && gone.iter().any(|g| Arc::ptr_eq(g, &b)));
        assert!(!Arc::ptr_eq(&icons["a"].1, &a));
        assert_eq!(icons.len(), 1);
    }

    #[test]
    fn close_popover_slot_keeps_slot_visible_during_view_close_and_clears_stale_handles() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Kind {
            Calendar,
            QuickSettings,
        }

        // Live popover: view's close sees the slot still open, logs once, and clears it.
        let mut slot = Some(Kind::Calendar);
        let mut logged = 0usize;
        close_popover_slot(
            &mut slot,
            |s| *s,
            |kind, s| {
                if *s == Some(kind) {
                    logged += 1;
                }
                *s = None;
                true
            },
            |_, _| panic!("live close should not fall back to stale clear"),
        );
        assert_eq!(logged, 1);
        assert_eq!(slot, None);

        // Stale handle (view already gone): close returns false, coordinator clears slot.
        let mut slot = Some(Kind::QuickSettings);
        close_popover_slot(
            &mut slot,
            |s| *s,
            |_, _| false,
            |kind, s| {
                if *s == Some(kind) {
                    *s = None;
                }
            },
        );
        assert_eq!(slot, None);
    }
}
