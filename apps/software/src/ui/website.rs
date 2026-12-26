// SPDX-License-Identifier: MIT

use super::field::field;
use super::item_page::{Title, back, said, top, under_way};
use super::logo::logo;
use super::parts::{actions, muted, page, small, stack, text};
use super::view::{MAIN, Pen, View};
use crowbar_ui::{Icon, UiPalette};
use crowbaros_software::calls::website::Awaited;
use crowbaros_software::calls::{Machine, Said};
use crowbaros_software::model::act::{Act, FormAct};
use crowbaros_software::model::discover::WHAT_IT_GETS;
use crowbaros_software::model::item::{IconRef, ItemId, Symbol};
use crowbaros_software::model::job::JobView;
use crowbaros_software::model::page::{Button, busy, result};
use crowbaros_software::model::shelf::Shelf;
use crowbaros_software::model::website::{ADD_A_WEBSITE, ADD_IT, NOT_DRAWN, WebsiteForm, head, is_an_address};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions, Role, SharedString,
    Stateful, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use std::sync::Arc;

pub(super) const CHOOSE: &str = "icon-act-0";
pub(super) const LEAVE_OUT: &str = "icon-act-1";
const FORM_WIDTH: f32 = 460.;

pub(super) struct SiteForm {
    machine: Arc<dyn Machine>,
    form: WebsiteForm,
    address: Entity<InputState>,
    name: Entity<InputState>,
    looks: Option<(Awaited, Task<()>)>,
    draws: Option<(Awaited, Task<()>)>,
    chooses: Option<Task<()>>,
    is_shown: bool,
    _subscriptions: [Subscription; 2],
}

pub(super) struct Submitted;

impl EventEmitter<Submitted> for SiteForm {}

impl SiteForm {
    pub(super) fn new(machine: Arc<dyn Machine>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(w, cx));
        let name = cx.new(|cx| InputState::new(w, cx));
        let subscriptions = [
            cx.subscribe_in(&address, w, |this, field, event, w, cx| match event {
                InputEvent::Change => {
                    let typed = field.read(cx).value();
                    if this.form.type_address(&typed) {
                        this.looks = None;
                        this.settle(w, cx);
                    }
                }
                InputEvent::PressEnter { .. } if this.form.enter_looks_up() => this.look_up(w, cx),
                _ => {}
            }),
            cx.subscribe_in(&name, w, |this, field, event, w, cx| match event {
                InputEvent::Change => {
                    let typed = field.read(cx).value();
                    this.form.type_name(&typed);
                    cx.notify();
                }
                InputEvent::Focus if this.form.is_unknown() => this.look_up(w, cx),
                InputEvent::PressEnter { .. } => cx.emit(Submitted),
                _ => {}
            }),
        ];
        Self {
            machine,
            form: WebsiteForm::default(),
            address,
            name,
            looks: None,
            draws: None,
            chooses: None,
            is_shown: false,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn begins_at(&self, cx: &App) -> FocusHandle {
        self.address.focus_handle(cx)
    }

    pub(super) fn add(&self, shelf: &Shelf) -> Button {
        self.form.add(shelf)
    }

    pub(super) fn does(&mut self, act: FormAct, w: &mut Window, cx: &mut Context<Self>) {
        match act {
            FormAct::Begin(address) => {
                self.empty(w, cx);
                self.form.type_address(&address);
                self.look_up(w, cx);
            }
            FormAct::LookUp => self.look_up(w, cx),
            FormAct::Stop => {
                self.stop(w, cx);
            }
            FormAct::ChooseIcon => self.choose(w, cx),
            FormAct::UseSitesIcon => {
                self.draws = None;
                self.form.use_sites_icon();
                cx.notify();
            }
            FormAct::Cancel => self.empty(w, cx),
        }
    }

    pub(super) fn stop(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let was_looking = self.form.is_looking();
        self.looks = None;
        self.form.stop();
        self.settle(w, cx);
        was_looking
    }

    pub(super) fn arrive(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.is_shown = true;
        self.draw(w, cx);
    }

    pub(super) fn leave(&mut self) {
        self.is_shown = false;
        self.looks = None;
        self.draws = None;
        self.form.leave();
    }

    pub(super) fn is_done_with(&self, website: &ItemId) -> bool {
        self.form == WebsiteForm::default() || self.form.is_for(website.name())
    }

    pub(super) fn empty(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.looks = None;
        self.draws = None;
        self.chooses = None;
        self.form = WebsiteForm::default();
        self.settle(w, cx);
    }

    fn settle(&self, w: &mut Window, cx: &mut Context<Self>) {
        for (field, text) in [(&self.address, self.form.address()), (&self.name, self.form.name())] {
            if field.read(cx).value().as_str() != text {
                let text = text.to_owned();
                field.update(cx, |field, cx| field.set_value(text, w, cx));
            }
        }
        cx.notify();
    }

    fn look_up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.form.begin_looking();
        self.settle(w, cx);
        let (tell, told) = async_channel::unbounded();
        let hears = Box::new(move |answer| drop(tell.try_send(answer)));
        let looking = self.machine.look_up_site(self.form.address(), hears);
        let hears = cx.spawn_in(w, async move |this, cx| {
            while let Ok(answer) = told.recv().await {
                let _ = this.update_in(cx, |this, w, cx| {
                    this.form.hear(answer);
                    this.settle(w, cx);
                });
            }
            let _ = this.update_in(cx, |this, w, cx| {
                this.form.no_more();
                this.settle(w, cx);
            });
        });
        self.looks = Some((looking, hears));
    }

