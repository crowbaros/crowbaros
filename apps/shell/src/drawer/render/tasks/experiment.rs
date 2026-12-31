use super::*;
use crowbar_protocol::lever::{SystemCopyCommand, SystemCopyReceipt};

pub(super) fn open_hint(p: Palette) -> Div {
    let ink = evidence::link_ink(p);
    div()
        .debug_selector(|| "open-copy-thread".into())
        .ml_auto()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(p.interface.line(18.))
        .text_size(p.interface.px(style::META))
        .text_color(rgb(ink))
        .font_weight(FontWeight::SEMIBOLD)
        .child("Open")
        .child(icon("chevron-right", ink, 12.))
}

pub(super) fn child_approval(copy: &TaskSystemCopy, short: bool, p: Palette) -> Option<Stateful<Div>> {
    let prompt = copy.approval_prompt()?;
    let status = copy.status();
    let files = copy.selected.join(", ");
    let label = format!("{status}\n{files}\n{prompt}");
    let ink = crowbar_theme::ensure_contrast(p.warning(), p.canvas, 4.5);
    Some(
        div()
            .id("child-copy-approval")
            .debug_selector(|| "child-copy-approval".into())
            .role(Role::Status)
            .aria_label(label)
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .my(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(16.))
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ink))
                    .child(icon("clock", ink, 14.).flex_none())
                    .child(div().min_w_0().child(status)),
            )
            .when(!short && !files.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_none().text_color(rgb(p.muted)).child("Selected"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font(literal_font(p.mono))
                                .text_size(p.mono.px(style::META))
                                .line_clamp(2)
                                .child(style::clipped_text(files.clone().into(), files.into(), p)),
                        ),
                )
            })
            .child(prompt),
    )
}

fn identity(copy: &TaskSystemCopy, owner_title: Option<String>, p: Palette) -> Div {
    let named = owner_title.is_some();
    let identifier = |text: &str| {
        div()
            .min_w_0()
            .max_w_full()
            .font(literal_font(p.mono))
            .text_size(p.mono.px(style::META))
            .child(text.to_owned())
    };
    div()
        .w_full()
        .mt(px(6.))
        .flex()
        .flex_col()
        .line_height(p.interface.line(15.))
        .text_size(p.interface.px(style::META))
        .when_some(owner_title, |row, title| {
            row.child(
                div()
                    .debug_selector(|| "copy-owner-title".into())
                    .w_full()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_none().child("Owner"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(p.text))
                            .child(style::clipped_text(title.clone().into(), title.into(), p)),
                    ),
            )
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .when(named, |line| line.child("IDs"))
                .when_some(copy.id.as_deref(), |line, id| line.child(identifier(id)))
                .when_some(copy.owner.as_deref(), |line, owner| {
                    line.child(
                        div()
                            .debug_selector(|| "task-copy-owner".into())
                            .max_w_full()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(!named, |line| line.child("Owner"))
                            .child(identifier(owner)),
                    )
                }),
        )
}

