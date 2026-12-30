// SPDX-License-Identifier: MIT

use crate::{
    CancelArchive, CancelOverlay, ChooseTar, ChooseZip, CompressItem, CopyFullPath, CopyItem, CreateTheme, CutItem,
    DeletePermanent, DuplicateItem, ExtendDown, ExtendUp, ExtractItem, FocusPath, FocusSearch, FollowThemeWallpaper,
    GoBack, GoForward, GoUp, MoveDown, MoveLeft, MoveRight, MoveUp, NewFolder, OpenContextMenu, OpenSelected,
    OpenTerminal, PasteItem, PinWallpaper, QuickPreview, Quit, Refresh, RenameItem, SelectFirst, SelectLast,
    SendToDevice, SwitchPane, ToggleHelp, ToggleHidden, ToggleInspector, TogglePin, ToggleSplit, TrashItem,
    ViewColumns, ViewGrid, ViewList,
    app_icon::AppIcon,
    cache::PaneLoadQueue,
    controller::{
        self, FilesController, OpenEntryAction, PaneLoadJob, PaneLoadResult, PromptSubmitAction, QuickPreviewJob,
        QuickPreviewResult, ReloadBatch, SidebarLoadJob,
    },
    fs_model::{
        self, Entry, SortField,
        archive::{Action as ArchiveAction, Format},
    },
    launcher::SystemLauncher,
    layout::{self, PaneScroll, PaneSpot},
    photo::PhotoOutcome,
    root_key_context,
    state::{FileSelection, FolderChoices, Location, MenuAnchor, OpenWith, Overlay, PromptMode, SavedState, ViewMode},
    transfer,
};
use crowbar_actions::open_with::FileApp;
use crowbar_ui::{
    TEXT_BODY, TextInput, TextInputEvent, TextInputStyle, UiPalette, WindowControlFocus, quote::QuoteRequest,
    watch_user_palette,
};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, ImgResourceLoader, Pixels, Point, Resource, Subscription,
    Window, div, prelude::*, rgb,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

struct PendingFileDrag {
    origin: gpui::Point<gpui::Pixels>,
    // Each path with whether it is a directory.
    paths: Vec<(PathBuf, bool)>,
    // A plain click on a selected item narrows the selection only if released without dragging.
    collapse_to: Option<PathBuf>,
}

