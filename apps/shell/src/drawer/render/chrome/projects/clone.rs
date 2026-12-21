use super::*;
use crowbar_protocol::launcher::GitCloneArgs;

impl AgentSurface {
    pub(super) fn clone_panel(
        &self,
        controller: &AgentRenderSnapshot,
        stage: &CloneStep,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, Div) {
        let proj = &controller.project;
        let available = proj.clone_available(&controller.state);
        let label = |text| project_label(text, p);
        let field = |input, control| project_field(&self.frame, input, control, None, p, window, cx).flex_none();
        let mut body = div()
            .id("clone-body")
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.clone_fields().review_scroll)
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.));
        let help = |text: String| {
            div()
                .w_full()
                .flex_none()
                .text_size(p.interface.px(style::UI))
                .line_height(p.interface.line(20.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let value = |id: &'static str, kind: &str, text: &str| {
            div()
                .id(id)
                .role(Role::Label)
                .aria_label(format!("{kind}: {text}"))
                .w_full()
                .flex_none()
                .font(literal_font(p.mono))
                .text_size(p.mono.px(style::SMALL))
                .line_height(p.mono.line(18.))
                .text_color(rgb(p.text))
                .child(text.to_owned())
        };
        let summary = |args: &GitCloneArgs| {
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(label("Git remote"))
                .child(value("clone-remote", "Git remote", &args.remote))
                .child(label("Destination folder").mt(px(4.)))
                .child(value("clone-destination", "Destination folder", &args.destination))
        };
        let mut actions = div()
            .w_full()
            .flex_none()
            .px(px(14.))
            .pb(px(8.))
            .flex()
            .flex_wrap()
            .gap(px(8.));
        if let Some(err) = &proj.error {
            body = body.child(
                div()
                    .id("project-clone-error")
                    .role(Role::Alert)
                    .aria_label(err.clone())
                    .w_full()
                    .flex_none()
                    .relative()
                    .child(failure_card(err.clone(), p))
                    .child(tracked(&self.frame, "project-clone-error".into(), false)),
            );
        } else if let Some(notice) = &proj.clone_notice {
            body = body.child(
                help(notice.clone())
                    .id("project-clone-status")
                    .role(Role::Status)
                    .aria_label(notice.clone())
                    .relative()
                    .child(tracked(&self.frame, "project-clone-status".into(), false)),
            );
        }
        match stage {
            CloneStep::Edit(remote) => {
                let checked = proj.clone_request();
                let invalid = remote.is_empty() && !self.clone_fields().remote.read(cx).is_empty();
                body = body
                    .child(label("Git remote"))
                    .child(field(self.clone_fields().remote.clone(), "project-clone-remote"))
                    .when(proj.error.is_none(), |body| {
                        body.child(help(if invalid {
                            "Enter the full address without passwords, tokens or query parameters.".into()
                        } else {
                            "Use HTTPS, Git over SSH or a local path. Leave out credentials.".into()
                        }))
                    })
                    .child(label("Destination folder").mt(px(4.)))
                    .child(field(
                        self.clone_fields().destination.clone(),
                        "project-clone-destination",
                    ))
                    .when(proj.error.is_none(), |body| {
                        body.child(help(match &checked {
                            Err(message) if !remote.is_empty() && !proj.folder.is_empty() => message.clone(),
                            _ => "Name a new folder inside an existing one.".into(),
                        }))
                    });
                actions = actions.child(self.primary_button(
                    "clone-review",
                    "Review clone",
                    ThreadAction::ReviewClone,
                    !proj.saving && !proj.browse_loading && checked.is_ok(),
                    p,
                    cx,
                ));
            }
            CloneStep::Review(args) => {
                body = body.child(summary(args)).child(help(
                    "Git will create this folder and open it as a project. No thread will start.".into(),
                ));
                actions = actions
                    .child(
                        self.primary_button(
                            "clone-confirm",
                            "Clone and open",
                            ThreadAction::ConfirmClone,
                            available,
                            p,
                            cx,
                        )
                        .when(available, |button| button.aria_keyshortcuts("Control+Enter")),
                    )
                    .child(self.button("clone-edit", "Edit", ThreadAction::EditClone, true, p, cx));
            }
            CloneStep::Running(job) => {
                let cancelled = job.cancelled();
                let message = if cancelled {
                    "Cancelling…"
                } else {
                    "Cloning repository…"
                };
                body = body
                    .child(
                        help(message.into())
                            .id("project-clone-progress")
                            .role(Role::Status)
                            .aria_label(message),
                    )
                    .child(summary(&job.args));
                actions = actions.child(self.button(
                    "clone-cancel",
                    "Cancel clone",
                    ThreadAction::CancelClone,
                    !cancelled,
                    p,
                    cx,
                ));
            }
            CloneStep::Cloned(checkout) => {
                body = body.child(label("Cloned folder")).child(value(
                    "cloned-folder",
                    "Cloned folder",
                    &checkout.destination,
                ));
                actions = actions.child(
                    self.primary_button(
                        "clone-open",
                        if proj.saving {
                            "Opening project…"
                        } else {
                            "Open project"
                        },
                        ThreadAction::OpenClone,
                        available,
                        p,
                        cx,
                    )
                    .when(available, |button| button.aria_keyshortcuts("Enter")),
                );
            }
        }
        (body, actions)
    }
}
