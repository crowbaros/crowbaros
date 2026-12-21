// SPDX-License-Identifier: MIT

use super::{Action, Command, Control, ControlSpec, Draft, Failure, Review, Studio, Workspace, toggled};
use crate::ui::swatches;
use crowbar_theme::Appearance;
use crowbar_ui::{ButtonLabel, FocusPool, Icon, UiPalette, scroll, toggle_pill};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use std::sync::Arc;

struct View<'a> {
    page: &'a Workspace,
    draft: &'a Draft,
    previews: &'a [Arc<RenderImage>],
    controls: &'a mut FocusPool<Control>,
    palette: UiPalette,
    busy: bool,
    narrow: bool,
}

pub(in crate::ui) fn panel(studio: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> (Div, Div) {
    let (Some(page), Some(draft)) = (&studio.export, &studio.design) else {
        return (div(), div());
    };
    let mut view = View {
        page,
        draft,
        previews: &studio.previews,
        controls: &mut studio.controls,
        palette: studio.palette,
        busy: studio.busy,
        narrow: w.viewport_size().width < px(470.),
    };
    let ready = page.review.as_ref().is_some_and(|r| !r.report.written);
    let back = if ready { "Edit options" } else { "Back to draft" };
    let compact = w.viewport_size().width < px(590.);
    let label = if compact {
        ButtonLabel::icon(Icon::ArrowLeft, back)
    } else {
        ButtonLabel::leading(Icon::ArrowLeft, back)
    };
    let bar = div().flex().items_center().child(
        view.button(Command::Back, label, w, cx)
            .when(compact, |d| d.w(px(28.)).px_0())
            .aria_keyshortcuts("Escape")
            .tooltip(move |w, cx| Tooltip::new(format!("{back} · Esc")).build(w, cx)),
    );
    let body = if let Some(review) = &page.review {
        view.review(review, w, cx)
    } else {
        view.options(w, cx)
    };
    let content = div()
        .w_full()
        .max_w(px(568.))
        .flex_none()
        .flex()
        .flex_col()
        .px(px(if view.narrow { 9. } else { 24. }))
        .py(px(if w.viewport_size().height < px(280.) { 6. } else { 24. }))
        .child(body);
    let panel = scroll::follow(
        div().w_full().flex().flex_col().items_center().child(content),
        &page.scroll,
        !studio.browsing,
        Some(&studio.focus),
    )
    .id("export-panel")
    .flex_1()
    .min_h_0()
    .overflow_y_scroll()
    .track_scroll(&page.scroll)
    .on_scroll(cx.listener(|s, _, _, _| s.browsing = true));
    (bar, div().flex_1().min_h_0().flex().flex_col().child(panel))
}

impl View<'_> {
    fn button(
        &mut self,
        command: Command,
        label: impl Into<ButtonLabel>,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        ControlSpec::new(
            format!("export-{command:?}"),
            Control::Export(command),
            label,
            Action::Export(command),
        )
        .primary(matches!(command, Command::Choose | Command::Write))
        .enabled(!self.busy)
        .draw(self.controls, self.palette, command != Command::Back, w, cx)
        .px(px(if self.narrow { 6. } else { 10. }))
        .h(px(30.))
    }

    fn title(&self, text: impl Into<SharedString>) -> Div {
        div()
            .min_w_0()
            .text_size(self.palette.interface.px(if self.narrow { 16. } else { 21. }))
            .font_weight(self.palette.interface.emphasis())
            .child(text.into())
    }

    fn note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .min_w_0()
            .text_size(self.palette.interface.px(12.))
            .line_height(self.palette.interface.line(19.))
            .text_color(rgb(self.palette.muted))
            .child(text.into())
    }

    fn tones(&self) -> Div {
        let p = self.palette;
        let narrow = self.narrow;
        let mut list = div()
            .w_full()
            .flex()
            .flex_none()
            .rounded(px(10.))
            .p(px(8.))
            .bg(rgb(p.surface))
            .when(narrow, |d| d.flex_col().gap(px(4.)))
            .when(!narrow, Styled::justify_around);
        for tone in Appearance::ALL {
            let first = tone == self.draft.variant;
            let text = if first {
                format!("{} · first", tone.label())
            } else {
                tone.label().into()
            };
            let colors = self.draft.colors_for(tone);
            let row = div()
                .flex()
                .gap(px(4.))
                .items_center()
                .when(narrow, |d| d.w_full().justify_between())
                .when(!narrow, Styled::flex_col)
                .child(swatches(
                    p,
                    &colors,
                    if narrow { 9. } else { 17. },
                    if narrow { 12. } else { 21. },
                ))
                .child(
                    div()
                        .text_size(p.interface.px(11.))
                        .when(first, |d| d.font_weight(p.interface.emphasis()))
                        .child(text),
                );
            list = list.child(row);
        }
        list
    }

    fn options(&mut self, w: &Window, cx: &mut Context<Studio>) -> Div {
        let page = self.page;
        let p = self.palette;
        let focused = page.author.read(cx).focus_handle(cx).is_focused(w);
        let credit = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .w_full()
            .map(|d| {
                if let Some(Failure::Credit(message)) = page.error {
                    d.child(
                        self.status("export-credit-error", message.into())
                            .text_color(rgb(p.danger)),
                    )
                } else {
                    d.child(div().font_weight(p.interface.emphasis()).child("Credit the designer"))
                }
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                        if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                            s.execute(Action::Export(Command::Choose), w, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(crowbar_ui::component_input(&page.author, w, cx).disabled(self.busy)),
            );
        let mut terms = div().flex().items_center().gap(px(4.)).flex_wrap();
        for (command, label, active) in [
            (Command::Credit, "CC BY 4.0", !page.zero),
            (Command::Zero, "CC0 1.0", page.zero),
        ] {
            let face = if active {
                ButtonLabel::leading(Icon::Check, label)
            } else {
                label.into()
            };
            terms = terms.child(
                self.button(command, face, w, cx)
                    .aria_toggled(toggled(active))
                    .when(active, |d| d.bg(rgba(p.selection_bg())))
                    .when(self.narrow, |d| d.px(px(4.))),
            );
        }
        let license = if page.zero {
            "Anyone may use the work without giving credit. You waive your rights where possible."
        } else {
            "Anyone may share and adapt the work with credit, including for commercial use."
        };
        let mut options = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .map(|d| {
                if let Some(Failure::Export(reason)) = &page.error {
                    d.child(self.status("export-error", reason.clone()).text_color(rgb(p.danger)))
                } else {
                    d
                }
            })
            .child(self.title(format!("Export “{}”", self.draft.name)))
            .child(self.tones())
            .child(scroll::target(credit, focused))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(terms)
                    .child(self.note(license)),
            );
        if page.generated > 0 {
            let label = if self.narrow {
                "Generated art"
            } else {
                "Include generated wallpapers"
            };
            options = options.child(
                self.button(Command::Artwork, label, w, cx)
                    .role(Role::Switch)
                    .aria_label("Include generated wallpapers")
                    .aria_toggled(toggled(page.include))
                    .aria_description(format!(
                        "Share {} editable wallpapers under the same terms.",
                        page.generated
                    ))
                    .w_full()
                    .justify_between()
                    .bg(rgb(p.surface))
                    .child(toggle_pill(page.include, p).debug_selector(|| "Wallpaper sharing".into())),
            );
        }
        let details = if self.draft.pictures().len() > page.generated {
            "Imported pictures and copied artwork stay private. Choose a new folder name to review what will go in it."
        } else {
            "Choose a new folder name. You can review the contents before writing."
        };
        options
            .child(self.note(details))
            .child(div().flex().justify_end().child(self.button(
                Command::Choose,
                if self.busy { "Preparing…" } else { "Choose folder…" },
                w,
                cx,
            )))
    }

    fn status(&self, id: &'static str, text: String) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(text.clone())
            .child(text)
            .text_size(self.palette.interface.px(12.))
            .line_height(self.palette.interface.line(19.))
    }
}

