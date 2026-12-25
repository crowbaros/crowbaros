// SPDX-License-Identifier: MIT

mod guide;
mod view;

use super::{PageId, SettingsPage, common::scope_label};
use crate::{Settings, async_state::AsyncState, theme::Palette};
use crowbar_actions::{
    apps,
    fulcrum::FulcrumBridge,
    windows::{
        self, SocketWindows, WindowInfo, WindowsPort,
        placement::{
            self, AppRule, PlacementCaptureArgs, PlacementReport, PlacementResetArgs, PlacementSetArgs, WindowsPaths,
        },
    },
};
use crowbar_protocol::{
    settings::SettingsApp,
    settings_bridge::{AGENT_APP_ID, valid_app_id},
};
use crowbar_ui::Icon;
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Window, WindowHandle};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

type Target = Option<String>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Control {
    Guide(Target),
    Pick(Target),
    ApplySize(Target),
    AppDefault(String),
    Reset(Target),
    Add,
    App(String),
    Window(String),
    Back,
}

#[derive(Clone)]
enum Picker {
    Apps,
    Windows(Target),
}

enum Change {
    Set(PlacementSetArgs),
    Guide(Target, placement::Placement),
    Capture(PlacementCaptureArgs),
    Reset(PlacementResetArgs),
}

#[derive(Clone)]
struct Backend {
    paths: WindowsPaths,
    bridge: Arc<dyn FulcrumBridge>,
    windows: Arc<dyn DesktopSource>,
}

impl Backend {
    fn save(&self, change: Change) -> Result<PlacementReport, String> {
        let bridge = self.bridge.as_ref();
        match change {
            Change::Set(args) => placement::set_with(&self.paths, &args, bridge),
            Change::Guide(app, frame) => placement::save_captured_with(&self.paths, app, frame, bridge),
            Change::Capture(args) => placement::capture_with(&self.paths, &args, self.windows.as_ref(), bridge),
            Change::Reset(args) => placement::reset_with(&self.paths, &args, bridge),
        }
        .map_err(|error| error.message)
    }
}

fn app_icon(id: &str) -> Option<Icon> {
    match id.to_ascii_lowercase().as_str() {
        "" => None,
        "foot" | "footclient" | "foot-server" | "com.mitchellh.ghostty" | "utilities-terminal" => Some(Icon::Terminal),
        "chromium" | "chromium-browser" | "firefox" | "web-browser" => Some(Icon::Browser),
        apps::WEBSITE_ICON => Some(Icon::Browser),
        "accessories-text-editor" => Some(Icon::Pencil),
        "accessories-calculator" => Some(Icon::Calculator),
        "system-file-manager" => Some(Icon::Folder),
        "utilities-system-monitor" => Some(Icon::Monitor),
        _ => Icon::native(&format!("{id}.desktop")),
    }
}

fn can_capture_open_window(target: &Target) -> bool {
    target.as_deref() != Some(AGENT_APP_ID)
}

struct AppLabel {
    name: String,
    icon: Icon,
}

#[derive(Default)]
struct Desktop {
    apps: BTreeMap<String, AppLabel>,
    open: Vec<WindowInfo>,
    usable: Option<(i32, i32)>,
    list_error: Option<String>,
}

pub(crate) trait DesktopSource: WindowsPort + Send + Sync {
    fn installed(&self) -> Vec<apps::DesktopEntry>;
    fn own(&self, app_id: &str) -> Result<Option<WindowInfo>, String>;
}

impl DesktopSource for SocketWindows {
    fn own(&self, app_id: &str) -> Result<Option<WindowInfo>, String> {
        self.own_window(app_id).map_err(|error| error.message)
    }

    fn installed(&self) -> Vec<apps::DesktopEntry> {
        apps::discover_personal_and_system(
            apps::personal_application_dir().as_deref(),
            &apps::system_application_dirs(),
            &apps::current_locale(),
            apps::is_executable,
        )
    }
}

