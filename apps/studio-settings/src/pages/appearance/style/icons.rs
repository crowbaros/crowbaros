// SPDX-License-Identifier: MIT

use super::{
    Page, Settings, Tools, edit,
    fonts::{progress_of, source},
    packs::{self, About, Dress, Shelf},
    parts::{Choose, Group, Item, LABEL_LEAD, Measures, note, reveal, row, section},
};
use crate::pages::common::fresh_click;
use crowbar_actions::packs::{Kind, PACKS, Pack, Packs};
use crowbar_theme::icons::{AppIcons, FolderColor, PackName, Treatment};
use crowbar_ui::{
    FocusPool, Icon, TEXT_LABEL, action_button,
    compact::{focus_ring, signal},
};
use gpui::{Context, Div, FocusHandle, Stateful, Window, div, prelude::*, px, rgb, rgba};
use std::{collections::HashMap, rc::Rc};

pub(super) struct Controls {
    treatment: Group,
    folder: Group,
    dresses: Group,
    worn: HashMap<Option<PackName>, FocusHandle>,
    acts: FocusPool<&'static str>,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        let mut acts = FocusPool::new();
        for pack in PACKS.iter().filter(|pack| pack.kind == Kind::Icons) {
            acts.handle(pack.id, cx);
        }
        let mut controls = Self {
            treatment: Group::new("Icon style", Treatment::ALL.len(), cx),
            folder: Group::new("Folder tint", FolderColor::ALL.len(), cx),
            dresses: Group::new("App icons", 0, cx),
            worn: HashMap::new(),
            acts,
        };
        controls.follow(&[Dress::own(None)], cx);
        controls
    }

    pub(super) fn follow(&mut self, dresses: &[Dress], cx: &mut Context<Settings>) {
        let handles = dresses.iter().map(|dress| {
            let handle = self.worn.entry(dress.choice().pack());
            handle.or_insert_with(|| cx.focus_handle()).clone()
        });
        self.dresses.follow(handles.collect());
    }

    pub(super) fn keep_focus(
        &self,
        shelf: &Shelf,
        chosen: AppIcons,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> bool {
        let kept = self.worn.values().any(|option| option.is_focused(window));
        if kept {
            self.dresses.focus(shelf.place(chosen).unwrap_or(0), window, cx);
        }
        kept
    }

    pub(super) fn focus(&self, chosen: Treatment, window: &mut Window, cx: &mut Context<Settings>) {
        let at = Treatment::ALL.iter().position(|treatment| *treatment == chosen);
        self.treatment.focus(at.unwrap_or(0), window, cx);
    }

    pub(super) fn render(&self, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let icons = page.state.preferences().icons;
        let card = (m.control() - 24.) / 3. - 12.;
        let most = if card < 4. * 20. + 3. * 10. + 24. { 3 } else { 4 };
        let treatments = Treatment::ALL
            .map(|treatment| {
                let mut dressed = p;
                dressed.icons.treatment = treatment;
                let shown = [
                    (Icon::Folder, p.icons.folder),
                    (Icon::Settings, p.text),
                    (Icon::Image, p.text),
                    (Icon::Wifi, p.text),
                ];
                let face = div()
                    .h(px(56.))
                    .w_full()
                    .rounded(px(6.))
                    .bg(rgb(p.surface))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .children(
                        shown
                            .into_iter()
                            .take(most)
                            .map(|(icon, ink)| dressed.icon(icon, ink, 20.).flex_none()),
                    );
                Item::new(treatment.to_string(), treatment == icons.treatment, face)
            })
            .into();
        let tints = FolderColor::ALL
            .map(|color| {
                let face = p.icon(Icon::Folder, p.folder_ink(color), 22.);
                Item::new(color.to_string(), color == icons.folder, face)
            })
            .into();
        let said = page.shelf.said(About::Icons);
        section("Icons", p)
            .child(row(
                "CrowbarOS",
                self.treatment.pictures(
                    treatments,
                    3,
                    page.editable,
                    Rc::new(|this, at, cx| {
                        edit(this, cx, |preferences| preferences.icons.treatment = Treatment::ALL[at]);
                    }),
                    tools,
                ),
                m,
                p,
            ))
            .child(row(
                "Folders",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.folder.strip(
                        tints,
                        40.,
                        page.editable,
                        Rc::new(|this, at, cx| {
                            edit(this, cx, |preferences| preferences.icons.folder = FolderColor::ALL[at]);
                        }),
                        tools,
                    ))
                    .child(note(icons.folder.to_string(), p).px(px(4.))),
                m,
                p,
            ))
            .child(row(
                "Other apps",
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(6.))
                    .child(self.dresses(page, m, tools))
                    .children(said.map(|notice| super::said("icon-notice", notice, tools))),
                m,
                p,
            ))
    }

    fn dresses(&self, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let Tools { window, cx, .. } = *tools;
        let chosen = page.state.preferences().icons.apps;
        let dresses = &page.shelf.dresses;
        let missing = chosen
            .pack()
            .filter(|_| page.shelf.knows() && page.shelf.place(chosen).is_none());
        let stop = self.dresses.stop(page.shelf.place(chosen), window);
        let rows = dresses.iter().enumerate();
        let choices =
            self.dresses.frame(page.editable, cx).flex().flex_col().children(
                rows.map(|(at, dress)| self.dress(dress, (at, stop), dress.choice() == chosen, page, m, tools)),
            );
        let offers = PACKS
            .iter()
            .filter(|pack| pack.kind == Kind::Icons && !page.shelf.has(pack))
            .map(|pack| self.offer(pack, page, m, tools));
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .when_some(missing, |d, pack| {
                let known = PACKS.iter().find(|known| Packs::icons_of(known) == Some(pack));
                let pack = known.map_or_else(|| pack.to_string(), |known| known.name.to_owned());
                d.child(
                    tools
                        .status(
                            "pack-missing",
                            format!("The icon pack {pack} is not installed. Apps show their own icons until it is."),
                            tools.palette.muted,
                        )
                        .px(px(10.))
                        .pb(px(6.)),
                )
            })
            .child(choices)
            .when(page.shelf.read, |d| d.children(offers))
    }

    fn dress(
        &self,
        dress: &Dress,
        (at, stop): (usize, usize),
        selected: bool,
        page: &Page<'_>,
        m: Measures,
        tools: &Tools<'_, '_>,
    ) -> Div {
        let Tools { palette: p, window, .. } = *tools;
        let choice = dress.choice();
        let own = dress
            .pack
            .as_ref()
            .and_then(|pack| PACKS.iter().find(|known| Some(known.id) == pack.pack.as_deref()));
        let name = dress
            .pack
            .as_ref()
            .map_or_else(|| "Each app’s own".to_owned(), |pack| pack.name.clone());
        let choose: Choose = Rc::new(move |this, _, cx| {
            edit(this, cx, |preferences| preferences.icons.apps = choice);
        });
        let option = self
            .dresses
            .option(
                at,
                &Item::new(name.clone(), selected, div()),
                stop,
                page.editable,
                &choose,
                tools,
            )
            .min_h(p.grow(44.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .text_size(p.interface.px(TEXT_LABEL))
            .flex_1()
            .min_w_0()
            .hover(move |s| s.bg(rgb(p.surface)))
            .when(selected, |d| d.bg(rgba(p.selection_bg())))
            .when(self.dresses.ringed(at, window), |d| focus_ring(d, p))
            .child(div().w(p.grow(14.)).flex_none().when(selected, |mark| {
                mark.child(p.icon(Icon::Check, signal(p), p.grow(14.).into()))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(selected, |d| d.font_weight(p.interface.emphasis()))
                    .child(name),
            )
            .child(
                div().flex_none().flex().gap(px(8.)).children(
                    dress
                        .apps
                        .iter()
                        .take(if m.control() < f32::from(p.grow(360.)) { 3 } else { 5 })
                        .map(|app| app.draw(24., p)),
                ),
            );
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(option)
            .children(own.and_then(|pack| {
                let focus = self.acts.get(&pack.id)?;
                Some(act_button(pack, focus, "Remove", tools, move |this, cx| {
                    packs::remove(this, pack, cx);
                }))
            }))
    }

    fn offer(&self, pack: &'static Pack, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let progress = page.shelf.progress(pack);
        let roomy = m.control() >= f32::from(p.grow(560.));
        let source = format!("{}, {}", source(pack, roomy), pack.license);
        let button = self.acts.get(&pack.id).map(|focus| {
            if progress.is_some() {
                act_button(pack, focus, "Cancel", tools, move |this, cx| {
                    packs::cancel(this, pack, cx);
                })
            } else {
                act_button(pack, focus, "Install", tools, move |this, cx| {
                    packs::install(this, pack, cx);
                })
            }
        });
        line(p)
            .debug_selector(|| format!("Offer {}", pack.name))
            .pr(px(6.))
            .child(div().w(p.grow(14.)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(pack.name))
                    .child(note(source, p).truncate()),
            )
            .when_some(progress, |d, done| d.child(progress_of(pack, done, p)))
            .children(button)
    }
}

fn line(p: crate::theme::Palette) -> Div {
    div()
        .min_h(p.grow(44.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(8.))
        .text_size(p.interface.px(TEXT_LABEL))
}

fn act_button(
    pack: &'static Pack,
    focus: &FocusHandle,
    word: &'static str,
    tools: &Tools<'_, '_>,
    act: impl Fn(&mut Settings, &mut Context<Settings>) + 'static,
) -> Stateful<Div> {
    let Tools { palette: p, window, cx } = *tools;
    let view = cx.weak_entity();
    action_button(
        (gpui::ElementId::from(word), pack.id),
        focus,
        word,
        p,
        window,
        crowbar_ui::ButtonVariant::Ghost,
        true,
        move |_, cx| {
            let _ = view.update(cx, |this, cx| act(this, cx));
        },
    )
    .map(fresh_click)
    .map(|button| crate::layout::small(p, button))
    .px(px(9.))
    .bg(rgba((p.text << 8) | if word == "Install" { 0x11 } else { 0 }))
    .border_color(gpui::transparent_black())
    .map(|mut button| {
        button.style().border_style = None;
        button
    })
    .aria_label(format!("{word} {}", pack.name))
    .when(focus.is_focused(window) && window.last_input_was_keyboard(), |button| {
        focus_ring(button, p)
    })
    .map(|button| reveal(button, focus.is_focused(window), LABEL_LEAD))
}