impl View<'_> {
    fn review(&mut self, review: &Review, w: &Window, cx: &mut Context<Studio>) -> Div {
        let p = self.palette;
        let report = &review.report;
        let folder = review
            .args
            .destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let location = review.args.destination.display().to_string();
        let heading = if report.written {
            format!("Exported “{}”", report.name)
        } else {
            format!("Review “{}”", report.name)
        };
        let credit = format!(
            "{} · {} · {}",
            report.attribution.author.as_deref().unwrap_or_default(),
            self.page.license().replace('-', " "),
            report.version
        );
        let mut content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .id("export-summary")
                    .role(Role::Status)
                    .aria_label(heading.clone())
                    .child(self.title(heading))
                    .child(self.note(credit)),
            )
            .child(self.tones())
            .child(
                div()
                    .id("export-directory")
                    .role(Role::Group)
                    .aria_label(format!("New folder · {location}"))
                    .flex()
                    .gap(px(8.))
                    .items_center()
                    .child(p.icon(Icon::Folder, p.text, 17.).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(folder.into_owned()))
                    .tooltip(move |w, cx| Tooltip::new(location.clone()).build(w, cx)),
            );
        if let Some(source) = &report.attribution.credits {
            content = content.child(self.status("export-source", format!("Palette · {source}")));
        }
        if !report.notices.is_empty() {
            content = content.child(self.note(format!("License files · {}", report.notices.join(", "))));
        }
        let first = report.variants.first().and_then(|v| v.default.as_ref());
        let mut names = report.variants.first().into_iter().flat_map(|v| v.wallpapers.iter());
        if !report.included.is_empty() {
            for (index, picture) in self.draft.pictures().iter().enumerate() {
                let Some(recipe) = picture.authored_recipe() else {
                    continue;
                };
                let Some(id) = names.next() else { continue };
                let description = format!("{} · {}", recipe.settings.generator.label(), recipe.settings.seed);
                let label = if Some(id) == first {
                    "First wallpaper"
                } else {
                    "Wallpaper"
                };
                let text = format!("{label} · {description}");
                let image = div()
                    .flex_none()
                    .w(px(if self.narrow { 54. } else { 104. }))
                    .h(px(if self.narrow { 34. } else { 58. }))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .child(
                        img(self.previews[index].clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    );
                content = content.child(
                    div()
                        .id(("export-art", index))
                        .role(Role::Status)
                        .aria_label(text)
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .child(image)
                        .child(div().min_w_0().flex_1().child(self.note(label)).child(description)),
                );
            }
        }
        if first.is_none() {
            content = content.child(self.status("export-canvas", "Canvas color · no wallpaper".into()));
        }
        if !report.excluded.is_empty() {
            let rows = report
                .excluded
                .iter()
                .map(|item| format!("{} · {}", item.item.replace('-', " "), item.reason))
                .collect::<Vec<_>>();
            content = content.child(
                div()
                    .id("export-exclusions")
                    .role(Role::Status)
                    .aria_label(format!("Stays private · {}", rows.join(", ")))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().font_weight(p.interface.emphasis()).child("Stays private"))
                    .children(rows.into_iter().map(|text| self.note(text))),
            );
        }
        if report.written {
            content.child(self.note("Verified in a clean catalog. Your draft and desktop are unchanged."))
        } else {
            content
                .child(self.note(
                    "Export only work you have permission to share. Your draft and desktop will stay as they are.",
                ))
                .child(div().flex().justify_end().child(self.button(
                    Command::Write,
                    if self.busy { "Exporting…" } else { "Export" },
                    w,
                    cx,
                )))
        }
    }
}
