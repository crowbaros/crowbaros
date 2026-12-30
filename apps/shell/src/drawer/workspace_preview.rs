// SPDX-License-Identifier: MIT
use super::{AgentSurface, workspace::Assignment};
use crate::{
    channel::Receiver,
    compositor::{PreviewEnd, PreviewFrame, WorkspacePreview},
    model::Model,
};
use gpui::{App, Bounds, Context, Entity, Pixels, RenderImage, Task, Window};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) assignment: Assignment,
    pub(super) window: String,
}

impl Target {
    pub(super) fn current(&self, model: &Model) -> bool {
        model.agent.drawer_up()
            && !model.agent.state().hands_stopped()
            && self.assignment.matches(&model.agent)
            && self
                .assignment
                .window(&model.snapshot, &self.window)
                .is_some_and(|window| !window.minimized)
    }
}

fn tile_area(area: Bounds<Pixels>) -> [u32; 4] {
    let x = f32::from(area.left()).floor() as u32;
    let y = f32::from(area.top()).floor() as u32;
    let width = f32::from(area.right()).ceil() as u32 - x;
    let height = f32::from(area.bottom()).ceil() as u32 - y;
    [x, y, width, height]
}

pub(super) struct Preview {
    pub(super) target: Target,
    blocked: bool,
    grant: WorkspacePreview,
    pub(super) image: Option<Arc<RenderImage>>,
    refresh: Option<Task<()>>,
}

impl Preview {
    pub(super) fn number(&self) -> u64 {
        self.grant.number
    }

    fn pause(&mut self, window: Option<&mut Window>, cx: &mut App) {
        self.grant.cancel_frame();
        self.refresh = None;
        if let Some(image) = self.image.take() {
            cx.drop_image(image, window);
        }
    }
}

#[derive(Default)]
pub(super) struct Previews {
    open: Vec<Preview>,
    unavailable: HashMap<Target, Option<u64>>,
}

impl Previews {
    pub(super) fn active(&self) -> &[Preview] {
        &self.open
    }

    pub(super) fn failed(&self, target: &Target) -> bool {
        self.unavailable.contains_key(target)
    }

    pub(super) fn toggle(
        &mut self,
        target: &Target,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) {
        if let Some(index) = self.open.iter().position(|p| p.target == *target) {
            self.open.remove(index).pause(Some(window), cx);
        } else {
            let model = model.read(cx);
            if !target.current(model) {
                return;
            }
            self.unavailable.remove(target);
            match model
                .compositor
                .preview_workspace(target.assignment.child.clone(), target.window.clone())
            {
                Some(grant) => self.open.push(Preview {
                    target: target.clone(),
                    grant,
                    blocked: false,
                    image: None,
                    refresh: None,
                }),
                None => {
                    self.unavailable.insert(target.clone(), None);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn clear(&mut self, mut window: Option<&mut Window>, cx: &mut App) {
        for mut preview in self.open.drain(..) {
            preview.pause(window.as_deref_mut(), cx);
        }
        self.unavailable.clear();
    }

    pub(super) fn end(&mut self, end: PreviewEnd, window: Option<&mut Window>, cx: &mut Context<AgentSurface>) {
        if let Some(index) = self.open.iter().position(|p| p.number() == end.preview) {
            let mut preview = self.open.remove(index);
            preview.pause(window, cx);
            if end.unavailable {
                self.unavailable.insert(preview.target, Some(end.preview));
            }
            cx.notify();
        } else if !end.unavailable {
            let before = self.unavailable.len();
            self.unavailable.retain(|_, number| *number != Some(end.preview));
            if self.unavailable.len() != before {
                cx.notify();
            }
        }
    }

    pub(super) fn recheck(&mut self, model: &Entity<Model>, window: &mut Window, cx: &mut Context<AgentSurface>) {
        self.open.retain_mut(|preview| {
            if preview.target.current(model.read(cx)) {
                return true;
            }
            preview.pause(Some(window), cx);
            cx.notify();
            false
        });
        self.unavailable.retain(|target, _| target.current(model.read(cx)));
    }

    pub(super) fn visibility(
        &mut self,
        number: u64,
        visible: bool,
        window: Option<&mut Window>,
        cx: &mut Context<AgentSurface>,
    ) {
        if let Some(preview) = self.open.iter_mut().find(|p| p.number() == number) {
            preview.blocked = !visible;
            if !visible {
                preview.pause(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn request(
        &mut self,
        number: u64,
        model: &Entity<Model>,
        cx: &mut Context<AgentSurface>,
    ) -> Option<Receiver<PreviewFrame>> {
        let preview = self
            .open
            .iter_mut()
            .find(|p| p.number() == number && p.refresh.is_some())?;
        if preview.target.current(model.read(cx)) {
            Some(preview.grant.frame())
        } else {
            self.end(
                PreviewEnd {
                    preview: number,
                    unavailable: false,
                },
                None,
                cx,
            );
            None
        }
    }

    pub(super) fn present(
        &mut self,
        number: u64,
        frame: Option<PreviewFrame>,
        model: &Entity<Model>,
        cx: &mut Context<AgentSurface>,
    ) -> bool {
        let Some(preview) = self
            .open
            .iter_mut()
            .find(|p| p.number() == number && p.refresh.is_some())
        else {
            return false;
        };
        let current = preview.target.current(model.read(cx));
        let image = match frame {
            Some(PreviewFrame::Paused) => {
                self.visibility(number, false, None, cx);
                return false;
            }
            Some(PreviewFrame::Pixels(pixels)) if current => {
                crowbar_ui::render_image_from_rgba(WorkspacePreview::WIDTH, WorkspacePreview::HEIGHT, pixels)
            }
            _ => None,
        };
        let Some(image) = image else {
            self.end(
                PreviewEnd {
                    preview: number,
                    unavailable: current,
                },
                None,
                cx,
            );
            return false;
        };
        if let Some(old) = preview.image.replace(image) {
            cx.drop_image(old, None);
        }
        cx.notify();
        true
    }

    pub(super) fn sync(
        &mut self,
        tiles: &[(u64, Bounds<Pixels>)],
        popped: bool,
        covered: bool,
        virtualized: impl Fn(&Target, &App) -> bool,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) {
        self.open.retain_mut(|preview| {
            let number = preview.number();
            let Some((_, tile)) = tiles.iter().find(|(id, _)| *id == number) else {
                preview.pause(Some(window), cx);
                return virtualized(&preview.target, cx);
            };
            if popped && !tile.is_empty() && !covered {
                preview.grant.locate(tile_area(*tile));
            }
            if covered || preview.blocked || tile.is_empty() {
                if preview.image.is_some() {
                    cx.notify();
                }
                preview.pause(Some(window), cx);
            } else if preview.refresh.is_none() {
                preview.refresh = Some(refresh(number, cx));
            }
            true
        });
    }
}

fn refresh(number: u64, cx: &mut Context<AgentSurface>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let Ok(Some(frame)) = this.update(cx, |this, cx| this.request_preview_frame(number, cx)) else {
                return;
            };
            let pixels = frame.recv().await.ok();
            let keep = this.update(cx, |this, cx| this.present_preview_frame(number, pixels, cx));
            if !matches!(keep, Ok(true)) {
                return;
            }
            cx.background_executor().timer(Duration::from_millis(500)).await;
        }
    })
}
