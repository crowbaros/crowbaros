use super::*;
use crate::view::{inputs::styled_input, widgets::input_field};
use crowbar_protocol::lever::{AgentHomeReply, AgentHomeRequest};
use crowbar_ui::TextInput;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Collection {
    Roles,
    Teams,
}

impl Collection {
    pub(super) fn kind(self) -> DefinitionKind {
        match self {
            Self::Roles => DefinitionKind::Role,
            Self::Teams => DefinitionKind::Team,
        }
    }

    pub(super) fn heading(self) -> &'static str {
        match self {
            Self::Roles => "Role",
            Self::Teams => "Team",
        }
    }

    pub(super) fn placeholder(self) -> &'static str {
        match self {
            Self::Roles => "Describe what the delegate should do for one assignment.",
            Self::Teams => r#"{"members": [{"role": "reviewer"}]}"#,
        }
    }

    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Roles => {
                "A role gives instructions for one assignment. It grants no access. To require edits or commands, start with Requires: edits or Requires: commands. Keep secrets out of saved history."
            }
            Self::Teams => {
                r#"List one to three different roles in members. To keep a Model choice, add a target to that role, for example {"role": "reviewer", "target": {"instance": "work", "model": "one", "effort": "high"}}. Leave out target to choose each time. Keep secrets out of saved history."#
            }
        }
    }

    pub(super) fn examples(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Roles => ROLE_EXAMPLES,
            Self::Teams => crowbar_protocol::lever::TEAM_EXAMPLES,
        }
    }

    fn path(self, name: &str) -> Result<DefinitionPath, &'static str> {
        let name = name.trim();
        let path = if name.contains('/') {
            name.to_owned()
        } else {
            match self {
                Self::Roles => format!("global/roles/{name}.md"),
                Self::Teams => format!("global/teams/{name}.json"),
            }
        };
        let path = DefinitionPath::try_from(path)?;
        if path.kind() != self.kind() {
            return Err(match self {
                Self::Roles => "Choose a role, such as global/roles/reviewer.md.",
                Self::Teams => "Choose a team, such as global/teams/second-look.json.",
            });
        }
        Ok(path)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Roles => "Role name or scoped path",
            Self::Teams => "Team name or scoped path",
        }
    }

    fn input(self, palette: UiPalette, cx: &mut gpui::App) -> Entity<TextInput> {
        let example = match self {
            Self::Roles => "reviewer or project/ID/roles/reviewer.md",
            Self::Teams => "second-look or project/ID/teams/second-look.json",
        };
        cx.new(|cx| {
            styled_input(
                TextInput::new(example, 160, cx).with_aria_label(self.label()),
                true,
                palette,
            )
        })
    }
}

pub(super) struct Library {
    pub(super) collection: Collection,
    pub(super) path: Entity<TextInput>,
    paths: Option<Vec<DefinitionPath>>,
    shown: usize,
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
            collection: Collection::Roles,
            path: Collection::Roles.input(palette, cx),
            paths: None,
            shown: 12,
        });
        view
    }

    pub(super) fn refresh_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        if !self.stale || self.busy.is_some() {
            return;
        }
        self.stale = false;
        if self.open.is_some() {
            self.keep_draft(cx);
            self.reset(self.open.clone(), window, cx);
        } else if library.paths.is_some() {
            self.read_files(cx);
        }
    }

    fn list_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        window.focus(&library.path.focus_handle(cx), cx);
        self.keep_draft(cx);
        self.read_files(cx);
    }

    fn read_files(&mut self, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else { return };
        let kind = library.collection.kind();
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
                        paths.extend(this.drafts.keys().cloned());
                        paths.retain(|path| path.kind() == kind);
                        paths.sort();
                        paths.dedup();
                        if let Some(library) = &mut this.library {
                            library.paths = Some(paths);
                        }
                    }
                    Ok(_) => this.error = Some("Could not list these files. Check your Lever version.".into()),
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
                if path.kind() == DefinitionKind::Team {
                    "Back to teams"
                } else {
                    "Back to roles"
                },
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
        let collection = library.collection;
        let mut controls = settings_group(palette);
        for (which, key, label, hint, manage, refresh) in [
            (
                Collection::Roles,
                "roles-manage",
                "Roles",
                "Give a delegate reusable instructions for one assignment.",
                "Manage roles",
                "Refresh roles",
            ),
            (
                Collection::Teams,
                "teams-manage",
                "Teams",
                "Save a group of roles and optional Model choices. Saving starts no work.",
                "Manage teams",
                "Refresh teams",
            ),
        ] {
            let focus = self.handle(key, cx);
            let action = ghost_action(
                key,
                if paths.is_some() && collection == which {
                    refresh
                } else {
                    manage
                },
                false,
                self.busy.is_none(),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, move |this, window, cx| {
                    if let Some(library) = &mut this.library
                        && library.collection != which
                    {
                        library.collection = which;
                        library.path = which.input(this.palette, cx);
                        library.shown = 12;
                    }
                    this.list_files(window, cx);
                }),
            );
            controls = controls.child(settings_row(label, Some(hint), action, palette));
        }
        let mut body = div().flex().flex_col().gap(px(12.)).child(controls);
        let Some(paths) = paths else { return body };
        let focus = self.handle("role-open", cx);
        let field = input_field(input.clone()).flex_1().min_w(px(140.));
        let open = subtle_button(
            "role-open",
            "Open or create",
            false,
            false,
            self.busy.is_none(),
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            Self::act(cx, move |this, window, cx| {
                match collection.path(input.read(cx).text()) {
                    Ok(path) => this.open_file(path, window, cx),
                    Err(reason) => {
                        this.error = Some(reason.into());
                        cx.notify();
                    }
                }
            }),
        );
        let example = match collection {
            Collection::Roles => "/roles/name.md",
            Collection::Teams => "/teams/name.json",
        };
        let hint = format!(
            "A name applies everywhere. To narrow the scope, put machine/ID, harness/ID or project/ID before {example}. Project takes precedence, then harness, then machine."
        );
        body = body
            .child(section_title(collection.label(), palette))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(field)
                    .child(open),
            )
            .child(message("role-scopes", hint, palette.muted, palette));
        if let Some(error) = &self.error {
            body = body.child(message("role-error", error.clone(), palette.warning, palette));
        }
        if let Some(busy) = self.busy {
            return body.child(message("role-loading", busy.into(), palette.muted, palette));
        }
        let mut list = settings_group(palette);
        let examples = collection
            .examples()
            .iter()
            .filter_map(|(name, _)| collection.path(name).ok())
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
