// SPDX-License-Identifier: MIT
mod colors;
mod editor;
mod export;
mod generation;
mod import;
mod library;
mod opened;
mod review;
#[cfg(test)]
mod tests;
mod versions;
mod wallpapers;
mod work;

use crate::Open;
use colors::Command as ColorCommand;
use crowbar_actions::appearance::library::{
    self as themes, ImportReport, PICTURE_LIMIT, PictureUse as Pick, WorkingTheme,
};
use crowbar_actions::appearance::{AppearancePaths, LiveEdit, LivePreview};
use crowbar_theme::{
    Appearance,
    accessibility::{DisplayColors, display_colors},
    color::Rgb,
    extract::Study,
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
use opened::Opened;
use std::{path::PathBuf, sync::Arc};
use wallpapers::Command as ArtCommand;
use work::{Decision, Job, Outcome, Proceed, Saved};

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
        UndoColor,
        RedoColor,
        BrowseColors,
        SaveTheme,
        ExportTheme,
        ToggleMode,
        RefreshThemes,
        StartBlank,
        DuplicateTheme,
        ApplyTheme,
        BrowseLibrary,
        Natural,
        Muted,
        Vivid,
        Monochrome
    ]
);

#[derive(Clone)]
enum Start {
    Blank,
    Import,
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
    Browse,
    Hidden,
    Restore(String),
    Back,
    Start(Start),
    Import(ImportCommand),
    CheckArtwork,
    Save,
    Apply,
    Duplicate,
    Counterpart,
    Reset,
    Delete,
    CancelDecision,
    ConfirmDecision,
    Choose(Pick),
    Show(usize),
    Mode(Appearance),
    Study(Study),
    Accent(Rgb),
    Color(ColorCommand),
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
    KeepEditing,
    DiscardClose,
    Accent(u32),
    Color(ColorCommand),
    Artwork(ArtCommand),
    Export(ExportCommand),
    Generation(generation::Command),
    Library,
    Hidden,
    Row(String),
    CheckArtwork,
    Save,
    Apply,
    EditCopy,
    Duplicate,
    Counterpart,
    Reset,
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

fn display(theme: &WorkingTheme) -> DisplayColors {
    display_colors(theme.appearance, &theme.colors())
}

struct Studio {
    paths: AppearancePaths,
    library: Library,
    active: String,
    versions: Option<versions::Workspace>,
    artwork_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    library_focus: FocusHandle,
    fullscreen: FocusHandle,
    compact_focus: Option<FocusHandle>,
    browsing: bool,
    name: Entity<InputState>,
    design: Option<WorkingTheme>,
    report: Option<ImportReport>,
    saved_preview: Option<LiveEdit>,
    desktop: LivePreview,
    previews: Vec<Arc<RenderImage>>,
    review: Option<review::Sheet>,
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
    pending: Option<Start>,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<StudioControl>,
    guard: DraftGuard,
    _name_edits: Subscription,
}

impl Studio {
    fn new(paths: AppearancePaths, initial: Option<Open>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Theme Studio");
        let (active, palette) = watch_component_theme(cx, |s, active, palette, cx| {
            s.active.clone_from(&active.theme_id);
            s.palette = palette;
            cx.notify();
        });
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Name your theme")
                .validate(|s, _| s.len() <= 80)
        });
        let edits = cx.subscribe_in(&name, w, |s: &mut Self, _, event, w, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(theme) = &mut s.design
                && theme.name != s.name.read(cx).value().as_str()
            {
                theme.name = s.name.read(cx).value().to_string();
                s.edit_theme();
                s.update_title(w);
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
            guard: DraftGuard::default(),
            _name_edits: edits,
            paths,
            library: Library::default(),
            active: active.theme_id,
            versions: None,
            artwork_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            library_focus: cx.focus_handle(),
            fullscreen: cx.focus_handle().tab_stop(true),
            compact_focus: None,
            browsing: false,
            name,
            design: None,
            report: None,
            previews: Vec::new(),
            review: None,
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
        let first = match initial {
            None => Job::Refresh,
            Some(Open::Theme(id)) => Job::Open(id),
            Some(Open::Picture(path)) => Job::Picture(path, Pick::Study),
        };
        s.run_job(first, w, cx);
        s
    }

    fn interactive(&self) -> bool {
        !self.busy
            && self.import.is_none()
            && self.generation.is_none()
            && !self.guard.confirming_close
            && self.decision.is_none()
    }

    fn holds_work(&self) -> bool {
        self.guard.is_dirty() || self.design.as_ref().and_then(WorkingTheme::id).is_some()
    }

    fn superseded(&self) -> bool {
        self.design.as_ref().is_some_and(|theme| self.library.superseded(theme))
    }

    fn offer_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.error = true;
        self.controls.handle(StudioControl::EditCopy, cx).focus(w, cx);
    }

