// SPDX-License-Identifier: MIT

use super::super::{Tools, status};
use super::{
    Browser, Command, Settings,
    records::{AgentReview, Card, Change, Comparison, Step},
};
use crate::{
    pages::common::{PageAction, page_action_button},
    theme::Palette,
};
use crowbar_actions::appearance::{
    AppearanceField, ChangeSource, CursorChoices, FontChoices, HistoryEntry, IconChoices, TextSize, WallpaperOrigin,
};
use crowbar_actions::time_format::{self, TimeFormat};
use crowbar_theme::style::{StyleField, StyleSettings};
use crowbar_ui::compact::{accent_caption, focus_ring, signal};
use gpui::{Context, Div, FocusHandle, FontWeight, KeyDownEvent, Role, Stateful, Window, div, prelude::*, px, rgb};

fn time(entry: &HistoryEntry, format: TimeFormat) -> String {
    entry.local_time.map_or_else(
        || "Time unavailable".into(),
        |at| {
            let time = time_format::clock_with_seconds(format, &at);
            format!("{} · {time} {}", at.format("%b %-d, %Y"), at.format("%:z"))
        },
    )
}

fn source(entry: &HistoryEntry) -> String {
    let action = match entry.source {
        ChangeSource::Appearance => "Appearance",
        ChangeSource::Theme => "Theme change",
        ChangeSource::Wallpaper => "Wallpaper change",
        ChangeSource::Restore => "Restore",
        ChangeSource::Undo => "Undo",
        ChangeSource::Reset => "Reset",
    };
    let who = if entry.from_agent { "Agent · " } else { "" };
    let pin = if entry.pinned { " · Pinned" } else { "" };
    format!("{who}{action}{pin}")
}

fn picture(card: &Card) -> String {
    let choice = &card.entry.after;
    if !card.scene.picture_available {
        return "Picture unavailable".into();
    }
    match choice.picture.as_ref().map(|p| p.origin) {
        Some(WallpaperOrigin::Personal) => "Personal picture · Locked".into(),
        Some(WallpaperOrigin::Ambiguous) => "Unverified picture · Locked".into(),
        Some(WallpaperOrigin::Bundled) => choice
            .background
            .as_deref()
            .filter(|_| choice.background_revision.as_deref() == choice.picture.as_ref().map(|p| p.revision.as_str()))
            .map_or_else(
                || "Saved artwork".into(),
                |name| super::super::catalog::picture_label(!choice.personal_theme, name),
            ),
        None => choice.wallpaper.label().into(),
    }
}

fn switches(entry: &HistoryEntry) -> String {
    format!(
        "Studio Mode {} · Reduced motion {} · High contrast {}",
        if entry.after.studio { "on" } else { "off" },
        if entry.after.reduced_motion { "on" } else { "off" },
        if entry.after.high_contrast { "on" } else { "off" }
    )
}

fn access_changes(page: &Comparison, change: Change) -> Option<String> {
    let from = &page.current.entry.after;
    let to = match change {
        Change::Restore => &page.selected.entry.after,
        Change::Undo => &page.current.entry.before,
        _ => return None,
    };
    let mut changes = Vec::new();
    for (name, before, after) in [
        ("Reduced motion", from.reduced_motion, to.reduced_motion),
        ("High contrast", from.high_contrast, to.high_contrast),
    ] {
        if before != after {
            let state = if after { "on" } else { "off" };
            changes.push(format!("{name} turns {state}."));
        }
    }
    if from.text_size != to.text_size {
        changes.push(format!("Text size {} → {}.", from.text_size, to.text_size));
    }
    (!changes.is_empty()).then(|| changes.join(" "))
}

fn style_summary(settings: StyleSettings, other: StyleSettings) -> String {
    let mut labels = vec![
        StyleField::Style.value(settings).to_owned(),
        StyleField::Density.value(settings).to_owned(),
    ];
    for field in StyleField::ALL.into_iter().skip(2) {
        let inherited = field.value(StyleSettings::default());
        if field.value(settings) != inherited || field.value(other) != inherited {
            labels.push(format!("{}: {}", field.label(), field.value(settings)));
        }
    }
    labels.join(" · ")
}

fn shared_style(page: &Comparison) -> bool {
    page.current.entry.revision != page.selected.entry.revision
        && page.current.entry.after.visuals == page.selected.entry.after.visuals
        && !page.current.entry.after.visuals.is_default()
}

