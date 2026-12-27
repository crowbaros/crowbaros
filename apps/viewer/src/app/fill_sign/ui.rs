// SPDX-License-Identifier: MIT
use super::*;
use crate::app::{Document, Prompt};
use gpui::KeyDownEvent;

#[derive(Clone, Copy)]
pub(super) enum Command {
    Signature,
    Text,
    Date,
    Edit,
    Delete,
    Cycle(bool),
    Adjust(f32, f32, bool),
    Manage,
    Browse(bool),
    Import,
    Keep,
    Remove,
    Cancel,
    Save,
    Done,
}

impl Editor {
    pub(crate) fn clear(&mut self, retired: &mut Vec<Arc<RenderImage>>) {
        let fill = std::mem::take(self);
        for item in fill.items {
            if let Mark::Ink(ink) = item.mark {
                retired.push(ink.preview.clone());
            }
        }
        for image in [fill.signature, fill.candidate].into_iter().flatten() {
            retired.push(image.preview.clone());
        }
    }

    fn place(
        &mut self,
        page_size: Option<&(f32, f32)>,
        visible: Option<(f32, f32, f32, f32)>,
        mark: Mark,
        page: usize,
        edit: Option<usize>,
    ) -> Result<String, String> {
        let &(width, height) = page_size.ok_or("Wait for the page to load.")?;
        let aspect = width / height;
        if let Some(index) = edit {
            let item = self
                .items
                .get_mut(index)
                .filter(|i| i.page == page)
                .ok_or("Select a text box.")?;
            let old = item.area;
            item.area = mark.area(aspect, (0., 0.), Some(old.height))?.moved(old.x, old.y);
            item.mark = mark;
        } else {
            if self.items.len() >= MAX_ITEMS {
                return Err("A copy can contain up to 256 items.".into());
            }
            if let Mark::Ink(ink) = &mark {
                let mut unique = std::collections::BTreeSet::new();
                let used = self
                    .items
                    .iter()
                    .filter_map(|i| match &i.mark {
                        Mark::Ink(sig) => Some(sig),
                        _ => None,
                    })
                    .chain(std::iter::once(ink))
                    .filter(|sig| unique.insert(Arc::as_ptr(sig)))
                    .map(|sig| sig.pixels.as_raw().len())
                    .sum::<usize>();
                if used > overlay::MAX_INK_BYTES {
                    return Err("Remove a signature before adding another image.".into());
                }
            }
            let point = match self.anchor {
                Some((p, x, y)) if p == page => (x, y),
                _ => {
                    let (left, top, right, bottom) = visible.unwrap_or((0., 0., 1., 1.));
                    let count = self.items.iter().filter(|i| i.page == page).count();
                    let y = top + (bottom - top) * (0.3 + 0.1 * (count % 5) as f32);
                    (f32::midpoint(left, right), y)
                }
            };
            let area = mark.area(aspect, point, None)?;
            self.selected = Some(self.items.len());
            self.items.push(Item { page, area, mark });
            self.anchor = None;
        }
        self.draft.changed();
        self.managing = false;
        Ok(format!("Page {} · Drag to move · Shift+arrows resize", page + 1))
    }

    pub(crate) fn text(
        &mut self,
        page_size: Option<&(f32, f32)>,
        visible: Option<(f32, f32, f32, f32)>,
        page: usize,
        edit: Option<usize>,
        value: String,
    ) -> Result<String, String> {
        self.place(page_size, visible, Mark::Text(value), page, edit)
    }

