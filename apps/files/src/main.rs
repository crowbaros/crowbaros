// SPDX-License-Identifier: MIT
mod assets;
mod cache;
mod controller;
mod fs_model;
mod launcher;
mod state;
mod theme;
mod transfer;
mod views;

use assets::Assets;
use cache::PaneLoadQueue;
use controller::{
    FilesController, OpenEntryAction, PaneLoadJob, PaneLoadResult, PromptSubmitAction, QuickPreviewJob,
    QuickPreviewResult, ReloadBatch, SidebarLoadJob,
};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle, bind_text_input_keys, bootstrap_app, spawn_theme_watcher};
use fs_model::{
    Entry, SortField,
    archive::{Action as ArchiveAction, Format},
};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, ImgResourceLoader, KeyBinding, Resource, ScrollHandle,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use launcher::SystemLauncher;
use state::{Location, Overlay, PromptMode, SavedState, ViewMode};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use theme::{ActiveTheme, FONT_UI, Palette};

actions!(
    files,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        SelectFirst,
        SelectLast,
        OpenSelected,
        QuickPreview,
        GoUp,
        GoBack,
        GoForward,
        ViewColumns,
        ViewList,
        ViewGrid,
        FocusPath,
        FocusSearch,
        CopyItem,
        CutItem,
        PasteItem,
        DuplicateItem,
        CompressItem,
        ChooseZip,
        ChooseTar,
        ExtendUp,
        ExtendDown,
        ExtractItem,
        CancelArchive,
        RenameItem,
        TrashItem,
        DeletePermanent,
        NewFolder,
        TogglePin,
        ToggleHidden,
        ToggleInspector,
        ToggleSplit,
        SwitchPane,
        OpenTerminal,
        OpenContextMenu,
        ToggleHelp,
        Refresh,
        CancelOverlay,
        Quit,
    ]
);

struct PendingFileDrag {
    origin: gpui::Point<gpui::Pixels>,
    // Each path with whether it is a directory.
    paths: Vec<(PathBuf, bool)>,
    // A plain click on a selected item narrows the selection only if released without dragging.
    collapse_to: Option<PathBuf>,
}

pub(crate) struct FilesApp {
    pending_drag: Option<PendingFileDrag>,
    focus: FocusHandle,
    active_theme: ActiveTheme,
    pub(crate) controller: FilesController,
    pub(crate) pane_scrolls: Vec<ScrollHandle>,
    pub(crate) prompt_input: Entity<TextInput>,
    _prompt_sub: Subscription,
    last_window_title: String,
    save_in_flight: bool,
    pending_save: Option<SavedState>,
    sidebar_in_flight: bool,
    pending_sidebar: Option<SidebarLoadJob>,
    pane_loads: PaneLoadQueue<PaneLoadJob>,
    quick_preview_loads: PaneLoadQueue<QuickPreviewJob>,
}

impl FilesApp {
    fn new(
        initial_dir: PathBuf,
        open_archive: bool,
        active_theme: ActiveTheme,
        saved: SavedState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = fs_model::home_dir();
        let launcher = Arc::new(SystemLauncher);

        let (controller, initial_job, sidebar_job) = FilesController::new(home, saved, initial_dir, launcher);

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.set_window_title("Files");

        let palette = Palette::from_active(&active_theme);
        let prompt_input = cx.new(|cx| {
            let mut input = TextInput::new("", 4096, cx)
                .with_style(TextInputStyle::Bare)
                .with_tab_stop(false);
            input.palette = palette;
            input
        });
        let _prompt_sub =
            cx.subscribe_in(
                &prompt_input,
                window,
                |this, _, event: &TextInputEvent, window, cx| match event {
                    TextInputEvent::Submit => this.submit_prompt(window, cx),
                    TextInputEvent::Cancel => this.close_prompt(window, cx),
                    TextInputEvent::Changed => {}
                },
            );

        spawn_theme_watcher(cx, |this, active, cx| {
            let next_palette = Palette::from_active(&active);
            this.active_theme = active;
            this.prompt_input.update(cx, |i, _| i.palette = next_palette);
            cx.notify();
        });

        let mut app = Self {
            pending_drag: None,
            focus,
            active_theme,
            controller,
            pane_scrolls: vec![ScrollHandle::new()],
            prompt_input,
            _prompt_sub,
            last_window_title: "Files".into(),
            save_in_flight: false,
            pending_save: None,
            sidebar_in_flight: false,
            pending_sidebar: None,
            pane_loads: PaneLoadQueue::default(),
            quick_preview_loads: PaneLoadQueue::default(),
        };
        app.sync_title(window);
        // Submit the primary pane's startup open ahead of the sidebar scan so even on a single-CPU
        // executor a hung mount during drive discovery never delays opening the initial folder.
        app.run_bg(
            move || initial_job.run(),
            move |this, result, cx| match result {
                Ok(result) => {
                    let archive_path = result.requested_archive().filter(|_| open_archive).map(Path::to_owned);
                    let (changed, follow_up) = this.controller.apply_initial_open(result);
                    if let Some(job) = follow_up {
                        this.spawn_pane_load(job, cx);
                    }
                    if changed {
                        log::info!(
                            "FILES event=opened path={} view={:?}",
                            this.controller.pane().location.title(&this.controller.home),
                            this.controller.saved.view_mode
                        );
                        if let Some(path) = archive_path {
                            this.run_archive(ArchiveAction::Extract, vec![path], cx);
                        }
                        this.sync_caches(cx);
                        cx.notify();
                    }
                }
                Err(_) => {
                    this.controller.recover_initial_open_panic();
                    cx.notify();
                }
            },
            cx,
        );
        app.spawn_sidebar_load(sidebar_job, cx);
        app
    }

    fn palette(&self) -> Palette {
        Palette::from_active(&self.active_theme)
    }

    fn sync_title(&mut self, window: &mut Window) {
        let loc = self.controller.pane().location.title(&self.controller.home);
        let title = format!("Files — {loc}");
        if title != self.last_window_title {
            window.set_window_title(&title);
            self.last_window_title = title;
        }
    }

    fn scroll_selected_into_view(&self) {
        if let (Some(idx), Some(handle)) = (
            self.controller.pane().selected,
            self.pane_scrolls.get(self.controller.active_pane),
        ) {
            handle.scroll_to_item(idx);
        }
    }

