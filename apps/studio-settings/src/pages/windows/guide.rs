// SPDX-License-Identifier: MIT

use super::{Backend, Change, Control, PlacementReport, Target, WindowsPage, placement, view};
use crate::{Settings, layout::Layout, theme::Palette};
use crowbar_actions::windows::{WindowGeometry, placement::Placement};
use crowbar_ui::{
    ButtonVariant, TEXT_BODY, TEXT_SUPPORTING, TEXT_TITLE, WindowControlFocus, action_button, titlebar, window_controls,
};
use gpui::{
    Bounds, Context, FocusHandle, KeyDownEvent, Role, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, div, prelude::*, px, rgb, size,
};
use std::time::Duration;

pub(super) struct Guide {
    parent: WindowHandle<Settings>,
    backend: Backend,
    target: Target,
    app_name: Option<String>,
    palette: Palette,
    controls: WindowControlFocus,
    save: FocusHandle,
    cancel: FocusHandle,
    reading: Option<Result<(Placement, WindowGeometry), String>>,
    busy: bool,
    error: Option<String>,
}

impl WindowsPage {
    pub(crate) fn dismiss_guide(&mut self, cx: &mut Context<Settings>) {
        if !self.state.busy
            && let Some(guide) = self.guide.take()
        {
            let _ = guide.update(cx, |_, w, _| w.remove_window());
        }
    }

    pub(super) fn sync_guide_palette(&self, p: Palette, cx: &mut Context<Settings>) {
        if let Some(guide) = self.guide
            && guide.read(cx).is_ok_and(|g| g.palette != p)
        {
            let _ = guide.update(cx, |g, _, cx| {
                g.palette = p;
                cx.notify();
            });
        }
    }

    pub(super) fn show_guide(&mut self, target: Target, p: Palette, window: &Window, cx: &mut Context<Settings>) {
        let Some(parent) = window.window_handle().downcast::<Settings>() else {
            return;
        };
        let app_name = target.as_ref().map(|id| self.desktop.name(id).to_owned());
        let backend = self.backend.clone();
        let bounds = Bounds::centered(window.display(cx).map(|d| d.id()), size(px(600.), px(420.)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(182.), px(104.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Placement Guide".into()),
                    ..Default::default()
                }),
                app_id: Some(placement::guide_id(target.as_deref())),
                ..Default::default()
            },
            move |w, cx| {
                let guide = cx.new(|cx| {
                    let save = cx.focus_handle().tab_stop(true);
                    w.focus(&save, cx);
                    let mut guide = Guide {
                        parent,
                        backend,
                        target,
                        app_name,
                        palette: p,
                        save,
                        controls: WindowControlFocus::new(cx),
                        cancel: cx.focus_handle().tab_stop(true),
                        reading: None,
                        busy: false,
                        error: None,
                    };
                    guide.watch(cx);
                    guide
                });
                let weak = guide.downgrade();
                w.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |guide, cx| {
                        if guide.busy {
                            return false;
                        }
                        guide.finish(None, cx);
                        true
                    })
                    .unwrap_or(true)
                });
                guide
            },
        );
        match result {
            Ok(handle) => {
                self.guide = Some(handle);
                self.state.error = None;
            }
            Err(error) => self.state.error = Some(format!("Could not open the guide window. {error}")),
        }
    }
}

fn read(backend: &Backend, target: &Target) -> Result<(Placement, WindowGeometry), String> {
    let id = placement::guide_id(target.as_deref());
    let window = backend
        .windows
        .own(&id)?
        .ok_or_else(|| "Waiting for the guide window…".to_owned())?;
    let placement = placement::captured(&window).map_err(|error| error.message)?;
    let geometry = window
        .geometry
        .ok_or_else(|| "Move the guide onto a display.".to_owned())?;
    Ok((placement, geometry))
}

