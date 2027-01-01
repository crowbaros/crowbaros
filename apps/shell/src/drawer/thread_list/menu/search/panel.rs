use super::*;
use crowbar_ui::Icon;

struct Label {
    id: String,
    icon: Icon,
    lines: Vec<String>,
}

impl Label {
    fn more(id: &str, previous: bool, older: &str, newer: &str) -> Self {
        Self {
            id: id.into(),
            icon: if previous { Icon::ChevronUp } else { Icon::ChevronDown },
            lines: vec![if previous { newer } else { older }.into()],
        }
    }

    fn thread(
        row: &ThreadSummary,
        link: &HistoryLink,
        project: Option<&ProjectSummary>,
        name: String,
        folder: String,
        hint: Option<&rows::TitleHint>,
    ) -> Self {
        let place = if folder.is_empty() || name == folder {
            name
        } else {
            format!("{name} · {folder}")
        };
        let mut title = rows::row_title_or_untitled(&row.title);
        if let Some(hint) = hint {
            title = format!("#{} · {title}", hint.number);
        }
        if let Some(point) = link.point {
            let turn = point.turn;
            title = match point.message {
                ForkMessage::Message => format!("Message {turn} · {title}"),
                ForkMessage::Reply => format!("Reply {turn} · {title}"),
                ForkMessage::Steer(index) => format!("Follow-up {} in turn {turn} · {title}", u64::from(index) + 1),
            };
        }
        let id = match link.point {
            Some(p) => format!(
                "search-message:{}:{}",
                row.thread,
                crowbar_protocol::lever::message_fragment(p).unwrap_or_default()
            ),
            None => format!("search-thread:{}", row.thread),
        };
        Self {
            id,
            icon: project.map_or(Icon::FileText, |p| crate::catalog::project_icon(&p.icon)),
            lines: vec![title, place],
        }
    }

    fn render(
        self,
        target: Target,
        selected: bool,
        p: Palette,
        view: &AgentSurface,
        cx: &Context<AgentSurface>,
    ) -> Stateful<Div> {
        let full: SharedString = self.lines.join(", ").into();
        let fill = style::popover_row_focus(p);
        let mut text = div().min_w_0().flex_1().flex().flex_col();
        for (i, line) in self.lines.into_iter().enumerate() {
            text = text.child(
                div()
                    .min_w_0()
                    .w_full()
                    .text_ellipsis()
                    .line_height(p.grow(if i == 0 { 20. } else { 18. }))
                    .text_size(p.interface.px(if i == 0 { style::UI } else { style::SMALL }))
                    .text_color(rgb(if i == 0 { p.text } else { p.muted }))
                    .when(i == 0, |line| line.font_weight(FontWeight::MEDIUM))
                    .child(style::clipped_text(line.clone().into(), line.into(), p)),
            );
        }
        div()
            .id(SharedString::from(self.id.clone()))
            .role(Role::MenuItem)
            .aria_label(full)
            .aria_selected(selected)
            .when(selected, StatefulInteractiveElement::aria_active_descendant)
            .relative()
            .flex_none()
            .w_full()
            .px(px(9.))
            .py(px(5.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_1()
            .border_color(transparent_black())
            .when(selected, |row| {
                row.bg(rgb(fill)).border_dashed().border_color(rgb(p.focus))
            })
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(fill)))
            .child(p.icon(self.icon, p.muted, 16.).flex_none())
            .child(text)
            .child(tracked(&view.frame, self.id, false))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |view, _, w, cx| view.take_search_target(target.clone(), w, cx)))
    }
}

impl Search {
    fn label(
        &self,
        target: &Target,
        agent: &agent::AgentController,
        hints: &HashMap<&str, rows::TitleHint>,
        cx: &App,
    ) -> Option<Label> {
        let projects = agent.project();
        let name = |p: &ProjectSummary| rows::project_name(p, &projects.saved);
        let path = |folder: &str| display_folder_path(folder, projects.browse_home.as_deref());
        Some(match target {
            Target::Command(_) => return None,
            Target::Project(id) => {
                let project = projects.get(id)?;
                let folder = project_folder(project, self.field.read(cx).text()).unwrap_or(&project.primary);
                Label {
                    id: format!("search-project:{id}"),
                    icon: crate::catalog::project_icon(&project.icon),
                    lines: vec![name(project), format!("Project · {}", path(folder))],
                }
            }
            Target::Work(link) => {
                let thread = agent.state().threads().iter().find(|t| link.matches(t))?;
                let project = link.project.as_deref().and_then(|id| projects.get(id));
                let title = match project {
                    Some(project) => name(project),
                    None if link.project.is_some() => "Project unavailable".into(),
                    None if !thread.project_choices.is_empty() => "Choose project".into(),
                    None => "No project".into(),
                };
                let mut label = Label::thread(
                    thread,
                    link,
                    project,
                    title,
                    path(&thread.cwd),
                    hints.get(thread.thread.as_str()),
                );
                if link.point.is_some() {
                    let hit = self.page.matches.iter().find(|hit| hit.link == *link)?;
                    label.lines.insert(0, hit.excerpt.clone());
                }
                label
            }
            Target::Names(page) => Label::more(
                &format!("search-names-{page}"),
                *page < self.names,
                "More projects and threads",
                "Previous projects and threads",
            ),
            Target::Messages(cursor) => {
                let previous = cursor.is_none() || *cursor != self.page.next;
                Label::more(
                    if previous { "search-newer" } else { "search-older" },
                    previous,
                    "More messages",
                    "Previous messages",
                )
            }
        })
    }

