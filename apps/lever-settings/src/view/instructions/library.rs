use super::*;
use crate::view::{inputs::styled_input, widgets::input_field};
use crowbar_protocol::lever::{AgentHomeReply, AgentHomeRequest};
use crowbar_ui::TextInput;

pub(super) const HINT: &str = "A role gives instructions for one assignment. It grants no access. To require edits or commands, start with Requires: edits or Requires: commands. Keep secrets out of saved history.";

pub(super) struct Library {
    pub(super) path: Entity<TextInput>,
    paths: Option<Vec<DefinitionPath>>,
    shown: usize,
}

fn role_path(name: &str) -> Result<DefinitionPath, &'static str> {
    let name = name.trim();
    let path = if name.contains('/') {
        name.to_owned()
    } else {
        format!("global/roles/{name}.md")
    };
    let path = DefinitionPath::try_from(path)?;
    if path.kind() != DefinitionKind::Role {
        return Err("Choose a role, such as global/roles/reviewer.md.");
    }
    Ok(path)
}

impl Instructions {
    pub(in crate::view) fn library(
        backend: Arc<dyn LeverBackend>,
        palette: UiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new(backend, palette, window, cx);
        view.library = Some(Library {
            path: cx.new(|cx| {
                let input = TextInput::new("reviewer or project/ID/roles/reviewer.md", 160, cx)
                    .with_aria_label("Role name or scoped path");
                styled_input(input, true, palette)
            }),
            paths: None,
            shown: 12,
        });
        view
    }

    fn list_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        let Some(library) = &mut self.library else { return };
        window.focus(&library.path.focus_handle(cx), cx);
        library.paths = Some(Vec::new());
        self.open = None;
        self.loaded = false;
        self.history_open = false;
        self.busy = Some("Loading…");
        self.error = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.agent_home(AgentHomeRequest::List {}) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = None;
                match result {
                    Ok(AgentHomeReply::List { mut paths, .. }) => {
                        paths.retain(|path| path.kind() == DefinitionKind::Role);
                        paths.extend(this.drafts.keys().cloned());
                        paths.sort();
                        paths.dedup();
                        if let Some(library) = &mut this.library {
                            library.paths = Some(paths);
                        }
                    }
                    Ok(_) => this.error = Some("Could not list roles. Check your Lever version.".into()),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn library_back(&mut self, path: &DefinitionPath, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let focus = self.handle("roles-back", cx);
        let label = if self.saved.is_none() && self.example().is_some() {
            format!("Example · {path}")
        } else {
            path.to_string()
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(mono_value(label, self.palette))
            .child(ghost_action(
                "roles-back",
                "Back to roles",
                false,
                self.busy.is_none(),
                WidgetCtx::new(&focus, focus.is_focused(window), self.palette),
                Self::act(cx, Self::list_files),
            ))
    }

    pub(super) fn library_list(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let Some(library) = &self.library else { return div() };
        let palette = self.palette;
        let input = library.path.clone();
        let paths = library.paths.clone();
        let shown = library.shown;
        let focus = self.handle("roles-manage", cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(settings_group(palette).child(settings_row(
                "Roles",
                Some("Give delegates reusable instructions. A role starts no work on its own."),
                ghost_action(
                    "roles-manage",
                    if paths.is_some() { "Refresh" } else { "Manage roles" },
                    false,
                    self.busy.is_none(),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    Self::act(cx, Self::list_files),
                ),
                palette,
            )));
        let Some(paths) = paths else { return body };
        let focus = self.handle("role-open", cx);
        body = body.child(section_title("Role name or scoped path", palette))
            .child(div().flex().flex_wrap().items_center().gap(px(8.))
                .child(input_field(input.clone()).flex_1().min_w(px(140.)))
                .child(subtle_button("role-open", "Open or create", false, false, self.busy.is_none(),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    Self::act(cx, move |this, window, cx| {
                        match role_path(input.read(cx).text()) {
                            Ok(path) => this.open_file(path, window, cx),
                            Err(reason) => { this.error = Some(reason.into()); cx.notify(); }
                        }
                    }))))
            .child(message("role-scopes", "A name applies everywhere. For a narrower scope, use machine/ID, harness/ID or project/ID before /roles/name.md. The most specific file wins, with the project first.".into(), palette.muted, palette));
        if let Some(error) = &self.error {
            body = body.child(message("role-error", error.clone(), palette.warning, palette));
        }
        if let Some(busy) = self.busy {
            return body.child(message("role-loading", busy.into(), palette.muted, palette));
        }
        let mut list = settings_group(palette);
        let examples = ROLE_EXAMPLES
            .iter()
            .filter_map(|(name, _)| role_path(name).ok())
            .filter(|path| !paths.contains(path));
        let total = paths.len() + examples.clone().count();
        for (index, path) in paths.iter().cloned().chain(examples).take(shown).enumerate() {
            let key = format!("role-{path}");
            let focus = self.handle(&key, cx);
            let label = if self.drafts.contains_key(&path) {
                format!("Unsaved · {path}")
            } else if index < paths.len() {
                path.to_string()
            } else {
                "Example".into()
            };
            let name = path.name().to_owned();
            let control = named_action(
                key,
                "Edit",
                format!("Edit {path}"),
                false,
                true,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, move |this, window, cx| this.open_file(path.clone(), window, cx)),
            );
            list = list.child(settings_row(name, Some(&label), control, palette));
        }
        if total > shown {
            let focus = self.handle("roles-more", cx);
            list = list.child(ghost_action(
                "roles-more",
                "Show more",
                false,
                true,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, |this, _, cx| {
                    if let Some(library) = &mut this.library {
                        library.shown += 12;
                    }
                    cx.notify();
                }),
            ));
        }
        body.child(list)
    }
}