    fn choose(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.chooses.is_some() {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        self.chooses = Some(cx.spawn_in(w, async move |this, cx| {
            let chosen = picker.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.chooses = None;
                match chosen {
                    Ok(Ok(Some(files))) => {
                        if let Some(file) = files.into_iter().next() {
                            this.form.choose(file);
                            this.draw(w, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(_)) | Err(_) => this.form.cannot_choose(),
                }
                cx.notify();
            });
        }));
    }

    fn draw(&mut self, w: &Window, cx: &mut Context<Self>) {
        let Some(file) = self.form.undrawn().filter(|_| self.is_shown) else {
            return;
        };
        let (tell, told) = async_channel::unbounded::<Said<Vec<u8>>>();
        let hears = Box::new(move |drawn| drop(tell.try_send(drawn)));
        let drawing = self.machine.draw_icon(file, hears);
        let hears = cx.spawn_in(w, async move |this, cx| {
            let drawn = told.recv().await.unwrap_or_else(|_| Err(NOT_DRAWN.into()));
            let _ = this.update(cx, |this, cx| {
                this.form.draw(drawn);
                cx.notify();
            });
        });
        self.draws = Some((drawing, hears));
    }

    pub(super) fn page(&self, view: &View<'_>, w: &mut Window, cx: &mut App) -> Div {
        let pen = view.pen;
        let p = pen.p;
        let heading =
            stack(12.)
                .child(pen.title(ADD_A_WEBSITE, w, cx))
                .child(muted("page-line", Role::Label, WHAT_IT_GETS, p));
        let last = view.shelf.job.as_ref();
        let failed = last.filter(|job| matches!(job.item, ItemId::Website(_)));
        let failed = failed.and_then(|job| result(job, view.shelf));
        let failed = failed.map(|panel| said(view, 0, panel, w, cx));
        let waits = busy(view.shelf).map(|why| pen.quiet("page-waits", Role::Status, why));
        let add = self.form.add(view.shelf);
        let buttons = actions()
            .gap(px(20.))
            .child(pen.button(MAIN, &add, w, cx))
            .child(pen.button("form-cancel", &Pen::plain("Cancel", Act::Form(FormAct::Cancel)), w, cx));
        let form = stack(18.)
            .w_full()
            .max_w(p.grow(FORM_WIDTH))
            .child(self.address_field(view, w, cx))
            .child(self.name_field(view, w, cx))
            .child(self.icon_row(view, w, cx))
            .children(waits)
            .child(buttons);
        page()
            .child(back(view, w, cx))
            .child(heading)
            .children(failed)
            .child(form)
    }

    fn address_field(&self, view: &View<'_>, w: &Window, cx: &mut App) -> Div {
        let pen = view.pen;
        let p = pen.p;
        let beside = self.form.beside_the_address(view.shelf).map(|button| {
            pen.link("address-act", &button.label, button.name, button.act, w, cx)
                .text_size(p.interface.px(12.))
                .into_any_element()
        });
        let about = self.form.about_the_address(view.shelf);
        stack(6.)
            .child(label("Address", p))
            .child(field(&self.address, "Address", Some(Icon::Link), beside, p, w, cx))
            .child(line("about-the-address", about.words, about.is_wrong, p))
    }

    fn name_field(&self, view: &View<'_>, w: &Window, cx: &App) -> Div {
        let p = view.pen.p;
        let wrong = self.form.wrong_name().map(|wrong| line("wrong-name", wrong, true, p));
        stack(6.)
            .child(label("Name", p))
            .child(field(&self.name, "Name", None, None, p, w, cx))
            .children(wrong)
    }

    fn icon_row(&self, view: &View<'_>, w: &mut Window, cx: &mut App) -> Div {
        let pen = view.pen;
        let p = pen.p;
        let row = self.form.icon_row();
        let links: Vec<_> = row
            .buttons
            .into_iter()
            .zip([CHOOSE, LEAVE_OUT])
            .map(|(button, id)| {
                pen.link(id, &button.label, button.name, button.act, w, cx)
                    .text_size(p.interface.px(12.))
            })
            .collect();
        let words = text("icon-from", Role::Status, row.words).font_weight(p.interface.emphasis());
        stack(6.)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(logo(&row.icon, 36., p, w, cx))
                    .child(
                        stack(4.)
                            .flex_1()
                            .child(words)
                            .child(div().flex().flex_wrap().gap_x(px(16.)).children(links)),
                    ),
            )
            .children(row.wrong.map(|wrong| line("wrong-icon", wrong, true, p)))
    }