    fn live_edit(&self, cx: &App) -> Option<LiveEdit> {
        let theme = self.design.as_ref()?;
        if self.generation.is_some() || self.superseded() {
            return None;
        }
        let colors = self.colors.open().then(|| self.colors.preview(theme, cx));
        let study = self.art.preview();
        let edit = LiveEdit::design(colors.as_ref().unwrap_or(theme), study);
        (self.saved_preview.as_ref() != Some(&edit)).then_some(edit)
    }

    fn preview_palette(&self) -> UiPalette {
        let Some(theme) = &self.design else { return self.palette };
        let mut preview;
        let theme = if let Some(accent) = self.colors.starting_preview() {
            preview = theme.clone();
            preview.accent = accent;
            &preview
        } else {
            theme
        };
        UiPalette {
            interface: self.palette.interface,
            mono: self.palette.mono,
            room: self.palette.room,
            ..UiPalette::from_display(&display(theme))
        }
    }

    pub(super) fn browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.library.open = true;
        self.controls.handle(self.library.current(), cx).focus(w, cx);
    }

    fn show_hidden(&mut self, hidden: bool, w: &mut Window, cx: &mut Context<Self>) {
        let id = if hidden {
            None
        } else {
            let open = self.design.as_ref().and_then(WorkingTheme::id);
            Some(open.unwrap_or(&self.active).to_owned())
        };
        self.library.show(hidden, id.as_deref());
        self.browse(w, cx);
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
                s.library.open = matches!(back, StudioControl::Install);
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
        let saving = matches!(job, Job::Save { .. });
        let follows = matches!(job, Job::Reset(_)) || !self.guard.is_dirty();
        let refresh = self.library.is_empty() || job.refreshes();
        let current = self.design.clone();
        self.busy = true;
        self.error = false;
        self.brief_notice = None;
        self.message = job.status().into();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = job.perform(&paths, current.clone());
            let library = refresh.then(|| paths.theme_store().library());
            let followed = match (&result, &library, current) {
                (Ok(outcome), Some(library), Some(theme)) if follows => work::follow(&paths, &theme, outcome, library),
                _ => None,
            };
            (result, library, followed)
        });
        cx.spawn_in(w, async move |entity, cx| {
            let (result, library, followed) = task.await;
            let _ = entity.update_in(cx, |s, w, cx| {
                s.busy = false;
                if let Some(library) = library {
                    let row = s.library.current();
                    let on_row = s.focused(&row, w);
                    s.library.refresh(library, &s.active);
                    s.controls.retain(|key| s.library.contains(key));
                    if on_row {
                        s.controls.handle(s.library.current(), cx).focus(w, cx);
                    }
                }
                if let Some(opened) = followed {
                    s.set_design(opened, false, w, cx);
                }
                if s.superseded() && s.on_theme_control(w) {
                    s.controls.handle(StudioControl::EditCopy, cx).focus(w, cx);
                } else if !s.focus.contains_focused(w, cx) || !s.superseded() && s.focused(&StudioControl::EditCopy, w)
                {
                    s.focus_editor(w, cx);
                }
                match result {
                    Ok(outcome) => s.complete(outcome, w, cx),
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
                        if saving && s.superseded() {
                            s.offer_copy(w, cx);
                        } else if saving {
                            s.focus_editor(w, cx);
                            s.name.update(cx, |field, cx| field.select_all(w, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_theme_control(&self, w: &Window) -> bool {
        [
            StudioControl::Save,
            StudioControl::Apply,
            StudioControl::Export(ExportCommand::Open),
            StudioControl::Version(versions::Command::Open),
            StudioControl::Duplicate,
            StudioControl::Counterpart,
            StudioControl::Reset,
            StudioControl::Delete,
        ]
        .iter()
        .any(|key| self.focused(key, w))
    }

    fn focused(&self, key: &StudioControl, w: &Window) -> bool {
        self.controls.get(key).is_some_and(|h| h.is_focused(w))
    }

    fn complete(&mut self, outcome: Outcome, w: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            Outcome::Message(message) => self.message = message,
            Outcome::Decision(decision) => self.ask(decision, w, cx),
            Outcome::ArtworkStatus(status) => generation::Workspace::show(self, status, w, cx),
            Outcome::Versions(result) => {
                let (args, report) = *result;
                versions::Workspace::new(args, report).show(self, w, cx);
            }
            Outcome::Listed(id, message) => {
                self.library.show(false, Some(&id));
                self.browse(w, cx);
                self.message = message;
            }
            Outcome::Deleted(message) => {
                self.close_design(w);
                self.browse(w, cx);
                self.message = message;
            }
            Outcome::Opened(opened, message) => {
                let id = opened.theme.id().map(str::to_owned);
                self.set_design(*opened, id.is_none(), w, cx);
                if id.is_none() {
                    self.name_new_theme(w, cx);
                } else {
                    self.library.show(false, id.as_deref());
                    if self.library.sidebar {
                        self.browse(w, cx);
                    } else {
                        self.focus_editor(w, cx);
                    }
                }
                self.message = message;
            }
            Outcome::Picture(opened, Pick::Add) => self.wallpaper_added(*opened, w, cx),
            Outcome::Picture(opened, Pick::Study) => {
                self.set_design(*opened, true, w, cx);
                self.focus_editor(w, cx);
            }
            Outcome::Saved(saved) => self.finish_save(*saved, w, cx),
        }
    }

    fn wallpaper_added(&mut self, opened: Opened, w: &mut Window, cx: &mut Context<Self>) {
        self.show_opened(opened, true, w, cx);
        self.focus_editor(w, cx);
        let control = if self.previews.len() < PICTURE_LIMIT {
            StudioControl::AddBackground
        } else {
            StudioControl::Wallpaper(self.previews.len() - 1)
        };
        self.controls.handle(control, cx).focus(w, cx);
        self.message = "Wallpaper added. The selected picture will appear first.".into();
    }

    fn finish_save(&mut self, saved: Saved, w: &mut Window, cx: &mut Context<Self>) {
        let Saved {
            mut opened,
            revision,
            applied,
        } = saved;
        let newer = self.guard.revision() != revision;
        let edited = self.guard.is_dirty();
        if newer {
            opened.theme.name = self.name.read(cx).value().to_string();
        }
        let id = opened.theme.id().map(str::to_owned);
        let name = opened.theme.name.clone();
        self.show_opened(opened, newer, w, cx);
        if !self.library.standalone() {
            self.focus_editor(w, cx);
        }
        self.library.show(false, id.as_deref());
        self.message = match applied {
            None if id.as_deref() == Some(self.active.as_str()) => "Saved. Apply to update the desktop.".into(),
            None => "Saved. Desktop unchanged.".into(),
            Some(Ok(desktop)) => {
                self.active.clone_from(&desktop.active_theme.theme_id);
                if desktop.applications.warning().is_some() {
                    crowbaros_theme_studio::changed(format!("Applied “{name}”"), desktop.applications)
                } else if !desktop.changed {
                    format!("“{name}” is already on the desktop.")
                } else if desktop.appearance.wallpaper_pinned {
                    format!("Applied “{name}”. Your pinned picture stays.")
                } else {
                    format!("Applied “{name}”. Undo it in Studio Settings.")
                }
            }
            Some(Err(error)) => {
                self.error = true;
                let saved = if edited { "Saved, but the" } else { "The" };
                format!("{saved} desktop did not change. {}", error.message)
            }
        };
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
        if self.design.is_none() {
            self.set_design(Opened::blank(), false, w, cx);
        }
        self.artwork_command(ArtCommand::Open, true, w, cx);
    }

    fn save(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(theme) = &self.design else { return };
        let problem = if theme.name.trim().is_empty() {
            Some("Name your theme before saving.")
        } else {
            self.library.name_taken(theme)
        };
        if self.library.standalone() {
            self.focus_editor(w, cx);
        }
        if self.superseded() {
            self.message.clear();
            self.offer_copy(w, cx);
        } else if let Some(problem) = problem {
            self.focus_editor(w, cx);
            self.name.update(cx, |field, cx| field.select_all(w, cx));
            self.message = problem.into();
            self.error = true;
        } else {
            let revision = self.guard.revision();
            self.run_job(Job::Save { revision, apply }, w, cx);
        }
    }

    fn ask_about_theme(&mut self, reset: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some((id, version)) = self.design.as_ref().and_then(|theme| theme.id().zip(theme.version())) else {
            return;
        };
        let Some(entry) = self.library.entry(id) else { return };
        let active = self.active == id;
        let decision = if !reset {
            Decision::delete(entry, version, self.guard.is_dirty(), active)
        } else if entry.modified {
            Decision::reset(entry, version, active)
        } else {
            return;
        };
        self.ask(decision, w, cx);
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
        self.generation = None;
        if self
            .guard
            .request_close_if(self.guard.is_dirty() || self.colors.pending(cx) || self.art.pending(cx))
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
            Start::Blank => {
                self.set_design(Opened::blank(), false, w, cx);
                self.focus_editor(w, cx);
            }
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
            theme: self.design.as_mut()?,
            colors: &mut self.colors,
            palette: self.palette,
            previews: &self.previews,
            controls: &mut self.controls,
            focus: &self.focus,
            changed: false,
        };
        let result = update(&mut editor);
        if editor.changed {
            self.edit_theme();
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
                page.fetch_palette(themes::import_omarchy, w, cx);
            }
        }
        cx.notify();
    }

    fn open_export(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) || self.library.standalone() {
            return;
        }
        let Some(theme) = &self.design else { return };
        if self.guard.is_dirty() || !theme.unchanged() {
            self.error = true;
            self.message = "Save the theme before exporting.".into();
            return;
        }
        if self.superseded() {
            self.message.clear();
            self.offer_copy(w, cx);
            return;
        }
        if let Some(error) = crowbar_actions::appearance::export::name_error(&theme.name) {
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
        self.export = Some(export::Workspace::new(w, cx));
    }

    fn export_command(&mut self, command: ExportCommand, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) {
            return;
        }
        let Some(view) = &mut self.export else { return };
        let Some(theme) = &self.design else {
            return;
        };
        self.browsing = false;
        match view.command(command, &self.paths, theme, w, cx) {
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

    fn artwork_command(&mut self, command: ArtCommand, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if Self::single_row_only(w) {
            return;
        }
        let Some(theme) = &mut self.design else { return };
        let Some(outcome) = self.art.command(command, forward, theme, &self.paths, w, cx) else {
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
                self.edit_theme();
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
                self.guard.keep_editing();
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
                self.guard.keep_editing();
                if let Some(start) = self.pending.take() {
                    self.begin(start, w, cx);
                } else {
                    w.remove_window();
                }
                return;
            }
            _ => (),
        }
        if self.guard.confirming_close
            || self.review.is_some() && !matches!(action, Action::Review | Action::StepTheme(_))
            || self.decision.is_some() && !matches!(action, Action::CancelDecision | Action::ConfirmDecision)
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
                Action::Save | Action::Apply if self.with_colors(|e| e.finish_colors(w, cx)) == Some(true) => (),
                _ => return,
            }
        }
        if self.library.standalone() && matches!(action, Action::Mode(_) | Action::Study(_)) {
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
                self.library.show(false, None);
                self.browse(w, cx);
                let opens = !self.guard.is_dirty();
                self.pick_file(
                    "Review",
                    StudioControl::Install,
                    move |file| Job::ReviewInstall(file, opens),
                    w,
                    cx,
                );
            }
            Action::Browse => self.browse(w, cx),
            Action::Hidden => self.show_hidden(!self.library.hidden, w, cx),
            Action::Restore(id) => self.run_job(Job::Restore(id), w, cx),
            Action::Back => self.focus_editor(w, cx),
            Action::CheckArtwork
                if !Self::single_row_only(w) && !self.library.standalone() && self.previews.len() < PICTURE_LIMIT =>
            {
                self.run_job(Job::CheckArtwork, w, cx);
            }
            Action::Export(ExportCommand::Open) => self.open_export(w, cx),
            Action::Artwork(command) => self.artwork_command(command, true, w, cx),
            Action::Refresh => self.run_job(Job::Refresh, w, cx),
            Action::Save if self.guard.is_dirty() => self.save(false, w, cx),
            Action::Apply if !Self::single_row_only(w) => self.save(true, w, cx),
            Action::Duplicate => self.duplicate(w, cx),
            Action::Counterpart => self.make_counterpart(w, cx),
            Action::Reset => self.ask_about_theme(true, w, cx),
            Action::Delete => self.ask_about_theme(false, w, cx),
            Action::CancelDecision => self.decide(false, w, cx),
            Action::ConfirmDecision => self.decide(true, w, cx),
            Action::Review => {
                self.library.open = false;
                if self.review.take().is_none() {
                    self.review = Some(review::Sheet::new(self.design.as_ref().map(WorkingTheme::colors)));
                }
                self.controls.handle(StudioControl::Review, cx).focus(w, cx);
            }
            Action::StepTheme(forward) => {
                if let Some(sheet) = &mut self.review {
                    sheet.step(forward);
                }
            }
            Action::Show(index) => {
                if let Some(d) = &mut self.design
                    && d.selected() != Some(index)
                    && d.select(index).is_ok()
                {
                    self.edit_theme();
                    self.message = "This picture will be the first wallpaper.".into();
                    self.artwork_scroll.scroll_to_item(index);
                }
            }
            Action::Remove => self.remove_picture(w, cx),
            Action::Mode(_) | Action::Study(_) | Action::Accent(_) => {
                if let Some(theme) = &mut self.design {
                    let before = colors::Snapshot::from(&*theme);
                    match action {
                        Action::Mode(mode) if theme.appearance != mode => theme.appearance = mode,
                        Action::Study(study) if theme.study != study => theme.study = study,
                        Action::Accent(accent) if theme.accent != accent => theme.accent = accent,
                        _ => return,
                    }
                    self.colors.record(before);
                    self.edit_theme();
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
                StudioControl::KeepEditing | StudioControl::DiscardClose => self.guard.confirming_close,
                StudioControl::CancelDecision | StudioControl::ConfirmDecision => self.decision.is_some(),
                _ => !self.guard.confirming_close && self.decision.is_none(),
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
                | StudioControl::Duplicate
                | StudioControl::Counterpart
                | StudioControl::Version(versions::Command::Open)
                | StudioControl::Reset
                | StudioControl::Delete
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
pub(crate) fn run(initial: Option<Open>) -> std::process::ExitCode {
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
        KeyBinding::new("ctrl-b", BrowseLibrary, Some("ThemeStudio")),
        KeyBinding::new("ctrl-d", DuplicateTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-a", ApplyTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-s", SaveTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-e", ExportTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-1", Natural, Some("ThemeStudio")),
        KeyBinding::new("ctrl-2", Muted, Some("ThemeStudio")),
        KeyBinding::new("ctrl-3", Vivid, Some("ThemeStudio")),
        KeyBinding::new("ctrl-4", Monochrome, Some("ThemeStudio")),
        KeyBinding::new("ctrl-e", EditColors, Some("ThemeStudio")),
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
