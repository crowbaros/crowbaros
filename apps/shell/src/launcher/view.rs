// SPDX-License-Identifier: MIT

mod applications;
mod review;

use super::{
    Command, ItemKind, Launcher, Mode, PAGE_SIZE, ROW_GAP, ROW_HEIGHT, SelectionChange,
    actions::{Action, Sheet},
    pinnable,
};
use crate::{
    icons::{app_icon, offer_icon},
    model::Popover,
    theme::Palette,
    ui::{Close, Edges, LayerArea, Next, Previous, hint},
};
pub(super) use applications::CRAMPED_BELOW;
use applications::Tiles;
use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use crowbar_ui::{
    TextInput,
    compact::{keycap, shortcut, signal},
    text_input,
};
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Layout {
    width: f32,
    top: f32,
    header: f32,
    footer: f32,
    row: f32,
    compact: bool,
    heading: f32,
    text: TextSize,
    pub(super) rows: usize,
    tiles: Option<Tiles>,
}

impl Layout {
    pub(super) fn fit(size: Size<Pixels>, sections: usize, edges: impl Into<Edges>, mode: Mode) -> Self {
        let edges = edges.into();
        let text = edges.text;
        let area = LayerArea::new(size).between(edges);
        let grow = |designed| text.grow(designed);
        let compact = area.height < grow(224.) || area.width < grow(360.);
        let (header, footer, row, margin, room) = if compact {
            (grow(34.), grow(26.), grow(30.), 8., 4.)
        } else {
            (grow(52.), grow(38.), grow(ROW_HEIGHT), 12., 16.)
        };
        let widest = match mode {
            Mode::Search => 600.,
            Mode::Applications => 660.,
        };
        let width = area.width_inside(margin, grow(widest));
        let stride = row + ROW_GAP;
        let heading = grow(20.);
        let heading = if sections > 0
            && area.usable_height() >= header + footer + room + stride * 2. + heading * sections as f32
        {
            heading
        } else {
            0.
        };
        let fixed = header + footer + heading * sections as f32;
        let rows = area.rows(fixed + room, stride, PAGE_SIZE);
        let tiles = (mode == Mode::Applications)
            .then(|| Tiles::fit(area, width - 2. * (inset(compact) + 1.), fixed + room, row, text));
        let panel_height = fixed + tiles.map_or(0., Tiles::shown_height).max(rows as f32 * stride);
        let top = if compact {
            area.centered_top(panel_height)
        } else {
            let space = area.height - panel_height;
            (space / 2.).min(space - edges.dock - 8.).clamp(8., 56.)
        };
        Self {
            width,
            top,
            header,
            footer,
            row,
            compact,
            heading,
            text,
            rows,
            tiles,
        }
    }

    pub(super) fn shape(self) -> (usize, usize) {
        self.tiles.map_or((1, self.rows), |tiles| (tiles.columns, tiles.rows))
    }

    pub(super) fn row_stride(self) -> f32 {
        self.tiles.map_or(self.stride(), Tiles::stride)
    }

    fn holds(self, designed: f32) -> bool {
        self.width >= self.text.grow(designed)
    }

    pub(super) fn stride(self) -> f32 {
        self.row + ROW_GAP
    }

    pub(super) fn placeholder(self) -> &'static str {
        if !self.holds(286.) {
            "Search…"
        } else if self.tiles.is_some() {
            "Search applications…"
        } else if !self.holds(385.) {
            "Search the launcher…"
        } else {
            "Search apps, commands and projects…"
        }
    }

    pub(super) fn answer_size(self, characters: usize) -> f32 {
        if !self.holds(252.) && characters > 14 {
            12.
        } else if self.compact {
            16.
        } else {
            23.
        }
    }

    fn show_pin(self) -> bool {
        self.holds(262.)
    }

    fn row_start(self) -> f32 {
        if self.compact { 6. } else { 10. }
    }

    fn result_height(self, preferred: f32) -> f32 {
        if self.compact || self.rows == 1 {
            self.row
        } else {
            self.text.grow(preferred)
        }
    }

    fn inset(self) -> f32 {
        inset(self.compact)
    }
}

fn inset(compact: bool) -> f32 {
    if compact { 6. } else { 8. }
}

#[derive(Clone, Copy)]
struct Page {
    revision: u64,
    offset: usize,
    layout: Layout,
}

impl Page {
    fn can_select(self, view: &Launcher, cx: &App) -> bool {
        view.results_revision == self.revision
            && view.offset() == self.offset
            && view.layout == self.layout
            && view.can_choose(cx)
    }
}

