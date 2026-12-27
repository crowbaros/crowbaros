// SPDX-License-Identifier: MIT
//! The shell's state, which every view reads and changes: what the desktop
//! is now, the clients of the other processes, the Agent's controller, and
//! each window the shell has open. A window is kept without naming the view
//! that draws it, so the views are above this module and it names none.

mod dock_apps;
pub(crate) mod motion;
mod scripts;

pub(crate) use dock_apps::{
    LAUNCH_PULSE, activate_app, close_window, focus_window, launch_app, minimize_window, move_app, pin_app, quit_app,
    reconcile_dock, unpin_app,
};

pub(crate) use scripts::{ActionRun, Scripts, run_action, stop_action};

use crowbar_actions::time_format::TimeFormat;
use gpui::*;
use std::{
    any::TypeId,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::{
    agent, catalog, compositor, dock, drawer_place, events, icons::Icons, launcher_client, notifications, quick_status,
    quick_timer, recorder, theme, ui::ClockDisplay, unlock,
};

/// A window of the shell's of which at most one is open: opening one closes
/// the one that was.
pub(crate) trait Popover: Render + Sized {
    /// Takes the popover's window down and frees the slot it held.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

/// Exclusive shell modal popovers coordinated so at most one is open at a time.
#[derive(Clone, Copy)]
pub(crate) struct ActivePopover {
    kind: TypeId,
    window: AnyWindowHandle,
    close: fn(AnyWindowHandle, &mut App) -> bool,
}

impl ActivePopover {
    pub(crate) fn new<V: Popover>(window: WindowHandle<V>) -> Self {
        Self {
            kind: TypeId::of::<V>(),
            window: window.into(),
            close: |window, cx| {
                window
                    .downcast::<V>()
                    .is_some_and(|window| window.update(cx, V::close).is_ok())
            },
        }
    }

    /// Whether the popover is a `V`.
    pub(crate) fn is<V: Popover>(self) -> bool {
        self.kind == TypeId::of::<V>()
    }

    /// The popover's window, if the popover is a `V`.
    pub(crate) fn window<V: Popover>(self) -> Option<WindowHandle<V>> {
        self.window.downcast()
    }

    /// Closes the popover window through its own view `close` method, returning
    /// `true` if the window handle was still live.
    pub(crate) fn close(self, cx: &mut App) -> bool {
        (self.close)(self.window, cx)
    }

    fn same_kind(self, other: Self) -> bool {
        self.kind == other.kind
    }
}

/// Closes an active popover slot without clearing it before the view's own
/// `close` runs (so views that guard their `open=false` log on the slot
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
pub(crate) fn close_active_popover(model: &Entity<Model>, cx: &mut App) {
    close_popover_slot(
        cx,
        |cx| model.read(cx).active_popover,
        ActivePopover::close,
        |popover, cx| clear_active_popover_if(model, |p| p.same_kind(popover), cx),
    );
}

/// Clears `active_popover` only when the stored handle still matches `predicate`.
pub(crate) fn clear_active_popover_if(
    model: &Entity<Model>,
    predicate: impl FnOnce(ActivePopover) -> bool,
    cx: &mut App,
) {
    model.update(cx, |m, cx| {
        if m.active_popover.is_some_and(predicate) {
            m.active_popover = None;
            m.dock_menu_for = None;
            cx.notify();
        }
    });
}

/// Tells what follows the Agent's surface that it moved or changed its
/// width.
pub(crate) fn agent_surface_moved(model: &Entity<Model>, cx: &mut App) {
    let moved = model.read(cx).agent_surface_moved;
    moved(model, cx);
}

/// A byte offset within one rendered segment of a selectable message scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SelectionPoint {
    pub(crate) segment: usize,
    pub(crate) offset: usize,
}

/// How drag-selection extends from the initial pointer press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SelectionGranularity {
    #[default]
    Char,
    Word,
    Segment,
}

/// Active text selection inside one message/turn scope of the thread view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadSelection {
    pub(crate) scope: String,
    pub(crate) anchor: SelectionPoint,
    pub(crate) head: SelectionPoint,
    pub(crate) granularity: SelectionGranularity,
    pub(crate) anchor_word: std::ops::Range<usize>,
    pub(crate) anchor_snippet: Option<String>,
    pub(crate) tail_snippet: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct QuoteAnchor {
    pub(crate) selection: ThreadSelection,
    pub(crate) viewport: Size<Pixels>,
    pub(crate) area: Bounds<Pixels>,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) source: Option<Bounds<Pixels>>,
}