    /// GPUI keeps every decoded image until it is told to let go. Files lets go of each one when
    /// it leaves the screen or changes on disk, using only cached in-memory probe results.
    fn release_images_off_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in self.controller.plan_image_release() {
            let resource = Resource::Path(Arc::from(path.as_path()));
            if let Some(Ok(image)) = window.get_asset::<ImgResourceLoader>(&resource, cx) {
                cx.drop_image(image, Some(window));
            }
            cx.remove_asset::<ImgResourceLoader>(&resource);
        }
    }

    // ── Background task runners ───────────────────────────────────────────────

    fn save_pending(&self) -> bool {
        self.save_in_flight || self.pending_save.is_some()
    }

    fn maybe_finish_deferred_quit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.controller.should_finish_quit(self.save_pending()) {
            cx.quit();
            true
        } else {
            false
        }
    }

    pub(crate) fn request_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        let can_close = self.controller.request_quit(self.save_pending());
        if !can_close {
            cx.notify();
        }
        can_close
    }

    fn run_bg<R, Work, Apply>(&mut self, work: Work, apply: Apply, cx: &mut Context<Self>)
    where
        R: Send + 'static,
        Work: FnOnce() -> R + Send + 'static,
        Apply: FnOnce(&mut Self, std::thread::Result<R>, &mut Context<Self>) + 'static,
    {
        let task = cx
            .background_executor()
            .spawn(async move { std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| apply(this, result, cx));
        })
        .detach();
    }

    fn enqueue_save(&mut self, snapshot: SavedState, cx: &mut Context<Self>) {
        self.pending_save = Some(snapshot);
        if self.save_in_flight {
            return;
        }
        self.drain_pending_save(cx);
    }

    fn drain_pending_save(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.pending_save.take() else {
            self.maybe_finish_deferred_quit(cx);
            return;
        };
        self.save_in_flight = true;
        self.run_bg(
            move || snapshot.save(),
            |this, result, cx| {
                this.save_in_flight = false;
                if let Ok(Err(err)) = result {
                    this.controller.error = Some(err);
                    cx.notify();
                }
                this.drain_pending_save(cx);
            },
            cx,
        );
    }

    fn spawn_pane_load(&mut self, job: PaneLoadJob, cx: &mut Context<Self>) {
        if let Some(next) = self
            .pane_loads
            .enqueue(job.pane_id, job.generation, Arc::clone(&job.cancel), job)
        {
            self.run_pane_load(next, cx);
        }
    }

    fn run_pane_load(&mut self, job: PaneLoadJob, cx: &mut Context<Self>) {
        let pane_id = job.pane_id;
        let generation = job.generation;
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                for next in this.pane_loads.finish(pane_id, generation) {
                    this.run_pane_load(next, cx);
                }
                let load_result = result.unwrap_or_else(|_| PaneLoadResult {
                    pane_id,
                    generation,
                    entries: Err("Failed to load folder.".into()),
                });
                if this.controller.apply_pane_load(load_result) {
                    this.sync_caches(cx);
                    cx.notify();
                }
            },
            cx,
        );
    }

    // Deliberately keeps at most one sidebar scan running at a time (coalescing newer refreshes)
    // so repeated F5 presses on a hung mount in `/proc/mounts` never pile up blocked workers.
    fn spawn_sidebar_load(&mut self, job: SidebarLoadJob, cx: &mut Context<Self>) {
        self.pending_sidebar = Some(job);
        if self.sidebar_in_flight {
            return;
        }
        self.drain_pending_sidebar(cx);
    }

    fn drain_pending_sidebar(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.pending_sidebar.take() else {
            return;
        };
        self.sidebar_in_flight = true;
        self.run_bg(
            move || job.run(),
            |this, result, cx| {
                this.sidebar_in_flight = false;
                this.drain_pending_sidebar(cx);
                if let Ok(result) = result
                    && this.controller.apply_sidebar_load(result)
                {
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn spawn_reload(&mut self, batch: ReloadBatch, cx: &mut Context<Self>) {
        for pane_job in batch.pane_jobs {
            self.spawn_pane_load(pane_job, cx);
        }
        self.spawn_sidebar_load(batch.sidebar_job, cx);
        self.sync_caches(cx);
    }

    fn spawn_mutation(&mut self, job: controller::MutationJob, cx: &mut Context<Self>) {
        self.run_bg(
            move || job.run(),
            |this, result, cx| {
                let reload = match result {
                    Ok(result) => {
                        if result.spent_selection == Some(cx.clipboard_revision()) {
                            cx.write_to_clipboard(gpui::ClipboardItem { entries: Vec::new() });
                        }
                        this.controller.apply_mutation_result(result)
                    }
                    Err(_) => this.controller.recover_mutation_panic(),
                };
                if let Some(reload) = reload {
                    this.spawn_reload(reload, cx);
                }
                if !this.maybe_finish_deferred_quit(cx) {
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn spawn_launch(&mut self, job: controller::LaunchJob, cx: &mut Context<Self>) {
        self.run_bg(
            move || job.run(),
            |this, result, cx| {
                if let Ok(result) = result {
                    this.controller.apply_launch_result(result);
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn spawn_quick_preview(&mut self, job: QuickPreviewJob, cx: &mut Context<Self>) {
        if let Some(next) = self
            .quick_preview_loads
            .enqueue(0, job.generation, Arc::clone(&job.cancel), job)
        {
            self.run_quick_preview(next, cx);
        }
    }

    fn run_quick_preview(&mut self, job: QuickPreviewJob, cx: &mut Context<Self>) {
        let generation = job.generation;
        let path = job.entry.path.clone();
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                for next in this.quick_preview_loads.finish(0, generation) {
                    this.run_quick_preview(next, cx);
                }
                let preview = result.unwrap_or_else(|_| QuickPreviewResult::failed(generation, path));
                if this.controller.apply_quick_preview_result(preview) {
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn sync_caches(&mut self, cx: &mut Context<Self>) {
        self.schedule_columns(cx);
        self.schedule_image_probe(cx);
        self.schedule_inspector_preview(cx);
    }

    fn sync_selection_caches(&mut self, cx: &mut Context<Self>) {
        self.controller.unverify_offscreen_selected_image();
        self.schedule_columns(cx);
        if self.controller.saved.show_inspector || self.controller.overlay.is_some() {
            self.schedule_image_probe(cx);
        }
        self.schedule_inspector_preview(cx);
    }

    fn schedule_columns(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.controller.sync_columns_job() else {
            return;
        };
        let req = job.request();
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                let applied = match result {
                    Ok(result) => this.controller.apply_columns_result(result),
                    Err(_) => {
                        this.controller.columns_cache.abort_pending(&req);
                        false
                    }
                };
                this.schedule_columns(cx);
                if applied {
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn schedule_image_probe(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.controller.sync_image_probe_job() else {
            return;
        };
        let req = job.request();
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                let applied = match result {
                    Ok(result) => this.controller.apply_image_probe_result(result),
                    Err(_) => this.controller.image_probe.abort_pending(&req),
                };
                this.schedule_image_probe(cx);
                if applied {
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn schedule_inspector_preview(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.controller.sync_inspector_preview_job() else {
            return;
        };
        let req = job.request();
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                let applied = match result {
                    Ok(result) => this.controller.apply_inspector_preview_result(result),
                    Err(_) => {
                        this.controller.inspector_preview.abort_pending(&req);
                        false
                    }
                };
                this.schedule_inspector_preview(cx);
                if applied {
                    cx.notify();
                }
            },
            cx,
        );
    }

    // ── Coordinator methods called by views and action handlers ───────────────

    pub(crate) fn navigate_active(
        &mut self,
        target: Location,
        select_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_preview_loads.cancel_slot(0);
        self.end_prompt(window, cx);
        let job = self.controller.navigate_active(target, select_path);
        self.spawn_pane_load(job, cx);
        self.sync_caches(cx);
        self.sync_title(window);
        cx.notify();
    }

    pub(crate) fn navigate_in_pane(
        &mut self,
        pane_idx: usize,
        target: Location,
        select_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.controller.activate_pane(pane_idx);
        self.navigate_active(target, select_path, window, cx);
    }

    pub(crate) fn activate_pane(&mut self, pane_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.controller.activate_pane(pane_idx);
        self.sync_caches(cx);
        self.sync_title(window);
        cx.notify();
    }

    pub(crate) fn on_entry_click(
        &mut self,
        pane_idx: usize,
        row_idx: usize,
        event: &gpui::MouseDownEvent,
        entry: Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &self.controller.panes[pane_idx];
        let plain = !event.modifiers.control && !event.modifiers.shift;
        let draggable = event.click_count == 1 && !pane.location.is_trash();
        let keep_selection = draggable && plain && pane.is_selected(row_idx);
        if keep_selection {
            self.controller.activate_pane(pane_idx);
        } else {
            self.controller
                .select_entry(pane_idx, row_idx, event.modifiers.control, event.modifiers.shift);
        }
        self.sync_selection_caches(cx);
        if event.click_count >= 2 && plain {
            self.open_entry(entry, window, cx);
        } else {
            let pane = self.controller.pane();
            if draggable && pane.is_selected(row_idx) {
                self.pending_drag = Some(PendingFileDrag {
                    origin: event.position,
                    paths: pane
                        .selected_entries()
                        .into_iter()
                        .map(|entry| (entry.path.clone(), entry.is_dir))
                        .collect(),
                    collapse_to: keep_selection.then_some(entry.path),
                });
            }
            self.sync_title(window);
            cx.notify();
        }
    }

    fn drag_selection(&mut self, event: &gpui::MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(gpui::MouseButton::Left) {
            self.pending_drag = None;
            return;
        }
        if self
            .pending_drag
            .as_ref()
            .is_some_and(|drag| (event.position - drag.origin).magnitude() > 4.0)
            && let Some(drag) = self.pending_drag.take()
            && !window.start_external_drag(&gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(drag.paths)))
        {
            self.controller.error = Some("Could not start the file drag.".into());
            cx.notify();
        }
    }

    fn release_selection(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_drag.take().and_then(|drag| drag.collapse_to)
            && let Some(idx) = self
                .controller
                .pane()
                .entries
                .iter()
                .position(|entry| entry.path == path)
        {
            self.controller
                .select_entry(self.controller.active_pane, idx, false, false);
            self.sync_selection_caches(cx);
            cx.notify();
        }
    }

    pub(crate) fn on_entry_context_menu(
        &mut self,
        pane_idx: usize,
        row_idx: usize,
        entry: Entry,
        cx: &mut Context<Self>,
    ) {
        self.controller.open_context_menu_for(pane_idx, row_idx, entry);
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn reload_all(&mut self, prefer_select: Option<PathBuf>, cx: &mut Context<Self>) {
        let batch = self.controller.reload_all(prefer_select);
        self.spawn_reload(batch, cx);
        cx.notify();
    }

    pub(crate) fn open_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if !self.controller.pane().location.is_trash() && ArchiveAction::Extract.available(&entry) {
            self.run_archive(ArchiveAction::Extract, vec![entry.path], cx);
            return;
        }
        let had_prompt = self.controller.prompt.is_some();
        match self.controller.open_entry(entry) {
            OpenEntryAction::Navigate(job) => {
                if had_prompt {
                    window.focus(&self.focus, cx);
                }
                self.spawn_pane_load(job, cx);
                self.sync_caches(cx);
                self.sync_title(window);
            }
            OpenEntryAction::Mutation(job) => self.spawn_mutation(job, cx),
            OpenEntryAction::Launch(job) => self.spawn_launch(job, cx),
            OpenEntryAction::Busy => {}
        }
        cx.notify();
    }

    pub(crate) fn open_terminal_here(&mut self, cx: &mut Context<Self>) {
        let job = self.controller.open_terminal_here();
        self.spawn_launch(job, cx);
        cx.notify();
    }

    fn open_prompt(
        &mut self,
        mode: PromptMode,
        placeholder: &str,
        initial: &str,
        select_end: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_preview_loads.cancel_slot(0);
        self.controller.begin_prompt(mode);
        let palette = self.palette();
        let end = select_end.unwrap_or(initial.len());
        self.prompt_input.update(cx, |input, cx| {
            input.palette = palette;
            input.set_placeholder(placeholder.to_string(), cx);
            if select_end.is_some() {
                input.set_text_selected(initial.to_string(), 0..end, cx);
            } else {
                input.set_text(initial.to_string(), cx);
            }
        });
        let handle = self.prompt_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// A rename or new folder belongs to the folder it was started in, so leaving the folder ends it.
    fn end_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.cancel_prompt() {
            window.focus(&self.focus, cx);
        }
    }

    pub(crate) fn close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controller.cancel_prompt();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.prompt_input.read(cx).text().to_string();
        let action = self.controller.submit_prompt(value);
        if self.controller.prompt.is_none() {
            window.focus(&self.focus, cx);
        }
        match action {
            PromptSubmitAction::None => {}
            PromptSubmitAction::ResolvePath(job) => {
                self.run_bg(
                    move || job.run(),
                    |this, result, cx| {
                        if let Ok(result) = result
                            && let Some(pane_job) = this.controller.apply_path_resolve(result)
                        {
                            this.spawn_pane_load(pane_job, cx);
                            this.sync_caches(cx);
                        }
                        cx.notify();
                    },
                    cx,
                );
            }
            PromptSubmitAction::Navigate(job) => {
                self.spawn_pane_load(job, cx);
                self.sync_caches(cx);
                self.sync_title(window);
            }
            PromptSubmitAction::Mutation(job) => self.spawn_mutation(job, cx),
        }
        cx.notify();
    }

    pub(crate) fn restore_entry(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_restore(entry.clone()) {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    fn trash_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.controller.pane().selected_entry().cloned() {
            self.trash_entry(entry, cx);
        }
    }

    pub(crate) fn trash_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_trash(entry) {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    pub(crate) fn confirm_delete_permanent(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_delete_permanent(entry.clone()) {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    pub(crate) fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        let snapshot = self.controller.set_view_mode(mode);
        self.enqueue_save(snapshot, cx);
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn set_sort(&mut self, field: SortField, cx: &mut Context<Self>) {
        let batch = self.controller.set_sort(field);
        self.spawn_reload(batch, cx);
        cx.notify();
    }

    pub(crate) fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        let (snapshot, batch) = self.controller.toggle_hidden();
        self.enqueue_save(snapshot, cx);
        self.spawn_reload(batch, cx);
        cx.notify();
    }

    pub(crate) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.controller.toggle_inspector();
        self.enqueue_save(snapshot, cx);
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        let active = self.controller.active_pane;
        if let Some(job) = self.controller.toggle_split() {
            self.pane_scrolls.push(ScrollHandle::new());
            self.spawn_pane_load(job, cx);
        } else {
            let keep_scroll = self.pane_scrolls.remove(active);
            self.pane_scrolls = vec![keep_scroll];
            let live_ids: Vec<u64> = self.controller.panes.iter().map(|p| p.id).collect();
            self.pane_loads.retain_panes(&live_ids);
        }
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn toggle_pin_current(&mut self, target_dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.controller.toggle_pin_current(target_dir) {
            self.enqueue_save(snapshot, cx);
        }
        cx.notify();
    }

    pub(crate) fn paste_into_active(&mut self, cx: &mut Context<Self>) {
        for mime in [transfer::FILES_CUT, transfer::GNOME_FILES, transfer::URI_LIST] {
            if let Some((owned, reader)) = cx.open_clipboard_mime(mime) {
                let job = if owned && mime == transfer::FILES_CUT {
                    // A completed or dismissed local cut is spent even while we still own the selection.
                    self.controller.start_paste(cx.clipboard_revision())
                } else {
                    let kde_marker = if mime == transfer::URI_LIST {
                        cx.open_clipboard_mime(transfer::KDE_CUT).map(|(_, reader)| reader)
                    } else {
                        None
                    };
                    let offer = transfer::ClipboardOffer {
                        mime,
                        data: reader,
                        kde_marker,
                    };
                    self.controller.start_clipboard_read(offer, cx.clipboard_revision())
                };
                if let Some(job) = job {
                    self.spawn_mutation(job, cx);
                }
                cx.notify();
                return;
            }
        }
        self.controller.error = Some("The clipboard contains no files.".into());
        cx.notify();
    }

    pub(crate) fn open_quick_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.toggle_quick_preview() {
            self.spawn_quick_preview(job, cx);
        } else {
            self.quick_preview_loads.cancel_slot(0);
        }
        self.schedule_image_probe(cx);
        cx.notify();
    }

    pub(crate) fn open_quick_preview_for(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.open_quick_preview_for(entry) {
            self.spawn_quick_preview(job, cx);
        } else {
            self.quick_preview_loads.cancel_slot(0);
        }
        self.schedule_image_probe(cx);
        cx.notify();
    }

    pub(crate) fn toggle_simple_overlay(&mut self, target: Overlay, cx: &mut Context<Self>) {
        self.quick_preview_loads.cancel_slot(0);
        self.controller.toggle_simple_overlay(target);
        self.schedule_image_probe(cx);
        cx.notify();
    }

    pub(crate) fn show_confirm_delete(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.quick_preview_loads.cancel_slot(0);
        self.controller.show_confirm_delete(entry);
        cx.notify();
    }

    pub(crate) fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.quick_preview_loads.cancel_slot(0);
        self.controller.dismiss_overlay();
        self.schedule_image_probe(cx);
        cx.notify();
    }

    pub(crate) fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.controller.dismiss_notice();
        cx.notify();
    }

    fn apply_history_nav(&mut self, job: Option<PaneLoadJob>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(job) = job {
            self.quick_preview_loads.cancel_slot(0);
            window.focus(&self.focus, cx);
            self.spawn_pane_load(job, cx);
            self.sync_caches(cx);
            self.sync_title(window);
            cx.notify();
        }
    }

    // ── Action handlers ───────────────────────────────────────────────────────

    /// How far Up and Down move: a row of Grid as the active pane shows it, else one item.
    fn row_step(&self) -> usize {
        match (
            self.controller.saved.view_mode,
            self.pane_scrolls.get(self.controller.active_pane),
        ) {
            (ViewMode::Grid, Some(scroll)) => views::grid_columns(f32::from(scroll.bounds().size.width)),
            _ => 1,
        }
    }

    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            return;
        }
        let step = -(self.row_step() as isize);
        self.controller.pane_mut().move_selection(step);
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            return;
        }
        let step = self.row_step() as isize;
        self.controller.pane_mut().move_selection(step);
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    fn on_move_left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            return;
        }
        if self.controller.saved.view_mode == ViewMode::Grid {
            self.controller.pane_mut().move_selection(-1);
            self.sync_selection_caches(cx);
            self.scroll_selected_into_view();
            cx.notify();
        } else {
            let job = self.controller.go_up();
            self.apply_history_nav(job, window, cx);
        }
    }

    fn on_move_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            return;
        }
        if self.controller.saved.view_mode == ViewMode::Grid {
            self.controller.pane_mut().move_selection(1);
            self.sync_selection_caches(cx);
            self.scroll_selected_into_view();
            cx.notify();
        } else if let Some(entry) = self.controller.pane().selected_entry().cloned()
            && entry.is_dir
        {
            self.navigate_active(Location::Directory(entry.path), None, window, cx);
        }
    }

    fn on_select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        self.controller.pane_mut().select_first();
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    fn on_select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        self.controller.pane_mut().select_last();
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    fn on_open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            return;
        }
        if let Some(entry) = self.controller.pane().selected_entry().cloned() {
            self.open_entry(entry, window, cx);
        }
    }

    fn on_go_up(&mut self, _: &GoUp, window: &mut Window, cx: &mut Context<Self>) {
        let job = self.controller.go_up();
        self.apply_history_nav(job, window, cx);
    }

    pub(crate) fn on_go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        let job = self.controller.go_back();
        self.apply_history_nav(job, window, cx);
    }

    pub(crate) fn on_go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        let job = self.controller.go_forward();
        self.apply_history_nav(job, window, cx);
    }

    pub(crate) fn on_focus_path(&mut self, _: &FocusPath, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .controller
            .pane()
            .location
            .directory()
            .map(|p| fs_model::display_path(p, &self.controller.home))
            .unwrap_or_else(|| "~".into());
        self.open_prompt(
            PromptMode::Path,
            "Type a path…",
            &current,
            Some(current.len()),
            window,
            cx,
        );
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        let existing = match &self.controller.pane().location {
            Location::Search { query, .. } => query.clone(),
            _ => String::new(),
        };
        self.open_prompt(
            PromptMode::Search,
            "Search here and below…",
            &existing,
            None,
            window,
            cx,
        );
    }

    pub(crate) fn rename_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.pane().location.is_trash() {
            return;
        }
        let stem_end = fs_model::rename_stem_end(&entry.name, entry.is_dir);
        self.open_prompt(
            PromptMode::Rename(entry.path),
            "New name",
            &entry.name,
            Some(stem_end),
            window,
            cx,
        );
    }

    pub(crate) fn on_rename(&mut self, _: &RenameItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.controller.pane().selected_entry().cloned() {
            self.rename_entry(entry, window, cx);
        }
    }

    pub(crate) fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.controller.pane().location.directory().map(Path::to_path_buf) else {
            return;
        };
        self.open_prompt(
            PromptMode::NewFolder(dir),
            "New folder name",
            "New folder",
            Some("New folder".len()),
            window,
            cx,
        );
    }

    fn publish_clipboard(&self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(transfer::offer(&self.controller.clipboard));
        cx.notify();
    }

    pub(crate) fn copy_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.controller.copy_entry(entry);
        self.publish_clipboard(cx);
    }

    pub(crate) fn on_copy(&mut self, _: &CopyItem, _: &mut Window, cx: &mut Context<Self>) {
        if self.controller.copy_selected() {
            self.publish_clipboard(cx);
        }
    }

    pub(crate) fn cut_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.controller.cut_entry(entry) {
            self.publish_clipboard(cx);
        }
    }

    pub(crate) fn on_cut(&mut self, _: &CutItem, _: &mut Window, cx: &mut Context<Self>) {
        if self.controller.cut_selected() {
            self.publish_clipboard(cx);
        }
    }

    fn choose_compression(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.controller.pane().location.is_trash() {
            return;
        }
        let pane = self.controller.pane();
        let mut entries = pane.selected_entries();
        if !entries.iter().any(|e| e.path == entry.path) {
            entries = vec![&entry];
        }
        if entries
            .iter()
            .all(|e| ArchiveAction::Compress(Format::Zip).available(e))
        {
            self.controller.overlay = Some(Overlay::Compress(entries.iter().map(|e| e.path.clone()).collect()));
        } else {
            self.controller.error = Some("Select regular files or folders to compress.".into());
        }
        cx.notify();
    }

    fn compress_as(&mut self, format: Format, cx: &mut Context<Self>) {
        if matches!(self.controller.overlay, Some(Overlay::Compress(_)))
            && let Some(Overlay::Compress(paths)) = self.controller.overlay.take()
        {
            self.run_archive(ArchiveAction::Compress(format), paths, cx);
        }
    }

    fn extend_selection(&mut self, direction: isize, cx: &mut Context<Self>) {
        let step = direction * self.row_step() as isize;
        self.controller.pane_mut().extend_selection(step);
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    fn run_archive(&mut self, action: ArchiveAction, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_archive(action, paths) {
            let progress = self.controller.archive_progress.as_ref().unwrap().clone();
            self.spawn_mutation(job, cx);
            cx.spawn(async move |this, cx| {
                let mut previous = 0;
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    let active = this.update(cx, |this, cx| {
                        if !this
                            .controller
                            .archive_progress
                            .as_ref()
                            .is_some_and(|p| Arc::ptr_eq(p, &progress))
                        {
                            return false;
                        }
                        let current = progress.bytes();
                        if current != previous {
                            previous = current;
                            cx.notify();
                        }
                        true
                    });
                    if !matches!(active, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn cancel_archive(&mut self) {
        if let Some(progress) = &self.controller.archive_progress {
            progress.cancel();
        }
    }

    pub(crate) fn duplicate_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_duplicate_entry(entry) {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    pub(crate) fn on_duplicate(&mut self, _: &DuplicateItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_duplicate() {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        if self.request_window_close(cx) {
            cx.quit();
        }
    }

    fn on_cancel_overlay(&mut self, _: &CancelOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.overlay.is_some() {
            self.dismiss_overlay(cx);
        } else if self.controller.prompt.is_some() {
            self.close_prompt(window, cx);
        } else if matches!(self.controller.pane().location, Location::Search { .. }) {
            let root = self
                .controller
                .pane()
                .location
                .directory()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.controller.home.clone());
            self.navigate_active(Location::Directory(root), None, window, cx);
        } else if !self.controller.clipboard.is_empty()
            || self.controller.status.is_some()
            || self.controller.error.is_some()
        {
            self.dismiss_notice(cx);
        }
    }
}

impl Render for FilesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.controller.active_pane != self.controller.prompt_pane {
            self.end_prompt(window, cx);
        }
        if self.controller.prompt.is_none() && self.prompt_input.read(cx).focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        self.sync_title(window);
        self.release_images_off_screen(window, cx);
        let p = self.palette();
        let center_bar = views::panes::render_center_bars(self, p, cx);
        let footer_notice = views::panes::render_footer_notice(self, p, cx);
        let overlay = views::overlays::render_overlay(self, p, cx);

        let mut panes_row = div().flex_1().min_h(px(0.)).flex();
        for idx in 0..self.controller.panes.len() {
            panes_row = panes_row.child(views::panes::render_pane(self, idx, p, cx));
        }

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font_family(FONT_UI)
            .key_context(root_key_context(
                self.controller.prompt.is_some(),
                self.controller.overlay.is_some(),
            ))
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.pending_drag = None))
            .on_mouse_move(cx.listener(Self::drag_selection))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(Self::release_selection))
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.pending_drag = None),
            )
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_move_left))
            .on_action(cx.listener(Self::on_move_right))
            .on_action(cx.listener(Self::on_select_first))
            .on_action(cx.listener(Self::on_select_last))
            .on_action(cx.listener(Self::on_open_selected))
            .on_action(cx.listener(|this, _: &QuickPreview, _, cx| this.open_quick_preview(cx)))
            .on_action(cx.listener(Self::on_go_up))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(|this, _: &ViewColumns, _, cx| this.set_view_mode(ViewMode::Columns, cx)))
            .on_action(cx.listener(|this, _: &ViewList, _, cx| this.set_view_mode(ViewMode::List, cx)))
            .on_action(cx.listener(|this, _: &ViewGrid, _, cx| this.set_view_mode(ViewMode::Grid, cx)))
            .on_action(cx.listener(Self::on_focus_path))
            .on_action(cx.listener(Self::on_focus_search))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(|this, _: &PasteItem, _, cx| this.paste_into_active(cx)))
            .on_action(cx.listener(|this, _: &ChooseZip, _, cx| this.compress_as(Format::Zip, cx)))
            .on_action(cx.listener(|this, _: &ChooseTar, _, cx| this.compress_as(Format::TarZst, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.extend_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.extend_selection(1, cx)))
            .on_action(cx.listener(Self::on_duplicate))
            .on_action(cx.listener(|this, _: &CompressItem, _, cx| {
                if let Some(e) = this.controller.pane().selected_entry().cloned() {
                    this.choose_compression(e, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExtractItem, _, cx| {
                if let Some(e) = this
                    .controller
                    .pane()
                    .selected_entry()
                    .filter(|e| ArchiveAction::Extract.available(e))
                {
                    this.run_archive(ArchiveAction::Extract, vec![e.path.clone()], cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelArchive, _, _| this.cancel_archive()))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(|this, _: &TrashItem, _, cx| this.trash_selected(cx)))
            .on_action(cx.listener(|this, _: &DeletePermanent, _, cx| {
                if let Some(entry) = this.controller.pane().selected_entry().cloned() {
                    this.show_confirm_delete(entry, cx);
                }
            }))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| this.toggle_pin_current(None, cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden(cx)))
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| this.toggle_inspector(cx)))
            .on_action(cx.listener(|this, _: &ToggleSplit, _, cx| this.toggle_split(cx)))
            .on_action(cx.listener(|this, _: &SwitchPane, w, cx| {
                if this.controller.panes.len() > 1 {
                    let next = (this.controller.active_pane + 1) % this.controller.panes.len();
                    this.activate_pane(next, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| this.open_terminal_here(cx)))
            .on_action(cx.listener(|this, _: &OpenContextMenu, _, cx| {
                if let Some(entry) = this.controller.pane().selected_entry().cloned() {
                    this.controller.show_context_menu(entry);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleHelp, _, cx| {
                this.toggle_simple_overlay(Overlay::Help, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.reload_all(None, cx)))
            .on_action(cx.listener(Self::on_cancel_overlay))
            .on_action(cx.listener(Self::on_quit))
            .child(views::header::render_header(self, p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(views::sidebar::render_sidebar(self, p, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .when_some(center_bar, |d, bar| d.child(bar))
                            .child(panes_row)
                            .when_some(footer_notice, |d, bar| d.child(bar)),
                    )
                    .when(self.controller.saved.show_inspector, |d| {
                        d.child(views::inspector::render_inspector(self, p, cx))
                    }),
            )
            .when_some(overlay, |d, ov| d.child(ov))
    }
}

enum CliAction {
    ExitOk,
    Launch(PathBuf),
    Open(PathBuf),
}

fn parse_cli(args: &[OsString], home: &Path) -> Result<CliAction, String> {
    match args {
        [flag, tail @ ..]
            if flag == "--open" && tail.len() <= 1 && tail.first().is_none_or(|p| !p.as_bytes().starts_with(b"-")) =>
        {
            match parse_cli(tail, home)? {
                CliAction::Launch(path) => Ok(CliAction::Open(path)),
                _ => Err("Expected a path or file URI.".into()),
            }
        }
        [] => Ok(CliAction::Launch(home.to_path_buf())),
        [arg] if *arg == "--version" || *arg == "-V" => {
            println!("crowbaros-files {} (GPUI 0.3.15; Wayland)", env!("CARGO_PKG_VERSION"));
            Ok(CliAction::ExitOk)
        }
        [arg] if *arg == "--help" || *arg == "-h" => {
            println!("Usage: crowbaros-files [--version] [PATH|file://URI]");
            Ok(CliAction::ExitOk)
        }
        [arg] if !arg.as_bytes().starts_with(b"-") => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| home.to_path_buf());
            if let Some(uri_path) = crowbar_fs::parse_file_uri_lenient(arg) {
                return Ok(CliAction::Launch(fs_model::normalize_path(&uri_path)));
            }
            // A path is taken as given, byte for byte, spaces and all.
            Ok(CliAction::Launch(fs_model::normalize_path(&cwd.join(arg))))
        }
        _ => Err("Usage: crowbaros-files [--version] [PATH]".into()),
    }
}

/// Files' own keys. Every context the root can be in binds Escape, so the keyboard always has a
/// way out.
fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", MoveUp, Some("FilesBrowser")),
        KeyBinding::new("down", MoveDown, Some("FilesBrowser")),
        KeyBinding::new("left", MoveLeft, Some("FilesBrowser")),
        KeyBinding::new("right", MoveRight, Some("FilesBrowser")),
        KeyBinding::new("home", SelectFirst, Some("FilesBrowser")),
        KeyBinding::new("end", SelectLast, Some("FilesBrowser")),
        KeyBinding::new("enter", OpenSelected, Some("FilesBrowser")),
        KeyBinding::new("space", QuickPreview, Some("FilesBrowser")),
        KeyBinding::new("backspace", GoUp, Some("FilesBrowser")),
        KeyBinding::new("alt-left", GoBack, Some("FilesBrowser")),
        KeyBinding::new("alt-right", GoForward, Some("FilesBrowser")),
        KeyBinding::new("ctrl-1", ViewColumns, Some("FilesBrowser")),
        KeyBinding::new("ctrl-2", ViewList, Some("FilesBrowser")),
        KeyBinding::new("ctrl-3", ViewGrid, Some("FilesBrowser")),
        KeyBinding::new("ctrl-l", FocusPath, Some("FilesBrowser")),
        KeyBinding::new("/", FocusSearch, Some("FilesBrowser")),
        KeyBinding::new("ctrl-c", CopyItem, Some("FilesBrowser")),
        KeyBinding::new("ctrl-x", CutItem, Some("FilesBrowser")),
        KeyBinding::new("ctrl-v", PasteItem, Some("FilesBrowser")),
        KeyBinding::new("shift-up", ExtendUp, Some("FilesBrowser")),
        KeyBinding::new("shift-down", ExtendDown, Some("FilesBrowser")),
        KeyBinding::new("z", ChooseZip, Some("FilesOverlay")),
        KeyBinding::new("t", ChooseTar, Some("FilesOverlay")),
        KeyBinding::new("ctrl-shift-c", CompressItem, Some("FilesBrowser")),
        KeyBinding::new("ctrl-shift-e", ExtractItem, Some("FilesBrowser")),
        KeyBinding::new("ctrl-escape", CancelArchive, Some("FilesBrowser")),
        KeyBinding::new("ctrl-d", DuplicateItem, Some("FilesBrowser")),
        KeyBinding::new("f2", RenameItem, Some("FilesBrowser")),
        KeyBinding::new("delete", TrashItem, Some("FilesBrowser")),
        KeyBinding::new("shift-delete", DeletePermanent, Some("FilesBrowser")),
        KeyBinding::new("ctrl-shift-n", NewFolder, Some("FilesBrowser")),
        KeyBinding::new("ctrl-p", TogglePin, Some("FilesBrowser")),
        KeyBinding::new("ctrl-h", ToggleHidden, Some("FilesBrowser")),
        KeyBinding::new("ctrl-i", ToggleInspector, Some("FilesBrowser")),
        KeyBinding::new("ctrl-alt-n", ToggleSplit, Some("FilesBrowser")),
        KeyBinding::new("tab", SwitchPane, Some("FilesBrowser")),
        KeyBinding::new("ctrl-shift-t", OpenTerminal, Some("FilesBrowser")),
        KeyBinding::new("alt-enter", OpenContextMenu, Some("FilesBrowser")),
        KeyBinding::new("?", ToggleHelp, Some("FilesBrowser")),
        KeyBinding::new("f5", Refresh, Some("FilesBrowser")),
        KeyBinding::new("ctrl-r", Refresh, Some("FilesBrowser")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesBrowser")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesBrowser")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesOverlay")),
        KeyBinding::new("escape", CancelOverlay, Some("FilesPrompting")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesPrompting")),
        KeyBinding::new("space", QuickPreview, Some("FilesOverlay")),
        KeyBinding::new("?", ToggleHelp, Some("FilesOverlay")),
        KeyBinding::new("ctrl-q", Quit, Some("FilesOverlay")),
    ]
}

/// Browser keys apply only while nothing else has the keyboard: while a prompt is open they would
/// eat typed characters, and while an overlay is open they would act on a selection it hides.
fn root_key_context(prompt_open: bool, overlay_open: bool) -> &'static str {
    if prompt_open {
        "FilesPrompting"
    } else if overlay_open {
        "FilesOverlay"
    } else {
        "FilesBrowser"
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let home = fs_model::home_dir();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (initial_dir, open_archive) = match parse_cli(&args, &home) {
        Ok(CliAction::ExitOk) => return,
        Ok(CliAction::Launch(path)) => (path, false),
        Ok(CliAction::Open(path)) => (path, true),
        Err(e) => {
            eprintln!("Files: {e}");
            std::process::exit(1);
        }
    };

    // Load initial theme and saved preferences once before starting the GPUI UI loop.
    let active_theme = theme::load_active_theme();
    let saved = SavedState::load();

    let app = gpui_platform::application();
    app.with_assets(Assets).run(move |cx: &mut App| {
        bootstrap_app(cx);

        bind_text_input_keys(cx);
        cx.bind_keys(key_bindings());

        let bounds = Bounds::centered(None, size(px(1160.), px(740.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(780.), px(520.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Files".into()),
                    ..Default::default()
                }),
                app_id: Some("com.crowbaros.Files".into()),
                ..Default::default()
            },
            |w, cx| {
                let entity = cx.new(|cx| FilesApp::new(initial_dir, open_archive, active_theme, saved, w, cx));
                let weak = entity.downgrade();
                w.on_window_should_close(cx, move |_window, cx| {
                    weak.update(cx, |this, cx| this.request_window_close(cx))
                        .unwrap_or(true)
                });
                entity
            },
        )
        .expect("open Files window");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_by_the_columns_its_pane_shows() {
        // Padding 14 each side, tiles 124 wide with 10 between them.
        assert_eq!(views::grid_columns(28. + 124.), 1);
        assert_eq!(views::grid_columns(28. + 124. * 2. + 10.), 2);
        assert_eq!(views::grid_columns(28. + 124. * 2. + 10. - 1.), 1);
        assert_eq!(views::grid_columns(28. + 124. * 4. + 30.), 4);
        assert_eq!(views::grid_columns(28. + 124. * 7. + 60.), 7);
        // Not laid out yet, or narrower than a tile: one at a time.
        assert_eq!(views::grid_columns(0.), 1);
        assert_eq!(views::grid_columns(60.), 1);
    }

    #[test]
    fn every_root_context_has_a_way_out() {
        let bindings = key_bindings();
        for (prompt, overlay) in [(false, false), (true, false), (false, true)] {
            let context = root_key_context(prompt, overlay);
            assert!(
                bindings.iter().any(|b| {
                    b.predicate().is_some_and(|p| p.to_string() == context)
                        && b.keystrokes()
                            .iter()
                            .map(|k| k.unparse(gpui::OperatingSystem::Linux))
                            .collect::<Vec<_>>()
                            == ["escape"]
                }),
                "{context} has no Escape"
            );
        }
    }

    #[test]
    fn browser_keys_stand_down_while_a_prompt_or_overlay_is_open() {
        assert_eq!(root_key_context(false, false), "FilesBrowser");
        assert_eq!(root_key_context(true, false), "FilesPrompting");
        assert_eq!(root_key_context(true, true), "FilesPrompting");
        assert_eq!(root_key_context(false, true), "FilesOverlay");
    }

    #[test]
    fn cli_parses_version_and_paths() {
        let home = Path::new("/home/crowbar");
        assert!(matches!(
            parse_cli(&[], home).unwrap(),
            CliAction::Launch(p) if p == home
        ));
        assert!(matches!(
            parse_cli(&["--version".into()], home).unwrap(),
            CliAction::ExitOk
        ));
        assert!(matches!(
            parse_cli(&["file:///tmp/demo".into()], home).unwrap(),
            CliAction::Launch(p) if p == Path::new("/tmp/demo")
        ));
        assert!(parse_cli(&["--bogus".into()], home).is_err());

        use std::os::unix::ffi::OsStringExt;
        let odd = OsString::from_vec(b"/tmp/caf\xe9 ".to_vec());
        assert!(matches!(
            parse_cli(&[odd], home).unwrap(),
            CliAction::Launch(p) if p.as_os_str().as_bytes() == b"/tmp/caf\xe9 "
        ));
    }

    #[test]
    fn interface_text_uses_manrope_and_reserves_mono_for_technical_data() {
        let ui_files: [(&str, &str); 6] = [
            (
                "main.rs",
                include_str!("main.rs")
                    .split("#[cfg(test)]")
                    .next()
                    .expect("test module marker"),
            ),
            ("views/header.rs", include_str!("views/header.rs")),
            ("views/sidebar.rs", include_str!("views/sidebar.rs")),
            ("views/panes.rs", include_str!("views/panes.rs")),
            ("views/inspector.rs", include_str!("views/inspector.rs")),
            ("views/overlays.rs", include_str!("views/overlays.rs")),
        ];

        let mut mono_sites = 0usize;
        for (name, code) in ui_files {
            assert!(
                !code.contains(".font_family(\"IBM Plex Mono\")"),
                "{name} must not hardcode IBM Plex Mono; inherit FONT_UI or use FONT_MONO only for technical data"
            );
            assert!(
                !code.contains(".font_family(\"Manrope\")"),
                "{name} must use theme::FONT_UI instead of raw font literals"
            );
            assert!(
                !code.contains(".text_size(px(10.") && !code.contains(".text_size(px(10))"),
                "{name} copy must not drop below DESIGN.md technical size (11px)"
            );
            mono_sites += code
                .lines()
                .filter(|line| line.contains(".font_family(") && line.contains("FONT_MONO"))
                .count();
        }

        // Root window sets FONT_UI (Manrope); FONT_MONO appears strictly on technical-data sites:
        // 1. Path prompt input, 2. Breadcrumb "/" separator, 3. Breadcrumb path segment,
        // 4. List size/count column, 5. List date column, 6. Split-pane directory path header,
        // 7. Inspector text snippet, 8. Inspector metadata values, 9. View menu shortcut hints,
        // 10. Context menu shortcut hints, 11. Quick preview text body, 12. Help shortcut keys,
        // 13. Compression format shortcut keys.
        assert_eq!(
            mono_sites, 13,
            "unexpected FONT_MONO call count ({mono_sites}); update this list only for genuine technical data"
        );
        assert!(
            ui_files[0].1.contains(".font_family(FONT_UI)"),
            "root view must set theme::FONT_UI"
        );
    }

    #[test]
    fn views_and_render_perform_no_disk_io_or_process_spawning() {
        let view_files: [(&str, &str); 5] = [
            ("views/header.rs", include_str!("views/header.rs")),
            ("views/sidebar.rs", include_str!("views/sidebar.rs")),
            ("views/panes.rs", include_str!("views/panes.rs")),
            ("views/inspector.rs", include_str!("views/inspector.rs")),
            ("views/overlays.rs", include_str!("views/overlays.rs")),
        ];
        let forbidden = [
            "std::fs",
            "fs::",
            ".is_dir()",
            ".is_file()",
            ".exists()",
            "metadata(",
            "canonicalize(",
            "read_directory",
            "still_image_size",
            "probe_image",
            "read_text_preview",
            "read_recents",
            "read_trash",
            "search_below",
            "home_folders",
            "drives(",
            "item_identity",
            "normalize_path",
            "fs_model::copy_entry",
            "fs_model::move_entry",
            "fs_model::rename_entry",
            "delete_permanently",
            "move_to_trash",
            "restore_from_trash",
            "Command::new",
        ];
        for (name, code) in view_files {
            for pat in forbidden {
                assert!(
                    !code.contains(pat),
                    "{name} must not perform disk I/O or spawn processes ({pat})"
                );
            }
        }
        // Check all of `FilesApp` and `Render` in `main.rs` (excluding CLI startup parsing).
        let app_code = include_str!("main.rs")
            .split("enum CliAction")
            .next()
            .expect("CliAction marker");
        for pat in forbidden {
            assert!(
                !app_code.contains(pat),
                "FilesApp/Render in main.rs must delegate disk I/O and process spawning to background jobs ({pat})"
            );
        }
    }

    #[test]
    fn parse_cli_decodes_non_utf8_file_uris_byte_for_byte() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(b"file://laptop/tmp/dir-\xff-%20".to_vec());
        let action = parse_cli(&[raw], Path::new("/home/alex")).unwrap();
        match action {
            CliAction::Launch(path) => {
                assert_eq!(path.as_os_str().as_bytes(), b"/tmp/dir-\xff- ");
            }
            _ => panic!("expected Launch"),
        }
    }
}
