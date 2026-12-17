// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::lever::RequestLink;

pub(in crate::drawer) fn control_id(link: &RequestLink) -> String {
    let kind = if link.share { "share" } else { "request" };
    format!("waiting:{}:{}:{kind}:{}", link.thread, link.turn, link.request)
}

struct Choice {
    link: RequestLink,
    title: String,
    source: String,
}

fn shared_sources(choices: &[Choice]) -> HashSet<String> {
    let mut owners = HashMap::new();
    let mut shared_names = HashSet::new();
    for choice in choices {
        if let Some(owner) = owners.insert(&choice.source, &choice.link.thread)
            && owner != &choice.link.thread
        {
            shared_names.insert(choice.source.clone());
        }
    }
    shared_names
}

pub(super) struct Chooser {
    choices: Vec<Choice>,
    index: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

impl Navigation {
    pub(super) fn keeps_focus(&self, focus: &FocusHandle, window: &Window) -> bool {
        focus.is_focused(window) || self.chooser.as_ref().and_then(|chooser| chooser.previous.as_ref()) == Some(focus)
    }

    pub(in crate::drawer) fn choosing_request(&self) -> bool {
        self.chooser.is_some()
    }

    pub(in crate::drawer) fn leave_requests(&mut self) {
        self.chooser = None;
    }
}

impl AgentSurface {
    pub(in crate::drawer) fn cancel_request_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).agent.opening_request() {
            self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        }
    }

    pub(in crate::drawer) fn dismiss_requests(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chooser) = self.navigation_mut().chooser.take() else {
            return false;
        };
        self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        w.focus(chooser.previous.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
        true
    }

    pub(in crate::drawer) fn show_requests(&mut self, links: &[RequestLink], w: &mut Window, cx: &mut Context<Self>) {
        if !links.is_empty() && self.model.read(cx).agent.state().list_view() {
            self.remember_list(Some(w), cx);
        }
        let agent = &self.model.read(cx).agent;
        let state = agent.state();
        if !state.connected() || state.is_busy() || links.is_empty() {
            return;
        }
        if let [link] = links {
            self.action(ThreadAction::OpenRequest(link.clone()), w, cx);
            return;
        }
        let threads: HashMap<_, _> = state.threads().iter().map(|row| (row.thread.as_str(), row)).collect();
        let mut choices = links
            .iter()
            .filter_map(|link| {
                let thread = threads
                    .get(link.thread.as_str())
                    .filter(|thread| !thread.archived && thread.waiting)?;
                let (index, request) = thread
                    .pending
                    .iter()
                    .enumerate()
                    .find(|(_, request)| request.link == *link)?;
                let parent = thread
                    .parent
                    .as_ref()
                    .filter(|p| !p.independent)
                    .and_then(|p| threads.get(p.thread.as_str()).copied());
                let project = parent.unwrap_or(thread).project.as_deref().map_or_else(
                    || "No project".to_owned(),
                    |id| {
                        agent.project().get(id).map_or_else(
                            || "Project unavailable".into(),
                            |p| rows::project_name(p, &agent.project().saved),
                        )
                    },
                );
                let owner = rows::row_title_or_untitled(&thread.title);
                let source = if let Some(parent) = parent {
                    format!("{project} · {} › {owner}", rows::row_title_or_untitled(&parent.title))
                } else {
                    format!("{project} · {owner}")
                };
                let title = if request.title.is_empty() {
                    if link.share {
                        "Share request".to_owned()
                    } else {
                        "Request".to_owned()
                    }
                } else {
                    request.title.clone()
                };
                let title = if thread.pending.len() > 1 {
                    format!("Request {} · {title}", index + 1)
                } else {
                    title
                };
                Some(Choice {
                    link: link.clone(),
                    title,
                    source,
                })
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            return;
        }
        let shared = shared_sources(&choices);
        if !shared.is_empty() {
            for choice in &mut choices {
                if shared.contains(&choice.source)
                    && let Some(name) = threads[choice.link.thread.as_str()].harness_name.as_deref()
                    && !name.is_empty()
                {
                    choice.source = format!("{} · {name}", choice.source);
                }
            }
            let same_harness = shared_sources(&choices);
            for choice in &mut choices {
                if same_harness.contains(&choice.source) {
                    choice.source = format!("{} · {}", choice.source, choice.link.thread);
                }
            }
        }
        if !state.list_view() {
            self.remember_place(Some(w), cx);
        }
        self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        let previous = w.focused(cx);
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        self.navigation_mut().chooser = Some(Chooser {
            choices,
            index: 0,
            scroll: ScrollHandle::new(),
            focus,
            previous,
        });
        cx.notify();
    }

    pub(in crate::drawer) fn request_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chooser) = &mut self.navigation_mut().chooser else {
            return false;
        };
        let last = chooser.choices.len() - 1;
        let previous = chooser.index;
        match key {
            "escape" => return self.dismiss_requests(w, cx),
            "enter" => {
                let link = chooser.choices[chooser.index].link.clone();
                self.action(ThreadAction::OpenRequest(link), w, cx);
                return true;
            }
            "up" => chooser.index = chooser.index.saturating_sub(1),
            "down" => chooser.index = (chooser.index + 1).min(last),
            "home" => chooser.index = 0,
            "end" => chooser.index = last,
            _ => return true,
        }
        chooser.scroll.scroll_to_item(chooser.index);
        if chooser.index != previous {
            self.dispatch_intent(AgentIntent::CancelOpenRequest, w, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn waiting_button(
        &self,
        id: &str,
        label: String,
        activity: &rows::Activity,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let links = activity.links.clone();
        let click = links.clone();
        let enabled = !links.is_empty() && self.model.read(cx).agent.state().connected();
        let global = id == "waiting";
        div()
            .id(SharedString::from(id.to_owned()))
            .role(Role::Button)
            .aria_label(if activity.waiting == 0 {
                "No requests waiting".into()
            } else if global {
                format!("Open {label} requests")
            } else {
                format!("Open {label} in this project")
            })
            .aria_disabled(!enabled)
            .relative()
            .tab_index(0)
            .flex_none()
            .h(px(25.))
            .px(px(5.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .text_size(px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .bg(rgb(style::mix(p.canvas, p.warning(), 0.12)))
            .text_color(rgb(p.warning()))
            .focus(move |s| s.border_color(rgb(p.focus)))
            .when(global, |r| r.aria_keyshortcuts("Control+Shift+L"))
            .when(enabled, |r| {
                r.cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::mix(p.canvas, p.warning(), 0.22))))
            })
            .child(
                div()
                    .id(SharedString::from(format!("{id}-count")))
                    .when(global, |r| r.role(Role::Status).aria_label(label.clone()))
                    .child(label),
            )
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.show_requests(&click, w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.show_requests(&links, w, cx);
                }
            }))
    }

    pub(in crate::drawer) fn activity_strip(
        &mut self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !controller.state.connected() || controller.state.no_harness() {
            return None;
        }
        let activity = rows::Activity::all(controller.state.threads());
        let focus = self
            .navigation_mut()
            .waiting
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let focused = self.navigation().keeps_focus(&focus, window);
        if activity.waiting + activity.working == 0 && !focused {
            return None;
        }
        let count = |n, text| format!("{n} {text}");
        let waiting = count(activity.waiting, "waiting");
        let working = count(activity.working, "working");
        let line = div()
            .flex_none()
            .w_full()
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(style::SMALL))
            .text_color(rgb(p.muted));
        let line = if activity.waiting > 0 || focused {
            line.child(
                self.waiting_button("waiting", waiting, &activity, p, cx)
                    .track_focus(&focus)
                    .child(tracked(&self.frame, "waiting".into(), false)),
            )
        } else {
            line.child(waiting)
        };
        if activity.waiting + activity.working == 0 {
            return Some(line);
        }
        Some(
            line.child(
                div()
                    .id("working-count")
                    .role(Role::Status)
                    .aria_label(working.clone())
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .child(working),
            )
            .child(
                div()
                    .id("agent-stop-all")
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label("Stop all work")
                    .relative()
                    .flex_none()
                    .px(px(5.))
                    .h(px(26.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(rgb(p.text))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::mix(p.canvas, p.danger(), 0.16))))
                    .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(p.danger())))
                    .child("Stop all")
                    .child(tracked(&self.frame, "stop-all".into(), false))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::StopAllFromMark, w, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.dispatch_intent(AgentIntent::StopAllFromMark, w, cx);
                    })),
            ),
        )
    }

    pub(in crate::drawer) fn request_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let chooser = self.navigation().chooser.as_ref()?;
        let viewport = window.viewport_size();
        let mut list = div()
            .id("agent-requests")
            .role(Role::List)
            .aria_label("Waiting requests")
            .track_scroll(&chooser.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));
        let waiting: HashSet<_> = controller
            .state
            .threads()
            .iter()
            .filter(|thread| !thread.archived && thread.waiting)
            .flat_map(|thread| thread.pending.iter().map(|request| &request.link))
            .collect();
        for (index, choice) in chooser.choices.iter().enumerate() {
            let link = &choice.link;
            let id = control_id(link);
            let outstanding = waiting.contains(link);
            let available = controller.state.connected() && outstanding;
            let selected = chooser.index == index;
            let status = if !controller.state.connected() {
                "Offline"
            } else if !outstanding {
                "No longer waiting"
            } else {
                &choice.title
            };
            let description = format!("{} · Turn {}", choice.source, link.turn);
            let label = format!("{status}, {description}");
            let click = link.clone();
            list = list.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_disabled(!available)
                    .aria_selected(selected)
                    .when(selected, |row| row.track_focus(&chooser.focus))
                    .aria_description(format!(
                        "{} of {} · {} · {}",
                        index + 1,
                        chooser.choices.len(),
                        link.thread,
                        link.request
                    ))
                    .relative()
                    .flex_none()
                    .w_full()
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .when(selected, |r| r.border_color(rgb(p.focus)))
                    .px(px(9.))
                    .py(px(7.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(selected, |row| row.bg(rgb(style::hover_fill(p))))
                    .when(available, |row| {
                        row.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    })
                    .child(
                        div()
                            .w_full()
                            .text_size(px(style::UI))
                            .text_color(rgb(if available { p.text } else { p.muted }))
                            .font_weight(FontWeight::MEDIUM)
                            .text_ellipsis()
                            .child(status.to_owned()),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .whitespace_normal()
                            .child(description),
                    )
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into())
                    .child(tracked(&self.frame, id, false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if available && let Some(chooser) = &mut this.navigation_mut().chooser {
                            chooser.index = index;
                            this.action(ThreadAction::OpenRequest(click.clone()), w, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let panel = div()
            .id("request-chooser")
            .role(Role::Dialog)
            .aria_label("Waiting for you")
            .w((viewport.width - px(24.)).min(px(420.)))
            .max_h(viewport.height - px(48.))
            .p(px(10.))
            .rounded(px(style::RADIUS_L))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .bg(rgb(p.elevated()))
            .text_color(rgb(p.text))
            .flex()
            .flex_col()
            .gap(px(6.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Waiting for you"),
                    )
                    .child(
                        style::icon_button("close-waiting", "close", "Close waiting requests", true, p)
                            .child(tracked(&self.frame, "close-waiting".into(), false))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.dismiss_requests(w, cx);
                            })),
                    ),
            )
            .child(list);
        Some(
            deferred(
                div()
                    .id("request-backdrop")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .occlude()
                    .bg(rgba(0x00000033))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            w.prevent_default();
                            this.dismiss_requests(w, cx);
                        }),
                    )
                    .child(panel),
            )
            .with_priority(3),
        )
    }
}
