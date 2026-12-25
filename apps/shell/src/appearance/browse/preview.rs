// SPDX-License-Identifier: MIT

use super::{Browser, Choice};
use crate::{
    compositor::CompositorClient,
    launcher_client::{
        LauncherClient,
        switcher::{PendingPreview, PictureKey},
    },
    theme_catalog::{Preview, Recovery},
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{ConnectedTrial, ThemePreviewArgs},
};
use crowbar_protocol::launcher::{ThemeApplied, TrialReview};
use gpui::{App, Context, Task, Window};
use std::{sync::Arc, time::Duration};

pub(crate) trait ThemeView: Sized + 'static {
    fn browser(&mut self) -> &mut Browser;
    fn guide_loaded(&mut self, w: &mut Window, cx: &mut Context<Self>);
    fn preview_ended(&mut self, w: &mut Window, cx: &mut Context<Self>);
    fn finished(&mut self, action: Operation, w: &mut Window, cx: &mut Context<Self>);
    fn prepare_preview(&self, cx: &App) -> Option<Start>;
}

pub(crate) type Start = Box<dyn FnOnce() -> anyhow::Result<ConnectedTrial> + Send>;

pub(crate) struct Pending {
    pub choice: Choice,
    rapid: bool,
    preview: Preview,
    connection: PendingPreview,
    work: Option<Task<()>>,
}

pub(crate) struct Live {
    pub choice: Choice,
    preview: Arc<Preview>,
    rapid: bool,
    pub owner: Arc<ConnectedTrial>,
    visibility: Visibility,
}

enum Visibility {
    Waiting { _timeout: Task<()> },
    Shown,
}

impl Live {
    pub(crate) fn matches(&self, choice: &Choice) -> bool {
        if !self.preview.current() {
            return false;
        }
        self.choice == *choice
            || self.choice.index == choice.index
                && choice.background.is_some()
                && choice.background == self.owner.info().background
    }