#[derive(Clone, Debug)]
pub(crate) struct QuotePopoverState {
    pub(crate) resume_at: Option<Box<QuoteAnchor>>,
    pub(crate) target: Arc<str>,
    pub(crate) editing_id: Option<u64>,
    pub(crate) place: Option<crate::agent::quote_place::QuotePlace>,
    pub(crate) preview: String,
    pub(crate) markdown: String,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
}

pub(crate) struct Model {
    pub(crate) snapshot: compositor::Snapshot,
    focus_order: Vec<String>,
    pub(crate) displays: Vec<String>,
    pub(crate) preferences: theme::Preferences,
    pub(crate) themes: Option<theme::ThemeCatalog>,
    pub(crate) fonts: crowbar_ui::FontBook,
    pub(crate) appearance_revision: u64,
    pub(crate) trial_sequence: Option<u64>,
    pub(crate) cancellable_preview: bool,
    pub(crate) wallpaper: Option<crate::wallpaper::RenderedWallpaper>,
    pub(crate) wallpaper_info: Option<crowbar_theme::wallpaper::Info>,
    pub(crate) native: crate::wallpaper::native::Native,
    /// The lock screen's own picture and the header it should have, while it does not follow the desktop.
    pub(crate) lock_wallpaper: Option<crate::wallpaper::RenderedWallpaper>,
    pub(crate) lock_wallpaper_info: Option<crowbar_theme::wallpaper::Info>,
    pub(crate) lock_native: crate::wallpaper::native::Native,
    pub(crate) lock_faces: crate::wallpaper::faces::Faces,
    pub(crate) motion: motion::Motion,
    pub(crate) last_region: Option<crate::capture::LastRegion>,
    pub(crate) screenshots: crate::capture::Session,
    pub(crate) screenshot_editor: Option<AnyWindowHandle>,
    pub(crate) screenshot_notice: Option<AnyWindowHandle>,
    pub(crate) recording: recorder::Recording,
    pub(crate) quote_landing: Option<AnyWindowHandle>,
    pub(crate) pending_screenshot: Option<Task<()>>,
    pub(crate) active_popover: Option<ActivePopover>,
    /// The launcher's layer window, kept across closes so opening it again maps it without making a new one.
    pub(crate) launcher_window: Option<AnyWindowHandle>,
    pub(crate) launcher_history: launcher_client::usage::History,
    pub(crate) scripts: scripts::Scripts,
    pub(crate) updates_ready: u32,
    pub(crate) osd: Option<AnyWindowHandle>,
    pub(crate) quick_status: quick_status::QuickStatus,
    pub(crate) quick_requests: quick_status::DeviceRequests,
    pub(crate) osd_state: Option<quick_status::OsdState>,
    pub(crate) osd_seq: u64,
    /// An app's notifications, as cards, and the layer that draws them.
    pub(crate) notifications: notifications::Cards,
    pub(crate) notify_window: Option<(AnyWindowHandle, notifications::Place)>,
    /// The link to the person's notification service, if the shell has one.
    pub(crate) notify_link: Option<notifications::Link>,
    pub(crate) timer: quick_timer::QuickTimer,
    pub(crate) lock: Option<AnyWindowHandle>,
    /// The Agent's surface, while it is up.
    pub(crate) agent_window: Option<AnyWindowHandle>,
    pub(crate) hidden_drawer: Option<(String, AnyWindowHandle)>,
    pub(crate) drawer_quotes: Vec<(QuotePopoverState, AnyView)>,
    pub(crate) drawer_pointer_on_close: Option<(String, Point<Pixels>)>,
    /// Where the Agent's surface shows, and how wide.
    pub(crate) drawer_place: drawer_place::DrawerPlace,
    pub(crate) drawer_columns: drawer_place::DrawerColumns,
    /// What follows the Agent's surface when it moves or changes its width.
    pub(crate) agent_surface_moved: fn(&Entity<Model>, &mut App),
    /// Where the place is kept between one summon and the next.
    pub(crate) drawer_place_keeper: drawer_place::Keeper,
    /// True while a background poll of `drawer.json` is already running.
    pub(crate) drawer_place_polling: Arc<std::sync::atomic::AtomicBool>,
    /// The floating Agent mark shown over a fullscreen window.
    pub(crate) mark_overlay: Option<(AnyWindowHandle, String)>,
    /// Monotonic sequence number for clearing transient `share_take` highlights on the bar mark.
    pub(crate) share_take_seq: u64,
    /// Unified MVU controller for the Agent's surface and mark.
    pub(crate) agent: agent::AgentController,
    pub(crate) agent_tx: Option<agent::CommandSender>,
    pub(crate) agent_view: Arc<Mutex<agent::AgentViewSnapshot>>,
    pub(crate) apps: Vec<catalog::AppEntry>,
    pub(crate) software: launcher_client::Software,
    /// What the dock holds: the person's pins and the apps that run.
    pub(crate) dock: dock::Dock,
    /// Where the dock's pins are kept between one start and the next.
    pub(crate) dock_keeper: dock::Keeper,
    /// Apps started from the dock whose window has not come yet, each with
    /// when it was started and how many windows it had then.
    pub(crate) dock_launching: HashMap<String, (std::time::Instant, usize)>,
    pub(crate) dock_menu_for: Option<dock::Target>,
    pub(crate) dock_first: usize,
    /// The icons the apps' entries name, drawn by Base's launcher service.
    pub(crate) icons: Icons,
    pub(crate) window_icons: crate::icons::WindowIcons,
    pub(crate) tx: events::Sender,
    pub(crate) compositor: compositor::CompositorClient,
    pub(crate) launcher_client: launcher_client::LauncherClient,
    pub(crate) unlock_client: unlock::UnlockClient,
    pub(crate) time_format: TimeFormat,
    pub(crate) clock: String,
    pub(crate) lock_time: String,
    pub(crate) lock_date: String,
    pub(crate) person: String,
}