impl Guide {
    fn watch(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let target = self.target.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let source = backend.clone();
                let app = target.clone();
                let reading = cx.background_executor().spawn(async move { read(&source, &app) }).await;
                if this
                    .update(cx, |guide, cx| {
                        if guide.reading.as_ref() != Some(&reading) {
                            if reading.is_ok() {
                                guide.error = None;
                            }
                            guide.reading = Some(reading);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(200)).await;
            }
        })
        .detach();
    }

    fn finish(&self, saved: Option<PlacementReport>, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let _ = self.parent.update(cx, move |settings, w, cx| {
            let page = &mut settings.pages.windows;
            page.guide = None;
            if let Some(report) = saved {
                page.saved(report);
            }
            page.restore = Some(Control::Guide(target));
            settings.navigation.reveal = true;
            settings.navigation.browsing = false;
            w.activate_window();
            cx.notify();
        });
    }

    fn cancel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            self.finish(None, cx);
            w.remove_window();
        }
    }

    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(handle) = w.window_handle().downcast::<Self>() else {
            return;
        };
        let started = self.parent.update(cx, |settings, _, cx| {
            let started = settings.pages.windows.state.begin_mutation("Saving window placement…");
            cx.notify();
            started
        });
        if !matches!(started, Ok(true)) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let backend = self.backend.clone();
        let target = self.target.clone();
        let task = cx.background_executor().spawn(async move {
            let (placement, _) = read(&backend, &target)?;
            backend.save(Change::Guide(target, placement))
        });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            let _ = handle.update(cx, |guide, w, cx| {
                guide.busy = false;
                match result {
                    Ok(report) => {
                        guide.finish(Some(report), cx);
                        w.remove_window();
                    }
                    Err(error) => {
                        let _ = guide.parent.update(cx, |settings, _, cx| {
                            let state = &mut settings.pages.windows.state;
                            state.busy = false;
                            state.status.clear();
                            cx.notify();
                        });
                        guide.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform || event.is_held {
            return;
        }
        match key.key.as_str() {
            "escape" => self.cancel(w, cx),
            "tab" if key.modifiers.shift => w.focus_prev(cx),
            "tab" => w.focus_next(cx),
            "home" | "left" | "up" => w.focus(&self.save, cx),
            "end" | "right" | "down" => w.focus(&self.cancel, cx),
            "enter" if !self.cancel.is_focused(w) => self.save(w, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn readout(&self, compact: bool) -> String {
        if self.busy {
            return "Saving placement…".into();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        match &self.reading {
            None => "Reading window placement…".into(),
            Some(Err(message)) => message.clone(),
            Some(Ok((rect, g))) if compact => format!(
                "{},{} · {}×{}\n{},{} · {}×{} px",
                view::percent(rect.x_bp),
                view::percent(rect.y_bp),
                view::percent(rect.width_bp),
                view::percent(rect.height_bp),
                g.x,
                g.y,
                g.width,
                g.height
            ),
            Some(Ok((rect, g))) => format!(
                "{}\n{}",
                view::summary(*rect),
                view::pixels(g.x, g.y, g.width, g.height)
            ),
        }
    }
}

impl Render for Guide {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let small = w.viewport_size().width < px(440.) || Layout::height(w) < 260.;
        let tight = w.viewport_size().width < px(236.);
        let compact = w.viewport_size().width < px(340.) || Layout::height(w) < 195.;
        let readout = self.readout(compact);
        let heading = self.app_name.as_ref().map_or_else(
            || "Set default window placement".to_owned(),
            |name| format!("Set opening default for {name}"),
        );
        let caption = if compact {
            self.app_name
                .as_deref()
                .unwrap_or("Default window placement")
                .to_owned()
        } else {
            heading.clone()
        };
        let weak = cx.weak_entity();
        let save = action_button(
            "guide-save",
            &self.save,
            if tight { "Save" } else { "Save as default" },
            p,
            w,
            ButtonVariant::Primary,
            !self.busy,
            move |w, cx| {
                let _ = weak.update(cx, |guide, cx| guide.save(w, cx));
            },
        )
        .aria_label("Save as default");
        let weak = cx.weak_entity();
        let cancel = action_button(
            "guide-cancel",
            &self.cancel,
            "Cancel",
            p,
            w,
            ButtonVariant::Secondary,
            !self.busy,
            move |w, cx| {
                let _ = weak.update(cx, |guide, cx| guide.cancel(w, cx));
            },
        );
        let weak = cx.weak_entity();
        div()
            .id("placement-guide")
            .role(Role::Group)
            .aria_label(heading.clone())
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(if small { TEXT_SUPPORTING } else { TEXT_BODY }))
            .on_key_down(cx.listener(Self::key))
            .when(Layout::has_titlebar(w), |root| {
                root.child(titlebar(
                    "Placement Guide",
                    window_controls(p, w, move |w, cx| {
                        let _ = weak.update(cx, |guide, cx| guide.cancel(w, cx));
                    })
                    .focus(&self.controls)
                    .close_enabled(!self.busy),
                    p,
                ))
            })
            .child(
                div()
                    .id("guide-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(if compact {
                        5.
                    } else if small {
                        8.
                    } else {
                        24.
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(if compact {
                                1.
                            } else if small {
                                4.
                            } else {
                                12.
                            }))
                            .when(compact, |d| d.line_height(p.interface.line(16.)))
                            .child(
                                div()
                                    .id("guide-title")
                                    .role(Role::Heading)
                                    .aria_label(heading.clone())
                                    .font_weight(p.interface.emphasis())
                                    .text_size(p.interface.px(if small { 14. } else { TEXT_TITLE }))
                                    .when(compact, gpui::Styled::truncate)
                                    .child(caption),
                            )
                            .child(div().text_color(rgb(p.muted)).child(if compact {
                                "Move and resize, then save."
                            } else {
                                "Move and resize this window where you want new windows to open."
                            }))
                            .child(
                                div()
                                    .id("guide-readout")
                                    .role(Role::Status)
                                    .aria_label(self.readout(false))
                                    .font_family(crowbar_ui::FONT_MONO)
                                    .text_size(p.mono.px(TEXT_SUPPORTING))
                                    .child(readout),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .p(px(if compact {
                        4.
                    } else if small {
                        6.
                    } else {
                        16.
                    }))
                    .child(save.when(small, |d| crate::layout::small(p, d).h(p.grow(30.))))
                    .child(cancel.when(small, |d| crate::layout::small(p, d).h(p.grow(30.)))),
            )
    }
}