#[derive(Clone, Copy)]
enum Column {
    Current,
    Selected,
    Shared,
}

impl Column {
    fn shows<T: Eq>(&self, [current, selected, default]: [T; 3], single: bool) -> bool {
        match self {
            Self::Current | Self::Selected => current != selected || single && current != default,
            Self::Shared => !single && current == selected && current != default,
        }
    }
}

fn choice_lines(page: &Comparison, p: Palette, side: Column) -> impl Iterator<Item = Stateful<Div>> {
    let current = &page.current.entry;
    let selected = &page.selected.entry;
    let single = current.revision == selected.revision;
    let fonts = [
        current.after.typography.into(),
        selected.after.typography.into(),
        FontChoices::default(),
    ];
    let cursors = [
        current.after.cursor.into(),
        selected.after.cursor.into(),
        CursorChoices::default(),
    ];
    let icons = [
        IconChoices::from_icons(current.after.icons, current.after.studio),
        IconChoices::from_icons(selected.after.icons, selected.after.studio),
        IconChoices::default(),
    ];
    let sizes = [current.after.text_size, selected.after.text_size, TextSize::DEFAULT];
    let index = usize::from(matches!(side, Column::Selected));
    let text_size = || {
        let entry = [current, selected][index];
        if matches!(side, Column::Shared) || !entry.fields.contains(&AppearanceField::TextSize) {
            entry.after.text_size.to_string()
        } else {
            format!("{} → {}", entry.before.text_size, entry.after.text_size)
        }
    };
    let line = move |label: &str, text: String| {
        let key = label.to_ascii_lowercase();
        let (id, name) = match side {
            Column::Current => ("current", "Current"),
            Column::Selected => ("selected", "Selected"),
            Column::Shared => {
                return status(
                    p,
                    gpui::SharedString::from(format!("shared-{key}")),
                    format!("Shared {key} · {text}"),
                    p.muted,
                );
            }
        };
        status(
            p,
            gpui::SharedString::from(format!("{id}-{key}")),
            format!("{label} · {text}"),
            p.text,
        )
        .aria_label(format!("{name} {key}: {text}"))
    };
    [
        side.shows(sizes, single).then(|| line("Text size", text_size())),
        side.shows(fonts.map(|f| f.interface), single)
            .then(|| line("Interface", fonts[index].interface.to_string())),
        side.shows(fonts.map(|f| f.monospace), single)
            .then(|| line("Monospace", fonts[index].monospace.to_string())),
        side.shows(icons.map(|i| (i.treatment, i.adjustment.treatment)), single)
            .then(|| line("Icons", icons[index].treatment_label())),
        side.shows(icons.map(|i| (i.folder, i.adjustment.folder)), single)
            .then(|| line("Folders", icons[index].folder_label())),
        side.shows(cursors.map(|c| (c.family, c.adjustment.family)), single)
            .then(|| line("Cursor family", cursors[index].family_label())),
        side.shows(cursors.map(|c| (c.size, c.adjustment.size)), single)
            .then(|| line("Cursor size", cursors[index].size_label())),
    ]
    .into_iter()
    .flatten()
    .chain(
        crowbar_theme::applications::Application::ALL
            .into_iter()
            .filter_map(move |app| {
                let choices = [current.after.apps.get(&app), selected.after.apps.get(&app), None];
                side.shows(choices, single)
                    .then(|| line(app.label(), choices[index].cloned().unwrap_or_default().to_string()))
            }),
    )
}

#[derive(Clone, Copy)]
struct Look<'a> {
    palette: Palette,
    format: TimeFormat,
    window: &'a Window,
}

