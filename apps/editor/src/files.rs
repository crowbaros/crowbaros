// SPDX-License-Identifier: MIT
use super::{Editor, FileTarget, document};
use crowbar_ui::spelling::MenuHost;
use gpui::{Context, Window};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileWork {
    Choosing,
    Loading,
    Writing,
}

impl Editor {
    fn set_working(&mut self, work: Option<FileWork>) {
        self.working = work;
        self.dismiss_edit_menu();
    }

    pub(super) fn choose_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.set_working(Some(FileWork::Choosing));
        let request = crowbar_ui::choose_file("Open", cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let selection = request.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.set_working(None);
                match selection {
                    Ok(Some(path)) => s.load(vec![path], w, cx),
                    Ok(None) => (),
                    Err(error) => s.message = error.into(),
                }
                s.focus_buffer(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        self.set_working(Some(FileWork::Loading));
        self.message = "Opening…".into();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let mut failure = None;
            for path in paths {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        document::load(&path).map_err(|e| format!("Could not open {} · {e}", path.display()))
                    })
                    .await;
                let (target, text) = match result {
                    Ok(file) => file,
                    Err(error) => {
                        failure = Some(error);
                        continue;
                    }
                };
                if this
                    .update_in(cx, |s, w, cx| {
                        if let Some(i) = s.tabs.iter().position(|tab| tab.path() == Some(target.path())) {
                            s.select(i, w, cx);
                        } else {
                            if s.tabs.len() == 1 && s.tab().path().is_none() && !s.tab().dirty(cx) {
                                s.tabs.clear();
                            }
                            s.add(Some(target), text, w, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update_in(cx, |s, w, cx| {
                s.set_working(None);
                s.message = failure.unwrap_or_default();
                s.focus_buffer(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let path = self.tab().path();
        let name = path
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled.txt");
        let dir = path
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let picker = cx.prompt_for_new_path(&dir, Some(name));
        let owner = self.tab().buffer.entity_id();
        self.set_working(Some(FileWork::Choosing));
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) if path.is_absolute() => {
                    cx.background_executor()
                        .spawn(async move {
                            FileTarget::inspect(&path)
                                .map(Some)
                                .map_err(|e| format!("Could not save {} · {e}", path.display()))
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err("Could not choose a destination. Try again.".into()),
            };
            let _ = this.update_in(cx, |s, w, cx| {
                s.set_working(None);
                s.focus_buffer(w, cx);
                cx.notify();
                if s.tab().buffer.entity_id() != owner {
                    return;
                }
                match result {
                    Ok(None) => (),
                    Err(error) => s.message = error,
                    Ok(Some(target)) => {
                        if s.tabs
                            .iter()
                            .enumerate()
                            .any(|(i, tab)| i != s.active && tab.path() == Some(target.path()))
                        {
                            s.message = "That file is open in another tab. Choose another name.".into();
                        } else {
                            s.write(target, w, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn write(&mut self, target: FileTarget, w: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let tab = self.tab();
        let owner = tab.buffer.entity_id();
        let saved = tab.buffer.read(cx).text().clone();
        self.set_working(Some(FileWork::Writing));
        self.message = "Saving…".into();
        self.prompt = None;
        self.focus_buffer(w, cx);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = document::save(&target, &saved.to_string());
            (saved, result)
        });
        cx.spawn(async move |this, cx| {
            let (saved, result) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.set_working(None);
                cx.notify();
                let Some(tab) = s.tabs.iter_mut().find(|t| t.buffer.entity_id() == owner) else {
                    return;
                };
                match result {
                    Ok(target) => {
                        tab.saved = saved;
                        tab.buffer.update(cx, |input, cx| {
                            input.set_highlighter(document::language(Some(target.path())), cx);
                        });
                        let new_format = document::prose(tab.path()) != document::prose(Some(target.path()));
                        tab.target = Some(target);
                        s.message.clear();
                        s.notice = Some(if tab.dirty(cx) {
                            "Earlier edits saved. Further changes are unsaved.".into()
                        } else {
                            format!("Saved {}", tab.name())
                        });
                        if new_format && s.tab().buffer.entity_id() == owner {
                            s.start_spelling(cx);
                        }
                    }
                    Err(e) => s.message = format!("Could not save · {e} Choose Save as to try another name."),
                }
            });
        })
        .detach();
    }
}