pub(super) fn details(
    copy: &TaskSystemCopy,
    receipt: &SystemCopyReceipt<'_>,
    owner_title: Option<String>,
    p: Palette,
) -> Div {
    let prompt = copy.approval_prompt();
    div()
        .debug_selector(|| "task-system-copy".into())
        .w_full()
        .flex()
        .flex_col()
        .pr(px(5.))
        .line_height(p.interface.line(16.))
        .child(
            div()
                .debug_selector(|| "copy-outcome".into())
                .mt(px(4.))
                .text_color(rgb(p.text))
                .font_weight(FontWeight::SEMIBOLD)
                .when(prompt.is_some(), |status| {
                    status
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(rgb(p.warning()))
                        .child(icon("clock", p.warning(), 14.))
                })
                .child(div().min_w_0().child(copy.status())),
        )
        .when(!receipt.files.is_empty(), |row| {
            row.child(
                div()
                    .w_full()
                    .mt(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(receipt.files.iter().map(|(label, paths)| {
                        div()
                            .debug_selector(move || format!("copy-files:{label}"))
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(6.))
                            .child(
                                div()
                                    .w(p.grow(61.))
                                    .max_w_full()
                                    .text_size(p.interface.px(style::META))
                                    .child(*label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_basis(p.grow(88.))
                                    .font(literal_font(p.mono))
                                    .text_size(p.mono.px(style::META))
                                    .text_color(rgb(p.text))
                                    .flex()
                                    .flex_wrap()
                                    .gap_x(px(8.))
                                    .children(paths.iter().map(|path| div().max_w_full().child(path.clone()))),
                            )
                    })),
            )
        })
        .when_some(prompt, |row, text| {
            row.child(
                div()
                    .debug_selector(|| "task-copy-approval".into())
                    .mt(px(6.))
                    .text_color(rgb(p.text))
                    .child(text),
            )
        })
        .when(!receipt.notes.is_empty(), |row| {
            row.child(div().mt(px(6.)).child(receipt.notes.join(" ")))
        })
        .when(copy.id.is_some() || copy.owner.is_some(), |row| {
            row.child(identity(copy, owner_title, p))
        })
}

impl AgentSurface {
    pub(super) fn recovery_commands(
        &self,
        task: &str,
        commands: &[SystemCopyCommand<'_>],
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = evidence::link_ink(p);
        let heading = "Copy a terminal command";
        let group = div()
            .w_full()
            .min_w_0()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(17.))
            .child(
                div()
                    .id(SharedString::from(format!("copy-commands:{task}")))
                    .role(Role::Label)
                    .aria_label(heading)
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(rgb(p.text))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon("terminal", p.muted, 14.).flex_none())
                    .child(div().min_w_0().child(heading)),
            );
        let mut buttons = div().w_full().flex().flex_wrap().gap(px(4.));
        for cmd in commands {
            let caption = match cmd.verb {
                "list" => "List copies",
                "applied" => "Applied files",
                "discard" => "Discard copy",
                _ => cmd.purpose,
            };
            let discard = cmd.verb == "discard";
            let color = if discard {
                crowbar_theme::ensure_contrast(p.danger(), p.canvas, 4.5)
            } else {
                p.text
            };
            let arguments = cmd.arguments();
            let id = format!("copy-recovery:{task}:{arguments}");
            let command = cmd.text();
            let (glyph, verb) = if self.is_copied(&id) {
                ("check", "Copied")
            } else {
                ("copy", "Copy")
            };
            let label = format!("{verb} {command}");
            let button = self
                .task_action_button(
                    id.clone(),
                    format!("{} · {label}", cmd.purpose),
                    gpui::hash(&command),
                    p,
                    window,
                    cx,
                )
                .aria_label(label)
                .aria_description(cmd.purpose)
                .flex_1()
                .when_else(
                    cmd.target.is_some(),
                    |b| b.flex_basis(relative(1.)),
                    |b| b.flex_basis(p.grow(80.)),
                )
                .min_w_0()
                .min_h(px(32.))
                .h_auto()
                .py(px(2.))
                .line_height(p.interface.line(16.))
                .when(discard, |d| d.mt(px(6.)))
                .gap(px(6.))
                .bg(rgb(p.canvas))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(6.))
                        .text_size(p.interface.px(style::META))
                        .text_color(rgb(color))
                        .child(div().max_w_full().child(caption))
                        .when_some(cmd.target, |row, id| {
                            row.child(
                                div()
                                    .ml_auto()
                                    .max_w_full()
                                    .font(literal_font(p.mono))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(p.mono.px(style::META))
                                    .text_color(rgb(p.muted))
                                    .child(id.to_owned()),
                            )
                        }),
                )
                .child(icon(glyph, ink, 14.).flex_none());
            buttons = buttons.child(activate_once(
                button,
                move |this, _, cx| {
                    this.copy_code(id.clone(), command.clone(), cx);
                },
                cx,
            ));
        }
        group.child(buttons)
    }
}