    pub(super) fn adding(&self, view: &View<'_>, job: &JobView, w: &mut Window, cx: &mut App) -> Div {
        let (name, line) = head(job);
        let icon = if self.form.is_for(job.item.name()) {
            self.form.icon()
        } else {
            IconRef::symbol(Symbol::Website)
        };
        let title = Title {
            package: None,
            name: &name,
            is_technical: false,
            line: &line,
            icon: &icon,
        };
        let progress = under_way(view, job, w, cx).into_any_element();
        page().child(top(view, &title, Some(progress), w, cx))
    }
}

fn label(words: &'static str, p: UiPalette) -> Div {
    div().font_weight(p.interface.emphasis()).child(words)
}

fn line(id: &'static str, words: impl Into<SharedString>, is_wrong: bool, p: UiPalette) -> AnyElement {
    if !is_wrong {
        return small(id, Role::Status, words, p).into_any_element();
    }
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .flex_none()
                .h(p.interface.px(12.) * 1.5)
                .flex()
                .items_center()
                .child(p.icon(Icon::Info, p.danger, 14.)),
        )
        .child(
            text(id, Role::Alert, words)
                .flex_1()
                .min_w_0()
                .text_size(p.interface.px(12.)),
        )
        .into_any_element()
}

pub(super) fn offer(view: &View<'_>, query: &str, w: &Window, cx: &mut App) -> Option<Stateful<Div>> {
    let add = Pen::plain(ADD_IT, Act::Form(FormAct::Begin(query.to_owned())));
    is_an_address(query).then(|| view.pen.button("add-as-a-website", &add, w, cx))
}