fn item_details(
    item: &super::LauncherItem,
    text: (&str, &str),
    spans: &[std::ops::Range<usize>],
    launcher: &Launcher,
    cx: &App,
    ink: u32,
    p: Palette,
) -> Div {
    let compact = launcher.layout.compact;
    let size = if compact { 16. } else { 20. };
    let m = launcher.model.read(cx);
    let theme = launcher.themes.index(item).map(|i| &launcher.themes.browser.themes[i]);
    let (title, subtitle) = text;
    let app = match &item.kind {
        super::ItemKind::Window { app: Some(id), .. } | super::ItemKind::DesktopAction { app: id, .. } => {
            m.apps.iter().find(|app| app.id == *id)
        }
        _ => item.app(),
    };
    let action_icon = match &item.kind {
        super::ItemKind::DesktopAction { action, .. } => app
            .and_then(|entry| entry.actions.iter().find(|a| a.id == *action))
            .and_then(|a| m.icons.get(&a.icon_name)),
        _ => None,
    };
    let icon = if let Some(theme) = theme {
        super::themes::swatch(theme, p.line, size).into_any_element()
    } else if matches!(item.kind, super::ItemKind::Thread { .. } | super::ItemKind::Ask { .. }) {
        img(ImageSource::Resource(Resource::Embedded(
            crate::drawer::bar_mark_asset(m.palette()).into(),
        )))
        .size(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
    } else if let ItemKind::Offer(offer) = &item.kind {
        offer_icon(offer, &m.icons, p.ui, ink, size)
    } else if let Some((_, image)) = action_icon {
        img(image.clone()).size(px(size)).into_any_element()
    } else {
        match app {
            Some(app) => app_icon(app, &m.icons, p.ui, ink, size),
            None => p.icon(item.kind.icon(), ink, size).into_any_element(),
        }
    };
    let (title, number) = match item.kind {
        ItemKind::Command(Command::AgentActivity(_)) if compact => (subtitle, ""),
        ItemKind::Thread { title_len, .. } => title.split_at(title_len),
        _ => (title, ""),
    };
    let title = StyledText::new(title.to_owned()).with_highlights(spans.iter().cloned().map(|span| {
        (
            span,
            HighlightStyle {
                color: Some(rgb(signal(p.ui)).into()),
                ..Default::default()
            },
        )
    }));
    let name = div()
        .debug_selector(|| "Application name".into())
        .text_size(p.interface.px(13.5))
        .line_height(p.interface.line(18.))
        .font_weight(p.interface.emphasis());
    let name = if number.is_empty() {
        name.text_ellipsis()
            .when(
                matches!(item.kind, ItemKind::Thread { .. })
                    || compact && matches!(item.kind, ItemKind::Project { .. }),
                gpui::Styled::text_ellipsis_middle,
            )
            .child(title)
    } else {
        let number = number.trim_start().to_owned();
        let label = format!("Thread number {number}");
        name.flex()
            .items_center()
            .gap(px(4.))
            .child(div().min_w_0().text_ellipsis().child(title))
            .child(
                div()
                    .debug_selector(move || label.clone())
                    .flex_none()
                    .text_size(p.interface.px(12.))
                    .font_weight(p.interface.font().weight)
                    .text_color(rgb(p.muted))
                    .child(number),
            )
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(if compact { 6. } else { 10. }))
        .when(
            launcher.layout.holds(262.) || !matches!(item.kind, ItemKind::Thread { .. }),
            |row| {
                row.child(
                    div()
                        .size(px(if compact { 20. } else { 28. }))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
            },
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(name)
                .when(!compact && !subtitle.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(p.interface.px(12.))
                            .line_height(p.interface.line(16.))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .when(
                                matches!(item.kind, ItemKind::Project { .. }),
                                gpui::Styled::text_ellipsis_middle,
                            )
                            .child(subtitle.to_owned()),
                    )
                }),
        )
}

