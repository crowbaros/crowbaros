// SPDX-License-Identifier: MIT

mod records;
mod view;

use super::{AppearanceState, Settings, tab_focus};
use crowbar_actions::appearance::{AppearancePaths, Overlap};
use gpui::{Context, FocusHandle, KeyDownEvent, Task, Window};
pub(super) use records::Reviewed;
use records::{Card, Change, Comparison, Position, Step};

#[derive(Clone, Copy)]
pub(super) enum Command {
    Back,
    NextAdjustment,
    Move(Step),
    Edit(Change),
    Confirm,
    Replace,
    Cancel,
}

struct Controls {
    back: FocusHandle,
    compare: FocusHandle,
    next_adjustment: FocusHandle,
    older: FocusHandle,
    newer: FocusHandle,
    pin: FocusHandle,
    remove: FocusHandle,
    restore: FocusHandle,
    undo: FocusHandle,
    agent: FocusHandle,
    replace: FocusHandle,
    confirm: FocusHandle,
    cancel: FocusHandle,
}

pub(super) struct Browser {
    controls: Controls,
    wanted: Position,
    comparison: Option<Comparison>,
    adjustment_index: usize,
    loading: Option<Task<()>>,
    prompt: Option<Reviewed>,
    question_scroll: gpui::ScrollHandle,
    note: Option<String>,
    invalidated: bool,
}

impl Browser {
    pub(super) fn open(paths: AppearancePaths, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let mut history = Self {
            controls: Controls {
                back: tab_focus(cx),
                compare: tab_focus(cx),
                next_adjustment: tab_focus(cx),
                older: tab_focus(cx),
                newer: tab_focus(cx),
                pin: tab_focus(cx),
                remove: tab_focus(cx),
                restore: tab_focus(cx),
                undo: tab_focus(cx),
                agent: tab_focus(cx),
                replace: tab_focus(cx),
                confirm: tab_focus(cx),
                cancel: tab_focus(cx),
            },
            wanted: Position::default(),
            comparison: None,
            adjustment_index: 0,
            loading: None,
            prompt: None,
            question_scroll: gpui::ScrollHandle::new(),
            note: None,
            invalidated: false,
        };
        window.focus(&history.controls.compare, cx);
        history.load(paths, None, cx);
        history
    }