pub(crate) struct ModelInit {
    pub(crate) agent: agent::AgentController,
    pub(crate) agent_tx: Option<agent::CommandSender>,
    pub(crate) agent_view: Arc<Mutex<agent::AgentViewSnapshot>>,
    pub(crate) tx: events::Sender,
    pub(crate) compositor: compositor::CompositorClient,
    pub(crate) launcher_client: launcher_client::LauncherClient,
    pub(crate) unlock_client: unlock::UnlockClient,
    pub(crate) notify_link: Option<notifications::Link>,
    pub(crate) agent_surface_moved: fn(&Entity<Model>, &mut App),
    /// What the lock screen calls the person.
    pub(crate) person: String,
}

impl Model {
    /// The title of the thread the recording is for, unless it is the person's own.
    pub(crate) fn recorded_thread(&self) -> Option<String> {
        let thread = self.recording.flow.thread()?;
        Some(self.agent.target_label(thread))
    }

    /// The shell's state as it starts: nothing open, and the clock read once.
    pub(crate) fn new(init: ModelInit) -> Self {
        let time_format = TimeFormat::default();
        let now = ClockDisplay::now(time_format);
        Self {
            snapshot: Default::default(),
            focus_order: Vec::new(),
            displays: Vec::new(),
            wallpaper: None,
            wallpaper_info: None,
            native: crate::wallpaper::native::Native::new(),
            lock_wallpaper: None,
            lock_wallpaper_info: None,
            lock_native: crate::wallpaper::native::Native::new(),
            lock_faces: crate::wallpaper::faces::Faces::default(),
            motion: motion::Motion::default(),
            preferences: Default::default(),
            themes: None,
            fonts: crowbar_ui::FontBook::default(),
            appearance_revision: 0,
            trial_sequence: None,
            cancellable_preview: false,
            last_region: None,
            screenshots: Default::default(),
            screenshot_editor: None,
            screenshot_notice: None,
            recording: recorder::Recording::new(recorder::Client::disconnected()),
            quote_landing: None,
            pending_screenshot: None,
            active_popover: None,
            launcher_window: None,
            scripts: scripts::Scripts::default(),
            launcher_history: Default::default(),
            updates_ready: 0,
            osd: None,
            quick_status: quick_status::QuickStatus::default(),
            quick_requests: quick_status::DeviceRequests::default(),
            osd_state: None,
            osd_seq: 0,
            notifications: notifications::Cards::default(),
            notify_window: None,
            notify_link: init.notify_link,
            timer: quick_timer::QuickTimer::default(),
            lock: None,
            agent_window: None,
            hidden_drawer: None,
            drawer_quotes: Vec::new(),
            drawer_pointer_on_close: None,
            drawer_place: drawer_place::DrawerPlace::default(),
            drawer_columns: drawer_place::DrawerColumns::default(),
            agent_surface_moved: init.agent_surface_moved,
            drawer_place_keeper: drawer_place::Keeper::Nowhere,
            drawer_place_polling: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            mark_overlay: None,
            share_take_seq: 0,
            agent: init.agent,
            agent_tx: init.agent_tx,
            agent_view: init.agent_view,
            apps: catalog::discover(),
            software: Default::default(),
            dock: Default::default(),
            dock_keeper: Default::default(),
            dock_launching: HashMap::new(),
            dock_menu_for: None,
            dock_first: 0,
            icons: Default::default(),
            window_icons: crate::icons::WindowIcons::new(&init.compositor),
            tx: init.tx,
            compositor: init.compositor,
            launcher_client: init.launcher_client,
            unlock_client: init.unlock_client,
            time_format,
            clock: now.bar,
            lock_time: now.lock_time,
            lock_date: now.lock_date,
            person: init.person,
        }
    }

