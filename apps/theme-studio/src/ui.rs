// SPDX-License-Identifier: MIT
mod artwork;
mod colors;
mod compare;
mod editor;
mod export;
mod generation;
mod import;
mod library;
mod review;
#[cfg(test)]
mod tests;
mod versions;
mod wallpapers;
mod work;

use artwork::Artwork;
use colors::Command as ColorCommand;
use compare::Command as CompareCommand;
use crowbar_actions::appearance::drafts::{Draft, PictureUse as Pick};
use crowbar_actions::appearance::{
    AppearancePaths, LiveEdit, LivePreview,
    drafts::{self, PICTURE_LIMIT},
};
use crowbar_theme::{
    Appearance, ThemeColors,
    accessibility::{ContrastMode, DisplayColors},
    extract::Study,
    personalization::{Accent, Field, Source},
    preferences::AppearancePreferences,
};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, ColorPick, DraftGuard, FocusPool, UiPalette, WindowControlFocus, action_button,
    bootstrap_component_app, watch_component_theme,
};
use export::Command as ExportCommand;
use gpui::{actions, prelude::*, *};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};
use import::Command as ImportCommand;
use library::Library;
use std::{path::PathBuf, sync::Arc};
use wallpapers::Command as ArtCommand;
use work::{Decision, Job, Outcome, Proceed};

