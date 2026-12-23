use super::*;
use crowbar_actions::git::CloneField;
use crowbar_protocol::launcher::GitCloneArgs;

impl AgentSurface {
    pub(super) fn clone_panel(
        &self,
        controller: &AgentRenderSnapshot,
        stage: &CloneStep,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        let proj = &controller.project;
        let available = proj.clone_available(&controller.state);
        let label = |text| project_label(text, p);
        let mut body = div()
            .id("clone-body")
            .px(px(14.))
            .pt(px(12.))
            .pb(px(4.))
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
            .py(px(8.))
            .flex()
            .flex_wrap()
            .gap(px(8.));
        let refusal = |field| proj.refusal(field).map(|why| self.refusal_note(why, p));
        let [remote_refusal, parent_refusal, name_refusal] =
            [CloneField::Remote, CloneField::Parent, CloneField::Name].map(refusal);
        let beside_field = remote_refusal.is_some() || parent_refusal.is_some() || name_refusal.is_some();
        if let Some(err) = proj.error.as_deref().filter(|_| !beside_field) {
            body = body.children(self.refusal_note(err, p).into_line());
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
                let mut hint = checked.as_ref().err().cloned();
                if remote.is_empty() {
                    hint = proj.clone_destination().err();
                }
                let hint = |field| {
                    let refusal = hint.as_ref().filter(|refusal| refusal.field == field);
                    refusal.map(|refusal| refusal.error.message.as_str())
                };
                let remote_note = remote_refusal.unwrap_or_else(|| {
                    let says = if let Some(why) = hint(CloneField::Remote) {
                        why
                    } else if remote.is_empty() && !self.clone_fields().remote.read(cx).is_empty() {
                        "Enter the full address without passwords, tokens or query parameters."
                    } else {
                        "Use HTTPS, Git over SSH or a local path. Leave out credentials."
                    };
                    FieldNote::new(help(says.into()), says)
                });
                let unusable_parent = hint(CloneField::Parent);
                let parent_note = parent_refusal.unwrap_or_else(|| match unusable_parent {
                    Some(why) => self.parent_hint(why, p),
                    None => FieldNote::elsewhere(None),
                });
                let name_note = name_refusal.unwrap_or_else(|| {
                    if unusable_parent.is_some() && !proj.name.trim().is_empty() {
                        return FieldNote::elsewhere(None);
                    }
                    let problem = hint(CloneField::Name).or(unusable_parent);
                    new_folder::destination_note(&self.frame, proj, problem, "Clone to", p)
                });
                let remote = self.field_group(
                    &self.clone_fields().remote,
                    ("Git remote", "project-clone-remote"),
                    remote_note,
                    p,
                    window,
                    cx,
                );
                let parent = self.parent_group(available && proj.checking.is_none(), parent_note, proj, p, window, cx);
                let name = self.field_group(
                    &self.project_name_input,
                    ("Name", "project-name"),
                    name_note,
                    p,
                    window,
                    cx,
                );
                body = body.gap(px(12.)).child(remote).child(parent).child(name);
                actions = actions.child(self.primary_button(
                    "clone-review",
                    if proj.checking.is_some() {
                        "Checking…"
                    } else {
                        "Review clone"
                    },
                    ThreadAction::ReviewClone,
                    !proj.saving && !proj.browse_loading && proj.checking.is_none() && checked.is_ok(),
                    p,
                    cx,
                ));
            }
            CloneStep::Review(plan) => {
                let parent = std::path::Path::new(&plan.args.destination)
                    .parent()
                    .filter(|_| plan.makes_parent)
                    .map(|parent| display_folder_path(&parent.to_string_lossy(), proj.browse_home.as_deref()));
                body = body
                    .child(summary(&plan.args))
                    .child(help(
                        "Git will create this folder and open it as a project. No thread will start.".into(),
                    ))
                    .children(parent.map(|parent| {
                        let says = format!("{parent} does not exist yet, so it will be created too.");
                        help(says.clone())
                            .id("clone-makes-parent")
                            .role(Role::Label)
                            .aria_label(says)
                    }));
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
        (self.scrolling_form(body, p), actions)
    }
}