    pub(crate) fn update_snapshot(&mut self, snapshot: compositor::Snapshot) {
        let active = &snapshot.active.address;
        let live: std::collections::HashSet<_> = snapshot.clients.iter().map(|c| &c.address).collect();
        self.focus_order.retain(|id| id != active && live.contains(id));
        if !active.is_empty() && live.contains(active) {
            self.focus_order.push(active.clone());
        }
        self.snapshot = snapshot;
    }

    pub(crate) fn recent_window(&self, app: &catalog::AppEntry) -> Option<&compositor::Client> {
        self.snapshot
            .clients
            .iter()
            .filter(|c| dock::app_for(&self.dock.pins, &self.apps, c).is_some_and(|owner| owner.id == app.id))
            .max_by_key(|c| {
                (
                    c.address == self.snapshot.active.address,
                    self.focus_order.iter().position(|id| *id == c.address),
                )
            })
    }

    pub(crate) fn retired_preview(&self, cx: &App) -> bool {
        self.cancellable_preview
            && self
                .trial_sequence
                .is_some_and(|seq| !cx.global::<crate::theme_catalog::Recovery>().accepts_trial(seq, true))
    }

    pub(crate) fn committed_appearance(&self, cx: &App) -> crate::theme_catalog::Update {
        cx.global::<crate::theme_catalog::Recovery>().committed(
            self.appearance_revision,
            &self.preferences,
            self.themes.as_ref(),
        )
    }

    pub(crate) fn visuals(&self) -> crowbar_theme::style::StyleSettings {
        self.themes.as_ref().map_or_default(|catalog| catalog.active.visuals)
    }

    pub(crate) fn builtin_wallpaper(&self) -> theme::Wallpaper {
        self.themes
            .as_ref()
            .map_or_default(|catalog| catalog.active.builtin_wallpaper)
    }

    pub(crate) fn surface_style(&self) -> crowbar_theme::style::SurfaceStyle {
        self.palette().surface_style(self.visuals())
    }

    pub(crate) fn palette(&self) -> theme::Palette {
        self.themes.as_ref().map_or_else(theme::Palette::default, |t| {
            theme::Palette::from_active(&t.active, &self.fonts)
        })
    }

    /// The open popover's window, if the popover is a `V`.
    pub(crate) fn popover<V: Popover>(&self) -> Option<WindowHandle<V>> {
        self.active_popover.and_then(ActivePopover::window)
    }
}

#[cfg(test)]
mod tests {
    use super::close_popover_slot;

    #[test]
    fn close_popover_slot_keeps_slot_visible_during_view_close_and_clears_stale_handles() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Kind {
            Calendar,
            QuickSettings,
        }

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
