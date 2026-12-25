use super::*;
use crate::agent::controller::{DraftPlace, FolderAction, FolderPicker, StartsIn, WorkPlace, left_out};
use crate::drawer::focus::{reveal_picker_row, track_picker_focus_with};
use crowbar_protocol::lever::{CopyStart, GitStarts, ProjectCopy, ProjectCopyStatus};

const SHOWN_BRANCHES: usize = 5;

struct Choice {
    id: SharedString,
    title: String,
    details: Vec<String>,
    action: FolderAction,
    chosen: bool,
    held: Option<String>,
    focus: Option<FocusHandle>,
}

impl Choice {
    fn new(id: impl Into<SharedString>, title: impl Into<String>, action: FolderAction) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            details: Vec::new(),
            action,
            chosen: false,
            held: None,
            focus: None,
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.details.push(detail.into());
        self
    }
}

fn section(title: &'static str, p: Palette) -> Div {
    div().w_full().flex().flex_col().gap(px(2.)).child(
        div()
            .px(px(8.))
            .pb(px(2.))
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(p.muted))
            .child(title),
    )
}

fn unchecked(reason: &str, checking: bool) -> String {
    if checking {
        "Checking who else works here…".into()
    } else {
        format!("Lever can’t tell who else works here. {reason}")
    }
}

fn copy_leaves_out(copy: &ProjectCopy) -> String {
    left_out(&copy.left_out().collect::<Vec<_>>())
}

fn what_a_copy_takes(plain_folder: bool) -> &'static str {
    if plain_folder {
        "Edits in a copy leave the project’s folder as it is. A copy leaves out files with sensitive names and generated files. You see which before you send."
    } else {
        "Edits in a copy leave the project’s folder as it is. A copy has the committed files. It leaves out edits to those with sensitive names, and other files that have such names or are generated. You see which before you send."
    }
}

fn new_copies(git: Option<&GitStarts>, more: Option<&FocusHandle>) -> Vec<Choice> {
    let current = Choice::new(
        "copy-new:current",
        "Current work",
        FolderAction::Create(CopyStart::Current),
    )
    .detail(if git.is_some() {
        "With edits that are not committed"
    } else {
        "The files as they are now"
    });
    let mut choices = vec![current];
    let Some(git) = git else { return choices };
    if git.committed {
        choices.push(
            Choice::new(
                "copy-new:commit",
                "Last commit",
                FolderAction::Create(CopyStart::Revision("HEAD".into())),
            )
            .detail(git.branch.as_ref().map_or_else(
                || "Without edits that are not committed".to_owned(),
                |branch| format!("{branch}, without edits that are not committed"),
            )),
        );
    }
    if let Some(remote) = &git.remote_default {
        choices.push(
            Choice::new(
                "copy-new:remote",
                remote.clone(),
                FolderAction::Create(CopyStart::RemoteDefault),
            )
            .detail("Default branch, as last fetched"),
        );
    }
    let others = git.branches.iter().filter(|name| Some(*name) != git.branch.as_ref());
    let most = if more.is_some() { usize::MAX } else { SHOWN_BRANCHES };
    choices.extend(others.take(most).enumerate().map(|(index, name)| {
        let mut choice = Choice::new(
            format!("copy-new:branch:{name}"),
            format!("Branch {name}"),
            FolderAction::Create(CopyStart::Branch(name.clone())),
        );
        choice.focus = more.filter(|_| index == SHOWN_BRANCHES).cloned();
        choice
    }));
    choices
}

fn saved_copy(row: &ProjectCopyStatus, chosen: bool, home: Option<&str>) -> Choice {
    let copy = &row.copy;
    let mut choice = Choice::new(
        format!("copy-{}", copy.id),
        copy.start.describe(),
        FolderAction::Choose(copy.id.clone()),
    )
    .detail(style::middle_ellipsis(
        &display_folder_path(&copy.working.path, home),
        72,
    ));
    if let Some(git) = &copy.git {
        choice = choice.detail(format!("New branch {}", git.branch));
    }
    choice = choice.detail(copy_leaves_out(copy));
    choice.chosen = chosen;
    choice.held = row.unavailable().filter(|_| !chosen);
    choice
}