impl Desktop {
    fn app_labels(entries: Vec<apps::DesktopEntry>, known: BTreeSet<String>) -> BTreeMap<String, AppLabel> {
        let mut labels = BTreeMap::new();
        for entry in entries {
            let id = entry.id.strip_suffix(".desktop").unwrap_or(&entry.id);
            let label = |app: &str| AppLabel {
                name: entry.name.clone(),
                icon: [app, id, &entry.icon_name]
                    .into_iter()
                    .find_map(app_icon)
                    .unwrap_or(Icon::Application),
            };
            let mut matched = false;
            for app in known
                .iter()
                .filter(|app| apps::matches_app_id(&entry.id, &entry.wm_class, app))
            {
                matched = true;
                if app == id {
                    labels.insert(app.clone(), label(app));
                } else {
                    labels.entry(app.clone()).or_insert_with(|| label(app));
                }
            }
            if !matched
                && let Some(id) = [id, entry.wm_class.as_str()]
                    .into_iter()
                    .find(|id| valid_app_id(id) && !placement::is_guide(id))
            {
                labels.entry(id.to_owned()).or_insert_with(|| label(id));
            }
        }
        for app in known {
            labels.entry(app.clone()).or_insert_with(|| AppLabel {
                icon: app_icon(&app).unwrap_or(Icon::Application),
                name: app,
            });
        }
        labels.insert(
            AGENT_APP_ID.to_owned(),
            AppLabel {
                name: "Lever".into(),
                icon: Icon::PanelRight,
            },
        );
        labels
    }

    fn load(windows: &dyn DesktopSource, report: Option<&PlacementReport>) -> Self {
        let mut desktop = Self::default();
        let mut known: BTreeSet<_> = report
            .into_iter()
            .flat_map(|r| r.settings.apps.keys().cloned())
            .collect();
        match windows::list(windows) {
            Ok(list) => {
                for window in list.windows.into_iter().rev() {
                    if placement::is_guide(&window.app_id) || window.workspace == windows::AGENT_WORKSPACE {
                        continue;
                    }
                    if valid_app_id(&window.app_id) {
                        known.insert(window.app_id.clone());
                    }
                    if placement::captured(&window).is_ok() {
                        desktop.open.push(window);
                    }
                }
            }
            Err(error) => desktop.list_error = Some(error.message),
        }
        desktop.apps = Self::app_labels(windows.installed(), known);
        desktop.usable = windows
            .own(SettingsApp::StudioSettings.app_id())
            .ok()
            .flatten()
            .and_then(|win| win.geometry)
            .map(|g| (g.usable_width, g.usable_height));
        desktop
    }

    fn name<'a>(&'a self, app: &'a str) -> &'a str {
        self.apps.get(app).map_or(app, |label| &label.name)
    }

    fn icon(&self, app: &str) -> Icon {
        self.apps.get(app).map_or(Icon::Application, |label| label.icon)
    }
}

pub(crate) struct WindowsPage {
    backend: Backend,
    state: AsyncState<PlacementReport>,
    desktop: Desktop,
    picker: Option<Picker>,
    adding: Option<String>,
    paused: HashMap<String, placement::Placement>,
    focus: HashMap<Control, FocusHandle>,
    order: Vec<Control>,
    restore: Option<Control>,
    guide: Option<WindowHandle<guide::Guide>>,
    _activation: gpui::Subscription,
}

impl WindowsPage {
    pub(crate) fn new(
        paths: WindowsPaths,
        bridge: Arc<dyn FulcrumBridge>,
        windows: Arc<dyn DesktopSource>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let activation = cx.observe_window_activation(window, |this, w, cx| {
            let page = &mut this.pages.windows;
            if w.is_window_active() && this.page == PageId::Windows && page.picker.is_none() && page.can_refresh() {
                page.refresh(cx);
            }
        });
        Self {
            _activation: activation,
            backend: Backend { paths, bridge, windows },
            state: AsyncState::new(),
            desktop: Desktop::default(),
            picker: None,
            adding: None,
            paused: HashMap::new(),
            focus: HashMap::new(),
            order: Vec::new(),
            restore: None,
            guide: None,
        }
    }