impl Launcher {
    fn search(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let layout = self.layout;
        if let Some(menu) = &self.menu {
            let step = |id: &'static str, label: &'static str, icon, delta| {
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label)
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(p.icon(icon, p.muted, 15.))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 1 {
                            this.step_menu(delta, cx);
                        }
                    }))
            };
            let heading = menu.heading(self.lost_selection());
            let back = match self.mode {
                Mode::Search => "Back to search",
                Mode::Applications => "Back to applications",
            };
            return div()
                .h(px(layout.header))
                .px(px(layout.inset()))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id("launcher-dismiss-menu")
                        .role(Role::Button)
                        .aria_label(back)
                        .size(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(p.icon(Icon::ArrowLeft, p.muted, 15.))
                        .on_click(cx.listener(|this, event: &ClickEvent, w, cx| {
                            if event.click_count() == 1 {
                                this.close_menu(w, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id("launcher-menu-target")
                        .role(Role::Heading)
                        .aria_label(heading.clone())
                        .debug_selector(|| "Action target".into())
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(p.interface.px(13.5))
                        .font_weight(p.interface.emphasis())
                        .child(if menu.is_scale() && !layout.holds(286.) {
                            "Scale".to_owned()
                        } else {
                            heading
                        }),
                )
                .when(menu.matches.len() > layout.rows, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .child(step("action-up", "Previous action", Icon::ChevronUp, -1))
                            .child(step("action-down", "Next action", Icon::ChevronDown, 1)),
                    )
                });
        }
        let clear = !self.query.is_empty();
        let clear_ink = match self.mode {
            Mode::Search => signal(p.ui),
            Mode::Applications => p.text,
        };
        let label = match self.mode {
            _ if clear => "Clear search",
            Mode::Search => "Close launcher",
            Mode::Applications => "Close applications",
        };
        let button = div()
            .id(if clear { "launcher-clear" } else { "launcher-close" })
            .role(Role::Button)
            .aria_label(label)
            .h(if clear { p.grow(28.) } else { px(28.) })
            .w(if clear { p.grow(50.) } else { px(28.) })
            .flex_none()
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.surface)))
            .when(clear, |d| {
                d.text_color(rgb(clear_ink))
                    .text_size(p.interface.px(12.5))
                    .font_weight(p.interface.emphasis())
                    .child("Clear")
            })
            .when(!clear, |d| d.child(p.icon(Icon::Close, p.muted, 15.)))
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if this.menu.is_none() && clear != this.query.is_empty() && event.click_count() == 1 {
                    if clear {
                        this.input.update(cx, TextInput::clear);
                        w.focus(&this.input.focus_handle(cx), cx);
                    } else {
                        this.close(w, cx);
                    }
                }
            }));
        div()
            .flex()
            .items_center()
            .gap(px(if layout.compact { 4. } else { 9. }))
            .pl(px(if layout.compact { 12. } else { 18. }))
            .pr(px(if layout.compact { 6. } else { 12. }))
            .h(px(layout.header))
            .when(self.themes.parent.is_none(), |d| {
                d.child(p.icon(Icon::Search, p.muted, if layout.compact { 16. } else { 18. }))
            })
            .when(self.themes.parent.is_some(), |d| {
                d.child(
                    div()
                        .id("launcher-back-themes")
                        .role(Role::Button)
                        .aria_label("Back from Themes")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(p.grow(28.))
                        .px(px(4.))
                        .rounded(px(6.))
                        .flex_none()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(p.icon(Icon::ChevronLeft, p.muted, 16.))
                        .child("Themes")
                        .aria_disabled(!self.can_choose(cx))
                        .on_click(cx.listener(|this, event: &ClickEvent, w, cx| {
                            if event.click_count() == 1 && this.can_choose(cx) {
                                this.back_from_themes(w, cx);
                            }
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(p.interface.line(22.))
                    .child(self.input.clone()),
            )
            .when(
                self.mode == Mode::Applications && layout.holds(applications::COUNT_FROM),
                |d| d.child(self.app_count(p)),
            )
            .child(hint(button, label.into(), p))
    }

    fn choosable(&self, item: Stateful<Div>, i: usize, page: Page, cx: &mut Context<Self>) -> Stateful<Div> {
        item.when(self.can_choose(cx), gpui::Styled::cursor_pointer)
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if page.can_select(this, cx)
                    && (this.selected != i || !this.navigated || this.lost_selection().is_some())
                {
                    this.select_result(i);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if page.can_select(this, cx) && event.click_count() == 1 {
                    this.select_result(i);
                    this.open(w, cx);
                }
            }))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if event.is_right_click() && page.can_select(this, cx) {
                    this.select_result(i);
                    this.show_menu(w, cx);
                }
            }))
    }

    fn highlights(&self, i: usize) -> bool {
        self.selected == i && self.lost_selection().is_none()
    }

    fn row(&self, i: usize, page: Page, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let hit = &self.matches[i];
        let item = &self.items[hit.index];
        let selected = self.highlights(i);
        let enabled = self.can_choose(cx);
        let dock = item.app().is_some_and(pinnable);
        let m = self.model.read(cx);
        let color = signal(p.ui);
        let ink = if selected { color } else { p.muted };
        let bg = crowbar_theme::mix(p.canvas, color, 0.10);
        let confirming = selected && self.confirming.is_some();
        let satisfied = match item.kind {
            ItemKind::Command(command) => self.satisfied(command),
            _ => None,
        };
        let compact = self.layout.compact;
        let query = super::Query::parse(&self.query);
        let folders = item.matched_folders(m, query.text);
        let name = if confirming {
            format!("{} now?", item.title)
        } else if matches!(item.kind, ItemKind::Ask { .. }) {
            format!("Ask Agent: “{}”", query.text)
        } else if compact && !folders.is_empty() {
            match folders.as_slice() {
                [folder] => format!("{} · {}", item.title, folder.name),
                _ => format!("{} · {} folders", item.title, folders.len()),
            }
        } else {
            satisfied.unwrap_or(&item.title).to_owned()
        };
        let (detail, description) = if let [folder] = folders.as_slice() {
            let detail = match folder.path.rsplit_once('/') {
                Some((parent, leaf)) if leaf == folder.name && !parent.is_empty() => format!("{leaf} · {parent}"),
                _ => folder.path.to_owned(),
            };
            (detail, Some(format!("Project · {}", folder.path)))
        } else if !folders.is_empty() {
            let detail = format!("{} matching folders", folders.len());
            let description = format!("Project · {detail}");
            (detail, Some(description))
        } else if !self.ask_sends && matches!(item.kind, ItemKind::Ask { send: true }) {
            let detail = "Open a draft · Ctrl+Enter to send".to_owned();
            (detail.clone(), Some(detail))
        } else if let Some(description) = self.themes.description(item) {
            (description.clone(), Some(description))
        } else {
            (item.subtitle.clone(), None)
        };
        let pinned = dock && m.dock.is_pinned(&item.id);
        let thread = match item.kind {
            ItemKind::Thread { status, .. } => Some(status),
            _ => None,
        };
        let gap = if compact { 5. } else { 10. };
        let more_size = 28.;
        let show_actions = selected && enabled && !confirming;
        let reserve = if thread.is_some() && !show_actions {
            more_size + gap
        } else {
            0.
        };
        let row = div()
            .id(SharedString::from(format!("launcher-result-{}", item.id)))
            .role(Role::ListBoxOption)
            .aria_label(crate::dock::spoken(&name, item.agent, None))
            .aria_selected(selected)
            .aria_description(match (pinned, item.subtitle.is_empty()) {
                _ if confirming => "Press Enter to confirm or Escape to cancel".to_owned(),
                _ if thread.is_some() => format!("{} · {}", item.subtitle, item.kind.label()),
                (true, false) => format!("{} · In Dock", item.subtitle),
                (true, true) => "In Dock".to_owned(),
                (false, true) => item.kind.label().to_owned(),
                (false, false) => item.subtitle.clone(),
            })
            .when_some(description, gpui::StatefulInteractiveElement::aria_description)
            .aria_disabled(!enabled)
            .h(px(self.layout.row))
            .flex_none()
            .pl(px(self.layout.row_start()))
            .pr(px(reserve + if compact { 2. } else { 8. }))
            .flex()
            .items_center()
            .gap(px(gap))
            .rounded(px(8.))
            .overflow_hidden()
            .when(selected, |d| d.bg(rgb(bg)))
            .when(confirming, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .font_weight(p.interface.emphasis())
                        .child(p.icon(
                            item.kind.icon(),
                            crowbar_theme::ensure_contrast(p.warning(), bg, 3.0),
                            16.,
                        ))
                        .child(div().min_w_0().text_ellipsis().child(name.clone())),
                )
            })
            .when(!confirming, |row| {
                let spans = if satisfied.is_some()
                    || compact && matches!(item.kind, ItemKind::Command(Command::AgentActivity(_)))
                {
                    &[][..]
                } else {
                    &hit.spans
                };
                row.child(item_details(item, (&name, &detail), spans, self, cx, ink, p))
            })
            .when_some(thread, |d, status| {
                let tint = match status {
                    super::items::Status::Ask | super::items::Status::Waiting => p.warning(),
                    super::items::Status::Working | super::items::Status::Queued => p.focus,
                    super::items::Status::Failed | super::items::Status::Interrupted => p.danger(),
                    super::items::Status::Stopping | super::items::Status::Result(_) => p.muted,
                };
                d.child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(tint)))
            })
            .when(
                thread.is_some() || (selected && pinned && self.layout.show_pin()) || self.layout.holds(420.),
                |d| {
                    let short = !self.layout.holds(320.);
                    let label = match thread {
                        Some(super::items::Status::Waiting) if short => "Waiting",
                        _ if pinned => "In Dock",
                        _ => item.kind.label(),
                    };
                    d.child(
                        div()
                            .id(("launcher-result-label", i))
                            .debug_selector(move || format!("Launcher label: {label}"))
                            .when_some(thread.filter(|_| selected), |d, status| {
                                d.role(Role::Status).aria_label(status.label())
                            })
                            .flex_none()
                            .when(!short, |d| d.px(px(8.)).rounded(px(10.)).bg(rgb(p.surface)))
                            .line_height(p.interface.line(20.))
                            .text_size(p.interface.px(11.5))
                            .text_color(rgb(p.muted))
                            .child(label),
                    )
                },
            )
            .when(show_actions, |d| {
                let more = div()
                    .id("launcher-actions")
                    .role(Role::Button)
                    .aria_label(format!("Actions for {name}"))
                    .size(px(more_size))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(rgb(p.canvas)))
                    .child(p.icon(Icon::More, ink, 17.))
                    .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 && page.can_select(this, cx) && this.selected == i {
                            this.show_menu(w, cx);
                        }
                    }));
                let tip = if item.kind.opens_list() {
                    "Actions"
                } else if pinned && !self.layout.show_pin() {
                    "In Dock · Tab"
                } else {
                    "Actions · Tab"
                };
                d.child(hint(more, tip.into(), p))
            });
        self.choosable(row, i, page, cx)
    }

    fn waiting(&self, index: usize) -> bool {
        self.items[self.matches[index].index].kind.waiting()
    }

    fn section_start(&self, index: usize) -> bool {
        self.layout.heading > 0. && (index == self.offset() || self.waiting(index) != self.waiting(index - 1))
    }

    fn render_menu(&self, menu: &Sheet, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let layout = self.layout;
        let offset = menu.offset(layout.rows);
        let revision = self.results_revision;
        let mut body = div()
            .id("launcher-menu")
            .role(Role::Menu)
            .aria_label(format!("Actions for {}", menu.name))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if menu.matches.is_empty() {
            return body.track_focus(&self.menu_focus).child(
                div()
                    .id("no-actions")
                    .role(Role::Status)
                    .aria_label("No matching actions")
                    .h(px(layout.row))
                    .flex()
                    .items_center()
                    .px(px(layout.row_start()))
                    .child("No matching actions"),
            );
        }
        for index in (offset..menu.matches.len()).take(layout.rows) {
            let Some(action) = menu.action(index) else { continue };
            let enabled = menu.enabled(action, self, cx);
            let selected = menu.selected == index;
            let name = &menu.name;
            let label = match action {
                Action::Scale {
                    output,
                    scale_120,
                    label,
                } if self.model.read(cx).quick_status.display_scale.scale_of(output) == Some(*scale_120) => {
                    format!("{label} · Current")
                }
                Action::TextSize { size, label } if crate::quick_settings::text_size(self.model.read(cx)) == *size => {
                    format!("{label} · Current")
                }
                _ => action.label().to_owned(),
            };
            let spoken = match action {
                Action::Keep => format!("Keep {name} in Dock"),
                Action::Remove => format!("Remove {name} from Dock"),
                _ => label.clone(),
            };
            let color = signal(p.ui);
            let row = div()
                .id(("launcher-action", index))
                .role(Role::MenuItem)
                .aria_label(spoken)
                .aria_disabled(!enabled)
                .h(px(layout.row))
                .px(px(layout.row_start()))
                .flex()
                .items_center()
                .rounded(px(8.))
                .text_size(p.interface.px(13.5))
                .font_weight(p.interface.emphasis())
                .when(matches!(action, Action::Detail(_)), |d| {
                    d.font(p.mono.font()).text_size(p.mono.px(12.5))
                })
                .when(selected, |d| {
                    d.track_focus(&self.menu_focus)
                        .bg(rgb(crowbar_theme::mix(p.canvas, color, 0.10)))
                })
                .when(!enabled, |d| d.text_color(rgb(p.muted)))
                .child(
                    div()
                        .debug_selector(|| "Launcher action label".into())
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .when(
                            matches!(action, Action::Folder { .. }),
                            gpui::Styled::text_ellipsis_middle,
                        )
                        .child(label),
                )
                .when(matches!(action, Action::New) && layout.holds(340.), |d| {
                    d.child(keycap("Shift+Enter", p.ui))
                })
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .when(!selected, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                        .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                            if event.click_count() == 1
                                && this.results_revision == revision
                                && this.layout == layout
                                && this.menu.as_ref().is_some_and(|m| m.offset(layout.rows) == offset)
                            {
                                this.activate_menu(index, w, cx);
                            }
                        }))
                });
            body = body.child(row);
        }
        body
    }

    fn math(
        &self,
        result: Result<crowbar_calc::Value, crowbar_calc::Error>,
        wrap: bool,
        page: Page,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let valid = result.is_ok();
        let text = result.map_or_else(|e| e.to_string(), |v| v.to_string());
        div()
            .id("math-result")
            .role(if valid { Role::Button } else { Role::Status })
            .aria_label(if valid { format!("Copy {text}") } else { text.clone() })
            .flex()
            .items_center()
            .h(px(self.layout.result_height(60.)))
            .when(wrap, |d| d.h(px(self.layout.row + self.layout.footer - 6.)).mb(px(6.)))
            .px(px(if self.layout.compact { 8. } else { 14. }))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(rgb(p.surface))
            .child(
                div()
                    .debug_selector(|| "Calculation content".into())
                    .flex_1()
                    .min_w_0()
                    .when(valid, |d| {
                        d.font(p.mono.font())
                            .text_size(p.mono.px(self.layout.answer_size(text.len())))
                    })
                    .when(wrap, |d| d.line_height(p.interface.line(16.)).line_clamp(3))
                    .when(!wrap, gpui::Styled::text_ellipsis)
                    .child(text),
            )
            .when(valid, |d| {
                d.child(p.icon(Icon::Copy, signal(p.ui), 17.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if page.can_select(this, cx) {
                            this.open(w, cx);
                        }
                    }))
            })
    }

    fn footer(&self, math: Option<bool>, p: Palette, cx: &App) -> Div {
        let layout = self.layout;
        let total = self.matches.len();
        let mut bar = div()
            .debug_selector(|| "Applications footer".into())
            .flex()
            .items_center()
            .justify_between()
            .px(px(if self.layout.compact { 10. } else { 14. }))
            .h(px(self.layout.footer))
            .gap(px(if self.layout.compact { 6. } else { 10. }))
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted));
        if let Some(menu) = &self.menu {
            let prompt = if let Some(action) = menu.review() {
                let m = self.model.read(cx);
                let current = menu.target(self).is_some();
                if current && m.agent.state().connected() && m.scripts.loading {
                    "Checking action…".to_owned()
                } else if !current || !super::scripts::can_run(m, action) {
                    "Action unavailable".to_owned()
                } else if menu.matches.len() > self.layout.rows {
                    format!("{} of {}", menu.selected + 1, menu.matches.len())
                } else {
                    "Review before running".to_owned()
                }
            } else if !menu.filter.is_empty() {
                format!("Filter · {}", menu.filter)
            } else if menu.matches.len() > self.layout.rows {
                format!("{} of {}", menu.selected + 1, menu.matches.len())
            } else if let Some(item) = menu
                .target(self)
                .filter(|item| matches!(item.kind, ItemKind::Thread { .. }))
            {
                item.subtitle.clone()
            } else {
                "Type to filter".into()
            };
            return bar
                .child(
                    div()
                        .id("action-filter")
                        .role(Role::Status)
                        .aria_label(prompt.clone())
                        .min_w_0()
                        .text_ellipsis()
                        .child(prompt),
                )
                .child(shortcut("Esc", "back", p.ui));
        }
        if self.confirming.is_some() {
            return bar
                .child(shortcut("Enter", "confirm", p.ui))
                .child(shortcut("Esc", "cancel", p.ui));
        }
        if let Some(error) = self.error.as_deref().or_else(|| self.themes.status(cx)) {
            return bar.child(
                div()
                    .id("launch-error")
                    .min_w_0()
                    .role(Role::Alert)
                    .aria_label(error.to_owned())
                    .text_color(rgb(p.text))
                    .text_ellipsis()
                    .child(error.to_owned()),
            );
        }
        if self.busy {
            return bar.child(
                if matches!(self.selected_item().map(|item| &item.kind), Some(ItemKind::Command(_))) {
                    "Applying change…"
                } else {
                    "Opening application…"
                },
            );
        }
        if self.devices_failed && self.query.trim_start().starts_with('>') {
            return bar.child(
                div()
                    .id("device-error")
                    .role(Role::Alert)
                    .aria_label("Device controls unavailable")
                    .min_w_0()
                    .text_ellipsis()
                    .child("Device controls unavailable"),
            );
        }
        if self.input.read(cx).is_composing() {
            return bar.child("Finish typing to choose");
        }
        if let Some(reason) = self.lost_selection() {
            return bar
                .child(
                    div()
                        .id("launcher-selection-lost")
                        .role(Role::Status)
                        .aria_label(reason)
                        .min_w_0()
                        .text_ellipsis()
                        .child(reason),
                )
                .when(total > 0 && layout.holds(240.), |d| {
                    d.child(shortcut("↑ ↓", "choose", p.ui))
                });
        }
        let show_ask =
            self.mode == Mode::Search && layout.holds(530.) && !super::Query::parse(&self.query).text.is_empty();
        let ask_hint = |d: Div| {
            d.child(
                shortcut("Ctrl+Enter", "Ask Agent", p.ui)
                    .id("launcher-ask")
                    .role(Role::Status)
                    .aria_label("Ctrl+Enter Ask Agent"),
            )
        };
        if math.is_some() || total == 0 {
            let prompt = match math {
                Some(true) => "Calculator",
                Some(false) => "Edit the expression to try again",
                None if self.query.trim_start().starts_with('@') && !layout.holds(286.) => "Try @ on its own",
                None if self.query.trim_start().starts_with('@') => "Type @ to browse threads and projects",
                None if !layout.holds(286.) => "Try a shorter name",
                None => "Try a shorter name or clear your search",
            };
            return bar
                .child(div().min_w_0().text_ellipsis().child(prompt))
                .when(show_ask, ask_hint)
                .when(math == Some(true), |d| d.child(shortcut("Enter", "copy", p.ui)));
        }
        if layout.tiles.is_some() {
            return self.app_footer(bar, p, cx);
        }
        let offset = self.offset();
        let updated = self.selection_change == Some(SelectionChange::ThreadUpdated(self.selected));
        let project = match self.selected_item().map(|item| &item.kind) {
            Some(ItemKind::Thread { project, .. }) if layout.compact => project.as_ref(),
            _ => None,
        };
        let count = if updated && layout.holds(240.) {
            "Thread updated".into()
        } else if updated && project.is_none() && total == 1 {
            "Updated".into()
        } else if self.layout.rows == 1 && total > 1 {
            format!("{} of {total}", offset + 1)
        } else if total > self.layout.rows {
            format!("{}–{} of {total}", offset + 1, offset + self.layout.rows)
        } else if total == 1 {
            "1 result".into()
        } else {
            format!("{total} results")
        };
        if project.is_none() || layout.holds(240.) || total > 1 {
            bar = bar.child(
                div()
                    .id("launcher-result-count")
                    .role(Role::Status)
                    .aria_label(count.clone())
                    .min_w_0()
                    .text_ellipsis()
                    .child(count),
            );
        }
        if let Some(project) = project {
            bar = bar.child(
                div()
                    .id("launcher-thread-project")
                    .role(Role::Status)
                    .aria_label(format!("Project · {project}"))
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .child(project.clone()),
            );
        }
        let label = self.enter_label(cx);
        bar.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .when(show_ask, ask_hint)
                .when(total > 1 && layout.holds(355.) && !show_ask, |d| {
                    d.child(shortcut("↑ ↓", "choose", p.ui))
                })
                .when(
                    layout.holds(440.) && !self.selected_item().is_some_and(|item| item.kind.opens_list()),
                    |d| d.child(shortcut("Tab", "actions", p.ui)),
                )
                .child(enter_hint(label, p))
                .when(layout.holds(355.), |d| {
                    let exit = if self.themes.parent.is_some() { "back" } else { "close" };
                    d.child(shortcut("Esc", exit, p.ui))
                }),
        )
    }

    fn enter_label(&self, cx: &App) -> &'static str {
        match self.selected_item().map(|item| &item.kind) {
            Some(ItemKind::Theme(_) | ItemKind::Tone(_)) => self
                .selected_theme()
                .map_or("preview", |index| self.themes.primary(index, cx).label()),
            Some(
                super::ItemKind::Window { .. } | super::ItemKind::Workspace(_) | super::ItemKind::AgentWorkspace(_),
            ) => "switch",
            Some(super::ItemKind::App(app)) if self.model.read(cx).recent_window(app).is_some() => "switch",
            Some(ItemKind::Command(Command::Scale | Command::TextSize)) => "choose",
            Some(ItemKind::Command(Command::AgentActivity(_))) => "review",
            Some(ItemKind::Command(_)) => "run",
            Some(ItemKind::Ask { .. }) if self.ask_sends => "send",
            Some(super::ItemKind::ProjectAction(_)) => "review",
            _ => "open",
        }
    }
}