pub(crate) struct FilesApp {
    pub(crate) picker: Option<crowbar_protocol::picker::Picker>,
    pub(crate) picker_output: Option<std::io::Stdout>,
    pub(crate) save_form: Option<crate::save::SaveForm>,
    pending_drag: Option<PendingFileDrag>,
    focus: FocusHandle,
    pub(crate) window_controls_focus: WindowControlFocus,
    pub(crate) menu_focus: crate::focus::ControlFocus,
    pub(crate) navigation: crate::focus::ControlFocus,
    palette: UiPalette,
    pub(crate) wallpaper: Option<crowbar_theme::wallpaper::Status>,
    pub(crate) controller: FilesController,
    pub(crate) pane_scrolls: Vec<PaneScroll>,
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
    pub(crate) fn new(
        initial_dir: PathBuf,
        open_archive: bool,
        picker: Option<crowbar_protocol::picker::Picker>,
        saved: SavedState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = fs_model::home_dir();
        let launcher = Arc::new(SystemLauncher);

        let (mut controller, initial_job, sidebar_job) = FilesController::new(home, saved, initial_dir, launcher);
        if picker.is_some() {
            controller.saved.show_inspector = false;
            controller.pane_mut().select_first_on_load = false;
        } else {
            cx.refresh_on_clipboard_change();
        }

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.set_window_title("Files");

        let palette = watch_user_palette(cx, Self::set_palette);

        let wallpaper = crowbar_ui::watch_user_wallpaper(cx, |this, source, cx| {
            this.wallpaper = source;
            cx.notify();
        });
        let prompt_input = cx.new(|cx| {
            let mut input = TextInput::new("", 4096, cx)
                .with_style(TextInputStyle::Bare)
                .with_tab_stop(false);
            input.palette = palette;
            input
        });
        let prompt_sub =
            cx.subscribe_in(
                &prompt_input,
                window,
                |this, _, event: &TextInputEvent, window, cx| match event {
                    TextInputEvent::Submit => this.submit_prompt(window, cx),
                    TextInputEvent::Cancel => this.close_prompt(window, cx),
                    TextInputEvent::Changed => {}
                },
            );

        let mut app = Self {
            save_form: picker
                .as_ref()
                .and_then(|spec| spec.save_name.as_deref())
                .map(|name| crate::save::SaveForm::for_picker(name, palette, window, cx)),
            picker_output: picker.as_ref().map(|_| std::io::stdout()),
            picker,
            pending_drag: None,
            focus,
            window_controls_focus: WindowControlFocus::new(cx),
            menu_focus: Default::default(),
            navigation: Default::default(),
            palette,
            wallpaper,
            controller,
            pane_scrolls: vec![PaneScroll::default()],
            prompt_input,
            _prompt_sub: prompt_sub,
            last_window_title: "Files".into(),
            save_in_flight: false,
            pending_save: None,
            sidebar_in_flight: false,
            pending_sidebar: None,
            pane_loads: PaneLoadQueue::default(),
            quick_preview_loads: PaneLoadQueue::default(),
        };
        let photos = app.controller.photo.worker();
        App::on_app_quit(cx, move |_| {
            photos.close();
            std::future::ready(())
        })
        .detach();
        app.sync_title(window);
        // Enqueue initial_job before sidebar_job so a hung mount in drive discovery cannot delay opening.
        let picking = app.picker.is_some();
        app.run_bg(
            move || {
                if picking {
                    initial_job.open_folder()
                } else {
                    initial_job.run()
                }
            },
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
                        this.scroll_selected_into_view();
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

    fn sync_title(&mut self, window: &mut Window) {
        let loc = self.controller.pane().location.title(&self.controller.home);
        let title = match &self.picker {
            Some(spec) if !spec.title.is_empty() => format!("{} — Files", spec.title),
            _ => format!("Files — {loc}"),
        };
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
            handle.items.scroll_to_item(idx);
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
        for picture in self.controller.photo.take_released() {
            cx.drop_image(picture, Some(window));
        }
        for icon in self.controller.plan_app_icon_release() {
            match window.get_asset::<AppIcon>(&icon, cx) {
                Some(Ok(image)) => {
                    cx.drop_image(image, Some(window));
                    cx.remove_asset::<AppIcon>(&icon);
                }
                Some(Err(_)) => {}
                None => self.controller.keep_app_icon(icon),
            }
        }
    }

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
        self.picker_output = None;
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
        if self.picker.is_some() {
            return;
        }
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

    // Keep at most one sidebar scan in flight so repeated refreshes on a hung mount never pile up workers.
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

    pub(crate) fn spawn_mutation(&mut self, job: controller::MutationJob, cx: &mut Context<Self>) {
        let clear = job.may_clear_clipboard().then(|| cx.clipboard_writer());
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                let reload = match result {
                    Ok(result) => {
                        if let Some(clear) = clear
                            && result.spent_selection == Some(cx.clipboard_revision())
                        {
                            clear(gpui::ClipboardItem { entries: Vec::new() });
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
        self.schedule_pictures(cx);
        self.schedule_inspector_preview(cx);
    }

    fn sync_selection_caches(&mut self, cx: &mut Context<Self>) {
        self.controller.unverify_offscreen_selected_image();
        self.schedule_columns(cx);
        if self.controller.saved.show_inspector || self.controller.overlay.is_some() {
            self.schedule_pictures(cx);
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

    fn schedule_pictures(&mut self, cx: &mut Context<Self>) {
        self.schedule_image_probe(cx);
        self.schedule_photo(cx);
    }

    fn schedule_photo(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.controller.sync_photo_job() else {
            return;
        };
        let serial = job.serial;
        self.run_bg(
            move || job.run(),
            move |this, result, cx| {
                let outcome = result.unwrap_or(PhotoOutcome::Unknown);
                let changed = this.controller.photo.finish(serial, outcome);
                this.schedule_photo(cx);
                if changed {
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

    pub(crate) fn navigate_active(
        &mut self,
        target: Location,
        select_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_preview_loads.cancel_slot(0);
        self.end_prompt(window, cx);
        if self.navigation.contains_focus(window) {
            window.focus(&self.focus, cx);
        }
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
        if self.save_form.is_some() {
            window.focus(&self.focus, cx);
            if !entry.is_dir {
                self.use_filename(&entry.path, cx);
            }
        }
        let pane = &self.controller.panes[pane_idx];
        let single = self.picker.as_ref().is_some_and(|spec| !spec.multiple);
        let plain = single || (!event.modifiers.control && !event.modifiers.shift);
        let draggable = event.click_count == 1 && !pane.location.is_trash();
        let keep_selection = draggable && plain && pane.is_selected(row_idx);
        if keep_selection {
            self.controller.activate_pane(pane_idx);
        } else {
            self.controller.select_entry(
                pane_idx,
                row_idx,
                !single && event.modifiers.control,
                !single && event.modifiers.shift,
            );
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

    fn on_entry_context_menu(
        &mut self,
        pane_idx: usize,
        row_idx: usize,
        entry: Entry,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.controller
            .open_context_menu_for(pane_idx, row_idx, entry, MenuAnchor::Pointer(pointer));
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn move_context_menu(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overlay(cx);
        self.focus_browser(window, cx);
        self.open_menu_at(pointer, window, cx);
    }

    pub(crate) fn open_menu_at(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        let hit = self.pane_scrolls.iter().enumerate().find_map(|(pane_idx, scroll)| {
            let spot = scroll.spot_at(self.controller.columns_folder(pane_idx).is_some(), pointer)?;
            Some((pane_idx, spot))
        });
        let Some((pane_idx, spot)) = hit else {
            return;
        };
        if let PaneSpot::Item(row_idx) = spot
            && let Some(entry) = self.controller.panes[pane_idx].entries.get(row_idx).cloned()
        {
            self.on_entry_context_menu(pane_idx, row_idx, entry, pointer, cx);
        } else {
            self.activate_pane(pane_idx, window, cx);
            self.open_folder_menu(MenuAnchor::Pointer(pointer), cx);
        }
    }

    fn can_paste(cx: &App) -> bool {
        if let Some(selection) = cx.local_clipboard_data::<FileSelection>() {
            return selection.can_paste();
        }
        transfer::files_offered(cx.clipboard_mime_types(), || cx.read_from_clipboard())
    }

    fn open_folder_menu(&mut self, anchor: MenuAnchor, cx: &mut Context<Self>) {
        let can_paste = Self::can_paste(cx);
        self.controller.show_folder_menu(anchor, can_paste);
        cx.notify();
    }

    pub(crate) fn show_folder_choices(&mut self, choices: FolderChoices, cx: &mut Context<Self>) {
        self.controller.show_folder_choices(choices);
        cx.notify();
    }

    fn on_open_context_menu(&mut self, _: &OpenContextMenu, _: &mut Window, cx: &mut Context<Self>) {
        let pane_idx = self.controller.active_pane;
        let pane = self.controller.pane();
        let in_columns = self.controller.columns_folder(pane_idx).is_some();
        let (Some(row_idx), Some(entry)) = (pane.selected, pane.selected_entry().cloned()) else {
            let corner = self.pane_scrolls[pane_idx].reveal_folder(in_columns);
            self.open_folder_menu(MenuAnchor::Pointer(corner), cx);
            return;
        };
        let item = self.pane_scrolls[pane_idx].reveal(in_columns, row_idx);
        self.controller.show_context_menu(entry, MenuAnchor::Beside(item));
        cx.notify();
    }

    pub(crate) fn reload_all(&mut self, prefer_select: Option<PathBuf>, cx: &mut Context<Self>) {
        let batch = self.controller.reload_all(prefer_select);
        self.spawn_reload(batch, cx);
        cx.notify();
    }

    pub(crate) fn open_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_form.is_some() && !entry.is_dir {
            self.use_filename(&entry.path, cx);
            if let Some(form) = &self.save_form {
                window.focus(&form.name.read(cx).focus_handle(cx), cx);
            }
            cx.notify();
            return;
        }
        if self.picker.is_some() && !entry.is_dir {
            self.accept_picker(cx);
            return;
        }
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

    pub(crate) fn ask_agent(&mut self, cx: &mut Context<Self>) {
        if self.picker.is_some() || self.controller.prompt.is_some() {
            return;
        }
        self.submit_quote(self.controller.quote(), cx);
    }

    pub(crate) fn ask_agent_about_folder(&mut self, cx: &mut Context<Self>) {
        self.submit_quote(self.controller.quote_folder(), cx);
    }

    fn submit_quote(&mut self, quote: Result<QuoteRequest, String>, cx: &mut Context<Self>) {
        self.dismiss_overlay(cx);
        crowbar_ui::quote::open(quote, cx, |app, error, _| {
            app.controller.status = None;
            app.controller.error = Some(error);
        });
    }

    pub(crate) fn send_to_device(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.controller.start_transfer(self.picker.is_some()) else {
            cx.notify();
            return;
        };
        self.dismiss_overlay(cx);
        self.spawn_launch(job, cx);
    }

    pub(crate) fn show_open_with(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let job = self.controller.show_open_with(self.picker.is_some(), entry);
        self.look_up_apps(job, cx);
    }

    pub(crate) fn find_apps(&mut self, cx: &mut Context<Self>) {
        let job = self.controller.find_apps();
        self.look_up_apps(job, cx);
    }

    fn look_up_apps(&mut self, job: Option<controller::OpenWithJob>, cx: &mut Context<Self>) {
        if let Some(job) = job {
            let lookup = job.lookup;
            self.run_bg(
                move || job.run(),
                move |this, result, cx| {
                    let apps = result.unwrap_or_else(|_| Err("Could not find the installed apps. Try again.".into()));
                    if let Some(shown) = this.controller.apply_apps(lookup, apps) {
                        this.menu_focus.prefer(shown.first_control());
                        cx.notify();
                    }
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn show_other_apps(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.controller.show_other_apps() {
            self.menu_focus.prefer(shown.first_control());
            cx.notify();
        }
    }

    pub(crate) fn open_with(&mut self, app: FileApp, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.open_with(app) {
            self.spawn_launch(job, cx);
            cx.notify();
        }
    }

    pub(crate) fn open_default_apps(&mut self, cx: &mut Context<Self>) {
        let job = self.controller.open_default_apps();
        self.spawn_launch(job, cx);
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
        let is_path = matches!(mode, PromptMode::Path);
        self.controller.begin_prompt(mode);
        let palette = self.palette;
        let end = select_end.unwrap_or(initial.len());
        self.prompt_input.update(cx, |input, cx| {
            input.palette = palette;
            input.set_monospace(is_path);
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
                let picking = self.picker.is_some();
                self.run_bg(
                    move || job.run(picking),
                    |this, result, cx| {
                        if let Ok(result) = result {
                            if this.picker.as_ref().is_some_and(|spec| !spec.directory)
                                && let Some(path) = this.controller.resolved_file(&result)
                            {
                                if this.save_form.is_none() {
                                    Self::finish_picker(&mut this.picker_output, &[path], cx);
                                    return;
                                }
                                this.use_filename(path, cx);
                            }
                            if let Some(pane_job) = this.controller.apply_path_resolve(result) {
                                this.spawn_pane_load(pane_job, cx);
                                this.sync_caches(cx);
                            }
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

    pub(crate) fn create_theme(&mut self, cx: &mut Context<Self>) {
        if let Some(picture) = self.controller.theme_picture(self.picker.is_some()) {
            let job = self.controller.create_theme(picture);
            self.spawn_launch(job, cx);
            cx.notify();
        } else if self.picker.is_none()
            && self.controller.overlay.is_none()
            && self.controller.active_operation.is_none()
        {
            self.controller.error = Some(if self.controller.photo_selected() {
                "HEIC photos cannot be made into a theme. Choose a JPEG or PNG picture.".into()
            } else {
                "Select one local picture outside Trash to create a theme.".into()
            });
            cx.notify();
        }
    }

    pub(crate) fn change_wallpaper(&mut self, follow: bool, cx: &mut Context<Self>) {
        let Some(job) = self
            .controller
            .wallpaper_job(self.wallpaper, follow, self.picker.is_some())
        else {
            if self.picker.is_none() && self.controller.active_operation.is_none() && !follow {
                if !self.controller.saved.show_inspector
                    && !self.controller.pane().location.is_trash()
                    && self
                        .controller
                        .pane()
                        .single_selection()
                        .is_some_and(Entry::is_previewable_image)
                {
                    self.toggle_inspector(cx);
                    self.controller.status = Some("Check the preview, then choose Pin as wallpaper.".into());
                } else {
                    self.controller.error = Some(if self.controller.photo_selected() {
                        "HEIC photos cannot be pinned as wallpaper. Choose a JPEG or PNG picture.".into()
                    } else {
                        "Choose one still picture outside Trash and wait for its preview.".into()
                    });
                }
                cx.notify();
            }
            return;
        };
        self.controller.clear_notices();
        self.controller.active_operation = Some(if follow {
            "Following theme wallpaper…"
        } else {
            "Pinning picture…"
        });
        self.run_bg(
            move || job.run(),
            |this, result, cx| {
                this.controller.active_operation = None;
                match result {
                    Ok(Ok(message)) => this.controller.status = Some(message.into()),
                    Ok(Err(message)) => this.controller.error = Some(message),
                    Err(_) => this.controller.error = Some("Could not change the wallpaper.".into()),
                }
                if !this.maybe_finish_deferred_quit(cx) {
                    cx.notify();
                }
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn focus_browser(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controller.prompt.is_some() {
            window.focus(&self.prompt_input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub(crate) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.controller.toggle_inspector();
        self.enqueue_save(snapshot, cx);
        self.sync_caches(cx);
        cx.notify();
    }

    pub(crate) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        if self.save_form.is_some() {
            return;
        }
        let active = self.controller.active_pane;
        if let Some(job) = self.controller.toggle_split() {
            self.pane_scrolls.push(PaneScroll::default());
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
        let revision = cx.clipboard_revision();
        let job = if let Some(cut) = cx.local_clipboard_data::<FileSelection>().filter(|s| s.is_cut()) {
            self.controller.start_local_cut(cut, revision)
        } else if let Some(offer) = Self::clipboard_offer(cx) {
            self.controller.start_clipboard_read(offer, revision)
        } else {
            self.controller.error = Some("The clipboard contains no files.".into());
            None
        };
        if let Some(job) = job {
            self.spawn_mutation(job, cx);
        }
        cx.notify();
    }

    fn clipboard_offer(cx: &App) -> Option<transfer::ClipboardOffer> {
        for mime in transfer::PASTED {
            if let Some((owned, reader)) = cx.open_clipboard_mime(mime) {
                if owned && mime == transfer::FILES_CUT {
                    return None;
                }
                let kde_marker = if mime == transfer::URI_LIST {
                    cx.open_clipboard_mime(transfer::KDE_CUT).map(|(_, reader)| reader)
                } else {
                    None
                };
                return Some(transfer::ClipboardOffer {
                    mime,
                    data: reader,
                    kde_marker,
                });
            }
        }
        None
    }

    pub(crate) fn open_quick_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.toggle_quick_preview() {
            self.spawn_quick_preview(job, cx);
        } else {
            self.quick_preview_loads.cancel_slot(0);
        }
        self.schedule_pictures(cx);
        cx.notify();
    }

    pub(crate) fn open_quick_preview_for(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.open_quick_preview_for(entry) {
            self.spawn_quick_preview(job, cx);
        } else {
            self.quick_preview_loads.cancel_slot(0);
        }
        self.schedule_pictures(cx);
        cx.notify();
    }

    pub(crate) fn toggle_simple_overlay(&mut self, target: Overlay, cx: &mut Context<Self>) {
        self.quick_preview_loads.cancel_slot(0);
        self.controller.toggle_simple_overlay(target);
        self.schedule_pictures(cx);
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
        self.schedule_pictures(cx);
        cx.notify();
    }

    pub(crate) fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.controller.clipboard = cx.local_clipboard_data();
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

    /// How far Up and Down move: a row of Grid as the active pane shows it, else one item.
    fn row_step(&self) -> usize {
        match (
            self.controller.saved.view_mode,
            self.pane_scrolls.get(self.controller.active_pane),
        ) {
            (ViewMode::Grid, Some(scroll)) => layout::grid_columns(f32::from(scroll.items.bounds().size.width)),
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

    pub(crate) fn on_go_up(&mut self, _: &GoUp, window: &mut Window, cx: &mut Context<Self>) {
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
            .map_or_else(|| "~".into(), |p| fs_model::display_path(p, &self.controller.home));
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
        if let Some(selection) = &self.controller.clipboard {
            cx.write_to_clipboard_with_local_data(transfer::offer(selection.items()), selection.clone());
        }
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

    pub(crate) fn copy_full_path(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        if let Some(text) = self.controller.copy_full_path(entry) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        cx.notify();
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

    pub(crate) fn choose_compression(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.controller.pane().location.is_trash() {
            return;
        }
        let entries = self.controller.pane().selection_or(&entry);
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

    pub(crate) fn compress_as(&mut self, format: Format, cx: &mut Context<Self>) {
        if matches!(self.controller.overlay, Some(Overlay::Compress(_)))
            && let Some(Overlay::Compress(paths)) = self.controller.overlay.take()
        {
            self.run_archive(ArchiveAction::Compress(format), paths, cx);
        }
    }

    fn extend_selection(&mut self, direction: isize, cx: &mut Context<Self>) {
        if self.picker.as_ref().is_some_and(|spec| !spec.multiple) {
            return;
        }
        let step = direction * self.row_step() as isize;
        self.controller.pane_mut().extend_selection(step);
        self.sync_selection_caches(cx);
        self.scroll_selected_into_view();
        cx.notify();
    }

    pub(crate) fn run_archive(&mut self, action: ArchiveAction, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(job) = self.controller.start_archive(action, paths) {
            let progress = self.controller.archive_progress.clone();
            self.spawn_mutation(job, cx);
            if let Some(progress) = progress {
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
        }
        cx.notify();
    }

    pub(crate) fn cancel_archive(&mut self) {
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

    pub(crate) fn cancel_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(choices) = self.controller.leave_folder_choices() {
            self.menu_focus.prefer(choices.label());
            cx.notify();
        } else if let Some(reached_menu) = self.controller.leave_open_with_step() {
            self.menu_focus.prefer(OpenWith::way_in(reached_menu));
            cx.notify();
        } else if self.controller.overlay.is_some() {
            self.dismiss_overlay(cx);
        } else if self.controller.prompt.is_some() {
            self.close_prompt(window, cx);
        } else if matches!(self.controller.pane().location, Location::Search { .. }) {
            let root = self
                .controller
                .pane()
                .location
                .directory()
                .map_or_else(|| self.controller.home.clone(), Path::to_path_buf);
            self.navigate_active(Location::Directory(root), None, window, cx);
        } else if self.picker.is_some() {
            self.cancel_picker(window, cx);
        } else if cx
            .local_clipboard_data::<FileSelection>()
            .is_some_and(|s| !s.visible().is_empty())
            || self.controller.status.is_some()
            || self.controller.error.is_some()
        {
            self.dismiss_notice(cx);
        }
    }

    pub(crate) fn keyboard_entry(&self, window: &Window) -> Option<usize> {
        if self.focus.is_focused(window)
            && window.last_input_was_keyboard()
            && self.controller.prompt.is_none()
            && self.controller.overlay.is_none()
        {
            self.controller.pane().selected
        } else {
            None
        }
    }

    pub(crate) fn prepare_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> UiPalette {
        self.controller.clipboard = cx.local_clipboard_data();
        if let Some(Overlay::FolderMenu(menu)) = &mut self.controller.overlay {
            menu.can_paste = Self::can_paste(cx);
        }
        if self.save_form.as_ref().is_some_and(|form| form.focused(window, cx)) {
            self.controller.cancel_prompt();
        } else if self.controller.active_pane != self.controller.prompt_pane {
            self.end_prompt(window, cx);
        }
        if self.controller.prompt.is_none() && self.prompt_input.read(cx).focus_handle(cx).is_focused(window)
            || self.picker.is_some()
                && window.viewport_size().width < gpui::px(540.)
                && self.navigation.contains_focus(window)
            || self.controller.overlay.is_none() && self.menu_focus.contains_focus(window)
        {
            self.focus_browser(window, cx);
        }
        self.sync_title(window);
        self.release_images_off_screen(window, cx);
        self.palette
    }

    pub(crate) fn set_palette(&mut self, palette: UiPalette, cx: &mut Context<Self>) {
        self.palette = palette;
        self.prompt_input.update(cx, |input, cx| {
            input.palette = palette;
            cx.notify();
        });
        if let Some(form) = &self.save_form {
            form.name.update(cx, |input, cx| {
                input.palette = palette;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn navigate_controls(&mut self, event: &gpui::KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.controller.prompt.is_some() || self.controller.overlay.is_some() {
            return;
        }
        let key = &event.keystroke;
        let navigating = self.navigation.contains_focus(w);
        if !key.modifiers.modified() && (key.key == "f6" || navigating && key.key == "escape") {
            if navigating {
                w.focus(&self.focus, cx);
            } else {
                self.navigation.focus_first(w, cx);
            }
            cx.stop_propagation();
        } else if navigating {
            self.navigation.navigate(event, w, cx);
        }
    }

    pub(crate) fn root_element(&self, p: UiPalette, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(TEXT_BODY))
            .key_context(
                if self.save_form.as_ref().is_some_and(|form| form.focused(window, cx)) {
                    "FilesNaming"
                } else if self.controller.overlay.is_none()
                    && self.controller.prompt.is_none()
                    && self.navigation.contains_focus(window)
                {
                    "FilesNavigation"
                } else {
                    root_key_context(self.controller.prompt.is_some(), self.controller.overlay.is_some())
                },
            )
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::navigate_controls))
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
            .on_action(cx.listener(|this, _: &crate::SelectAllForPicker, _, cx| {
                if this.select_all_for_picker() {
                    this.sync_selection_caches(cx);
                    this.scroll_selected_into_view();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::AcceptPicker, _, cx| {
                if this.save_form.is_some() {
                    this.check_destination(true, cx);
                } else {
                    this.accept_picker(cx);
                }
            }))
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
            .on_action(cx.listener(|this, _: &CopyFullPath, _, cx| {
                if let Some(entry) = this.controller.pane().selected_entry().cloned() {
                    this.copy_full_path(&entry, cx);
                }
            }))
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
            .on_action(cx.listener(|this, _: &CreateTheme, _, cx| this.create_theme(cx)))
            .on_action(cx.listener(|this, _: &PinWallpaper, _, cx| this.change_wallpaper(false, cx)))
            .on_action(cx.listener(|this, _: &FollowThemeWallpaper, _, cx| this.change_wallpaper(true, cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden(cx)))
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| this.toggle_inspector(cx)))
            .on_action(cx.listener(|this, _: &ToggleSplit, _, cx| this.toggle_split(cx)))
            .on_action(cx.listener(|this, _: &SwitchPane, w, cx| {
                if let Some(form) = &this.save_form {
                    if form.focused(w, cx) {
                        w.focus(&this.focus, cx);
                    } else {
                        w.focus(&form.name.read(cx).focus_handle(cx), cx);
                    }
                    cx.notify();
                } else if this.controller.panes.len() > 1 {
                    let next = (this.controller.active_pane + 1) % this.controller.panes.len();
                    this.activate_pane(next, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| this.open_terminal_here(cx)))
            .on_action(cx.listener(|this, _: &SendToDevice, _, cx| this.send_to_device(cx)))
            .on_action(cx.listener(|this, _: &crate::AskAgent, _, cx| this.ask_agent(cx)))
            .on_action(cx.listener(Self::on_open_context_menu))
            .on_action(cx.listener(|this, _: &ToggleHelp, _, cx| {
                this.toggle_simple_overlay(Overlay::Help, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.reload_all(None, cx)))
            .on_action(cx.listener(|this, _: &CancelOverlay, w, cx| this.cancel_overlay(w, cx)))
            .on_action(cx.listener(Self::on_quit))
    }
}