    fn targets(&self) -> impl Iterator<Item = String> + '_ {
        let saved = self
            .state
            .value()
            .into_iter()
            .flat_map(|report| report.settings.apps.keys());
        self.adding
            .iter()
            .chain(saved.filter(|app| self.adding.as_ref() != Some(app)))
            .cloned()
    }

    fn controls(&self) -> Vec<Control> {
        let Some(report) = self.state.value() else {
            return Vec::new();
        };
        let mut order = Vec::new();
        match &self.picker {
            Some(Picker::Apps) => {
                let mut apps = self
                    .desktop
                    .apps
                    .iter()
                    .filter(|(id, _)| placement::supports_override(id) && !report.settings.apps.contains_key(*id))
                    .collect::<Vec<_>>();
                apps.sort_by_cached_key(|(_, label)| label.name.to_lowercase());
                order.extend(apps.into_iter().map(|(id, _)| Control::App(id.clone())));
                order.push(Control::Back);
            }
            Some(Picker::Windows(target)) => {
                order.extend(
                    self.desktop
                        .open
                        .iter()
                        .filter(|w| target.as_ref().is_none_or(|id| *id == w.app_id))
                        .map(|w| Control::Window(w.id.clone())),
                );
                order.push(Control::Back);
            }
            None => {
                order.extend([
                    Control::Guide(None),
                    Control::Pick(None),
                    Control::ApplySize(None),
                    Control::Reset(None),
                    Control::Add,
                ]);
                for app in self.targets() {
                    let target = Some(app.clone());
                    order.push(Control::Guide(target.clone()));
                    if can_capture_open_window(&target) {
                        order.push(Control::Pick(target.clone()));
                    }
                    order.extend([
                        Control::ApplySize(target.clone()),
                        Control::AppDefault(app),
                        Control::Reset(target),
                    ]);
                }
            }
        }
        order
    }

    fn enabled(&self, key: &Control) -> bool {
        let Some(report) = self.state.value() else { return false };
        if self.state.is_in_flight() || self.guide.is_some() {
            return matches!(key, Control::Back) && !self.state.busy;
        }
        match key {
            Control::ApplySize(app) => report.settings.placement(app.as_deref()).is_some(),
            Control::Reset(None) => report.settings.global.is_some(),
            Control::Add => report.settings.apps.len() < placement::MAX_APP_OVERRIDES,
            _ => true,
        }
    }

    pub(crate) fn focused_app(&self, w: &Window) -> Option<&str> {
        if self.state.is_in_flight() || self.guide.is_some() {
            return None;
        }
        let key = self.focus.iter().find(|(_, f)| f.is_focused(w))?.0;
        match key {
            Control::Guide(Some(app))
            | Control::Pick(Some(app))
            | Control::ApplySize(Some(app))
            | Control::AppDefault(app)
            | Control::Reset(Some(app)) => Some(self.desktop.name(app)),
            _ => None,
        }
    }

    fn move_focus(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Settings>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let stops = self
            .order
            .iter()
            .filter(|key| self.enabled(key))
            .filter_map(|key| self.focus.get(key))
            .collect::<Vec<_>>();
        let Some(index) = stops.iter().position(|focus| focus.is_focused(w)) else {
            return;
        };
        let next = match event.keystroke.key.as_str() {
            "up" | "left" => index.saturating_sub(1),
            "down" | "right" => (index + 1).min(stops.len() - 1),
            "home" => 0,
            "end" => stops.len() - 1,
            _ => return,
        };
        w.focus(stops[next], cx);
        self.clear_transient_status();
        cx.stop_propagation();
        cx.notify();
    }

    fn dismiss(&mut self) -> bool {
        self.restore = match self.picker.take() {
            Some(Picker::Apps) => Some(Control::Add),
            Some(Picker::Windows(app)) => Some(Control::Pick(app)),
            None if self.adding.take().is_some() => Some(Control::Add),
            None => return false,
        };
        true
    }

    fn activate(&mut self, key: Control, p: Palette, w: &mut Window, cx: &mut Context<Settings>) {
        if !self.enabled(&key) {
            return;
        }
        if let Some(focus) = self.focus.get(&key) {
            w.focus(focus, cx);
        }
        let Some(report) = self.state.value() else { return };
        match key {
            Control::Guide(app) => self.show_guide(app, p, w, cx),
            Control::Add | Control::Pick(_) => {
                self.picker = Some(if let Control::Pick(app) = key {
                    Picker::Windows(app)
                } else {
                    Picker::Apps
                });
                self.refresh(cx);
            }
            Control::App(app) => {
                self.picker = None;
                self.edit_app(app);
            }
            Control::Window(window) => {
                let Some(Picker::Windows(app_id)) = self.picker.clone() else {
                    return;
                };
                self.save(Change::Capture(PlacementCaptureArgs { window, app_id }), cx);
            }
            Control::ApplySize(app_id) => {
                let Some(saved) = report.settings.placement(app_id.as_deref()) else {
                    return;
                };
                self.save(
                    Change::Set(PlacementSetArgs {
                        app_id,
                        apply_size: Some(!saved.apply_size),
                        ..Default::default()
                    }),
                    cx,
                );
            }
            Control::AppDefault(app) => {
                if report.settings.apps.get(&app) == Some(&AppRule::AppDefault {}) {
                    if let Some(saved) = self.paused.get(&app).copied() {
                        self.save(Change::Set(PlacementSetArgs::custom(Some(app), saved)), cx);
                    } else {
                        let reset = PlacementResetArgs {
                            app_id: Some(app.clone()),
                            all: false,
                        };
                        self.save_then_edit(Change::Reset(reset), Some(app), cx);
                    }
                } else {
                    if let Some(saved) = report.settings.placement(Some(&app)) {
                        self.paused.insert(app.clone(), saved);
                    }
                    self.save(
                        Change::Set(PlacementSetArgs {
                            app_id: Some(app),
                            mode: Some("app_default".into()),
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            }
            Control::Reset(app_id) => {
                if app_id.is_some() && self.adding == app_id {
                    self.dismiss();
                } else {
                    self.save(Change::Reset(PlacementResetArgs { app_id, all: false }), cx);
                }
            }
            Control::Back => {
                self.dismiss();
            }
        }
        cx.notify();
    }

    fn edit_app(&mut self, app: String) {
        self.adding = Some(app.clone());
        self.restore = Some(Control::Guide(Some(app)));
    }

    fn sync_overrides(&mut self, report: &PlacementReport) {
        self.paused
            .retain(|app, _| report.settings.apps.get(app) == Some(&AppRule::AppDefault {}));
        if self
            .adding
            .as_ref()
            .is_some_and(|app| report.settings.apps.contains_key(app))
        {
            self.adding = None;
        }
    }

    fn saved(&mut self, report: PlacementReport) {
        if let Some(Picker::Windows(app)) = self.picker.take() {
            self.restore = Some(Control::Pick(app));
        }
        self.sync_overrides(&report);
        self.state.finish_mutation_ok(report, "Window placement saved.");
    }

    fn save(&mut self, change: Change, cx: &mut Context<Settings>) {
        self.save_then_edit(change, None, cx);
    }

    fn save_then_edit(&mut self, change: Change, edit: Target, cx: &mut Context<Settings>) {
        if !self.state.begin_mutation("Saving window placement…") {
            return;
        }
        let backend = self.backend.clone();
        let task = cx.background_executor().spawn(async move { backend.save(change) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.windows;
                match result {
                    Ok(report) => {
                        page.saved(report);
                        if this.page == PageId::Windows
                            && let Some(app) = edit
                        {
                            page.edit_app(app);
                        }
                    }
                    Err(error) => page.state.finish_mutation_err(error, "Placement could not be saved."),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl SettingsPage for WindowsPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.refresh(cx);
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.dismiss_guide(cx);
        self.picker = None;
        self.adding = None;
        self.paused.clear();
        self.restore = None;
    }

    fn cancel_escape(&mut self, _: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.state.busy || !self.dismiss() {
            return false;
        }
        cx.notify();
        true
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.sync_guide_palette(p, cx);
        let old = self
            .focus
            .iter()
            .find(|(_, f)| f.is_focused(window))
            .map(|(key, _)| key.clone());
        self.order = self.controls();
        let mut previous = std::mem::take(&mut self.focus);
        for key in &self.order {
            let focus = previous
                .remove(key)
                .unwrap_or_else(|| cx.focus_handle())
                .tab_stop(self.enabled(key));
            self.focus.insert(key.clone(), focus);
        }
        if let Some(key) = self.restore.take() {
            window.focus(self.focus.get(&key).unwrap_or(fallback), cx);
        } else if let Some(key) = old
            && !self.state.is_in_flight()
            && self.guide.is_none()
            && (!self.focus.contains_key(&key) || !self.enabled(&key))
        {
            let next = if matches!(key, Control::Reset(None) | Control::ApplySize(None)) {
                Control::Guide(None)
            } else {
                Control::Add
            };
            window.focus(self.focus.get(&next).unwrap_or(fallback), cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if self.guide.is_some() || !self.state.begin_refresh() {
            return false;
        }
        let backend = self.backend.clone();
        let executor = cx.background_executor().clone();
        let task = cx.background_executor().spawn(async move {
            let report = placement::get_with(&backend.paths, backend.bridge.as_ref()).map_err(|error| error.message);
            let mut desktop = Desktop::load(backend.windows.as_ref(), report.as_ref().ok());
            if desktop.usable.is_none()
                && desktop.list_error.is_none()
                && report.as_ref().is_ok_and(|report| report.live)
            {
                for delay in [80, 160, 320] {
                    executor.timer(std::time::Duration::from_millis(delay)).await;
                    if let Ok(Some(window)) = backend.windows.own(SettingsApp::StudioSettings.app_id())
                        && let Some(geometry) = window.geometry
                    {
                        desktop.usable = Some((geometry.usable_width, geometry.usable_height));
                        break;
                    }
                }
            }
            (report, desktop)
        });
        cx.spawn(async move |this, cx| {
            let (report, desktop) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.windows;
                page.desktop = desktop;
                match report {
                    Ok(report) => {
                        log::info!("STUDIO event=windows-loaded live={}", report.live);
                        page.sync_overrides(&report);
                        page.state.finish_ready(report);
                    }
                    Err(error) => page.state.finish_load_failed(error),
                }
                if page.picker.is_some() {
                    page.restore = page.controls().into_iter().next();
                    this.navigation.reveal = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.can_refresh() && self.guide.is_none()
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn keep_focus_on_refresh(&self, w: &Window) -> bool {
        self.focus.values().any(|f| f.is_focused(w))
    }

    fn footer_status(&self) -> String {
        if self.state.is_loading() {
            "Reading window placement…".into()
        } else if self.state.busy {
            "Saving window placement…".into()
        } else if self.guide.is_some() {
            "Move and resize the guide window.".into()
        } else if !self.state.status.is_empty() {
            self.state.status.clone()
        } else if let Some(report) = self.state.value() {
            scope_label(report.live).into()
        } else {
            "Window placement unavailable".into()
        }
    }

    fn error(&self) -> Option<String> {
        self.state.error().map(str::to_owned)
    }

    fn clear_transient_status(&mut self) {
        if !self.state.is_in_flight() {
            self.state.status.clear();
        }
    }

    fn render(&self, p: Palette, w: &Window, cx: &Context<Settings>) -> Div {
        view::render(self, p, w, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_shipped_terminals_share_the_terminal_symbol() {
        for id in ["foot", "footclient", "foot-server"] {
            assert_eq!(app_icon(id), Some(Icon::Terminal), "{id}");
        }
        assert_eq!(app_icon(apps::WEBSITE_ICON), Some(Icon::Browser));
    }

    #[test]
    fn observed_apps_keep_their_desktop_symbol_and_unknown_apps_have_a_fallback() {
        let text = "[Desktop Entry]\nType=Application\nName=Writer\nExec=writer\nIcon=accessories-text-editor\nStartupWMClass=Writer\n";
        let entry = crowbar_actions::apps::parse_desktop_entry(
            "org.example.Writer.desktop".into(),
            "writer".into(),
            text,
            "en",
        )
        .unwrap();
        let known = ["Writer".into(), "Foot".into(), "Firefox".into(), "Unlisted".into()];
        let labels = Desktop::app_labels(vec![entry], known.into());
        assert_eq!(labels["Writer"].icon, Icon::Pencil);
        assert_eq!(labels["Foot"].icon, Icon::Terminal);
        assert_eq!(labels["Firefox"].icon, Icon::Browser);
        assert_eq!(labels["Unlisted"].icon, Icon::Application);
    }
}