    fn status(&self, empty: bool, connected: bool, cx: &App) -> Option<&'static str> {
        if self.missing_project() {
            Some("This project is no longer available. Press Tab to search all projects.")
        } else if !connected {
            Some("Saved messages are unavailable on this machine.")
        } else if self.retry_on_enter() {
            Some("Saved messages are unavailable. Press Enter to try again.")
        } else if self.unavailable {
            Some("Saved messages are unavailable. Edit your search to try again.")
        } else if self.busy {
            Some("The drawer is busy. Try again in a moment.")
        } else if self.stale {
            Some("That result is no longer available.")
        } else if self.opening.is_some() {
            Some("Opening thread…")
        } else if self.needs_scan || self.pending.is_some() {
            Some("Searching saved messages…")
        } else if empty && !self.field.read(cx).text().trim().is_empty() {
            Some("No matches on this machine")
        } else {
            None
        }
    }

    fn scope_button(
        &self,
        view: &AgentSurface,
        agent: &agent::AgentController,
        p: Palette,
        cx: &Context<AgentSurface>,
    ) -> Stateful<Div> {
        let project = self.project.as_deref().and_then(|id| agent.project().get(id));
        let name = project.map(|p| rows::project_name(p, &agent.project().saved));
        let all = "All projects";
        let can_switch = project.is_some() || self.scoped;
        let scope = if self.scoped {
            name.as_deref().unwrap_or("Project unavailable")
        } else {
            all
        };
        let next = if self.scoped {
            all
        } else {
            name.as_deref().unwrap_or(all)
        };
        let tooltip = format!("Search {next} (Tab)");
        let label = format!("{scope} · This machine");
        div()
            .id("search-scope")
            .flex_none()
            .w_full()
            .relative()
            .h(p.grow(30.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .px(px(8.))
            .gap(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .role(if can_switch { Role::Button } else { Role::Label })
            .aria_label(label.clone())
            .child(div().min_w_0().flex_1().text_ellipsis().child(style::clipped_text(
                label.clone().into(),
                label.into(),
                p,
            )))
            .when(can_switch, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::popover_row_focus(p))))
                    .aria_keyshortcuts("Tab")
                    .aria_description(tooltip.clone())
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tooltip.clone(), p)).into())
                    .child(div().flex_none().child("Tab"))
                    .child(icon("chevron-right", p.muted, 12.))
                    .child(tracked(&view.frame, "search-scope".into(), false))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.switch_search_scope(w, cx)))
            })
    }
}

impl AgentSurface {
    pub(in crate::drawer::thread_list) fn search_layer(
        &self,
        activity: Option<Div>,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let search = self.navigation().search.as_ref()?;
        let viewport = window.viewport_size();
        let width = (viewport.width - px(24.)).min(p.grow(512.));
        let top = (viewport.height * 0.10).min(px(80.));
        let agent = &self.model.read(cx).agent;
        let targets = self.navigation().search_targets(agent);
        let status = search.status(targets.is_empty(), agent.state().connected(), cx);
        let hints = if targets.iter().any(|target| matches!(target, Target::Work(_))) {
            rows::thread_hints(agent, crowbar_ui::time_format::current(cx))
        } else {
            HashMap::new()
        };
        let labels: Vec<_> = targets
            .iter()
            .map(|target| search.label(target, agent, &hints, cx))
            .collect();
        let mut list = div()
            .id("search-list")
            .role(Role::Menu)
            .aria_label("Results")
            .w_full()
            .min_h_0()
            .track_scroll(&search.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (target, label) in targets.iter().zip(labels) {
            let selected = search.selected.as_ref() == Some(target);
            if let Target::Command(entry) = target {
                list = list.child(
                    self.menu_item(entry, selected, false, p, cx)
                        .aria_selected(selected)
                        .flex_none(),
                );
            } else if let Some(label) = label {
                list = list.child(label.render(target.clone(), selected, p, self, cx));
            }
        }
        let scope = search.scope_button(self, &self.model.read(cx).agent, p, cx);
        let panel = self
            .menu_panel("work-search", "Search this machine", width.into(), p)
            .role(Role::Dialog)
            .left((viewport.width - width) / 2.)
            .top(top)
            .max_h((viewport.height - top - px(12.)).max(px(80.)))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .h(p.grow(34.))
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(p.focus))
                    .child(icon("search", p.muted, 15.))
                    .child(div().min_w_0().flex_1().child(search.field.clone())),
            )
            .child(scope)
            .children(activity)
            .child(list)
            .when_some(status, |panel, status| {
                panel.child(
                    div()
                        .id("search-status")
                        .role(Role::Status)
                        .aria_label(status)
                        .flex_none()
                        .px(px(9.))
                        .py(px(5.))
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(style::SMALL))
                        .whitespace_normal()
                        .child(status),
                )
            });
        Some(
            deferred(
                div()
                    .id("work-search-layer")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.dismiss_search(w, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, w, cx| this.dismiss_search(w, cx)),
                    )
                    .child(takes_presses(&self.frame))
                    .child(panel),
            )
            .with_priority(2),
        )
    }
}