    fn load(&mut self, paths: AppearancePaths, current: Option<Card>, cx: &mut Context<Settings>) {
        if self.loading.is_some() {
            return;
        }
        let wanted = self.wanted.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let location = wanted.clone();
            let result = cx
                .background_executor()
                .spawn(async move { Comparison::read(&paths, location, current) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                let Some(history) = &mut page.history else { return };
                history.loading = None;
                if history.wanted != wanted {
                    let current = result.ok().flatten().map(|comparison| comparison.current);
                    history.load(page.state.paths.clone(), current, cx);
                    return;
                }
                history.adjustment_index = 0;
                match result {
                    Ok(compare) => {
                        history.wanted = compare.as_ref().map_or_default(|c| c.position.clone());
                        history.show(compare, cx);
                    }
                    Err(err) => {
                        history.show(None, cx);
                        history.note = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn close(mut self, cx: &mut gpui::App) {
        self.show(None, cx);
    }

    fn show(&mut self, next: Option<Comparison>, cx: &mut gpui::App) {
        let previous = std::mem::replace(&mut self.comparison, next);
        if let Some(previous) = previous {
            let kept = self.comparison.as_ref().and_then(|page| page.current.artwork.as_ref());
            let same = previous.selected.entry.revision == previous.current.entry.revision;
            let selected = previous.selected.artwork.filter(|_| !same);
            for image in [previous.current.artwork, selected].into_iter().flatten() {
                if kept.is_none_or(|current| current.id != image.id) {
                    cx.defer(move |cx| cx.drop_image(image, None));
                }
            }
        }
    }

    fn refresh(&mut self, paths: AppearancePaths, cx: &mut Context<Settings>) {
        self.loading = None;
        self.prompt = None;
        self.invalidated = false;
        self.load(paths, None, cx);
    }

    pub(super) fn observe(&mut self, changed: bool) {
        if changed || self.prompt.is_some() {
            self.note = Some("The appearance changed. Review the latest choices.".into());
        }
        self.invalidated = true;
    }

    pub(super) fn prepare(&mut self, state: &AppearanceState, window: &mut Window, cx: &mut Context<Settings>) {
        if self.invalidated && !state.busy {
            self.refresh(state.paths.clone(), cx);
        }
        let controls = &self.controls;
        if self.prompt.is_some()
            && crate::layout::Layout::fit(window) == crate::layout::Layout::Compact
            && (controls.compare.is_focused(window) || controls.back.is_focused(window))
        {
            window.focus(&controls.cancel, cx);
        }
        let lost_prompt = self.prompt.is_none()
            && (controls.confirm.is_focused(window)
                || controls.cancel.is_focused(window)
                || controls.replace.is_focused(window));
        let lost_undo = controls.undo.is_focused(window)
            && self
                .comparison
                .as_ref()
                .and_then(|page| page.action(Change::Undo))
                .is_none();
        let lost_agent = controls.agent.is_focused(window)
            && self
                .comparison
                .as_ref()
                .and_then(|page| page.action(Change::Agent))
                .is_none();
        let lost_page = self.comparison.is_none()
            && [
                &controls.older,
                &controls.newer,
                &controls.pin,
                &controls.remove,
                &controls.restore,
            ]
            .into_iter()
            .any(|handle| handle.is_focused(window));
        let lost_action = self.comparison.as_ref().is_some_and(|page| {
            let at_head = page.current.entry.revision == page.selected.entry.revision;
            controls.remove.is_focused(window) && page.action(Change::Remove).is_none()
                || at_head
                    && (controls.restore.is_focused(window)
                        || page.step(&page.position, Step::Older).is_none()
                            && (controls.older.is_focused(window) || controls.newer.is_focused(window)))
        });
        let lost_adjustment = controls.next_adjustment.is_focused(window)
            && self.comparison.as_ref().is_none_or(|page| page.adjustment_count() < 2);
        if lost_prompt || lost_undo || lost_agent || lost_page || lost_adjustment || lost_action {
            window.focus(&controls.compare, cx);
        }
    }

    pub(super) fn question_fallback(&self, window: &Window) -> Option<&FocusHandle> {
        let controls = &self.controls;
        (self.confirming()
            && crate::layout::Layout::fit(window) == crate::layout::Layout::Sidebar
            && (controls.cancel.is_focused(window)
                || controls.confirm.is_focused(window)
                || controls.replace.is_focused(window)))
        .then_some(&controls.compare)
    }

    pub(super) fn ready_comparison(&self) -> Option<&FocusHandle> {
        let page = self.comparison.as_ref()?;
        [&page.current, &page.selected]
            .iter()
            .all(|card| card.scene.in_catalog && card.scene.picture_available)
            .then_some(&self.controls.compare)
    }

    pub(super) fn confirming(&self) -> bool {
        self.prompt.is_some()
    }

    pub(super) fn shortcuts(&self, window: &Window) -> Vec<(&'static str, &'static str)> {
        if self.prompt.is_some() {
            return vec![("Tab", "Choose an action"), ("Enter", "Select"), ("Esc", "Cancel")];
        }
        let Some(page) = &self.comparison else {
            return vec![("Esc", "Back")];
        };
        let mut hints = Vec::new();
        if page.step(&page.position, Step::Older).is_some() || page.step(&page.position, Step::Newer).is_some() {
            hints.push(("← →", "Browse"));
        }
        if self.loading.is_none()
            && (self.controls.compare.is_focused(window) || self.controls.restore.is_focused(window))
            && page.action(Change::Restore).is_some()
        {
            hints.push(("Enter", "Review restore"));
        }
        if self.loading.is_none() && page.action(Change::Agent).is_some() {
            hints.push(("E", "Undo Agent edit"));
        }
        hints.push(("Esc", "Back"));
        hints
    }

    pub(super) fn can_refresh(&self) -> bool {
        self.loading.is_none() && self.prompt.is_none()
    }

    pub(super) fn reload(&mut self, paths: AppearancePaths, cx: &mut Context<Settings>) -> bool {
        if !self.can_refresh() {
            return false;
        }
        self.note = None;
        self.refresh(paths, cx);
        true
    }

    pub(super) fn finished(
        &mut self,
        saved: Option<Reviewed>,
        paths: AppearancePaths,
        message: String,
        cx: &mut Context<Settings>,
    ) {
        self.note = Some(message);
        if saved.is_some_and(|request| matches!(request.change, Change::Restore | Change::Undo | Change::Agent)) {
            self.wanted = Position::default();
        }
        self.refresh(paths, cx);
    }

    pub(super) fn escape(&self) -> Command {
        if self.prompt.is_some() {
            Command::Cancel
        } else {
            Command::Back
        }
    }

    fn toggle_pin(&self) -> Change {
        if self.comparison.as_ref().is_some_and(|page| page.selected.entry.pinned) {
            Change::Unpin
        } else {
            Change::Pin
        }
    }

    fn command(&self, event: &KeyDownEvent, window: &Window) -> Option<Command> {
        let key = &event.keystroke;
        if key.modifiers.modified() || self.prompt.is_some() {
            return None;
        }
        let step = match key.key.as_str() {
            "left" | "up" => Step::Newer,
            "right" | "down" => Step::Older,
            "home" => Step::First,
            "end" => Step::Last,
            "pagedown" => Step::NextPage,
            "pageup" => Step::PreviousPage,
            _ if event.is_held => return None,
            "a" => return Some(Command::NextAdjustment),
            "p" => return Some(Command::Edit(self.toggle_pin())),
            "delete" => return Some(Command::Edit(Change::Remove)),
            "u" => return Some(Command::Edit(Change::Undo)),
            "e" => return Some(Command::Edit(Change::Agent)),
            "enter" | "space" if self.controls.compare.is_focused(window) => {
                return Some(Command::Edit(Change::Restore));
            }
            _ => return None,
        };
        Some(Command::Move(step))
    }

    pub(super) fn dispatch(
        &mut self,
        command: Command,
        paths: AppearancePaths,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Option<Reviewed> {
        if self.invalidated {
            return None;
        }
        let page = self.comparison.as_ref()?;
        let write = match (self.prompt, command) {
            (None, Command::NextAdjustment) if self.loading.is_none() => {
                let count = page.adjustment_count();
                if count > 1 {
                    self.adjustment_index = (self.adjustment_index + 1) % count;
                    cx.notify();
                }
                return None;
            }
            (None, Command::Move(step)) => {
                let next = page.step(&self.wanted, step)?;
                self.wanted = next;
                self.note = None;
                self.load(paths, Some(page.current.clone()), cx);
                if self.controls.older.is_focused(window) || self.controls.newer.is_focused(window) {
                    return None;
                }
                None
            }
            (None, Command::Edit(change)) if self.loading.is_none() => {
                let request = page.action(change)?;
                if change == Change::Pin {
                    Some(request)
                } else {
                    self.prompt = Some(request);
                    self.question_scroll.set_offset(Default::default());
                    let focus = if request.permanent || matches!(change, Change::Restore | Change::Agent) {
                        &self.controls.cancel
                    } else {
                        &self.controls.confirm
                    };
                    window.focus(focus, cx);
                    cx.notify();
                    return None;
                }
            }
            (Some(request), Command::Confirm) => Some(request),
            (Some(mut request), Command::Replace) if request.change == Change::Agent && request.overlap.is_some() => {
                request.overlap = Some(Overlap::Replace);
                Some(request)
            }
            (Some(_), Command::Cancel) => None,
            _ => return None,
        };
        self.prompt = None;
        window.focus(&self.controls.compare, cx);
        cx.notify();
        write
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, px, size};

    #[gpui::test]
    fn comparing_another_entry_and_leaving_history_releases_the_sample_images(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = crate::tree_tests::tests::fake_backends(&dir);
        for _ in 0..2 {
            crowbar_actions::appearance::reset(&paths).unwrap();
        }
        cx.update(crate::bind_settings_keys);
        let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-h");
        cx.run_until_parked();
        let images = |cx: &VisualTestContext| {
            cx.read(|cx| {
                let state = &settings.read(cx).pages.appearance;
                let page = state.history.as_ref().unwrap().comparison.as_ref().unwrap();
                [
                    page.current.artwork.clone().unwrap(),
                    page.selected.artwork.clone().unwrap(),
                ]
            })
        };
        let [current, old] = images(cx);
        cx.update(|window, _| {
            assert!(window.has_image_atlas_entry(&current));
            assert!(window.has_image_atlas_entry(&old));
        });
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        let [kept, next] = images(cx);
        assert_eq!(kept.id, current.id);
        cx.update(|window, _| {
            assert!(!window.has_image_atlas_entry(&old));
            assert!(window.has_image_atlas_entry(&next));
            assert!(window.has_image_atlas_entry(&current));
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, _| {
            assert!(!window.has_image_atlas_entry(&current));
            assert!(!window.has_image_atlas_entry(&next));
        });
    }
}
