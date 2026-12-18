// SPDX-License-Identifier: MIT

mod browse;
mod input;
#[cfg(test)]
mod interaction_tests;
mod menu;
mod pictures;
#[cfg(test)]
mod tests;
mod view;

use self::{
    browse::{Browser, Choice, Filter},
    pictures::Pictures,
};
use crate::{
    launcher_client::{LauncherClient, THEME_STUDIO_DESKTOP, switcher::PendingPreview},
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    theme_catalog::{Preview, Recovery},
    ui::layer,
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{ConnectedTrial, ThemePreviewArgs},
};
use crowbar_protocol::launcher::{ThemeApplied, ThemeHint, TrialReview};
use crowbar_ui::{FocusPool, TextInput, TextInputEvent};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SwitcherControl {
    Themes,
    Wallpapers,
    More,
    Theme(String),
    Background(String),
    PreviousTheme,
    NextTheme,
    PreviousBackground,
    NextBackground,
    Filter(Filter),
    Clear,
    ShowAll,
    Favorite,
    Defaults,
    Follow,
    Customize,
    Keep,
    Cancel,
    CreateTheme,
}

struct Pending {
    choice: Choice,
    rapid: bool,
    preview: Preview,
    connection: PendingPreview,
    work: Option<Task<()>>,
}

struct Live {
    choice: Choice,
    preview: Arc<Preview>,
    rapid: bool,
    owner: Arc<ConnectedTrial>,
    visibility: Visibility,
}

enum Visibility {
    Waiting { _timeout: Task<()> },
    Shown,
}

impl Live {
    fn matches(&self, choice: &Choice) -> bool {
        if !self.preview.current() {
            return false;
        }
        self.choice == *choice
            || self.choice.index == choice.index
                && choice.background.is_some()
                && choice.background == self.owner.info().background
    }

    fn waiting(pending: Pending, owner: ConnectedTrial, w: &mut Window, cx: &mut Context<ThemeSwitcher>) -> Self {
        pending.connection.finish();
        let sequence = owner.info().sequence;
        let wait = Duration::from_secs(owner.info().expires_in_seconds.min(10));
        let timeout = cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(wait).await;
            let _ = view.update_in(cx, |this, w, cx| {
                let displayed = this.installed(cx).is_some();
                if let Some(live) = &mut this.live
                    && live.owner.info().sequence == sequence
                    && matches!(live.visibility, Visibility::Waiting { .. })
                {
                    if displayed {
                        live.visibility = Visibility::Shown;
                    } else {
                        this.end_preview(w, cx);
                    }
                    cx.notify();
                }
            });
        });
        Self {
            choice: pending.choice,
            preview: Arc::new(pending.preview),
            rapid: pending.rapid,
            owner: Arc::new(owner),
            visibility: Visibility::Waiting { _timeout: timeout },
        }
    }
}

enum Operation {
    Favorite(ThemeHint, bool),
    Follow { id: String, revision: u64, picture: String },
    Customize(Option<Arc<ConnectedTrial>>),
    Create,
    Keep(Arc<ConnectedTrial>),
}

impl Operation {
    fn execute(&self, client: &LauncherClient) -> anyhow::Result<Option<ThemeApplied>> {
        match self {
            Self::Favorite(hint, favorite) => client.favorite_theme(hint, *favorite)?,
            Self::Follow { id, revision, picture } => {
                return client.follow_theme_wallpaper(id, *revision, picture).map(Some);
            }
            Self::Customize(owner) => client.customize(owner.as_ref().map(|trial| trial.info().trial_id.clone()))?,
            Self::Create => client.launch_desktop_sync(THEME_STUDIO_DESKTOP)?,
            Self::Keep(owner) => return client.keep_preview(owner).map(Some),
        }
        Ok(None)
    }

    fn failure(&self) -> &'static str {
        match self {
            Self::Favorite(..) => "Could not update favorites. Try again.",
            Self::Follow { .. } => "Could not restore the theme wallpaper. Check the picture and try again.",
            Self::Customize(..) => "Could not open this choice in Appearance. Try again.",
            Self::Create => "Could not open Theme Studio. Try again.",
            Self::Keep(..) => "Could not confirm the save. Check the current theme and try again.",
        }
    }
}

