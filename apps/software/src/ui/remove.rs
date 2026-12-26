// SPDX-License-Identifier: MIT

use super::item_page::{Title, top};
use super::parts::{actions, group_title, muted, page, panel, stack};
use super::view::{Pen, View};
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_ui::bind_activate;
use crowbaros_software::model::act::Act;
use crowbaros_software::model::item::AppItem;
use crowbaros_software::model::page::{Button, Look};
use crowbaros_software::model::remove::{LEAVE_IT, OFFER, TrashOffer, question};
use crowbaros_software::model::shelf::Loaded;
use crowbaros_software::model::system::READING;
use gpui::{App, Div, Role, Stateful, Window, accesskit::Toggled, div, prelude::*, px, rgb};

pub(super) const CANCEL: &str = "remove-cancel";

pub(super) fn body(view: &View<'_>, item: &AppItem, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let asked = question(item, &view.opened.details, view.opened.is_trash_ticked, view.shelf);
    let cancel = Pen::plain("Cancel", Act::Back);
    let was_read = !matches!(view.opened.details, Loaded::Loading);
    let is_read_again = was_read && !view.opened.is_read && item.is_made_of_packages();
    let blocked = asked.blocked.or_else(|| is_read_again.then(|| READING.into()));
    let remove = Button {
        label: "Remove".into(),
        name: format!("Remove {}", item.label()),
        act: asked.act,
        look: Look::Primary,
        blocked: blocked.clone(),
    };
    let title = Title {
        name: &item.name,
        is_technical: item.is_technical(),
        package: item.package(),
        line: &item.line,
        icon: &item.icon,
    };
    let has_offer = asked.offer.is_some();
    let notes = asked
        .notes
        .into_iter()
        .enumerate()
        .map(|(at, note)| super::parts::small(("remove-note", at), Role::Label, note, p));
    let question = panel(p)
        .border_1()
        .border_color(rgb(p.line))
        .child(group_title("remove-question", asked.title, p))
        .children(asked.says.map(|says| muted("remove-says", Role::Label, says, p)))
        .children(asked.offer.map(|offer| tick(view, offer, w, cx)))
        .children(has_offer.then(|| pen.quiet("remove-leave", Role::Label, LEAVE_IT)))
        .children(notes)
        .children(
            blocked
                .filter(|why| why != RESTORE_WAITS)
                .map(|why| pen.quiet("remove-waits", Role::Status, why)),
        )
        .child(
            actions()
                .justify_end()
                .child(pen.button(CANCEL, &cancel, w, cx))
                .child(pen.button("remove-now", &remove, w, cx)),
        );
    page().child(top(view, &title, None, w, cx)).child(question)
}

fn tick(view: &View<'_>, offer: TrashOffer, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let focus = pen.focus("remove-trash", cx);
    let folders = offer.folders.iter().map(|(path, bytes)| match bytes {
        Some(bytes) => format!("{path}  {bytes}"),
        None => path.clone(),
    });
    let spoken: Vec<String> = std::iter::once(offer.words.clone()).chain(folders.clone()).collect();
    let row = div()
        .id("remove-trash")
        .role(Role::CheckBox)
        .aria_label(OFFER)
        .aria_description(spoken.join(". "))
        .aria_toggled(if offer.is_ticked { Toggled::True } else { Toggled::False })
        .track_focus(&focus)
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.))
        .cursor_pointer()
        .child(pen.tick(offer.is_ticked, &focus, w))
        .child(
            stack(0.)
                .flex_1()
                .child(div().font_weight(p.interface.emphasis()).child(OFFER))
                .child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(offer.words),
                )
                .children(folders.map(|folder| {
                    div()
                        .font(p.mono.font())
                        .text_size(p.mono.px(11.))
                        .text_color(rgb(p.muted))
                        .child(folder)
                })),
        );
    let row = crowbar_ui::scroll::target(row, focus.is_focused(w));
    bind_activate(row, true, pen.does(Act::TickTrash(!offer.is_ticked)))
}