actions!(
    studio,
    [
        Quit,
        Tab,
        BackTab,
        CancelClose,
        FullScreen,
        ChooseImage,
        ImportPalette,
        AddImage,
        MakeWallpaper,
        CheckArtwork,
        InstallTheme,
        ThemeVersions,
        UseWallpaper,
        EditColors,
        CompareDrafts,
        TryDraft,
        UndoColor,
        RedoColor,
        BrowseColors,
        SaveDraft,
        SaveTheme,
        ExportTheme,
        ToggleMode,
        RefreshThemes,
        StartBlank,
        Duplicate,
        Suggest,
        ApplyDraft,
        BrowseDrafts,
        BrowseThemes,
        Natural,
        Muted,
        Vivid,
        Monochrome
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Themes,
    Drafts,
}

#[derive(Clone)]
enum Start {
    Blank,
    LocalWallpaper,
    Import,
    Duplicate(String),
    Open(String),
}

#[derive(Clone)]
enum Action {
    Close,
    KeepEditing,
    Discard,
    Refresh,
    Install,
    Version(versions::Command),
    Review,
    StepTheme(bool),
    Browse(Section),
    Back,
    Start(Start),
    Import(ImportCommand),
    Suggest,
    Dismiss,
    CheckArtwork,
    DiscardArtwork,
    ReviewDraft,
    Apply(String),
    Delete(String),
    ConfirmDecision,
    Choose(Pick),
    Show(usize),
    CancelDecision,
    Save,
    EditCopy,
    NameTheme,
    CreateTheme,
    CancelTheme,
    Mode(Appearance),
    Study(Study),
    Accent(Accent),
    Color(ColorCommand),
    Compare(CompareCommand),
    Artwork(ArtCommand),
    Export(ExportCommand),
    Generation(generation::Command),
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum StudioControl {
    Extract,
    Import,
    ImportChoice(ImportCommand),
    AddBackground,
    Mode(Appearance),
    Study(Study),
    Refresh,
    Install,
    Version(versions::Command),
    Review,
    StepTheme(bool),
    DraftAction,
    CreateTheme,
    CancelTheme,
    KeepEditing,
    DiscardClose,
    Accent(u32),
    Color(ColorCommand),
    Compare(CompareCommand),
    Artwork(ArtCommand),
    Export(ExportCommand),
    Generation(generation::Command),
    Library,
    Section(Section),
    Row(Section, String),
    Suggestion(usize),
    Duplicate,
    Suggest,
    Dismiss,
    CheckArtwork,
    DiscardArtwork,
    ApplyDraft,
    Apply,
    Delete,
    Blank,
    RemoveBackground,
    Wallpaper(usize),
    CancelDecision,
    ConfirmDecision,
}

fn swatches(p: UiPalette, c: &crowbar_theme::ThemeColors, width: f32, height: f32) -> Div {
    div().flex().gap(px(4.)).children(
        [c.canvas, c.surface, c.text, c.accent, c.danger, c.success]
            .into_iter()
            .map(|color| {
                crowbar_ui::compact::color_sample(p, color)
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(3.))
            }),
    )
}

#[derive(Clone, Copy)]
struct Samples {
    studio: bool,
    locked: Option<Accent>,
}

impl Samples {
    fn display(self, palette: UiPalette, tone: Appearance, colors: &ThemeColors) -> DisplayColors {
        AppearancePreferences {
            studio: self.studio,
            high_contrast: palette.contrast == ContrastMode::High,
            ..Default::default()
        }
        .display_colors(
            tone,
            colors,
            Field {
                locked: self.locked,
                ..Default::default()
            },
        )
    }

    fn draft(self, palette: UiPalette, draft: &Draft) -> DisplayColors {
        self.display(palette, draft.variant, &draft.colors())
    }

    fn notice(self, contrast: ContrastMode) -> Option<&'static str> {
        contrast
            .notice()
            .or(self.studio.then_some("Studio Mode"))
            .or(self.locked.map(|_| "Accent locked"))
    }

    fn short_notice(label: &'static str, tiny: bool) -> &'static str {
        if !tiny {
            return label;
        }
        match label {
            "Contrast adjusted" => "Safer\ncolors",
            "High contrast" => "High\ncontrast",
            "Accent locked" => "Accent\nlocked",
            _ => "Studio\nMode",
        }
    }
}

struct Studio {
    paths: AppearancePaths,
    library: Library,
    active: String,
    applied_release: Option<crowbar_theme::Theme>,
    versions: Option<versions::Workspace>,
    samples: Samples,
    accent_read: Option<Task<()>>,
    artwork_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    library_focus: FocusHandle,
    fullscreen: FocusHandle,
    compact_focus: Option<FocusHandle>,
    browsing: bool,
    name: Entity<InputState>,
    theme_name: Entity<InputState>,
    design: Option<Draft>,
    saved_preview: Option<LiveEdit>,
    desktop: LivePreview,
    previews: Vec<Arc<RenderImage>>,
    review: Option<review::Sheet>,
    comparison: Option<compare::Comparison>,
    export: Option<export::Workspace>,
    import: Option<import::Workspace>,
    generation: Option<generation::Workspace>,
    colors: colors::Workspace,
    art: wallpapers::Workspace,
    palette: UiPalette,
    message: String,
    brief_notice: Option<(String, &'static str)>,
    error: bool,
    busy: bool,
    decision: Option<Decision>,
    decision_scroll: ScrollHandle,
    naming_theme: bool,
    pending: Option<Start>,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<StudioControl>,
    draft: DraftGuard,
    _subscriptions: [Subscription; 2],
}

impl Studio {
    fn new(paths: AppearancePaths, initial: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Theme Studio");
        let (active, palette) = watch_component_theme(cx, |s, active, palette, cx| {
            s.active.clone_from(&active.theme_id);
            s.samples.studio = active.studio;
            s.refresh_accent(cx);
            s.palette = palette;
            cx.notify();
        });
        let field = |w: &mut Window, cx: &mut Context<Self>, placeholder| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(placeholder)
                    .validate(|s, _| s.len() <= 80)
            })
        };
        let name = field(w, cx, "Name your draft");
        let theme_name = field(w, cx, "Name your theme");
        let edits = cx.subscribe_in(&name, w, |s: &mut Self, _, event, _, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut s.design
                && draft.name != s.name.read(cx).value().as_str()
            {
                draft.name = s.name.read(cx).value().to_string();
                s.edit_draft();
                cx.notify();
            }
        });
        let create = cx.subscribe_in(&theme_name, w, |s: &mut Self, _, event, _, cx| {
            if s.naming_theme && !s.busy && s.error && matches!(event, InputEvent::Change) {
                s.error = false;
                s.message.clear();
                cx.notify();
            }
        });
        let (tx, rx) = async_channel::bounded(1);
        let desktop = LivePreview::new(move || {
            let _ = tx.try_send(());
        });
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut s = Self {
            desktop,
            saved_preview: None,
            draft: DraftGuard::default(),
            _subscriptions: [edits, create],
            paths,
            library: Library::default(),
            active: active.theme_id,
            applied_release: None,
            versions: None,
            samples: Samples {
                studio: active.studio,
                locked: None,
            },
            accent_read: None,
            artwork_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            library_focus: cx.focus_handle(),
            fullscreen: cx.focus_handle().tab_stop(true),
            compact_focus: None,
            browsing: false,
            name,
            theme_name,
            design: None,
            previews: Vec::new(),
            review: None,
            comparison: None,
            export: None,
            import: None,
            generation: None,
            colors: colors::Workspace::new(w, cx),
            art: wallpapers::Workspace::new(w, cx),
            palette,
            message: String::new(),
            brief_notice: None,
            error: false,
            busy: false,
            decision: None,
            decision_scroll: ScrollHandle::new(),
            naming_theme: false,
            pending: None,
            focus: cx.focus_handle(),
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
        };
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| s.can_leave(None, w, cx)).unwrap_or(true)
        });
        s.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        s.run_job(
            initial.map_or(Job::Refresh, |path| Job::Picture(path, Pick::Study)),
            w,
            cx,
        );
        s
    }

    fn interactive(&self) -> bool {
        !self.busy
            && self.import.is_none()
            && self.generation.is_none()
            && !self.draft.confirming_close
            && self.decision.is_none()
            && !self.naming_theme
    }

    fn superseded(&self) -> bool {
        self.design.as_ref().is_some_and(|draft| self.library.needs_copy(draft))
    }

    fn offer_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.naming_theme = false;
        if !self.error {
            self.message.clear();
        }
        self.error = true;
        self.controls.handle(StudioControl::DraftAction, cx).focus(w, cx);
    }

    fn refresh_accent(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let task = cx.background_executor().spawn(async move {
            (
                crowbar_actions::appearance::get(&paths),
                crowbar_actions::appearance::applied_release(&paths),
            )
        });
        self.accent_read = Some(cx.spawn(async move |this, cx| {
            let (Ok(desktop), applied) = task.await else { return };
            let accent = desktop.accent;
            let locked = (accent.choice_source == Source::Locked).then_some(accent.choice);
            let _ = this.update(cx, |s, cx| {
                if s.samples.locked != locked || s.applied_release != applied {
                    s.applied_release = applied;
                    s.samples.locked = locked;
                    cx.notify();
                }
            });
        }));
    }

    fn live_edit(&self, cx: &App) -> Option<LiveEdit> {
        let draft = self.design.as_ref()?;
        if self.comparison.is_some() || self.generation.is_some() || self.superseded() {
            return None;
        }
        let colors = self.colors.open().then(|| self.colors.preview(draft, cx));
        let study = self.art.preview();
        let edit = LiveEdit::design(colors.as_ref().unwrap_or(draft), study)?;
        (self.saved_preview.as_ref() != Some(&edit)).then_some(edit)
    }

    fn preview_palette(&self) -> UiPalette {
        let Some(draft) = &self.design else { return self.palette };
        let mut preview;
        let draft = if let Some(accent) = self.colors.starting_preview() {
            preview = draft.clone();
            preview.accent = accent;
            &preview
        } else {
            draft
        };
        UiPalette {
            interface: self.palette.interface,
            mono: self.palette.mono,
            room: self.palette.room,
            ..UiPalette::from_display(&self.samples.draft(self.palette, draft))
        }
    }

    pub(super) fn browse(&mut self, section: Section, w: &mut Window, cx: &mut Context<Self>) {
        self.library.open = true;
        if self.library.section != section {
            let id = match section {
                Section::Themes => Some(self.active.clone()),
                Section::Drafts => self.design.as_ref().and_then(|d| d.id()).map(str::to_owned),
            };
            self.library.reveal(section, id.as_deref());
        }
        self.controls.handle(self.library.current(), cx).focus(w, cx);
    }

    pub(super) fn choose(&mut self, kind: Pick, w: &mut Window, cx: &mut Context<Self>) {
        let extra = kind == Pick::Add;
        if extra && (self.design.is_none() || self.previews.len() >= PICTURE_LIMIT) {
            return;
        }
        let (prompt, back) = if extra {
            ("Add", StudioControl::AddBackground)
        } else {
            ("Choose", StudioControl::Extract)
        };
        self.pick_file(prompt, back, move |path| Job::Picture(path, kind), w, cx);
    }

    pub(super) fn is_active(&self, theme: &crowbar_theme::Theme) -> bool {
        if self.paths.theme_store().release_id(theme).is_some() {
            self.applied_release.as_ref() == Some(theme)
        } else {
            self.active == theme.id
        }
    }

    fn pick_file(
        &mut self,
        prompt: &'static str,
        back: StudioControl,
        selected: impl FnOnce(PathBuf) -> Job + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        let answer = crowbar_ui::choose_file(prompt, cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = answer.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.library.open = matches!(back, StudioControl::Install | StudioControl::Version(_));
                s.controls.handle(back, cx).focus(w, cx);
                match result {
                    Ok(Some(path)) => s.run_job(selected(path), w, cx),
                    Ok(None) => (),
                    Err(reason) => {
                        reason.clone_into(&mut s.message);
                        s.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn run_job(&mut self, job: Job, w: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let saving_draft = matches!(job, Job::Save(_));
        let applying = matches!(job, Job::Apply(_));
        let initial = self.library.themes.is_empty();
        let landing = initial && matches!(job, Job::Refresh);
        let refresh = initial
            || matches!(&job,Job::Versions(args) if args.accept.is_some())
            || matches!(
                job,
                Job::Refresh
                    | Job::Install(_)
                    | Job::Delete(_)
                    | Job::Save(_)
                    | Job::Create(_)
                    | Job::Suggest(_)
                    | Job::Dismiss(_)
                    | Job::DiscardArtwork
                    | Job::ReviewDraft
                    | Job::ApplyDraft(_)
            );
        if initial || matches!(job, Job::Refresh | Job::Open(_) | Job::Suggest(_)) {
            self.refresh_accent(cx);
        }
        let current = self.design.clone();
        self.busy = true;
        self.error = false;
        self.brief_notice = None;
        self.message = match job {
            Job::Picture(..) => "Reading picture…",
            Job::Import(_) => "Reading colors…",
            Job::ReviewInstall(_) => "Checking theme…",
            Job::Install(_) => "Installing theme…",
            Job::Versions(_) | Job::ReviewUpdate(..) => "Checking release…",
            Job::Duplicate(_) | Job::Open(_) => "Opening design…",
            Job::Save(_) | Job::Create(_) => "Saving…",
            Job::Suggest(_) => "Preparing three warmer versions…",
            Job::CheckArtwork => "Checking image generation…",
            Job::DiscardArtwork => "Discarding artwork…",
            Job::ApplyDraft(_) => "Applying draft…",
            _ => "",
        }
        .into();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = job.perform(&paths, current);
            let library = (refresh || matches!(result, Ok(Outcome::Opened(_)))).then(|| {
                (
                    paths.theme_store().list_themes(),
                    drafts::summaries(&paths).map_err(|e| e.message),
                )
            });
            (result, library)
        });
        cx.spawn_in(w, async move |entity, cx| {
            let (result, library) = task.await;
            let _ = entity.update_in(cx, |s, w, cx| {
                s.busy = false;
                let mut warning = None;
                let mut restore_row = false;
                if let Some((themes, drafts)) = library {
                    let slots = 0..s.library.suggestions(s.library.index).len();
                    let mut previous = [s.library.current(), StudioControl::Dismiss]
                        .into_iter()
                        .chain(slots.map(StudioControl::Suggestion));
                    warning = s.library.refresh(themes, drafts, &s.active);
                    restore_row = previous
                        .any(|key| !s.library.contains(&key) && s.controls.get(&key).is_some_and(|h| h.is_focused(w)));
                    s.controls.retain(|key| s.library.contains(key));
                    if s.superseded()
                        && [
                            StudioControl::ApplyDraft,
                            StudioControl::DiscardArtwork,
                            StudioControl::Export(ExportCommand::Open),
                        ]
                        .iter()
                        .any(|key| s.controls.get(key).is_some_and(|h| h.is_focused(w)))
                    {
                        s.controls.handle(StudioControl::DraftAction, cx).focus(w, cx);
                    }
                }
                if landing && (s.library.request().is_some() || s.library.has_artwork()) {
                    s.browse(Section::Drafts, w, cx);
                } else if restore_row {
                    s.controls.handle(s.library.current(), cx).focus(w, cx);
                } else if !s.focus.contains_focused(w, cx) {
                    s.focus_editor(w, cx);
                }
                match result {
                    Ok(outcome) => {
                        if applying {
                            s.refresh_accent(cx);
                        }
                        s.complete(outcome, w, cx);
                        if let Some(reason) = warning {
                            s.message = format!("{} Could not refresh drafts. {reason}", s.message);
                            s.error = true;
                        }
                    }
                    Err(error) => {
                        if let Some(page) = &mut s.versions {
                            page.failed();
                            s.decision_scroll = ScrollHandle::new();
                            s.controls
                                .handle(StudioControl::Version(versions::Command::Back), cx)
                                .focus(w, cx);
                        }
                        s.message = error.message;
                        s.error = true;
                        s.brief_notice = error.brief.map(|brief| (s.message.clone(), brief));
                        if refresh && s.superseded() {
                            if s.naming_theme || saving_draft {
                                s.offer_copy(w, cx);
                            }
                        } else if s.naming_theme || saving_draft {
                            let name = if s.naming_theme { &s.theme_name } else { &s.name };
                            name.update(cx, |field, cx| {
                                field.focus(w, cx);
                                field.select_all(w, cx);
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn complete(&mut self, outcome: Outcome, w: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            Outcome::Message(message) => self.message = message,
            Outcome::Suggested(id) => {
                self.library.reveal(Section::Drafts, Some(&id));
                self.browse(Section::Drafts, w, cx);
                self.message = "Three suggestions ready. Desktop unchanged.".into();
            }
            Outcome::Decision(decision) => self.ask(decision, w, cx),
            Outcome::Dismissed(request) => self.dismissed(&request, w, cx),
            Outcome::ArtworkStatus(status) => generation::Workspace::show(self, status, w, cx),
            Outcome::ArtworkDiscarded => {
                self.clear_design(w);
                self.message = "Artwork discarded. Desktop unchanged.".into();
                self.browse(Section::Drafts, w, cx);
            }
            Outcome::Versions(result) => {
                let (args, report) = *result;
                versions::Workspace::new(args, report).show(self, w, cx);
            }
            Outcome::Installed(id, name) => {
                self.library.reveal(Section::Themes, Some(&id));
                self.browse(Section::Themes, w, cx);
                self.message = format!("Installed “{name}”. Desktop unchanged.");
            }
            Outcome::Applied(id, message) => {
                self.active.clone_from(&id);
                self.library.reveal(Section::Themes, Some(&id));
                self.browse(Section::Themes, w, cx);
                self.message = message;
            }
            Outcome::Opened(artwork) => {
                let unsaved = artwork.draft.id().is_none();
                self.set_design(artwork, unsaved, w, cx);
                if self.reviewing_artwork() && w.viewport_size().height < px(320.) {
                    self.controls.handle(StudioControl::Wallpaper(0), cx).focus(w, cx);
                } else if unsaved {
                    self.name.update(cx, |field, cx| field.select_all(w, cx));
                }
            }
            Outcome::Picture(artwork, kind) => {
                if kind == Pick::Add {
                    self.show_artwork(artwork, true, w, cx);
                    let control = if self.previews.len() < PICTURE_LIMIT {
                        StudioControl::AddBackground
                    } else {
                        StudioControl::Wallpaper(self.previews.len() - 1)
                    };
                    self.controls.handle(control, cx).focus(w, cx);
                    self.message = "Wallpaper added. The selected picture will appear first.".into();
                } else {
                    self.set_design(artwork, true, w, cx);
                }
            }
            Outcome::Saved(mut draft, revision) => {
                self.draft.saved(revision);
                self.message = if self.draft.is_dirty() {
                    draft.name = self.name.read(cx).value().to_string();
                    "Draft saved. Further edits are unsaved."
                } else {
                    "Draft saved. Desktop unchanged."
                }
                .into();
                self.library.reveal(Section::Drafts, draft.id());
                self.show_draft(draft, w, cx);
            }
            Outcome::Created(theme) => {
                self.naming_theme = false;
                self.library.reveal(Section::Themes, Some(&theme.id));
                self.browse(Section::Themes, w, cx);
                self.message = format!("Saved “{}” as a personal theme. Desktop unchanged.", theme.name);
            }
        }
    }
}

impl Studio {
    fn ask(&mut self, decision: Decision, w: &mut Window, cx: &mut Context<Self>) {
        self.message.clear();
        self.decision = Some(decision);
        self.decision_scroll = ScrollHandle::new();
        self.controls.handle(StudioControl::CancelDecision, cx).focus(w, cx);
    }

    fn decide(&mut self, confirm: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(decision) = self.decision.take() else { return };
        let back = if confirm && decision.in_library() {
            self.library.current()
        } else {
            decision.back
        };
        self.controls.handle(back, cx).focus(w, cx);
        if confirm {
            match decision.proceed {
                Proceed::Run(job) => self.run_job(job, w, cx),
                Proceed::Generate => self.local_wallpaper(w, cx),
            }
        }
    }

    fn local_wallpaper(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.design.is_none() || self.previews.len() == PICTURE_LIMIT {
            self.execute(Action::Start(Start::LocalWallpaper), w, cx);
        } else {
            self.artwork_command(ArtCommand::Open, true, w, cx);
        }
    }

    fn theme_name_taken(&self) -> bool {
        self.design.as_ref().is_some_and(|draft| {
            let id = crowbar_theme::slugify(&draft.name);
            self.library.themes.iter().any(|t| t.id == id)
        })
    }

    fn review_apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.library.standalone() || Self::single_row_only(w) {
            return;
        }
        let Some(draft) = self.design.as_ref() else { return };
        if self.draft.is_dirty() || !draft.unchanged() {
            self.message = "Save the draft before applying it.".into();
            self.error = true;
        } else if self.superseded() {
            self.offer_copy(w, cx);
        } else if self.theme_name_taken() {
            self.focus_editor(w, cx);
            self.name.update(cx, |field, cx| field.select_all(w, cx));
            self.message = "Name in use. Rename and save the draft.".into();
            self.brief_notice = Some((self.message.clone(), "Rename first."));
            self.error = true;
        } else {
            self.library.open = false;
            self.run_job(Job::ReviewDraft, w, cx);
        }
    }

    fn working_request(&self) -> Option<&str> {
        self.design.as_ref()?.saved()?.info.suggestion.as_deref()
    }

    fn review_dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.library.request() else { return };
        if self.draft.is_dirty() && self.working_request() == Some(request) {
            self.focus_editor(w, cx);
            self.error = true;
            self.message = "Save your edits before dismissing these suggestions.".into();
            return;
        }
        let names = self
            .library
            .drafts
            .iter()
            .filter(|row| row.info.suggestion.as_deref() == Some(request))
            .map(|row| row.info.name.as_str())
            .collect::<Vec<_>>();
        let question = if names.len() == 1 {
            "Dismiss this suggestion?".into()
        } else {
            format!("Dismiss {} suggestions?", names.len())
        };
        self.ask(
            Decision {
                question,
                detail: format!("{}. Saved edits and themes stay in the library.", names.join(" · ")),
                label: "Dismiss",
                proceed: Proceed::Run(Job::Dismiss(request.to_owned())),
                back: StudioControl::Dismiss,
            },
            w,
            cx,
        );
    }

    fn reviewing_artwork(&self) -> bool {
        self.design
            .as_ref()
            .and_then(Draft::saved)
            .is_some_and(|row| row.info.artwork)
    }

    fn review_discard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.superseded() {
            self.offer_copy(w, cx);
            return;
        }
        let question = if self.draft.is_dirty() {
            "Discard artwork and your edits?"
        } else {
            "Discard this artwork?"
        };
        self.ask(
            Decision {
                question: question.into(),
                detail: "Remove this trial from Drafts. The original picture and your desktop stay unchanged.".into(),
                label: "Discard",
                proceed: Proceed::Run(Job::DiscardArtwork),
                back: StudioControl::DiscardArtwork,
            },
            w,
            cx,
        );
    }

    fn clear_design(&mut self, w: &mut Window) {
        self.design = None;
        self.saved_preview = None;
        self.desktop.cancel();
        self.draft = Default::default();
        self.colors.reset();
        for image in self.previews.drain(..) {
            let _ = w.drop_image(image);
        }
        self.controls
            .retain(|key| !matches!(key, StudioControl::Accent(_) | StudioControl::Wallpaper(_)));
        w.set_window_title("Theme Studio");
    }

    fn dismissed(&mut self, request: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.working_request() == Some(request) && !self.draft.is_dirty() {
            self.clear_design(w);
        }
        self.message = "Suggestions dismissed. Saved work kept.".into();
        self.browse(Section::Drafts, w, cx);
    }
}

impl Studio {
    fn can_leave(&mut self, pending: Option<Start>, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        self.cancel_color_drag(w, cx);
        if self
            .generation
            .as_mut()
            .is_some_and(generation::Workspace::close_after_cleanup)
        {
            cx.notify();
            return false;
        }
        self.import = None;
        self.comparison = None;
        self.generation = None;
        if self
            .draft
            .request_close_if(self.draft.is_dirty() || self.colors.pending(cx) || self.art.pending(cx))
        {
            return true;
        }
        self.art.remember_focus(w, cx);
        self.pending = pending;
        self.review = None;
        self.versions = None;
        self.decision = None;
        self.controls.handle(StudioControl::KeepEditing, cx).focus(w, cx);
        cx.notify();
        false
    }

    fn begin(&mut self, start: Start, w: &mut Window, cx: &mut Context<Self>) {
        match start {
            Start::Blank => self.set_design(Artwork::blank(), false, w, cx),
            Start::LocalWallpaper => {
                self.set_design(Artwork::blank(), false, w, cx);
                self.artwork_command(ArtCommand::Open, true, w, cx);
            }
            Start::Duplicate(id) => self.run_job(Job::Duplicate(id), w, cx),
            Start::Import => {
                if Self::single_row_only(w) {
                    return;
                }
                self.library.open = false;
                self.browsing = false;
                self.import = Some(import::Workspace::new(w, cx));
                self.controls
                    .handle(StudioControl::ImportChoice(ImportCommand::File), cx)
                    .focus(w, cx);
            }
            Start::Open(id) => self.run_job(Job::Open(id), w, cx),
        }
    }

    pub(super) fn color_history_key(&mut self, command: ColorCommand, w: &mut Window, cx: &mut Context<Self>) {
        if self.colors.open() && !self.colors.pending(cx) {
            cx.stop_propagation();
            self.execute(Action::Color(command), w, cx);
        }
    }

    fn pick_color(&mut self, event: &ColorPick, w: &mut Window, cx: &mut Context<Self>) {
        if self.interactive() || *event == ColorPick::Cancel {
            self.browsing = false;
            self.with_colors(|e| e.pick(*event, w, cx));
        }
    }

    fn cancel_color_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.colors.picker.cancel_drag() {
            return false;
        }
        self.pick_color(&ColorPick::Cancel, w, cx);
        true
    }

    fn with_colors<R>(&mut self, update: impl FnOnce(&mut colors::Editor<'_>) -> R) -> Option<R> {
        let mut editor = colors::Editor {
            draft: self.design.as_mut()?,
            colors: &mut self.colors,
            palette: self.palette,
            samples: self.samples,
            previews: &self.previews,
            controls: &mut self.controls,
            focus: &self.focus,
            changed: false,
        };
        let result = update(&mut editor);
        if editor.changed {
            let restored = editor.draft.unchanged();
            self.edit_draft();
            if restored {
                self.draft.saved(self.draft.revision());
            }
        }
        Some(result)
    }

    fn single_row_only(w: &Window) -> bool {
        w.viewport_size().height < px(115.)
    }

    fn import_command(&mut self, command: ImportCommand, w: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.import else { return };
        if command != ImportCommand::Cancel && (page.downloading() || Self::single_row_only(w)) {
            return;
        }
        self.browsing = false;
        match command {
            ImportCommand::Cancel => {
                self.import = None;
                self.controls.handle(StudioControl::Import, cx).focus(w, cx);
            }
            ImportCommand::File => {
                self.import = None;
                self.pick_file("Import colors", StudioControl::Import, Job::Import, w, cx);
            }
            ImportCommand::Preview => {
                self.controls
                    .handle(StudioControl::ImportChoice(ImportCommand::Cancel), cx)
                    .focus(w, cx);
                page.fetch_palette(drafts::import_omarchy, w, cx);
            }
        }
        cx.notify();
    }

    fn open_export(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) || self.library.standalone() {
            return;
        }
        let Some(draft) = &self.design else { return };
        if self.draft.is_dirty() || !draft.unchanged() {
            self.error = true;
            self.message = "Save the draft before exporting.".into();
            return;
        }
        if self.superseded() {
            self.offer_copy(w, cx);
            return;
        }
        if let Some(error) = crowbar_actions::appearance::export::name_error(&draft.name) {
            self.focus_editor(w, cx);
            self.name.update(cx, |field, cx| field.select_all(w, cx));
            self.error = true;
            self.message = error;
            return;
        }
        self.library.open = false;
        self.error = false;
        self.message.clear();
        self.browsing = false;
        self.export = Some(export::Workspace::new(draft, w, cx));
    }

    fn export_command(&mut self, command: ExportCommand, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) {
            return;
        }
        let Some(view) = &mut self.export else { return };
        let Some(saved) = self.design.as_ref().and_then(Draft::saved) else {
            return;
        };
        self.browsing = false;
        match view.command(command, &self.paths, saved, w, cx) {
            export::Outcome::Stay => (),
            export::Outcome::Working => self.busy = true,
            export::Outcome::Close { written } => {
                if written {
                    self.message = "Theme exported. Desktop unchanged.".into();
                }
                self.export = None;
                self.controls
                    .handle(StudioControl::Export(ExportCommand::Open), cx)
                    .focus(w, cx);
            }
        }
        cx.notify();
    }

    fn compare_command(&mut self, command: CompareCommand, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) && !self.comparison.as_ref().is_some_and(compare::Comparison::trying) {
            return;
        }
        let target = if let Some(view) = &mut self.comparison {
            let Some(target) = view.command(command, &self.paths, w, cx) else {
                return;
            };
            if target == CompareCommand::Open {
                self.comparison = None;
                self.controls
                    .retain(|key| !matches!(key, StudioControl::Compare(CompareCommand::Pick(_))));
            }
            target
        } else if command == CompareCommand::Open
            && let Some(work) = &self.design
        {
            self.desktop.cancel();
            self.library.open = false;
            self.comparison = Some(compare::Comparison::new(work, &self.library.drafts));
            CompareCommand::Select(compare::Side::A)
        } else {
            return;
        };
        self.controls.handle(StudioControl::Compare(target), cx).focus(w, cx);
        cx.notify();
    }

    fn artwork_command(&mut self, command: ArtCommand, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) {
            return;
        }
        let Some(draft) = &mut self.design else { return };
        let Some(outcome) = self.art.command(command, forward, draft, w, cx) else {
            return;
        };
        self.library.open = false;
        self.browsing = false;
        let focus = match outcome {
            wallpapers::Outcome::Focus(next) => StudioControl::Artwork(next),
            wallpapers::Outcome::Accepted { replace, tile } => {
                let index = if let Some(i) = replace {
                    let _ = w.drop_image(std::mem::replace(&mut self.previews[i], tile));
                    i
                } else {
                    self.previews.push(tile);
                    self.previews.len() - 1
                };
                self.edit_draft();
                self.message = if replace.is_some() {
                    "Wallpaper updated."
                } else {
                    "Wallpaper added."
                }
                .into();
                self.artwork_scroll.scroll_to_item(index);
                StudioControl::Wallpaper(index)
            }
        };
        self.controls.handle(focus, cx).focus(w, cx);
        cx.notify();
    }

    fn execute(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_color_drag(w, cx) && matches!(action, Action::Color(ColorCommand::Back)) {
            return;
        }
        if !matches!(action, Action::Color(ColorCommand::Custom | ColorCommand::Back)) {
            self.colors.finish_starting();
        }
        if self.busy {
            return;
        }
        if self.import.is_some() && !matches!(action, Action::Close) {
            if let Action::Import(command) = action {
                self.import_command(command, w, cx);
            }
            return;
        }
        match action {
            Action::Close => {
                if self.can_leave(None, w, cx) {
                    w.remove_window();
                }
                return;
            }
            Action::KeepEditing => {
                self.pending = None;
                self.draft.keep_editing();
                if self.art.open() {
                    self.art.resume(w, cx);
                } else if self.colors.open() {
                    self.with_colors(|e| e.focus_color(w, cx));
                } else {
                    self.focus_editor(w, cx);
                }
                cx.notify();
                return;
            }
            Action::Discard => {
                self.draft.keep_editing();
                if let Some(start) = self.pending.take() {
                    self.begin(start, w, cx);
                } else {
                    w.remove_window();
                }
                return;
            }
            _ => (),
        }
        if self.draft.confirming_close
            || self.review.is_some() && !matches!(action, Action::Review | Action::StepTheme(_))
            || self.decision.is_some() && !matches!(action, Action::CancelDecision | Action::ConfirmDecision)
            || self.naming_theme && !matches!(action, Action::CreateTheme | Action::CancelTheme)
        {
            return;
        }
        if self.generation.is_some() {
            if let Action::Generation(command) = action {
                generation::Workspace::command(self, command, w, cx);
            }
            return;
        }
        if self.versions.is_some() {
            if let Action::Version(command) = action {
                versions::Workspace::command(self, command, w, cx);
            }
            return;
        }
        if self.export.is_some() {
            if let Action::Export(command) = action {
                self.export_command(command, w, cx);
            }
            return;
        }
        if let Some(view) = &self.comparison {
            let command = match action {
                Action::Compare(command) => command,
                Action::Mode(_) => CompareCommand::Tone,
                Action::Browse(Section::Drafts) => CompareCommand::Choose(view.active()),
                _ => return,
            };
            self.compare_command(command, w, cx);
            return;
        }
        if self.art.open() {
            if let Action::Artwork(command) = action {
                self.artwork_command(command, true, w, cx);
            }
            return;
        }
        if let Action::Color(command) = action {
            if command == ColorCommand::Open && self.design.is_some() {
                self.library.open = false;
            }
            self.browsing = false;
            self.with_colors(|e| e.color_command(command, w, cx));
            return;
        }
        if self.colors.open() {
            match action {
                Action::Save | Action::NameTheme if self.with_colors(|e| e.finish_colors(w, cx)) == Some(true) => (),
                Action::Mode(_) => {
                    self.with_colors(|e| e.color_command(ColorCommand::Companion, w, cx));
                    return;
                }
                _ => return,
            }
        }
        if self.library.standalone()
            && matches!(
                action,
                Action::Mode(_) | Action::Study(_) | Action::NameTheme | Action::Save
            )
        {
            self.focus_editor(w, cx);
        }
        match action {
            Action::Start(start) => {
                if self.can_leave(Some(start.clone()), w, cx) {
                    self.begin(start, w, cx);
                }
            }
            Action::Choose(kind) => self.choose(kind, w, cx),
            Action::Version(versions::Command::Open) if !Self::single_row_only(w) => {
                versions::Workspace::open(self, w, cx);
            }
            Action::Install if !Self::single_row_only(w) => {
                self.browse(Section::Themes, w, cx);
                self.pick_file("Review", StudioControl::Install, Job::ReviewInstall, w, cx);
            }
            Action::Browse(section) => self.browse(section, w, cx),
            Action::Back => self.focus_editor(w, cx),
            Action::Compare(command) => self.compare_command(command, w, cx),
            Action::CheckArtwork if !Self::single_row_only(w) && !self.library.standalone() => {
                self.run_job(Job::CheckArtwork, w, cx);
            }
            Action::DiscardArtwork if self.reviewing_artwork() => self.review_discard(w, cx),
            Action::Export(ExportCommand::Open) | Action::ReviewDraft | Action::NameTheme
                if self.reviewing_artwork() =>
            {
                self.focus_editor(w, cx);
                self.message = "Keep the draft first.".into();
                self.brief_notice = Some((self.message.clone(), "Keep first."));
                self.error = true;
                self.controls.handle(StudioControl::DraftAction, cx).focus(w, cx);
            }
            Action::Export(ExportCommand::Open) => self.open_export(w, cx),
            Action::Artwork(command) => self.artwork_command(command, true, w, cx),
            Action::Refresh => self.run_job(Job::Refresh, w, cx),
            Action::Suggest if self.library.section == Section::Themes && !Self::single_row_only(w) => {
                if let Some(theme) = self.library.themes.get(self.library.index) {
                    self.run_job(Job::Suggest(theme.id.clone()), w, cx);
                }
            }
            Action::Apply(id) => {
                if let Some(theme) = self.library.themes.iter().find(|t| t.id == id) {
                    self.run_job(Job::Apply(Box::new(theme.clone())), w, cx);
                }
            }
            Action::Delete(id) => self.run_job(Job::ReviewDelete(id), w, cx),
            Action::ReviewDraft => self.review_apply(w, cx),
            Action::Dismiss => self.review_dismiss(w, cx),
            Action::CancelDecision => self.decide(false, w, cx),
            Action::ConfirmDecision => self.decide(true, w, cx),
            Action::Review => {
                self.library.open = false;
                if self.review.take().is_none() {
                    let draft = self.design.as_ref().map(|d| (d.variant, d.colors()));
                    self.review = Some(review::Sheet::new(draft));
                }
                self.controls.handle(StudioControl::Review, cx).focus(w, cx);
            }
            Action::StepTheme(forward) => {
                if let Some(sheet) = &mut self.review {
                    sheet.step(forward);
                }
            }
            Action::Save | Action::NameTheme if self.superseded() => self.offer_copy(w, cx),
            Action::EditCopy if self.superseded() => {
                if let Some(draft) = &mut self.design {
                    draft.edit_copy();
                    let name = draft.name.clone();
                    self.name.update(cx, |field, cx| {
                        field.set_value(name, w, cx);
                        field.focus(w, cx);
                        field.select_all(w, cx);
                    });
                    self.edit_draft();
                    self.update_title(w);
                }
            }
            Action::Save if self.draft.is_dirty() || self.working_request().is_some() || self.reviewing_artwork() => {
                if self.name.read(cx).value().trim().is_empty() {
                    self.focus_editor(w, cx);
                    self.message = "Name your draft before saving.".into();
                    self.error = true;
                } else {
                    self.run_job(Job::Save(self.draft.revision()), w, cx);
                }
            }
            Action::NameTheme if !self.draft.is_dirty() => {
                if let Some(draft) = &self.design
                    && draft.id().is_some()
                {
                    self.naming_theme = true;
                    self.error = false;
                    self.message.clear();
                    self.theme_name.update(cx, |field, cx| {
                        field.set_value(draft.name.clone(), w, cx);
                        field.focus(w, cx);
                        field.select_all(w, cx);
                    });
                }
            }
            Action::CancelTheme => {
                self.naming_theme = false;
                self.error = false;
                self.message.clear();
                self.controls.handle(StudioControl::DraftAction, cx).focus(w, cx);
            }
            Action::CreateTheme if self.naming_theme => {
                self.run_job(Job::Create(self.theme_name.read(cx).value().to_string()), w, cx);
            }
            Action::Show(index) => {
                if let Some(d) = &mut self.design
                    && d.selected() != Some(index)
                    && d.select(index).is_ok()
                {
                    self.edit_draft();
                    self.message = "This picture will be the first wallpaper.".into();
                    self.artwork_scroll.scroll_to_item(index);
                }
            }
            Action::Remove => self.remove_picture(w, cx),
            Action::Mode(_) | Action::Study(_) | Action::Accent(_) => {
                if let Some(draft) = &mut self.design {
                    let before = colors::Snapshot::from(&*draft);
                    match action {
                        Action::Mode(mode) if draft.variant != mode => draft.variant = mode,
                        Action::Study(study) if draft.study != study => draft.study = study,
                        Action::Accent(accent) if draft.accent != accent => draft.accent = accent,
                        _ => return,
                    }
                    self.colors.record(before);
                    self.edit_draft();
                }
            }
            _ => (),
        }
        cx.notify();
    }
    fn control(&mut self, spec: ControlSpec, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled = spec.enabled
            && !self.busy
            && match spec.key {
                StudioControl::KeepEditing | StudioControl::DiscardClose => self.draft.confirming_close,
                StudioControl::CancelDecision | StudioControl::ConfirmDecision => self.decision.is_some(),
                StudioControl::CreateTheme | StudioControl::CancelTheme => self.naming_theme,
                _ => !self.draft.confirming_close && self.decision.is_none() && !self.naming_theme,
            };
        let scroll = matches!(
            spec.key,
            StudioControl::Extract
                | StudioControl::Import
                | StudioControl::AddBackground
                | StudioControl::CheckArtwork
                | StudioControl::Artwork(ArtCommand::Open)
                | StudioControl::Mode(_)
                | StudioControl::RemoveBackground
                | StudioControl::Color(_)
                | StudioControl::Compare(CompareCommand::Open)
        ) || spec.key == StudioControl::Blank && self.design.is_none();
        spec.enabled(enabled)
            .draw(&mut self.controls, self.palette, scroll, w, cx)
    }
}
fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

struct ControlSpec {
    id: ElementId,
    key: StudioControl,
    label: ButtonLabel,
    action: Action,
    enabled: bool,
    primary: bool,
}
impl ControlSpec {
    fn draw(
        self,
        controls: &mut FocusPool<StudioControl>,
        palette: UiPalette,
        scroll: bool,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let enabled = self.enabled;
        let danger =
            self.key == StudioControl::DiscardClose || self.key == StudioControl::ConfirmDecision && !self.primary;
        let focus = controls.handle(self.key, cx).tab_stop(enabled);
        let entity = cx.entity().downgrade();
        let action = self.action;
        action_button(
            self.id,
            &focus,
            self.label,
            palette,
            w,
            if danger {
                ButtonVariant::Danger
            } else if self.primary {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Ghost
            },
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |s, cx| s.execute(action.clone(), w, cx));
            },
        )
        .h(px(32.))
        .px(px(12.))
        .rounded(px(7.))
        .whitespace_nowrap()
        .flex_shrink_0()
        .map(|button| crowbar_ui::scroll::target(button, scroll && focus.is_focused(w)))
    }

    fn new(id: impl Into<ElementId>, key: StudioControl, label: impl Into<ButtonLabel>, action: Action) -> Self {
        Self {
            id: id.into(),
            key,
            label: label.into(),
            action,
            enabled: true,
            primary: false,
        }
    }
    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }
}
pub(crate) fn run(initial: Option<PathBuf>) -> std::process::ExitCode {
    let paths = match AppearancePaths::for_user() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(1000.), px(710.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(213.), px(133.))),
                    app_id: Some("com.crowbaros.ThemeStudio".into()),
                    ..Default::default()
                },
                move |w, cx| {
                    let studio = cx.new(|cx| Studio::new(paths, initial, w, cx));
                    cx.new(|cx| Root::new(studio, w, cx))
                },
            )
            .expect("open Theme Studio window");
        }));
    std::process::ExitCode::SUCCESS
}

fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    cx.bind_keys([
        KeyBinding::new("f11", FullScreen, Some("ThemeStudio")),
        KeyBinding::new("ctrl-q", Quit, Some("ThemeStudio")),
        KeyBinding::new("ctrl-o", ChooseImage, Some("ThemeStudio")),
        KeyBinding::new("ctrl-p", ImportPalette, Some("ThemeStudio")),
        KeyBinding::new("ctrl-i", InstallTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-u", ThemeVersions, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-o", AddImage, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-i", CheckArtwork, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-i", CheckArtwork, Some("ThemeStudio > Input")),
        KeyBinding::new("ctrl-shift-g", MakeWallpaper, Some("ThemeStudio")),
        KeyBinding::new("ctrl-enter", UseWallpaper, Some("ThemeStudioArtwork")),
        KeyBinding::new("ctrl-n", StartBlank, Some("ThemeStudio")),
        KeyBinding::new("ctrl-b", BrowseDrafts, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-b", BrowseThemes, Some("ThemeStudio")),
        KeyBinding::new("ctrl-d", Duplicate, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-d", Suggest, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-a", ApplyDraft, Some("ThemeStudio")),
        KeyBinding::new("ctrl-s", SaveDraft, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-s", SaveTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-e", ExportTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-1", Natural, Some("ThemeStudio")),
        KeyBinding::new("ctrl-2", Muted, Some("ThemeStudio")),
        KeyBinding::new("ctrl-3", Vivid, Some("ThemeStudio")),
        KeyBinding::new("ctrl-4", Monochrome, Some("ThemeStudio")),
        KeyBinding::new("ctrl-e", EditColors, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-c", CompareDrafts, Some("ThemeStudio")),
        KeyBinding::new("ctrl-t", TryDraft, Some("ThemeStudioCompare")),
        KeyBinding::new("ctrl-z", UndoColor, Some("ThemeStudioColors")),
        KeyBinding::new("ctrl-shift-z", RedoColor, Some("ThemeStudioColors")),
        KeyBinding::new("ctrl-y", RedoColor, Some("ThemeStudioColors")),
        KeyBinding::new("ctrl-g", BrowseColors, Some("ThemeStudioColors")),
        KeyBinding::new("ctrl-l", ToggleMode, Some("ThemeStudio")),
        KeyBinding::new("ctrl-r", RefreshThemes, Some("ThemeStudio")),
        KeyBinding::new("escape", CancelClose, Some("ThemeStudio")),
        KeyBinding::new("tab", Tab, Some("ThemeStudio")),
        KeyBinding::new("shift-tab", BackTab, Some("ThemeStudio")),
    ]);
}