fn card(page: &Comparison, current: bool, look: Look<'_>, adjustment_index: usize, focus: bool, shared: bool) -> Div {
    let Look {
        palette: p,
        format,
        window,
    } = look;
    let available = super::super::content_width(window, p.text_size());
    let stacked = available < 460.;
    let width = if stacked {
        (available - 20.).clamp(1., 320.)
    } else {
        ((available - 12.) / 2. - 28.).min(430.)
    };
    let side = if current { "Current" } else { "Selected" };
    let (card, compared) = if current {
        (&page.current, &page.selected)
    } else {
        (&page.selected, &page.current)
    };
    let entry = &card.entry;
    let other = card
        .other_adjustments()
        .nth(adjustment_index)
        .or_else(|| card.other_adjustments().last());
    let name = format!("{side} · Revision {} · {}", entry.revision, card.scene.name);
    let accent = entry.after.accent;
    let desktop = if entry.after.high_contrast || p.contrast == crowbar_theme::accessibility::ContrastMode::High {
        let tone = if card.scene.dark {
            crowbar_theme::Appearance::Dark
        } else {
            crowbar_theme::Appearance::Light
        };
        let prefs = super::super::Preferences {
            studio: entry.after.studio,
            high_contrast: true,
            ..Default::default()
        };
        Palette::from_display(&prefs.display_colors(tone, &card.scene.colors, Default::default()))
    } else {
        Palette::from_colors(&card.scene.colors, card.scene.dark)
    };
    let label = if current { "history-current" } else { "history-selected" };
    let picture_id = if current { "current-picture" } else { "selected-picture" };
    let asset_id = if current { "current-design" } else { "selected-design" };
    let meta_id = if current { "current-source" } else { "selected-source" };
    let switch_id = if current {
        "current-switches"
    } else {
        "selected-switches"
    };
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_1()
        .gap_1()
        .p_3()
        .when(stacked, |d| d.flex_none().p_2())
        .rounded(px(12.))
        .border_2()
        .border_color(gpui::transparent_black())
        .when(!current && !focus, |d| d.border_color(rgb(signal(p))))
        .when(focus, |d| focus_ring(d, p))
        .bg(rgb(p.surface))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when(stacked, |d| d.flex_col().items_start().gap_0())
                .map(|d| crate::scroll::target(d, focus))
                .child(
                    status(p, label, card.scene.name.clone(), p.text)
                        .aria_label(name)
                        .when(!stacked, gpui::Styled::flex_1)
                        .when(stacked, gpui::Styled::w_full)
                        .text_size(p.interface.px(if stacked { 14. } else { 18. }))
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                )
                .child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(if current { p.muted } else { signal(p) }))
                        .child(format!("{side} · Revision {}", entry.revision)),
                ),
        )
        .child(status(
            p,
            meta_id,
            format!("{} · {}", time(entry, format), source(entry)),
            if entry.pinned { p.focus } else { p.muted },
        ))
        .child(
            div()
                .flex()
                .justify_center()
                .my_2()
                .when(super::super::short_window(window), gpui::Styled::my_1)
                .child(
                    crowbar_ui::styled_desktop_scene(
                        card.artwork.clone(),
                        desktop,
                        width,
                        desktop.surface_style(entry.after.visuals),
                    )
                    .id(if current { "current-sample" } else { "selected-sample" })
                    .role(Role::Image)
                    .aria_label(if card.artwork.is_some() {
                        format!("{side} desktop with bundled artwork")
                    } else {
                        format!("{side} desktop color sample")
                    }),
                ),
        )
        .child(
            status(
                p,
                picture_id,
                picture(card),
                if card.scene.picture_available { p.text } else { p.focus },
            )
            .truncate(),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(12.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(desktop.accent)),
                )
                .child(
                    status(
                        p,
                        if current { "current-accent" } else { "selected-accent" },
                        accent_caption(accent),
                        p.text,
                    )
                    .aria_label(format!("Accent: {}", accent.explanation()))
                    .flex_1(),
                ),
        )
        .when(
            entry.after.visuals != compared.entry.after.visuals
                || entry.revision == compared.entry.revision && !entry.after.visuals.is_default(),
            |d| {
                let summary = style_summary(entry.after.visuals, compared.entry.after.visuals);
                let id = if current { "current-style" } else { "selected-style" };
                let label = format!("{side} style: {summary}");
                d.child(status(p, id, summary, p.text).aria_label(label))
            },
        )
        .children(choice_lines(
            page,
            p,
            if current { Column::Current } else { Column::Selected },
        ))
        .when_some(entry.after.masked_accent(), |d, local| {
            let id = if current { "current-local" } else { "selected-local" };
            d.child(status(p, id, local, p.muted))
        })
        .when_some(other, |d, edit| {
            let id = if current {
                "current-other-adjustment"
            } else {
                "selected-other-adjustment"
            };
            d.child(status(p, id, edit.to_string(), p.muted))
        })
        .when(!shared, |d| d.child(status(p, switch_id, switches(entry), p.muted)))
        .when(!card.scene.in_catalog, |d| {
            d.child(status(p, asset_id, "Design unavailable · saved colors", p.focus))
        })
}