pub(crate) struct ThemeSwitcher {
    model: Entity<Model>,
    browser: Browser,
    input: Entity<TextInput>,
    controls: FocusPool<SwitcherControl>,
    focus_visible: bool,
    pictures: Pictures,
    pending: Option<Pending>,
    last_move: Option<Instant>,
    live: Option<Live>,
    loading: Option<Task<()>>,
    busy: bool,
    initial_focus: bool,
    menu_open: bool,
    menu_focus: FocusHandle,
    menu_scroll: ScrollHandle,
    wheel_delta: f32,
    warning: Option<(u64, String)>,
    message: Option<String>,
    _input_events: Subscription,
}

impl Popover for ThemeSwitcher {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(w, cx);
        self.restore_desktop(cx);
    }
}

fn compact(w: &Window) -> bool {
    let size = w.viewport_size();
    (size.width > px(0.) && size.width < px(600.)) || (size.height > px(0.) && size.height < px(368.))
}

impl ThemeSwitcher {
    fn restore_desktop(&self, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| {
            if m.cancellable_preview {
                cx.emit(crate::model::motion::ReturnToSaved);
            }
        });
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.loading = None;
        self.live = None;
        self.pictures.clear(w);
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
        cx.refresh_windows();
    }

    pub(crate) fn rapid_preview(&self, saved: &crate::theme::Appearance) -> bool {
        let Some(sequence) = saved.trial_sequence else {
            return false;
        };
        if !saved.requires_receipt || self.browser.revision != saved.revision {
            return false;
        }
        self.live
            .as_ref()
            .is_some_and(|live| live.rapid && live.preview.matches(sequence))
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.rapid && pending.preview.matches(sequence))
    }

    fn backgrounds(&self) -> &[String] {
        let Some(index) = self.browser.index() else { return &[] };
        if self.browser.pin.is_some()
            || (self.browser.active != Some(index)
                && !self.live.as_ref().is_some_and(|v| v.choice.index == index)
                && !self.pending.as_ref().is_some_and(|v| v.choice.index == index))
        {
            return &[];
        }
        &self.browser.themes[index].backgrounds
    }

    fn can_follow(&self) -> bool {
        self.browser.pin.is_some()
            && self.browser.index().is_some()
            && self.live.is_none()
            && self.pending.is_none()
            && !self.busy
    }

    fn favorite_target(&self, w: &Window) -> Option<&ThemeHint> {
        let index = self.browser.index()?;
        if compact(w) && self.browser.wallpapers && self.can_follow() && self.browser.active != Some(index) {
            return None;
        }
        self.browser.hint(index)
    }

    fn keep_target(&self, w: &Window, cx: &App) -> Option<&Live> {
        let live = self.displayed(cx)?;
        if compact(w) {
            let choice = self.browser.cursor.as_ref()?;
            if !live.matches(choice)
                || self.browser.wallpapers
                    && !self.backgrounds().is_empty()
                    && self.browser.background(choice.index) != live.owner.info().background.as_deref()
            {
                return None;
            }
        }
        Some(live)
    }

    fn cursor_control(&self) -> Option<SwitcherControl> {
        let index = self.browser.index()?;
        if self.browser.wallpapers && self.can_follow() {
            return Some(SwitcherControl::Follow);
        }
        if self.browser.wallpapers
            && !self.backgrounds().is_empty()
            && let Some(name) = self.browser.background(index)
        {
            return Some(SwitcherControl::Background(name.into()));
        }
        Some(SwitcherControl::Theme(self.browser.themes[index].id.clone()))
    }

    fn cursor_focused(&self, w: &Window) -> bool {
        self.cursor_control()
            .and_then(|control| self.controls.get(&control))
            .is_some_and(|handle| handle.is_focused(w))
    }

    fn focus_cursor(&mut self, w: &mut Window, cx: &mut App) {
        let handle = match self.cursor_control() {
            Some(control) => self.controls.handle(control, cx),
            None => self.input.focus_handle(cx),
        };
        w.focus(&handle, cx);
    }

    fn filter(&mut self, filter: Filter, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.filter(
            filter,
            self.input.read(cx).text().into(),
            self.live.as_ref().map(|live| &live.choice),
        );
        self.focus_cursor(w, cx);
        cx.notify();
    }

    fn load_guide(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let client = self.model.read(cx).launcher_client.clone();
        self.loading = None;
        if self.browser.themes.is_empty() || !client.is_configured() {
            return;
        }
        let task = cx.background_executor().spawn(async move { client.browse_themes() });
        self.loading = Some(cx.spawn_in(w, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.loading = None;
                if !result.is_ok_and(|guide| this.browser.install(guide)) {
                    this.message = Some("Some designs are unavailable. Reopen Themes to refresh them.".into());
                }
                if this.browser.cursor.is_none() {
                    this.browser.reselect(this.live.as_ref().map(|live| &live.choice));
                    if this.browser.query.is_empty() && this.browser.cursor.is_some() {
                        this.focus_cursor(w, cx);
                    }
                }
                this.schedule_preview(w, cx);
                cx.notify();
            });
        }));
    }

    fn sync(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let displayed = self.installed(cx).is_some();
        if !self.busy && self.browser.changed(model) {
            let focused = self.cursor_focused(w)
                || self
                    .controls
                    .get(&SwitcherControl::Follow)
                    .is_some_and(|handle| handle.is_focused(w));
            self.pending = None;
            self.live = None;
            self.last_move = None;
            self.browser = Browser::new(model, self.browser.wallpapers);
            if self.browser.pin.is_some() {
                self.browser.wallpapers = false;
            }
            self.pictures.clear(w);
            self.input.update(cx, TextInput::clear);
            if self
                .warning
                .as_ref()
                .is_none_or(|(revision, _)| *revision != self.browser.revision)
            {
                self.warning = None;
                self.message = Some("The desktop changed. Review the current choice.".into());
            }
            self.restore_desktop(cx);
            self.load_guide(w, cx);
            if focused {
                self.focus_cursor(w, cx);
            }
        } else if let Some(live) = &mut self.live {
            if displayed {
                live.visibility = Visibility::Shown;
            } else if self.pending.is_none()
                && !self.busy
                && (!live.preview.current()
                    || !matches!(live.visibility, Visibility::Waiting { .. })
                    || model.trial_sequence.is_some_and(|seq| seq > live.owner.info().sequence))
            {
                self.end_preview(w, cx);
            }
        }
    }

    fn end_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let focused = self.cursor_focused(w);
        self.live = None;
        self.restore_desktop(cx);
        if self.pending.is_some() || self.busy {
            return;
        }
        self.browser.reselect(None);
        if self.backgrounds().is_empty() {
            self.browser.wallpapers = false;
        }
        if focused {
            self.focus_cursor(w, cx);
        }
        self.message = Some("Preview ended. Choose a theme to try it again.".into());
    }

    fn displayed(&self, cx: &App) -> Option<&Live> {
        if self.pending.is_some() {
            return None;
        }
        self.installed(cx)
    }

    fn installed(&self, cx: &App) -> Option<&Live> {
        let live = self.live.as_ref()?;
        let receipt = live.owner.info();
        let m = self.model.read(cx);
        let catalog = m.themes.as_ref()?;
        let pixels = m
            .wallpaper_info
            .as_ref()
            .is_none_or(|info| m.wallpaper.as_ref().is_some_and(|w| &w.info == info));
        (live.preview.current()
            && m.trial_sequence == Some(receipt.sequence)
            && m.appearance_revision == receipt.base_revision
            && catalog.active_in_catalog
            && catalog.active.theme_id == receipt.theme_id
            && catalog.active.background == receipt.background
            && (receipt.keeps_photo || m.preferences.studio || pixels))
            .then_some(live)
    }

    fn try_choice(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.browser.cursor = Some(choice.clone());
        self.focus_cursor(w, cx);
        cx.notify();
        if self.pending.as_ref().is_some_and(|pending| pending.choice == choice) {
            return;
        }
        let in_flight = self.pending.take().is_some_and(|pending| pending.connection.cancel());
        if in_flight {
            self.restore_desktop(cx);
        }
        self.message = None;
        self.warning = None;
        let now = cx.background_executor().now();
        let rapid = self
            .last_move
            .replace(now)
            .is_some_and(|last| now.duration_since(last) < crate::model::motion::FADE);
        if rapid {
            if let Some(live) = &mut self.live {
                live.rapid = true;
            }
            self.model.update(cx, |m, cx| {
                if m.motion.fading.is_some() {
                    cx.emit(crate::model::motion::InterruptFade);
                }
            });
        }
        if !in_flight && self.live.as_ref().is_some_and(|live| live.matches(&choice)) {
            return;
        }
        if self.browser.is_saved(&choice) && self.browser.active.is_some() {
            self.live = None;
            self.restore_desktop(cx);
            return;
        }
        self.pending = Some(Pending {
            choice,
            rapid,
            preview: cx.default_global::<Recovery>().preview(),
            connection: PendingPreview::default(),
            work: None,
        });
        self.schedule_preview(w, cx);
    }

    fn schedule_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = &mut self.pending else { return };
        if self.loading.is_some() || pending.work.is_some() {
            return;
        }
        pending.work = Some(cx.spawn_in(w, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(45)).await;
            let Ok(start) = this.update(cx, |this, cx| this.prepare_preview(cx)) else {
                return;
            };
            let Some(start) = start else {
                let _ = this.update(cx, |this, cx| {
                    let reconnected = this.pending.take().is_some_and(|pending| !pending.preview.current());
                    this.message = Some(if reconnected {
                        "The desktop reconnected. Choose a theme to preview it.".into()
                    } else {
                        "This design is unavailable. Reopen Themes and try again.".into()
                    });
                    cx.notify();
                });
                return;
            };
            let result = cx.background_executor().spawn(async move { start() }).await;
            let _ = this.update_in(cx, |this, w, cx| {
                let Some(pending) = this.pending.take() else { return };
                match result {
                    Ok(owner) if pending.preview.current() => {
                        this.live = Some(Live::waiting(pending, owner, w, cx));
                        this.message = None;
                    }
                    _ if !pending.preview.current() => {
                        this.restore_desktop(cx);
                        this.message = Some("The desktop reconnected. Choose a theme to preview it.".into());
                    }
                    Err(error)
                        if error
                            .downcast_ref::<ActionError>()
                            .is_some_and(|e| e.kind == ErrorKind::Conflict) =>
                    {
                        let model = this.model.read(cx);
                        this.message = Some(if model.trial_sequence.is_some() && !model.cancellable_preview {
                            "Finish the other desktop preview, then try again.".into()
                        } else {
                            "Reopen Themes to review the latest choices.".into()
                        });
                    }
                    _ => {
                        this.message = Some("Could not preview this choice. Check the design and its artwork.".into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn prepare_preview(
        &self,
        cx: &App,
    ) -> Option<impl FnOnce() -> anyhow::Result<ConnectedTrial> + Send + 'static + use<>> {
        let pending = self.pending.as_ref().filter(|p| p.preview.current())?;
        let choice = &pending.choice;
        let hint = self.browser.hint(choice.index)?;
        let args = ThemePreviewArgs {
            draft: None,
            id: hint.id.clone(),
            background: choice.background.clone(),
        };
        let digest = if self.browser.pin.is_some() {
            None
        } else {
            args.background
                .as_deref()
                .or(hint.background.as_deref())
                .and_then(|name| self.browser.key(choice.index, name))
                .and_then(|key| self.pictures.get(&key))
                .map(|tile| tile.digest)
        };
        let review = TrialReview {
            base_revision: self.browser.revision,
            design: hint.design,
            digest,
            wallpaper_only: self.browser.active == Some(choice.index) && args.background.is_some(),
        };
        let client = self.model.read(cx).launcher_client.clone();
        let start = pending.connection.start(client, args, review);
        let recorder = pending.preview.recorder();
        Some(move || {
            let owner = start(&|| recorder.active())?;
            recorder.record(owner.info().sequence);
            Ok(owner)
        })
    }

    fn operate(&mut self, action: Operation, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let handoff = match action {
            Operation::Keep(_) | Operation::Customize(Some(_)) => self.live.as_ref().map(|live| live.preview.clone()),
            _ => None,
        };
        self.busy = true;
        self.warning = None;
        self.message = None;
        cx.notify();
        let model = self.model.clone();
        let client = model.read(cx).launcher_client.clone();
        let work = cx.background_executor().spawn(async move {
            let result = action.execute(&client);
            (action, result)
        });
        cx.spawn_in(w, async move |view, cx| {
            let (action, result) = work.await;
            if let Some(preview) = handoff {
                model.update(cx, |m, cx| {
                    if m.cancellable_preview && m.trial_sequence.is_some_and(|seq| preview.matches(seq)) {
                        if result.is_ok() {
                            m.cancellable_preview = false;
                        } else {
                            drop(preview);
                            cx.emit(crate::model::motion::ReturnToSaved);
                        }
                    }
                });
            }
            let _ = view.update_in(cx, |this, w, cx| {
                this.busy = false;
                match (action, result) {
                    (action, Err(_)) => this.message = Some(action.failure().into()),
                    (Operation::Favorite(hint, favorite), Ok(_)) => {
                        this.browser.mark(&hint, favorite);
                        this.filter(this.browser.filter, w, cx);
                    }
                    (
                        _,
                        Ok(Some(ThemeApplied {
                            revision,
                            notice: Some(message),
                            ..
                        })),
                    ) => {
                        this.live = None;
                        this.warning = Some((revision, message));
                    }
                    (Operation::Keep(_) | Operation::Customize(Some(_)), Ok(_)) => return this.dismiss(w, cx),
                    (_, Ok(_)) => return this.close(w, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<ThemeSwitcher>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    show(model, false, cx);
}

pub(crate) fn open_backgrounds(model: Entity<Model>, cx: &mut App) {
    show(model, true, cx);
}

fn show(model: Entity<Model>, wallpapers: bool, cx: &mut App) {
    close_active_popover(&model, cx);
    let shared = model.clone();
    match cx.open_window(
        layer(
            "theme-switcher",
            Layer::Overlay,
            Anchor::all(),
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let input = cx.new(|cx| {
                TextInput::new("Search themes", 128, cx)
                    .with_aria_label("Search themes")
                    .with_style(crowbar_ui::TextInputStyle::Bare)
                    .with_line_height(20.)
                    .with_text_size(13.)
                    .with_submit_cancel_keys(false)
            });
            cx.new(|cx| {
                let subscription = cx.subscribe(&input, |this: &mut ThemeSwitcher, input, event, cx| {
                    if event == &TextInputEvent::Changed {
                        this.browser.filter(
                            this.browser.filter,
                            input.read(cx).text().into(),
                            this.live.as_ref().map(|live| &live.choice),
                        );
                        cx.notify();
                    }
                });
                let browser = Browser::new(shared.read(cx), wallpapers);
                let mut this = ThemeSwitcher {
                    model: shared,
                    browser,
                    input,
                    controls: FocusPool::new(),
                    focus_visible: false,
                    pictures: Pictures::default(),
                    pending: None,
                    last_move: None,
                    live: None,
                    loading: None,
                    busy: false,
                    initial_focus: true,
                    menu_open: false,
                    menu_focus: cx.focus_handle(),
                    menu_scroll: ScrollHandle::new(),
                    wheel_delta: 0.,
                    warning: None,
                    message: None,
                    _input_events: subscription,
                };
                this.focus_cursor(w, cx);
                this.load_guide(w, cx);
                this
            })
        },
    ) {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(w)));
            cx.refresh_windows();
            log::info!("SHELL theme-switcher open=true");
        }
        Err(e) => log::error!("Opening theme switcher: {e}"),
    }
}