    fn waiting<V: ThemeView>(pending: Pending, owner: ConnectedTrial, w: &mut Window, cx: &mut Context<V>) -> Self {
        pending.connection.finish();
        let sequence = owner.info().sequence;
        let wait = Duration::from_secs(owner.info().expires_in_seconds.min(10));
        let timeout = cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(wait).await;
            let _ = view.update_in(cx, |this, w, cx| {
                let browser = this.browser();
                let displayed = browser.installed(cx).is_some();
                if let Some(live) = &mut browser.live
                    && live.owner.info().sequence == sequence
                    && matches!(live.visibility, Visibility::Waiting { .. })
                {
                    if displayed {
                        live.visibility = Visibility::Shown;
                    } else {
                        browser.end_preview(cx);
                        this.preview_ended(w, cx);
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

pub(crate) enum Operation {
    Favorite(String, bool),
    Follow {
        id: String,
        revision: u64,
        picture: Option<String>,
    },
    ThemeStudio(Option<String>),
    Keep(Arc<ConnectedTrial>),
}

impl Operation {
    fn execute(&self, client: &LauncherClient, compositor: &CompositorClient) -> anyhow::Result<Option<ThemeApplied>> {
        match self {
            Self::Favorite(id, favorite) => client.favorite_theme(id, *favorite)?,
            Self::Follow { id, revision, picture } => {
                return client
                    .follow_theme_wallpaper(id, *revision, picture.as_deref())
                    .map(Some);
            }
            Self::ThemeStudio(id) => client.launch_theme_studio(id.as_deref(), compositor)?,
            Self::Keep(owner) => return client.keep_preview(owner).map(Some),
        }
        Ok(None)
    }

    fn failure(&self) -> &'static str {
        match self {
            Self::Favorite(..) => "Could not update favorites. Try again.",
            Self::Follow { .. } => "Could not restore the theme wallpaper. Check the picture and try again.",
            Self::ThemeStudio(..) => "Could not open Theme Studio. Try again.",
            Self::Keep(..) => "Could not confirm the save. Check the current theme and try again.",
        }
    }
}

impl Browser {
    pub(crate) fn refresh(&mut self, cx: &mut App) {
        self.cancel(cx);
        let warning = self.warning.take();
        let next = Self::new(self.model.clone(), self.wallpapers, cx);
        let previous = std::mem::replace(self, next);
        self.filter = previous.filter;
        self.tone = previous.tone;
        self.query = previous.query;
        self.adopt(&previous.hints.into_iter().flatten().collect::<Vec<_>>());
        self.reselect();
        self.warning = warning.filter(|(revision, _)| *revision == self.revision);
        if self.warning.is_none() {
            self.message = Some("The desktop changed. Review the current choice.".into());
        }
    }

    pub(crate) fn end_session(&mut self) {
        self.session = std::rc::Rc::default();
        self.busy = false;
        self.saving = false;
        self.loading = None;
    }

    pub(crate) fn cancel(&mut self, cx: &mut App) {
        self.pending = None;
        self.live = None;
        self.last_move = None;
        self.restore_desktop(cx);
    }

    fn restore_desktop(&self, cx: &mut App) {
        self.model.update(cx, |m, cx| {
            if m.cancellable_preview {
                cx.emit(crate::model::motion::ReturnToSaved);
            }
        });
    }

    pub(crate) fn rapid_preview(&self, saved: &crate::theme::Appearance) -> bool {
        let Some(sequence) = saved.trial_sequence else {
            return false;
        };
        if !saved.requires_receipt || self.revision != saved.revision {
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

    pub(crate) fn load_guide<V: ThemeView>(&mut self, w: &mut Window, cx: &mut Context<V>) {
        let client = self.model.read(cx).launcher_client.clone();
        self.loading = None;
        if self.themes.is_empty() || !client.is_configured() {
            return;
        }
        let task = cx.background_executor().spawn(async move { client.browse_themes() });
        self.loading = Some(cx.spawn_in(w, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, w, cx| {
                let browser = this.browser();
                browser.loading = None;
                if !result.is_ok_and(|guide| browser.install(guide)) {
                    browser.message = Some("Some designs are unavailable. Reopen Themes to refresh them.".into());
                }
                this.guide_loaded(w, cx);
                this.browser().schedule_preview(w, cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn sync_preview(&mut self, cx: &mut App) -> bool {
        let displayed = self.installed(cx).is_some();
        let model = self.model.read(cx);
        if let Some(live) = &mut self.live {
            if displayed {
                live.visibility = Visibility::Shown;
            } else if self.pending.is_none()
                && !self.busy
                && (!live.preview.current()
                    || !matches!(live.visibility, Visibility::Waiting { .. })
                    || model.trial_sequence.is_some_and(|seq| seq > live.owner.info().sequence))
            {
                self.end_preview(cx);
                return true;
            }
        }
        false
    }

    fn end_preview(&mut self, cx: &mut App) {
        self.live = None;
        self.restore_desktop(cx);
        if self.pending.is_none() && !self.busy {
            self.message = Some("Preview ended. Choose a theme to try it again.".into());
        }
    }

    pub(crate) fn displayed(&self, cx: &App) -> Option<&Live> {
        if self.saving {
            return self.live.as_ref();
        }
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
            && (receipt.keeps_photo || pixels))
            .then_some(live)
    }

    pub(crate) fn preview<V: ThemeView>(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<V>) {
        if self.busy {
            return;
        }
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
        if self.is_saved(&choice) && self.active.is_some() {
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

    fn schedule_preview<V: ThemeView>(&mut self, w: &mut Window, cx: &mut Context<V>) {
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
                    let this = this.browser();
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
                let this = this.browser();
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

    pub(crate) fn prepare_preview(
        &self,
        cx: &App,
        digest: impl FnOnce(&PictureKey) -> Option<[u8; 32]>,
    ) -> Option<Start> {
        let pending = self.pending.as_ref().filter(|p| p.preview.current())?;
        let choice = &pending.choice;
        let hint = self.hint(choice.index)?;
        let args = ThemePreviewArgs {
            id: hint.id.clone(),
            background: choice.background.clone(),
        };
        let digest = if self.pin.is_some() {
            None
        } else {
            args.background
                .as_deref()
                .or(hint.background.as_deref())
                .and_then(|name| self.key(choice.index, name))
                .and_then(|key| digest(&key))
        };
        let review = TrialReview {
            base_revision: self.revision,
            design: hint.design,
            digest,
            wallpaper_only: self.active == Some(choice.index) && args.background.is_some(),
        };
        let client = self.model.read(cx).launcher_client.clone();
        let start = pending.connection.start(client, args, review);
        let recorder = pending.preview.recorder();
        Some(Box::new(move || {
            let owner = start(&|| recorder.active())?;
            recorder.record(owner.info().sequence);
            Ok(owner)
        }))
    }

    pub(crate) fn operate<V: ThemeView>(&mut self, action: Operation, w: &mut Window, cx: &mut Context<V>) {
        if self.busy {
            return;
        }
        let kept = match &action {
            Operation::Keep(owner) => {
                let Some(live) = self.displayed(cx).filter(|live| Arc::ptr_eq(&live.owner, owner)) else {
                    return;
                };
                Some(live.preview.clone())
            }
            Operation::ThemeStudio(_) => {
                self.cancel(cx);
                None
            }
            _ => None,
        };
        let session = std::rc::Rc::downgrade(&self.session);
        self.busy = true;
        self.saving = kept.is_some();
        self.warning = None;
        self.message = None;
        cx.notify();
        let model = self.model.clone();
        let client = model.read(cx).launcher_client.clone();
        let compositor = model.read(cx).compositor.clone();
        let work = cx.background_executor().spawn(async move {
            let result = if kept.as_ref().is_some_and(|preview| !preview.current()) {
                Err(anyhow::anyhow!("Preview ended"))
            } else {
                action.execute(&client, &compositor)
            };
            (action, result, kept)
        });
        cx.spawn_in(w, async move |view, cx| {
            let (action, result, kept) = work.await;
            if let Some(preview) = kept {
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
                let browser = this.browser();
                if session.upgrade().is_none() {
                    return;
                }
                browser.busy = false;
                browser.saving = false;
                match (action, result) {
                    (action, Err(_)) => browser.message = Some(action.failure().into()),
                    (
                        _,
                        Ok(Some(ThemeApplied {
                            revision,
                            notice: Some(message),
                            ..
                        })),
                    ) => {
                        browser.live = None;
                        browser.warning = Some((revision, message));
                    }
                    (action, Ok(_)) => {
                        match &action {
                            Operation::Favorite(id, favorite) => browser.mark(id, *favorite),
                            Operation::Keep(_) => browser.live = None,
                            _ => {}
                        }
                        this.finished(action, w, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