fn enter_hint(label: &'static str, p: Palette) -> Stateful<Div> {
    shortcut("Enter", label, p.ui)
        .id("launcher-enter")
        .role(Role::Status)
        .aria_label(format!("Enter {label}"))
}

impl Render for Launcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections =
            if self.menu.is_none() && !self.listing() && self.query.trim().is_empty() && !self.matches.is_empty() {
                1 + usize::from(self.waiting(0) != self.waiting(self.matches.len() - 1))
            } else {
                0
            };
        let p = self.palette(w, cx);
        let layout = Layout::fit(w.viewport_size(), sections, p, self.mode);
        self.input.update(cx, |input, cx| {
            input.set_palette(p.ui);
            if self.themes.parent.is_none() && layout.placeholder() != self.layout.placeholder() {
                input.set_placeholder(layout.placeholder(), cx);
            }
        });
        if self.layout != layout {
            self.layout = layout;
            self.reveal();
        }
        self.sync_themes(w, cx);
        let page = Page {
            revision: self.results_revision,
            offset: self.offset(),
            layout,
        };
        if let Some(menu) = &mut self.menu
            && let Some(action) = menu.review()
        {
            menu.set_review(review::lines(action, layout, p, w).unwrap_or_default(), layout.rows);
        }
        let calculation = (!self.listing())
            .then(|| crowbar_calc::launcher_result(&self.query))
            .flatten();
        let math = calculation.as_ref().map(Result::is_ok);
        let wrap_error = math == Some(false) && !layout.holds(340.) && !self.input.read(cx).is_composing();
        let mut body = div()
            .id("launcher-body")
            .px(px(layout.inset()))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if let Some(menu) = &self.menu {
            body = body.child(self.render_menu(menu, p, cx));
        } else if let Some(result) = calculation {
            body = body.child(self.math(result, wrap_error, page, p, cx));
        } else if self.matches.is_empty() {
            let message = match self.mode {
                Mode::Search => "No results found",
                Mode::Applications => "No apps found",
            };
            body = body.child(
                div()
                    .id("launcher-empty")
                    .role(Role::Status)
                    .aria_label(message)
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(rgb(p.surface))
                    .h(px(layout.result_height(54.)))
                    .px(px(if layout.compact { 8. } else { 12. }))
                    .font_weight(p.interface.emphasis())
                    .child(message),
            );
        } else if let Some(tiles) = layout.tiles {
            body = self.tiles(body, tiles, page, p, cx);
        } else {
            body = body
                .role(Role::ListBox)
                .aria_label(if sections > 0 { "Home" } else { "Search results" });
            let mut group = None;
            for i in (page.offset..self.matches.len()).take(layout.rows) {
                if self.section_start(i) {
                    if let Some(rows) = group.take() {
                        body = body.child(rows);
                    }
                    let label = if self.waiting(i) { "Waiting for you" } else { "Recent" };
                    group = Some(
                        div()
                            .id(label)
                            .role(Role::Group)
                            .aria_label(label)
                            .flex()
                            .flex_col()
                            .gap(px(ROW_GAP))
                            .child(
                                div()
                                    .h(px(layout.heading - ROW_GAP))
                                    .pl(px(layout.row_start()))
                                    .text_color(rgb(p.muted))
                                    .text_size(p.interface.px(12.))
                                    .line_height(p.interface.line(18.))
                                    .font_weight(p.interface.emphasis())
                                    .child(label),
                            ),
                    );
                }
                let row = self.row(i, page, p, cx);
                if let Some(rows) = group.take() {
                    group = Some(rows.child(row));
                } else {
                    body = body.child(row);
                }
            }
            if let Some(rows) = group {
                body = body.child(rows);
            }
        }
        let panel = div()
            .id("launcher-panel")
            .debug_selector(|| "Applications panel".into())
            .relative()
            .w(px(layout.width))
            .flex()
            .flex_col()
            .rounded(px(13.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgba((p.text << 8) | 0x24))
            .overflow_hidden()
            .on_scroll(cx.listener(move |this, event, _, cx| {
                if page.revision == this.results_revision {
                    this.scroll(event, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.search(p, cx))
            .child(body)
            .when(!wrap_error, |d| d.child(self.footer(math, p, cx)));
        let backdrop = div()
            .id("launcher-backdrop")
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(layout.top))
            .bg(rgba(0x080d1270))
            .font(p.interface.font())
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.));
        if self.handoff.is_some() {
            return backdrop
                .track_focus(&self.menu_focus)
                .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(|this, event, _, cx| {
                    if let Some(handoff) = &this.handoff {
                        handoff.key(event, &this.model, cx);
                    }
                }))
                .child(panel);
        }
        backdrop
            .key_context("Launcher")
            .capture_action(cx.listener(|this, _: &text_input::Backspace, w, cx| {
                if this.themes.parent.is_some() && this.input.read(cx).text().is_empty() && this.can_choose(cx) {
                    cx.stop_propagation();
                    this.back_from_themes(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Close, w, cx| {
                if this.themes.parent.is_some() && this.can_choose(cx) {
                    this.back_from_themes(w, cx);
                } else if this.mode == Mode::Applications && !this.query.is_empty() && this.can_choose(cx) {
                    this.input.update(cx, TextInput::clear);
                } else {
                    this.dismiss(w, cx);
                }
            }))
            .when(layout.tiles.is_some(), |d| {
                d.capture_action(cx.listener(|this, _: &text_input::Left, _, cx| this.arrow(-1, cx)))
                    .capture_action(cx.listener(|this, _: &text_input::Right, _, cx| this.arrow(1, cx)))
            })
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.dismiss(w, cx)))
            .when(self.menu.is_some(), |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, w, cx| {
                        this.close_menu(w, cx);
                    }),
                )
            })
            .child(panel)
    }
}