fn edit_details(review: &AgentReview, p: Palette) -> Div {
    let group = |key: &'static str, title: &'static str, lines: &[String]| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(status(p, key, title, p.muted).font_weight(p.interface.emphasis()))
            .children(
                lines
                    .iter()
                    .enumerate()
                    .map(|(i, line)| status(p, (key, i), line.clone(), p.text)),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .when(!review.changes.is_empty(), |d| {
            d.child(group("history-agent-changes", "Undo these changes", &review.changes))
        })
        .when(!review.overlaps.is_empty(), |d| {
            let title = if review.changes.is_empty() {
                "Cancel to keep these later edits"
            } else {
                "Keep or replace these later edits?"
            };
            d.child(group("history-agent-overlaps", title, &review.overlaps))
        })
}

impl Browser {
    pub(in crate::pages::appearance) fn back_button(&self, tools: &Tools<'_, '_>, busy: bool) -> Stateful<Div> {
        tools
            .link(
                "history-back",
                &self.controls.back,
                crowbar_ui::ButtonLabel::icon(crowbar_ui::Icon::ArrowLeft, "Back to Appearance"),
                !busy,
                |this, w, cx| {
                    if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                        this.pages.appearance.history_command(Command::Back, w, cx);
                        if crate::layout::Layout::fit(w) == crate::layout::Layout::Compact
                            && !w.last_input_was_keyboard()
                        {
                            w.focus(this.page_focus(w), cx);
                        }
                    }
                },
            )
            .w(px(34.))
            .px_0()
    }

    pub(in crate::pages::appearance) fn render(
        &self,
        busy: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let available = super::super::content_width(window, p.text_size());
        let compact = crate::layout::Layout::fit(window) == crate::layout::Layout::Compact;
        let stacked = available < 460.;
        let controls = &self.controls;
        let tools = Tools { palette: p, window, cx };
        let button = |id: &'static str,
                      label: &'static str,
                      focus: &FocusHandle,
                      command: Command,
                      enabled: bool,
                      primary: bool| {
            let activate = move |this: &mut Settings, w: &mut Window, cx: &mut Context<Settings>| {
                if !this.close_guard.confirming_close && !this.pages.any_save_busy() {
                    this.pages.appearance.history_command(command, w, cx);
                }
            };
            if primary {
                page_action_button(
                    PageAction {
                        id: id.into(),
                        focus,
                        label: label.into(),
                        p,
                        primary: true,
                        enabled: enabled && !busy,
                    },
                    window,
                    cx,
                    activate,
                )
                .px_3()
                .h(p.grow(34.))
                .whitespace_nowrap()
                .rounded(px(8.))
                .when(compact, |b| crate::layout::small(p, b))
                .when(focus.is_focused(window), |b| focus_ring(b, p))
                .map(|d| crate::scroll::target(d, focus.is_focused(window)))
            } else {
                tools.link(id, focus, label, enabled && !busy, activate)
            }
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .gap_2()
                .when(stacked, gpui::Styled::gap_1)
                .flex_shrink_0()
        };
        let with_note = |panel: Div| {
            panel.when_some(self.note.as_ref(), |d, message| {
                d.child(status(p, "history-note", message.clone(), p.text))
            })
        };
        let question = self.prompt.zip(self.comparison.as_ref()).map(|(prompt, page)| {
            let review = (prompt.change == Change::Agent).then(|| page.review()).flatten();
            let compact_choice = stacked && review.is_some();
            let label = match prompt.change {
                Change::Unpin => "Unpin",
                Change::Pin => "Pin",
                Change::Remove => "Remove",
                Change::Restore => "Confirm restore",
                Change::Undo => "Undo restore",
                Change::Agent if prompt.overlap.is_none() => "Undo edit",
                Change::Agent if compact_choice => "Keep",
                Change::Agent => "Keep later edits",
            };
            let restore = prompt.change == Change::Restore;
            let title = if restore {
                let selected = &page.selected;
                let artwork = if selected.entry.after.personal_theme {
                    "its saved artwork".into()
                } else if selected
                    .entry
                    .after
                    .picture
                    .as_ref()
                    .is_some_and(|pic| pic.origin != WallpaperOrigin::Bundled)
                {
                    "your pinned picture".into()
                } else {
                    picture(selected)
                };
                format!("Restore {} with {artwork}?", selected.scene.name)
            } else {
                prompt.prompt()
            };
            let message = status(p, "history-question", title, p.text)
                .debug_selector(|| "History question".into())
                .aria_description(prompt.prompt())
                .text_size(p.interface.px(if compact { 13. } else { 15. }))
                .font_weight(p.interface.emphasis());
            let message = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(message)
                .when_some(review, |d, review| d.child(edit_details(review, p)))
                .when_some(access_changes(page, prompt.change), |d, note| {
                    d.child(status(p, "history-access", note, p.focus))
                });
            let question = if compact || review.is_some() {
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .gap_1()
                    .when(!compact, |d| {
                        d.flex_shrink_0()
                            .gap_2()
                            .p_3()
                            .rounded(px(12.))
                            .bg(gpui::rgba((signal(p) << 8) | 0x18))
                    })
                    .child(
                        div()
                            .id("history-question-view")
                            .relative()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .when(compact, |d| d.mr(px(-16.)))
                            .when(!compact, |d| {
                                d.max_h((window.viewport_size().height * 0.45).min(px(240.)))
                            })
                            .child(
                                div()
                                    .id("history-question-text")
                                    .overflow_y_scroll()
                                    .track_scroll(&self.question_scroll)
                                    .min_h_0()
                                    .pr(px(16.))
                                    .child(div().flex().flex_col().gap_2().child(message).when(compact, with_note)),
                            )
                            .child(crate::scroll::bar(&self.question_scroll, p)),
                    )
            } else {
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap_2()
                    .rounded(px(12.))
                    .bg(gpui::rgba((signal(p) << 8) | 0x18))
                    .px_4()
                    .py_3()
                    .child(message)
            };
            question.child(
                row()
                    .when(compact && review.is_none(), |d| d.flex_row_reverse().justify_between())
                    .when(compact && review.is_some(), |d| d.justify_between().gap_0())
                    .when(!compact, |row| {
                        row.child(div().flex_1().min_w_0().when(restore, |d| {
                            d.text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(format!("{} stays in history.", page.current.scene.name))
                        }))
                    })
                    .child(
                        button(
                            "history-cancel",
                            "Cancel",
                            &controls.cancel,
                            Command::Cancel,
                            true,
                            false,
                        )
                        .when(compact_choice, |b| b.px(px(3.)))
                        .when(controls.cancel.is_focused(window), |b| {
                            b.shadow_none().border_2().border_color(rgb(p.text))
                        }),
                    )
                    .when(review.is_none_or(|edit| !edit.changes.is_empty()), |d| {
                        d.child(
                            button(
                                "history-confirm",
                                label,
                                &controls.confirm,
                                Command::Confirm,
                                true,
                                true,
                            )
                            .when(prompt.overlap.is_some(), |b| {
                                b.aria_description("Undo the other changes and keep your later edits.")
                            })
                            .when(compact_choice, |b| b.px(px(3.)))
                            .map(crate::pages::common::fresh_click),
                        )
                    })
                    .when(prompt.overlap.is_some(), |d| {
                        d.child(
                            button(
                                "history-replace",
                                if compact_choice {
                                    "Replace"
                                } else {
                                    "Replace later edits"
                                },
                                &controls.replace,
                                Command::Replace,
                                true,
                                false,
                            )
                            .aria_description("Undo the Agent edit, including fields you changed later.")
                            .when(compact_choice, |b| b.px(px(3.)))
                            .map(crate::pages::common::fresh_click),
                        )
                    }),
            )
        });
        let panel = div()
            .key_context("AppearanceHistory")
            .flex()
            .flex_col()
            .gap_3()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if this.close_guard.confirming_close || this.pages.any_save_busy() {
                    return;
                }
                let page = &this.pages.appearance;
                let Some(history) = &page.history else { return };
                let reading = if history.prompt.is_some_and(|request| {
                    request.change == Change::Agent || crate::layout::Layout::fit(w) == crate::layout::Layout::Compact
                }) {
                    crate::scroll::read(&history.question_scroll, event)
                } else {
                    history.controls.compare.is_focused(w) && crate::scroll::page(&page.scroll, event)
                };
                if reading {
                    this.navigation.browsing = true;
                    cx.stop_propagation();
                    cx.notify();
                } else if let Some(command) = history.command(event, w) {
                    cx.stop_propagation();
                    this.pages.appearance.history_command(command, w, cx);
                }
            }));
        if compact && let Some(question) = question {
            return panel.child(question);
        }
        let adjustments = self.comparison.as_ref().map_or(0, Comparison::adjustment_count);
        let header = row()
            .flex_wrap()
            .when(!compact, |row| {
                row.child(self.back_button(&tools, busy))
                    .child(
                        div()
                            .text_size(p.interface.px(if stacked { 16. } else { 21. }))
                            .font_weight(FontWeight::BOLD)
                            .child(if stacked { "History" } else { "Appearance history" }),
                    )
                    .child(div().flex_1())
            })
            .when(adjustments > 1 && self.prompt.is_none(), |row| {
                row.child(status(
                    p,
                    "history-adjustment-position",
                    format!("{} of {adjustments}", self.adjustment_index + 1),
                    p.muted,
                ))
                .child(
                    button(
                        "history-next-adjustment",
                        "Next adjustment",
                        &controls.next_adjustment,
                        Command::NextAdjustment,
                        self.loading.is_none(),
                        false,
                    )
                    .aria_description("Press A to cycle through changes to other themes."),
                )
            });
        let compare = div()
            .id("history-compare")
            .track_focus(&controls.compare)
            .role(Role::Group)
            .aria_label("Compare appearances")
            .aria_description(
                "Arrow keys browse. Home and End jump within a page. Page Up and Page Down change pages. \
                Hold Shift with Page Up or Page Down to scroll the comparison. \
                A cycles through edits to other themes. Enter reviews a restore. P pins or unpins. \
                Delete removes an entry. U reviews Undo restore. E reviews an Agent edit.",
            )
            .flex()
            .flex_col()
            .gap_3()
            .flex_shrink_0();
        let focus = controls.compare.is_focused(window) && window.last_input_was_keyboard();
        let mut panel = panel.when(!compact || adjustments > 1, |d| d.child(header));
        if let Some(page) = &self.comparison {
            let same = page.current.entry.revision == page.selected.entry.revision;
            let shared = !same
                && page.current.entry.after.studio == page.selected.entry.after.studio
                && page.current.entry.after.reduced_motion == page.selected.entry.after.reduced_motion
                && page.current.entry.after.high_contrast == page.selected.entry.after.high_contrast;
            let look = Look {
                palette: p,
                format: crowbar_ui::time_format::current(cx),
                window,
            };
            let can_browse = page.step(&page.position, Step::Older).is_some() || !same;
            let private = || {
                div()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child("Your windows and personal pictures stay private.")
            };
            let mut browse = row()
                .h(p.grow(if stacked { 26. } else { 32. }))
                .when(!compact, |d| d.child(private().flex_1().min_w_0()))
                .when(compact, gpui::Styled::justify_between);
            if can_browse && self.prompt.is_none() {
                if let Some(position) = page.position_label() {
                    browse = browse.child(status(p, "history-position", position, p.muted));
                }
                for (id, label, focus, step) in [
                    ("history-newer", "Newer", &controls.newer, Step::Newer),
                    ("history-older", "Older", &controls.older, Step::Older),
                ] {
                    let enabled = page.step(&self.wanted, step).is_some();
                    browse = browse.child(
                        button(id, label, focus, Command::Move(step), enabled, false)
                            .when(!enabled, |d| d.opacity(0.5)),
                    );
                }
            }
            let compare = compare.when(!compact || (can_browse && self.prompt.is_none()), |d| d.child(browse));
            let cards = div().flex().gap_3().when(stacked, gpui::Styled::flex_col).child(card(
                page,
                true,
                look,
                self.adjustment_index,
                same && focus,
                shared,
            ));
            panel =
                panel.child(compare.child(if same {
                    cards.child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .items_center()
                            .gap_2()
                            .p_3()
                            .when(stacked, gpui::Styled::flex_none)
                            .child(
                                status(
                                    p,
                                    "history-first",
                                    if can_browse {
                                        "This is your current appearance"
                                    } else {
                                        "No earlier appearances yet"
                                    },
                                    p.text,
                                )
                                .text_size(p.interface.px(15.))
                                .font_weight(p.interface.emphasis()),
                            )
                            .child(div().text_size(p.interface.px(12.)).text_color(rgb(p.muted)).child(
                                if can_browse {
                                    "Choose Older to compare a previous desktop."
                                } else {
                                    "Save another appearance to compare it here."
                                },
                            )),
                    )
                } else {
                    cards.when(stacked, gpui::Styled::flex_col_reverse).child(card(
                        page,
                        false,
                        look,
                        self.adjustment_index,
                        focus,
                        shared,
                    ))
                }));
            panel = panel.children(choice_lines(page, p, Column::Shared));
            if shared_style(page) {
                let summary = style_summary(page.current.entry.after.visuals, page.selected.entry.after.visuals);
                panel = panel.child(
                    status(p, "history-common-style", format!("Shared style · {summary}"), p.muted)
                        .w_full()
                        .text_center()
                        .text_size(p.interface.px(13.)),
                );
            }
            if shared {
                let text = format!("Shared settings · {}", switches(&page.current.entry));
                panel = panel.child(
                    status(p, "history-common", text, p.muted)
                        .w_full()
                        .text_center()
                        .text_size(p.interface.px(13.)),
                );
            }
            if let Some(question) = question {
                panel = panel.child(question);
            } else {
                let edit = |change| self.loading.is_none() && page.action(change).is_some();
                let pin = self.toggle_pin();
                let pin_hint = "A pinned appearance stays in history until you unpin it.";
                let mut actions = row()
                    .flex_wrap()
                    .when(!same, gpui::Styled::justify_end)
                    .when(page.action(Change::Remove).is_some(), |row| {
                        row.child(
                            button(
                                "history-remove",
                                "Remove",
                                &controls.remove,
                                Command::Edit(Change::Remove),
                                edit(Change::Remove),
                                false,
                            )
                            .when(
                                [p.surface, crowbar_theme::mix(p.canvas, p.text, 17. / 255.)]
                                    .into_iter()
                                    .all(|bg| crowbar_theme::contrast_ratio(p.danger, bg) >= 4.5),
                                |b| b.text_color(rgb(p.danger)),
                            )
                            .aria_description("Review removing this saved appearance from history."),
                        )
                    })
                    .child(
                        button(
                            "history-pin",
                            if pin == Change::Pin { "Pin" } else { "Unpin" },
                            &controls.pin,
                            Command::Edit(pin),
                            edit(pin),
                            false,
                        )
                        .aria_description(pin_hint)
                        .tooltip(move |_, cx| cx.new(|_| super::super::Hint(pin_hint.into(), p)).into()),
                    );
                if let Some(agent) = &page.agent {
                    match agent {
                        Ok(_) if page.action(Change::Agent).is_some() => {
                            actions = actions.child(
                                button(
                                    "history-agent",
                                    "Undo Agent edit…",
                                    &controls.agent,
                                    Command::Edit(Change::Agent),
                                    edit(Change::Agent),
                                    false,
                                )
                                .aria_description("Press E to reverse just this edit and review any later changes."),
                            );
                        }
                        Ok(_) => panel = panel.child(status(p, "history-no-edit", "No fields to undo.", p.muted)),
                        Err(error) => {
                            panel = panel.child(status(
                                p,
                                "history-edit-error",
                                format!("Cannot undo this edit. {error}"),
                                p.focus,
                            ));
                        }
                    }
                }
                if page.current.entry.source == ChangeSource::Restore {
                    actions = actions.child(button(
                        "history-undo",
                        "Undo restore",
                        &controls.undo,
                        Command::Edit(Change::Undo),
                        edit(Change::Undo),
                        false,
                    ));
                }
                panel = panel.when(compact, |d| d.child(private().flex_none()));
                panel = panel.child(actions.when(!same, |row| {
                    row.child(button(
                        "history-restore",
                        "Review restore…",
                        &controls.restore,
                        Command::Edit(Change::Restore),
                        edit(Change::Restore),
                        true,
                    ))
                }));
            }
        } else {
            panel = panel.child(
                compare.when(focus, |el| focus_ring(el.rounded(px(8.)), p)).child(
                    status(
                        p,
                        "history-empty",
                        if self.loading.is_some() {
                            "Loading history…"
                        } else if self.note.is_some() {
                            "History unavailable"
                        } else {
                            "No saved appearances yet"
                        },
                        p.muted,
                    )
                    .p_3(),
                ),
            );
        }
        with_note(panel)
    }
}