impl AgentSurface {
    fn choice_row(
        &self,
        choice: Choice,
        enabled: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Choice {
            id,
            title,
            mut details,
            action,
            chosen,
            held,
            focus,
        } = choice;
        let enabled = enabled && !chosen && held.is_none();
        details.extend(held);
        let label = std::iter::once(title.clone())
            .chain(chosen.then(|| "chosen".into()))
            .chain(details.iter().cloned())
            .collect::<Vec<_>>()
            .join(", ");
        let button = self.button(id, "", ThreadAction::WorkFolder(action), enabled, p, cx);
        let (button, focus) = track_picker_focus_with(button, focus.as_ref(), window, cx);
        button
            .when(focus.reveal, |row| {
                row.child(reveal_picker_row(&[self.project_review_scroll()]))
            })
            .aria_label(label)
            .w_full()
            .items_start()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .opacity(1.)
            .when(chosen, |row| row.bg(rgb(p.surface)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .truncate()
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(if enabled || chosen { p.text } else { p.muted }))
                            .child(title),
                    )
                    .children(details.into_iter().map(|detail| {
                        div()
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(16.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(p.muted))
                            .child(detail)
                    })),
            )
            .when(chosen, |row| {
                row.child(div().flex_none().pt(px(2.)).child(icon("check", p.text, 14.)))
            })
    }

    fn folder_choices(
        &self,
        picker: &FolderPicker,
        home: Option<&str>,
        connected: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().w_full().flex().flex_col().gap(px(16.));
        if let Some(error) = &picker.error {
            list = list.child(
                div()
                    .id("work-folder-error")
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .px(px(8.))
                    .text_color(rgb(p.danger()))
                    .child(error.clone()),
            );
        }
        if let Some(reason) = &picker.unchecked {
            let text = unchecked(reason, picker.checking);
            let again = self.button(
                "work-folder-check",
                "Check again",
                ThreadAction::WorkFolder(FolderAction::Check),
                connected,
                p,
                cx,
            );
            list = list.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("work-folder-unchecked")
                            .role(Role::Status)
                            .aria_label(text.clone())
                            .px(px(8.))
                            .child(text),
                    )
                    .children((!picker.checking).then_some(again)),
            );
        }
        let Some(source) = &picker.source else {
            return list.child(
                div()
                    .px(px(8.))
                    .child("No matching project folder is available to copy."),
            );
        };
        if picker.roots.len() > 1 {
            let mut roots = section("Project folder", p);
            for root in &picker.roots {
                let mut choice = Choice::new(
                    format!("work-root:{root}"),
                    display_folder_path(root, home),
                    FolderAction::Root(root.clone()),
                );
                choice.chosen = root == source;
                roots = roots.child(self.choice_row(choice, connected, p, window, cx));
            }
            list = list.child(roots);
        }
        let others = picker.folder.as_ref().and_then(|folder| folder.others());
        if picker.for_draft() || picker.selected.is_some() {
            let mut choice = Choice::new("work-in-folder", "Work in the folder itself", FolderAction::Folder)
                .detail(display_folder_path(source, home));
            choice.details.extend(others);
            choice.chosen = picker.in_folder();
            list = list.child(section("Folder", p).child(self.choice_row(choice, connected, p, window, cx)));
        }
        let git = picker.folder.as_ref().and_then(|folder| folder.git.as_ref());
        let mut fresh = section("New separate copy", p);
        let shown = picker.all_branches.then(|| self.more_branches());
        for choice in new_copies(git, shown) {
            fresh = fresh.child(self.choice_row(choice, connected, p, window, cx));
        }
        let more = git.map_or(0, |git| {
            git.branches
                .iter()
                .filter(|name| Some(*name) != git.branch.as_ref())
                .count()
        });
        if more > SHOWN_BRANCHES && !picker.all_branches {
            fresh = fresh.child(div().flex().child(self.button(
                "copy-branches",
                format!("Show all {more} branches"),
                ThreadAction::WorkFolder(FolderAction::Branches),
                connected,
                p,
                cx,
            )));
        }
        let kept = what_a_copy_takes(picker.folder.as_ref().is_some_and(|folder| folder.git.is_none()));
        list = list.child(
            fresh.child(
                div()
                    .id("copy-new-note")
                    .role(Role::Label)
                    .aria_label(kept)
                    .px(px(8.))
                    .pt(px(4.))
                    .child(kept),
            ),
        );
        let saved: Vec<_> = picker
            .copies
            .iter()
            .filter(|row| row.copy.source.path == *source)
            .collect();
        if !saved.is_empty() {
            let mut copies = section("Saved copies", p);
            for row in saved {
                let chosen = picker.selected.as_ref() == Some(&row.copy.id);
                copies = copies.child(self.choice_row(saved_copy(row, chosen, home), connected, p, window, cx));
            }
            list = list.child(copies);
        }
        if picker.before.is_some() {
            list = list.child(div().flex().child(self.button(
                "copy-more",
                "Earlier copies",
                ThreadAction::WorkFolder(FolderAction::More),
                connected,
                p,
                cx,
            )));
        }
        list
    }

    pub(super) fn folder_picker_layer(
        &self,
        controller: &AgentRenderSnapshot,
        picker: &FolderPicker,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let scroll = self.project_review_scroll().clone();
        let size = window.viewport_size();
        let connected = controller.state.connected();
        let home = controller.project.browse_home.as_deref();
        let status = if picker.copying() {
            "Copying the folder…"
        } else if picker.busy() {
            "Checking your choice…"
        } else {
            ""
        };
        let end = if picker.copying() {
            self.button(
                "copy-cancel",
                "Cancel copy",
                ThreadAction::WorkFolder(FolderAction::Cancel),
                connected,
                p,
                cx,
            )
        } else {
            self.button(
                "work-folder-close",
                "Close",
                ThreadAction::WorkFolder(FolderAction::Close),
                !picker.busy(),
                p,
                cx,
            )
        };
        let panel = div()
            .id("work-folder-panel")
            .track_focus(self.work_place_focus())
            .role(Role::Dialog)
            .aria_label("Where to work")
            .w((size.width - px(28.)).min(p.grow(440.)))
            .max_h(size.height - px(32.))
            .p(px(14.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex_none()
                    .px(px(8.))
                    .text_size(p.interface.px(style::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Where to work"),
            )
            .child(
                div()
                    .relative()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("work-folder-list")
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .pr(px(10.))
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(17.))
                            .text_color(rgb(p.muted))
                            .when(!picker.busy(), |list| {
                                list.child(self.folder_choices(picker, home, connected, p, window, cx))
                            }),
                    )
                    .child(controls::overflow(scroll, p.elevated(), p, true)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("work-folder-status")
                            .role(Role::Status)
                            .aria_label(status)
                            .px(px(8.))
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .child(status),
                    )
                    .child(end),
            );
        div().size_full().flex().items_center().justify_center().child(panel)
    }

    pub(super) fn work_place_note(
        &self,
        controller: &AgentRenderSnapshot,
        short: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let place = controller
            .work_place
            .as_ref()
            .filter(|_| controller.destination_warning().is_none() && controller.draft_recovery.is_none())?;
        let WorkPlace {
            workspace,
            chosen,
            starts,
            others,
            others_counted,
            unchecked: failed_check,
            checking,
            setup,
        } = place;
        let folder = display_folder_path(&workspace.folder, controller.project.browse_home.as_deref());
        let in_folder = if *chosen || *starts == StartsIn::Folder {
            format!("Works in {folder}")
        } else {
            format!("Project folder {folder}")
        };
        let enabled = controller.can_change_destination && controller.state.connected();
        let button = |id: &'static str, label: &'static str, action: FolderAction, cx: &mut Context<Self>| {
            self.button(id, label, ThreadAction::WorkFolder(action), enabled, p, cx)
                .flex_none()
                .px(px(8.))
                .text_size(p.interface.px(style::SMALL))
        };
        let change = |cx: &mut Context<Self>| {
            button("work-folder", "Change", FolderAction::Show, cx).aria_label("Choose where to work")
        };
        let mut role = Role::Status;
        let mut ink = p.muted;
        let mut glyph = icon("folder", p.muted, 14.);
        let mut more = None;
        let mut whole_place = None;
        let (says, buttons) = match &workspace.place {
            DraftPlace::Folder if place.asks_for_copy() => (
                format!("This project starts in a separate copy of {folder}"),
                vec![
                    button("copy-make", "Make a copy", FolderAction::Create(CopyStart::Current), cx),
                    change(cx),
                ],
            ),
            DraftPlace::Folder if failed_check.is_some() => {
                let text = unchecked(failed_check.as_deref().unwrap_or_default(), *checking);
                let again =
                    (!checking && enabled).then(|| button("work-folder-check", "Check again", FolderAction::Check, cx));
                more = Some((text, again));
                (in_folder, vec![change(cx)])
            }
            DraftPlace::Folder => {
                more = if short { others_counted } else { others }.clone().map(|others| {
                    (
                        others,
                        Some(button(
                            "copy-offer",
                            "Use a separate copy",
                            FolderAction::Create(CopyStart::Current),
                            cx,
                        )),
                    )
                });
                (in_folder, vec![change(cx)])
            }
            DraftPlace::Copying(_) => {
                glyph = icon("clock", p.muted, 14.);
                (
                    format!("Copying {folder}…"),
                    vec![button("copy-cancel", "Cancel copy", FolderAction::Cancel, cx)],
                )
            }
            DraftPlace::Failed { reason, .. } => {
                role = Role::Alert;
                ink = p.text;
                glyph = icon("alert", p.danger(), 14.);
                (
                    reason.clone(),
                    vec![button("copy-retry", "Try again", FolderAction::Retry, cx), change(cx)],
                )
            }
            DraftPlace::Copy(copy) => {
                glyph = icon("copy", p.muted, 14.);
                let path = display_folder_path(&copy.working.path, controller.project.browse_home.as_deref());
                let mut about = copy_leaves_out(copy);
                if short {
                    whole_place = Some(format!("Works in a separate copy of {folder}, in {path}"));
                } else {
                    about = format!("{about} The copy is in {path}.");
                }
                if !setup.is_empty() {
                    about = format!(
                        "{about} Setup has not run here. To set it up, run {} from the project’s menu.",
                        setup.join(", ")
                    );
                }
                more = Some((about, None));
                (format!("Works in a separate copy of {folder}"), vec![change(cx)])
            }
        };
        let failed = role == Role::Alert;
        let whole_place = whole_place.unwrap_or_else(|| says.clone());
        let whole =
            |text: String| move |_: &mut Window, cx: &mut App| cx.new(|_| style::Tip::new(text.clone(), p)).into();
        let row = div()
            .w_full()
            .flex()
            .when(failed, Styled::flex_wrap)
            .items_center()
            .gap_x(px(6.))
            .child(div().flex_none().child(glyph))
            .child(
                div()
                    .id("work-place")
                    .role(role)
                    .aria_label(whole_place.clone())
                    .tooltip(whole(whole_place))
                    .flex_1()
                    .min_w(if failed { p.interface.line(200.) } else { px(0.) })
                    .when(!failed, Styled::truncate)
                    .child(says),
            )
            .child(div().flex_none().flex().children(buttons));
        let detail = more.map(|(text, offer)| {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(6.))
                .pl(px(20.))
                .child(
                    div()
                        .id("work-place-detail")
                        .role(Role::Status)
                        .aria_label(text.clone())
                        .tooltip(whole(text.clone()))
                        .flex_1()
                        .min_w(p.interface.line(280.).min(px(280.)))
                        .text_ellipsis()
                        .line_clamp(if short { 2 } else { 4 })
                        .child(text),
                )
                .children(offer.map(|offer| offer.ml(px(-8.))))
        });
        Some(
            div()
                .id("work-place-line")
                .track_focus(self.work_place_focus())
                .role(Role::Group)
                .aria_label("Where to work")
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(17.))
                .text_color(rgb(ink))
                .child(row)
                .children(detail),
        )
    }
}