    pub(crate) fn leave_page(&mut self) {
        self.anchor = None;
        self.selected = None;
        self.drag = None;
    }
}
impl Viewer {
    pub(crate) fn end_fill_drag(&mut self) {
        self.fill.drag = None;
    }
    fn place(&mut self, mark: Mark, page: usize, cx: &mut Context<Self>) -> Result<(), String> {
        let message = self.fill.place(
            self.page_sizes.get(&page),
            self.visible_page_rect(page),
            mark,
            page,
            None,
        )?;
        self.report(message, cx);
        Ok(())
    }
    pub(crate) fn toggle_fill(&mut self, _: &FillSign, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Document::Pdf(pdf)) = &self.document else {
            return;
        };
        if self.busy || self.prompt.is_some() {
            return;
        }
        if self.fill.active {
            self.dismiss_fill(cx);
        } else if pdf.encrypted {
            self.report("Choose an unencrypted PDF for Fill & Sign.", cx);
        } else {
            self.fill.active = true;
            self.fill.directory = ink::directory().ok();
            self.page_selection = None;
            self.text = false;
            self.text_focus_pending = false;
            self.clamp_pdf_scroll_x();
            self.fetch_pages(cx);
            self.report("Click a spot or drag an item. Arrows move · Shift+arrows resize", cx);
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_fill(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.fill.active {
            return false;
        }
        if self.busy || self.fill.processing.is_some() {
            return true;
        }
        self.end_fill_drag();
        if self.fill.photo.take().is_some() {
            self.set_candidate(None);
        } else if self.fill.remove_pending {
            self.fill.remove_pending = false;
        } else if self.fill.managing {
            self.fill.managing = false;
        } else {
            self.fill.active = false;
            self.fetch_tiles(cx);
            self.fill.selected = None;
            self.fill.anchor = None;
            let message = if self.fill.items.is_empty() {
                ""
            } else {
                "Reopen Fill & Sign to edit or save a copy."
            };
            self.report(message, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn selected_item(&self) -> Option<&Item> {
        self.fill.selected.and_then(|i| self.fill.items.get(i))
    }

    fn target_page(&self) -> usize {
        self.fill
            .anchor
            .map(|(page, _, _)| page)
            .filter(|p| self.pages.contains_key(p))
            .unwrap_or(self.page)
    }

    fn reveal_item(&mut self, index: usize, cx: &mut Context<Self>) {
        let Item { page, area, .. } = self.fill.items[index];
        self.fill.anchor = None;
        self.select_page(page, cx);
        self.fill.selected = Some(index);
        self.reveal_pdf_rect(page, (area.x, area.y, area.width, area.height), cx);
    }

    pub(super) fn fill_command(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.fill.active || self.prompt.is_some() || self.fill.processing.is_some() {
            return;
        }
        self.focus.focus(w, cx);
        self.end_fill_drag();
        let page = self.target_page();
        let result = match cmd {
            Command::Signature => {
                if let Some(ink) = self.fill.signature.clone() {
                    self.place(Mark::Ink(ink), page, cx)
                } else {
                    self.read_library(None, true, cx);
                    Ok(())
                }
            }
            Command::Date => self.place(Mark::Date(today()), page, cx),
            Command::Text => {
                self.ask(Prompt::FillText(page, None), w, cx);
                Ok(())
            }
            Command::Edit => {
                if let Some(Item {
                    page,
                    mark: Mark::Text(text),
                    ..
                }) = self.selected_item().cloned()
                {
                    self.ask(Prompt::FillText(page, self.fill.selected), w, cx);
                    self.field.update(cx, |f, cx| f.set_value(text, w, cx));
                }
                Ok(())
            }
            Command::Delete => {
                if let Some(index) = self.fill.selected.take() {
                    let item = self.fill.items.remove(index);
                    self.fill.draft.changed();
                    if let Mark::Ink(ink) = item.mark
                        && Arc::strong_count(&ink) == 1
                    {
                        self.retired.push(ink.preview.clone());
                    }
                    self.report("Item removed.", cx);
                }
                Ok(())
            }
            Command::Adjust(dx, dy, resize) => {
                if let Some(item) = self.fill.selected.and_then(|i| self.fill.items.get_mut(i)) {
                    let a = item.area;
                    item.area = if resize {
                        a.scaled(1. + (dx + dy) * 10.)
                    } else {
                        a.moved(a.x + dx, a.y + dy)
                    };
                    if item.area != a {
                        self.fill.draft.changed();
                    }
                    self.status = format!(
                        "Page {} · Left {:.1}% · Top {:.1}% · Width {:.1}%",
                        item.page + 1,
                        item.area.x * 100.,
                        item.area.y * 100.,
                        item.area.width * 100.
                    );
                }
                Ok(())
            }
            Command::Cycle(back) => {
                let n = self.fill.items.len();
                if n != 0 {
                    let index = self.fill.selected.map_or(if back { n - 1 } else { 0 }, |i| {
                        if back { (i + n - 1) % n } else { (i + 1) % n }
                    });
                    let page = self.fill.items[index].page;
                    self.reveal_item(index, cx);
                    self.status = format!("Item {} of {n} · Page {}", index + 1, page + 1);
                }
                Ok(())
            }
            Command::Manage => {
                self.read_library(None, false, cx);
                Ok(())
            }
            Command::Browse(back) => {
                let n = self.fill.library.len();
                if n > 0 {
                    let next = (self.fill.current + if back { n - 1 } else { 1 }) % n;
                    self.read_library(Some(self.fill.library[next].clone()), false, cx);
                }
                Ok(())
            }
            Command::Import => {
                self.choose_ink(w, cx);
                Ok(())
            }
            Command::Keep | Command::Remove => {
                if matches!(cmd, Command::Remove) && !self.fill.remove_pending {
                    self.fill.remove_pending = true;
                } else {
                    self.update_library(matches!(cmd, Command::Keep), cx);
                }
                Ok(())
            }
            Command::Save => {
                self.save_signed_copy(w, cx);
                Ok(())
            }
            Command::Done | Command::Cancel => {
                self.dismiss_fill(cx);
                Ok(())
            }
        };
        if let Err(e) = result {
            self.report(e, cx);
        }
        cx.notify();
    }

    pub(crate) fn fill_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let m = key.modifiers;
        if !self.fill.active
            || self.prompt.is_some()
            || self.text
            || m.alt
            || m.platform
            || m.function
            || (!m.control && key.key.as_str() != "tab" && self.outline.focus.is_focused(w))
        {
            return;
        }
        let name = key.key.as_str();
        if name == "tab" && !m.control {
            if m.shift {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
            cx.notify();
        } else if self.fill.photo.is_some()
            && self.fill.threshold > 0
            && !m.control
            && matches!(name, "left" | "right" | "up" | "down" | "home" | "end")
        {
            let t = self.fill.threshold;
            self.threshold(
                match name {
                    "left" | "down" => t.saturating_sub(5).max(1),
                    "home" => 1,
                    "end" => 255,
                    _ => t.saturating_add(5),
                },
                cx,
            );
        } else {
            let cmd = match (m.control, name) {
                (true, "s") if !m.shift && !self.fill.managing => Command::Save,
                _ if self.fill.remove_pending || self.fill.photo.is_some() => return,
                (false, "i") if self.fill.managing => Command::Import,
                (false, "s") if self.fill.managing => Command::Signature,
                _ if self.fill.managing => return,
                (false, "s") => Command::Signature,
                (false, "t") => Command::Text,
                (false, "d") => Command::Date,
                (false, "delete" | "backspace") => Command::Delete,
                (false, "enter") if self.focus.is_focused(w) => Command::Edit,
                (false, "left") => Command::Adjust(-0.005, 0., m.shift),
                (false, "right") => Command::Adjust(0.005, 0., m.shift),
                (false, "up") => Command::Adjust(0., -0.005, m.shift),
                (false, "down") => Command::Adjust(0., 0.005, m.shift),
                (false, "[" | "]") => Command::Cycle(name == "["),
                _ => return,
            };
            self.fill_command(cmd, w, cx);
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn set_candidate(&mut self, ink: Option<Arc<Signature>>) {
        if let Some(old) = self.fill.candidate.take() {
            self.retired.push(old.preview.clone());
        }
        self.fill.candidate = ink;
    }

    pub(super) fn threshold(&mut self, t: u8, cx: &mut Context<Self>) {
        let Some(photo) = self.fill.photo.clone() else {
            return;
        };
        self.fill.threshold = t;
        cx.notify();
        if self.fill.processing.is_some() {
            return;
        }
        self.fill.processing = Some(t);
        let task = cx.background_executor().spawn(async move { ink::prepare(&photo, t) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.fill.processing.take() != Some(t) {
                    return;
                }
                if s.fill.threshold != t {
                    s.threshold(s.fill.threshold, cx);
                    return;
                }
                match result {
                    Ok(ink) => {
                        s.set_candidate(Some(ink));
                        s.report("Keep this signature for reuse on this account.", cx);
                    }
                    Err(e) => {
                        s.set_candidate(None);
                        s.report(e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_ink(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        let request = crowbar_ui::choose_file("Import signature", cx);
        cx.spawn_in(w, async move |this, cx| {
            let result = match request.await {
                Ok(Some(path)) => {
                    cx.background_executor()
                        .spawn(async move { ink::import(&path).map(Some) })
                        .await
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.focus.focus(w, cx);
                match result {
                    Ok(Some(photo)) => {
                        let t = if photo.pixels().any(|p| p[3] < 255) { 0 } else { 200 };
                        s.fill.photo = Some(Arc::new(photo));
                        s.threshold(t, cx);
                    }
                    Ok(None) => (),
                    Err(e) => s.report(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_library(&mut self, path: Option<PathBuf>, place: bool, cx: &mut Context<Self>) {
        self.busy = true;
        self.fill.managing = true;
        let directory = self.fill.directory.clone();
        let task = cx.background_executor().spawn(async move {
            let list = ink::entries(&directory.ok_or("Cannot locate the signature library.")?)?;
            let current = list.iter().position(|p| Some(p) == path.as_ref()).unwrap_or(0);
            let image = list.get(current).map(|p| ink::load(p)).transpose();
            Ok::<_, String>((list, current, image))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.fill.remove_pending = false;
                if let Some(old) = s.fill.signature.take()
                    && Arc::strong_count(&old) == 1
                {
                    s.retired.push(old.preview.clone());
                }
                match result {
                    Ok((list, index, image)) => {
                        s.fill.library = list;
                        s.fill.current = index;
                        match image {
                            Ok(Some(image)) => {
                                s.fill.signature = Some(image.clone());
                                s.report("Use this signature or import another.", cx);
                                if place && let Err(e) = s.place(Mark::Ink(image), s.target_page(), cx) {
                                    s.report(e, cx);
                                }
                            }
                            Ok(None) => {
                                s.report("Import a transparent PNG or a photo of dark ink on white paper.", cx);
                            }
                            Err(e) => s.report(e, cx),
                        }
                    }
                    Err(e) => s.report(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_library(&mut self, keep: bool, cx: &mut Context<Self>) {
        let directory = self.fill.directory.clone();
        let candidate = self.fill.candidate.clone();
        let selected = self.fill.library.get(self.fill.current).cloned();
        self.busy = true;
        let task = cx.background_executor().spawn(async move {
            let dir = directory.ok_or("Cannot locate the signature library.")?;
            if keep {
                let ink = candidate.ok_or("Choose a signature first.")?;
                ink::save(&dir, &ink.pixels).map(Some)
            } else {
                let path = selected
                    .filter(|p| p.parent() == Some(&dir))
                    .ok_or("Choose a saved signature.")?;
                crowbar_fs::refuse_symlink_ancestors(&dir)
                    .and_then(|()| std::fs::remove_file(path))
                    .map_err(|e| e.to_string())?;
                Ok(None)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(path) => {
                        s.fill.photo = None;
                        s.set_candidate(None);
                        s.read_library(path, keep, cx);
                    }
                    Err(e) => s.report(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_signed_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(source), Some(Document::Pdf(doc))) = (&self.path, &self.document) else {
            return;
        };
        if self.fill.items.is_empty() {
            self.report("Add text, a date or a signature first.", cx);
            return;
        }
        let source = source.clone();
        let doc = doc.clone();
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let picker = cx.prompt_for_new_path(
            source.parent().unwrap_or(Path::new("/")),
            Some(&format!("{stem}-signed.pdf")),
        );
        self.busy = true;
        self.report("Choose a new PDF filename.", cx);
        let items = self.fill.items.clone();
        let revision = self.fill.draft.revision();
        cx.spawn_in(w, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(dest))) => {
                    let _ = this.update_in(cx, |s, _, cx| {
                        s.status = "Saving a signed copy…".into();
                        cx.notify();
                    });
                    cx.background_executor()
                        .spawn(async move { export::save(&doc, &source, &dest, &items).map(|()| Some(dest)) })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err("Cannot choose a PDF destination. Try again.".into()),
            };
            let _ = this.update_in(cx, |s, w, cx| {
                s.focus.focus(w, cx);
                s.busy = false;
                let message = match result {
                    Ok(Some(dest)) => {
                        s.fill.draft.saved(revision);
                        format!("Saved {}", dest.display())
                    }
                    Ok(None) => "Save canceled. Your items are still here.".into(),
                    Err(e) => e,
                };
                s.report(message, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
