mod library;
mod render;

use super::widgets::{
    WidgetCtx, ghost_action, message, mono_value, named_action, reveal_on_focus, section_title, settings_group,
    settings_row, subtle_button,
};
use crate::backend::{BackendError, LeverBackend};
use crate::state::instructions::{
    Act, Answer, Ask, CHANGED_ELSEWHERE, Loaded, NEWER_SHOWN, Opens, Saved, Versions, project_file, scope_label,
    sources, when, withheld,
};
use crowbar_protocol::lever::{
    DefinitionChange, DefinitionKind, DefinitionPath, DefinitionScope, Guidance, HarnessKind, InstancesSnapshot,
    MAX_DEFINITION_BYTES, ProjectSummary, ROLE_EXAMPLES,
};
use crowbar_ui::{FocusPool, RADIUS_CONTROL, TEXT_BODY, UiPalette};
use gpui::{
    Context, Entity, FocusHandle, Focusable, IntoElement, Render, SharedString, Subscription, Window, actions, div,
    prelude::*, px, rgb,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use std::collections::BTreeMap;
use std::sync::Arc;

actions!(lever_settings, [SaveInstructions]);

const VERSIONS_AT_ONCE: usize = 5;
const EMPTY: &str = "No text yet. Threads work without this file.";
const HINT: &str = "A thread gets these when its harness starts, and keeps them until it starts again. They grant no access. Earlier versions stay in the history, so keep secrets out.";

const SKILL_HINT: &str = "A thread gets the name and description when its harness starts. It can ask for this version until the harness starts again. Skills grant no access. Earlier versions stay in the history, so keep secrets out.";

struct Draft {
    from: Option<String>,
    text: String,
    conflict: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct EnabledHarness {
    id: String,
    name: String,
    kind: HarnessKind,
}

pub(super) fn enabled_harnesses(snapshot: &InstancesSnapshot) -> Vec<EnabledHarness> {
    let configs = snapshot.instances.iter().map(|instance| &instance.config);
    configs
        .filter(|config| config.enabled)
        .map(|config| EnabledHarness {
            id: config.id.clone(),
            name: config.name.clone(),
            kind: config.kind,
        })
        .collect()
}

pub(crate) struct Instructions {
    backend: Arc<dyn LeverBackend>,
    palette: UiPalette,
    project: Option<ProjectSummary>,
    library: Option<library::Library>,
    loaded: bool,
    open: Option<DefinitionPath>,
    field: Entity<TextareaState>,
    loaded_text: SharedString,
    drafts: BTreeMap<DefinitionPath, Draft>,
    draft_only: bool,
    saved: Option<Saved>,
    guidance: Option<Guidance>,
    versions: Versions,
    history_open: bool,
    versions_shown: usize,
    stale: bool,
    sources_for: Vec<EnabledHarness>,
    sources_ask: u64,
    conflict: bool,
    busy: Option<&'static str>,
    error: Option<String>,
    notice: Option<String>,
    generation: u64,
    focus: FocusPool<String>,
    revealed: bool,
    _changes: Subscription,
}

impl Instructions {
    pub(super) fn new(
        backend: Arc<dyn LeverBackend>,
        palette: UiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextareaState::new(window, cx).placeholder(EMPTY));
        let changes = cx.subscribe(&field, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
                cx.notify();
            }
        });
        Self {
            backend,
            palette,
            project: None,
            library: None,
            loaded: false,
            open: None,
            field,
            loaded_text: SharedString::default(),
            drafts: BTreeMap::new(),
            draft_only: false,
            saved: None,
            guidance: None,
            versions: Versions::default(),
            history_open: false,
            versions_shown: VERSIONS_AT_ONCE,
            stale: false,
            sources_for: Vec::new(),
            sources_ask: 0,
            conflict: false,
            busy: None,
            error: None,
            notice: None,
            generation: 0,
            focus: FocusPool::new(),
            revealed: false,
            _changes: changes,
        }
    }

    pub(super) fn set_palette(&mut self, palette: UiPalette, cx: &mut Context<Self>) {
        self.palette = palette;
        if let Some(library) = &self.library {
            library.path.update(cx, |field, cx| {
                field.set_palette(palette);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn text(&self, cx: &Context<Self>) -> SharedString {
        self.field.read(cx).value()
    }

    fn example(&self) -> Option<&'static str> {
        let path = self.open.as_ref()?;
        let collection = self.library.as_ref()?.collection;
        if path.kind() != collection.kind() || path.scope() != &DefinitionScope::Global {
            return None;
        }
        collection
            .examples()
            .iter()
            .find_map(|(name, text)| (*name == path.name()).then_some(*text))
    }

    fn saved_text(&self) -> String {
        self.saved.as_ref().map_or_else(
            || self.example().unwrap_or_default().to_owned(),
            |saved| saved.text.clone(),
        )
    }

    fn can_save(&self, cx: &gpui::App) -> bool {
        self.dirty(cx) || (self.loaded && self.saved.is_none() && self.example().is_some())
    }

    fn dirty(&self, cx: &gpui::App) -> bool {
        self.loaded && !self.draft_only && self.field.read(cx).value() != self.loaded_text
    }

    pub(super) fn has_unsaved(&self, cx: &gpui::App) -> bool {
        self.dirty(cx) || !self.drafts.is_empty()
    }

    pub(super) fn unsaved(&self, kind: DefinitionKind, cx: &gpui::App) -> bool {
        self.drafts.keys().any(|path| path.kind() == kind)
            || (self.open.as_ref().is_some_and(|path| path.kind() == kind) && self.dirty(cx))
    }

    pub(super) fn show(
        &mut self,
        project: Option<&ProjectSummary>,
        harnesses: Vec<EnabledHarness>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = match (&self.project, project) {
            (Some(shown), Some(next)) => shown.id == next.id && shown.primary == next.primary,
            (None, None) => true,
            _ => false,
        };
        if same {
            if self.stale && !self.draft_only {
                self.sources_for = harnesses;
                self.keep_draft(cx);
                self.reset(self.open.clone(), window, cx);
            } else if (self.stale || self.sources_for != harnesses) && self.guidance.is_some() && self.busy.is_none() {
                self.stale = false;
                self.sources_for = harnesses;
                self.read_sources(cx);
            }
            return;
        }
        self.keep_draft(cx);
        self.history_open = false;
        self.sources_for = harnesses;
        self.project = project.cloned();
        let file = project.and_then(|project| project_file(&project.id));
        self.reset(file, window, cx);
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    fn read_sources(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.as_ref().map(|project| project.id.clone()) else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        self.sources_ask += 1;
        let ask = self.sources_ask;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { backend.project_guidance(&project) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sources_answered(ask, read);
                cx.notify();
            });
        })
        .detach();
    }

    fn sources_answered(&mut self, ask: u64, read: Result<Guidance, BackendError>) {
        if ask == self.sources_ask {
            match read {
                Ok(guidance) => self.guidance = Some(guidance),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    fn keep_draft(&mut self, cx: &Context<Self>) {
        let Some(path) = self.open.clone() else { return };
        if self.dirty(cx) {
            let draft = Draft {
                from: self.saved.as_ref().map(|saved| saved.text.clone()),
                text: self.text(cx).to_string(),
                conflict: self.conflict,
            };
            self.drafts.insert(path, draft);
        }
    }

    fn select(&mut self, file: Option<DefinitionPath>) {
        self.generation = self.generation.wrapping_add(1);
        self.open = file;
        self.saved = None;
        self.sources_ask += 1;
        self.versions = Versions::default();
        self.versions_shown = VERSIONS_AT_ONCE;
        self.stale = false;
        self.conflict = false;
        self.busy = None;
        self.error = None;
        self.notice = None;
    }

    fn reset(&mut self, file: Option<DefinitionPath>, window: &mut Window, cx: &mut Context<Self>) {
        self.select(file);
        self.loaded = false;
        self.draft_only = false;
        self.guidance = None;
        self.fill("", window, cx);
        self.ask(Act::Load, window, cx);
    }

    fn open_draft(&mut self, path: DefinitionPath, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.drafts.get(&path).map(|draft| draft.text.clone()) else {
            return;
        };
        self.keep_draft(cx);
        self.select(Some(path));
        self.history_open = false;
        self.draft_only = true;
        self.loaded = true;
        self.fill(&text, window, cx);
        self.revealed = false;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn open_file(&mut self, path: DefinitionPath, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        if let Some(library) = &self.library {
            self.field.update(cx, |field, cx| {
                field.set_placeholder(library.collection.placeholder(), window, cx);
            });
        }
        self.reset(Some(path), window, cx);
        self.revealed = false;
        window.focus(&self.field.focus_handle(cx), cx);
    }

    fn fill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .update(cx, |field, cx| field.set_value(text.to_owned(), window, cx));
        self.loaded_text = self.field.read(cx).value();
    }

    fn ask(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = &self.open else {
            return;
        };
        if self.busy.is_some() || self.draft_only {
            return;
        }
        let ask = Ask {
            project: self.project.as_ref().map_or_default(|project| project.id.clone()),
            path: path.clone(),
            expected: self.saved.as_ref().map(|saved| saved.revision.clone()),
            act,
        };
        self.busy = Some(match ask.act {
            Act::Load | Act::Older(_) => "Loading…",
            Act::Save(_) => "Saving…",
            Act::Remove => "Removing…",
            Act::Recover(_) => "Restoring…",
        });
        self.error = None;
        self.notice = None;
        let generation = self.generation;
        let backend = Arc::clone(&self.backend);
        cx.spawn_in(window, async move |this, cx| {
            let (ask, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = ask.run(backend.as_ref());
                    (ask, result)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.generation == generation {
                    this.busy = None;
                    this.answered(&ask, result, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn accept(&mut self, loaded: Loaded) {
        self.saved = loaded.saved;
        self.guidance = loaded.guidance;
        self.loaded = true;
        self.sources_ask += 1;
        self.versions = loaded.versions;
    }

    fn answered(
        &mut self,
        ask: &Ask,
        result: Result<Answer, BackendError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Err(error) => self.error = Some(error.to_string()),
            Ok(Answer::Older(versions)) => {
                self.versions.list.extend(versions.list);
                self.versions.before = versions.before;
            }
            Ok(Answer::Conflict(loaded)) => {
                let text = self.text(cx);
                self.accept(*loaded);
                let saved = self.saved_text();
                self.fill(&saved, window, cx);
                self.conflict = matches!(ask.act, Act::Save(_));
                if self.conflict {
                    self.field.update(cx, |field, cx| field.set_value(text, window, cx));
                } else {
                    self.error = Some(if self.library.is_some() {
                        "This file changed elsewhere. The newer version is shown. Nothing was saved.".into()
                    } else {
                        NEWER_SHOWN.into()
                    });
                }
            }
            Ok(Answer::Loaded(loaded)) => {
                let written = match &ask.act {
                    Act::Save(text) => Some(text.clone()),
                    _ => None,
                };
                let typed_since = written.filter(|text| **text != *self.text(cx)).map(|_| self.text(cx));
                self.accept(*loaded);
                self.conflict = false;
                let saved = self.saved_text();
                self.fill(&saved, window, cx);
                if let Some(text) = typed_since {
                    self.field.update(cx, |field, cx| field.set_value(text, window, cx));
                }
                self.notice = match ask.act {
                    Act::Save(_) => Some("Saved.".into()),
                    Act::Remove if self.library.is_some() => {
                        Some("Removed. You can restore the file from History.".into())
                    }
                    Act::Remove if ask.path.kind() == DefinitionKind::Skill => {
                        Some("Removed. History can bring it back.".into())
                    }
                    Act::Remove => Some("Removed. History can bring them back.".into()),
                    Act::Recover(_) => Some("Restored.".into()),
                    Act::Load | Act::Older(_) => None,
                };
                if matches!(ask.act, Act::Load)
                    && let Some(draft) = self.drafts.remove(&ask.path)
                {
                    self.conflict =
                        draft.conflict || draft.from.as_deref() != self.saved.as_ref().map(|saved| saved.text.as_str());
                    self.field
                        .update(cx, |field, cx| field.set_value(draft.text, window, cx));
                }
            }
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if !self.can_save(cx) || self.busy.is_some() {
            return;
        }
        if text.trim().is_empty() {
            if self.library.is_some() {
                self.error = Some(if self.saved.is_some() {
                    "This file is empty. Discard your edits to use Remove. Nothing was saved.".into()
                } else {
                    "Enter a definition before saving, or discard your edits.".into()
                });
                cx.notify();
            } else if self.saved.is_some() {
                self.ask(Act::Remove, window, cx);
            } else {
                self.fill("", window, cx);
                cx.notify();
            }
        } else if text.len() > MAX_DEFINITION_BYTES {
            self.error = Some("Keep this file within 64 KiB. Nothing was saved.".into());
            cx.notify();
        } else {
            self.ask(Act::Save(text.to_string()), window, cx);
        }
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_only {
            if let Some(path) = &self.open {
                self.drafts.remove(path);
            }
            if let Some(own) = self.project.as_ref().and_then(|project| project_file(&project.id)) {
                self.open_file(own, window, cx);
            }
            return;
        }
        let saved = self.saved_text();
        self.fill(&saved, window, cx);
        self.error = None;
        self.conflict = false;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn handle(&mut self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.focus.handle(key.to_owned(), cx)
    }

    fn act<F>(cx: &Context<Self>, run: F) -> impl Fn(&mut Window, &mut gpui::App) + 'static
    where
        F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    {
        let entity = cx.entity().downgrade();
        move |window, cx| {
            let _ = entity.update(cx, |this, cx| run(this, window, cx));
        }
    }

    fn editor(&mut self, path: &DefinitionPath, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let palette = self.palette;
        let own = self.project.as_ref().and_then(|project| project_file(&project.id));
        let field_focus = self.field.focus_handle(cx);
        let focused = field_focus.is_focused(window);
        let reveal = focused && !std::mem::replace(&mut self.revealed, focused);
        let dirty = self.dirty(cx);
        let idle = self.busy.is_none() && self.loaded;
        let (noun, label) = match path.kind() {
            DefinitionKind::Role => ("role", format!("Role in {path}")),
            DefinitionKind::Team => ("team", format!("Team in {path}")),
            DefinitionKind::Skill => ("skill", format!("Skill in {path}")),
            _ => (
                "instructions",
                match &self.project {
                    Some(project) if own.as_ref() == Some(path) => format!("Instructions for {}", project.name),
                    _ => format!("Instructions in {path}"),
                },
            ),
        };
        let mut group = settings_group(palette).px(px(16.)).py(px(12.)).gap(px(10.));
        if self.library.is_none() && own.as_ref() != Some(path) {
            let focus = self.handle("instructions-back", cx);
            let label = scope_label(path, self.guidance.as_ref());
            group = group.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .child(div().text_size(palette.interface.px(TEXT_BODY)).child(label))
                            .child(mono_value(path.to_string(), palette)),
                    )
                    .child(ghost_action(
                        "instructions-back",
                        "Back to this project",
                        false,
                        true,
                        WidgetCtx::new(&focus, focus.is_focused(window), palette),
                        Self::act(cx, move |this, window, cx| {
                            if let Some(own) = own.clone() {
                                this.open_file(own, window, cx);
                            }
                        }),
                    )),
            );
        }
        group = group.child(
            div()
                .key_context("Instructions")
                .rounded(px(RADIUS_CONTROL))
                .border_2()
                .border_color(rgb(if focused { palette.focus } else { palette.line }))
                .when(focused, gpui::Styled::border_dashed)
                .bg(rgb(palette.canvas))
                .child(
                    Textarea::new(&self.field)
                        .aria_label(label)
                        .appearance(false)
                        .disabled(!idle)
                        .readonly(self.draft_only)
                        .h(palette.grow(168.))
                        .text_size(palette.interface.px(TEXT_BODY)),
                )
                .on_children_prepainted(move |children, window, _| {
                    if reveal && let Some(bounds) = children.last() {
                        reveal_on_focus(*bounds, window);
                    }
                }),
        );
        let mut actions = div().flex().flex_none().items_center().gap(px(8.));
        if dirty || self.draft_only {
            let focus = self.handle("instructions-discard", cx);
            actions = actions.child(ghost_action(
                "instructions-discard",
                "Discard",
                false,
                idle,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, Self::discard),
            ));
        } else if self.saved.is_some() {
            let focus = self.handle("instructions-remove", cx);
            actions = actions.child(named_action(
                "instructions-remove",
                "Remove",
                format!("Remove {noun}"),
                true,
                idle,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, |this, window, cx| {
                    this.ask(Act::Remove, window, cx);
                    window.focus(&this.field.focus_handle(cx), cx);
                }),
            ));
        }
        if !self.loaded && self.error.is_some() {
            let focus = self.handle("instructions-retry", cx);
            actions = actions.child(subtle_button(
                "instructions-retry",
                "Try again",
                false,
                false,
                self.busy.is_none(),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, |this, window, cx| this.ask(Act::Load, window, cx)),
            ));
        } else if !self.draft_only {
            let focus = self.handle("instructions-save", cx);
            actions = actions.child(
                subtle_button(
                    "instructions-save",
                    "Save",
                    true,
                    false,
                    idle && self.can_save(cx),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    Self::act(cx, Self::save),
                )
                .aria_label(format!("Save {noun}")),
            );
        }
        let conflict = self.conflict && dirty;
        let (text, color) = match (&self.error, self.busy, &self.notice) {
            (Some(error), ..) => (Some(error.clone()), palette.warning),
            _ if self.draft_only => (
                Some("Lever couldn’t read the saved skill. You can copy or discard this draft.".into()),
                palette.warning,
            ),
            (_, Some(busy), _) => (Some(busy.to_owned()), palette.muted),
            (_, _, Some(notice)) => (Some(notice.clone()), palette.muted),
            _ if conflict => (None, palette.muted),
            _ => (dirty.then(|| "Unsaved changes".to_owned()), palette.muted),
        };
        group.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(conflict.then(|| {
                            message(
                                "instructions-conflict",
                                if self.library.is_some() {
                                    "This file changed elsewhere. Discard to read it or save again to replace it."
                                        .into()
                                } else {
                                    CHANGED_ELSEWHERE.into()
                                },
                                palette.warning,
                                palette,
                            )
                        }))
                        .children(text.map(|text| message("instructions-status", text, color, palette))),
                )
                .child(actions),
        )
    }

    fn history(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let palette = self.palette;
        let idle = self.busy.is_none() && !self.dirty(cx);
        let mut group = settings_group(palette);
        if self.versions.list.is_empty() {
            return group.child(div().px(px(16.)).py(px(8.)).child(message(
                "instructions-no-history",
                "No earlier versions.".into(),
                palette.muted,
                palette,
            )));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs() as i64);
        let current = self.saved.is_some();
        let rows: Vec<_> = self
            .versions
            .list
            .iter()
            .take(self.versions_shown)
            .cloned()
            .enumerate()
            .collect();
        for (index, version) in rows {
            let change = match version.change {
                DefinitionChange::Created => "Created",
                DefinitionChange::Edited => "Edited",
                DefinitionChange::Removed => "Removed",
            };
            let age = when(now, version.time);
            let key = format!("instructions-restore-{index}");
            let control = if version.change == DefinitionChange::Removed {
                div().into_any_element()
            } else if index == 0 && current {
                mono_value("Current", palette).into_any_element()
            } else {
                let focus = self.handle(&key, cx);
                let revision = version.revision.clone();
                named_action(
                    key,
                    "Restore",
                    format!("Restore the version from {age}"),
                    false,
                    idle,
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    Self::act(cx, move |this, window, cx| {
                        this.ask(Act::Recover(revision.clone()), window, cx);
                        window.focus(&this.field.focus_handle(cx), cx);
                    }),
                )
                .into_any_element()
            };
            let short = version.revision.get(..8).unwrap_or(&version.revision).to_owned();
            group = group.child(settings_row(format!("{change} {age}"), Some(&short), control, palette));
        }
        let before = self.versions.before.clone();
        if self.versions.list.len() > self.versions_shown || before.is_some() {
            let focus = self.handle("instructions-older", cx);
            group = group.child(div().px(px(8.)).flex().child(ghost_action(
                "instructions-older",
                "Show older versions",
                false,
                self.busy.is_none(),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                Self::act(cx, move |this, window, cx| {
                    this.versions_shown += VERSIONS_AT_ONCE;
                    if this.versions.list.len() < this.versions_shown
                        && let Some(before) = before.clone()
                    {
                        this.ask(Act::Older(before), window, cx);
                    }
                    cx.notify();
                }),
            )));
        }
        group
    }

    fn also_applies(&mut self, path: &DefinitionPath, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let palette = self.palette;
        let (Some(guidance), Some(project)) = (&self.guidance, &self.project) else {
            return div();
        };
        let rows = sources(guidance, &project.primary, path, self.drafts.keys());
        let reasons = withheld(guidance);
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(section_title("Also applies here", palette));
        if rows.is_empty() {
            section = section.child(message(
                "instructions-alone",
                "Nothing else was found.".into(),
                palette.muted,
                palette,
            ));
        } else {
            let mut group = settings_group(palette);
            for (index, source) in rows.into_iter().enumerate() {
                let Some(opens) = source.opens else {
                    group = group.child(settings_row(source.title, Some(&source.detail), div(), palette));
                    continue;
                };
                let key = format!("instructions-source-{index}");
                let focus = self.handle(&key, cx);
                let (label, name) = match &opens {
                    Opens::Definition(path) => ("Open", format!("Open {path}")),
                    Opens::Draft(path) => ("Open draft", format!("Open draft for {path}")),
                    Opens::File(_) => ("Open", format!("Open {} in Editor", source.title)),
                };
                group = group.child(settings_row(
                    source.title,
                    Some(&source.detail),
                    named_action(
                        key,
                        label,
                        name,
                        false,
                        true,
                        WidgetCtx::new(&focus, focus.is_focused(window), palette),
                        Self::act(cx, move |this, window, cx| match &opens {
                            Opens::Definition(path) => this.open_file(path.clone(), window, cx),
                            Opens::Draft(path) => this.open_draft(path.clone(), window, cx),
                            Opens::File(file) => this.open_in_editor(file.clone(), cx),
                        }),
                    ),
                    palette,
                ));
            }
            section = section.child(group);
        }
        for (index, reason) in reasons.into_iter().enumerate() {
            section = section.child(
                message("instructions-withheld", reason, palette.muted, palette).id(("instructions-withheld", index)),
            );
        }
        section
    }

    fn open_in_editor(&mut self, file: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.open_file(&file) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error.to_string());
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

#[cfg(all(test, feature = "gallery"))]
mod tests {
    use super::*;
    use crate::backend::LiveEvent;
    use crate::gallery::{GalleryBackend, sample_project, state_for_scene};
    use crate::view::LeverSettingsView;
    use crowbar_protocol::lever::AgentHomeRequest;
    use gpui::{TestAppContext, VisualTestContext};

    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Arc<GalleryBackend>,
        async_channel::Sender<LiveEvent>,
        Entity<LeverSettingsView>,
        &mut VisualTestContext,
    ) {
        cx.update(gpui_component::init);
        let state = state_for_scene("project-instructions").unwrap_or_else(|error| panic!("{error}"));
        let (backend, providers) = GalleryBackend::for_scene("project-instructions");
        let backend = Arc::new(backend);
        let shared = Arc::clone(&backend);
        let (tx, rx) = async_channel::unbounded();
        let (view, window) = cx.add_window_view(|w, cx| {
            let view = LeverSettingsView::new(state, providers, shared, Some(rx), None, w, cx);
            crate::gallery_view(view, w, cx)
        });
        window.run_until_parked();
        (backend, tx, view, window)
    }

    #[gpui::test]
    fn an_older_answer_about_sources_never_replaces_what_a_save_showed(cx: &mut TestAppContext) {
        let (backend, _tx, view, window) = open(cx);
        let page = view.read_with(window, |view, _| view.instructions.clone());
        let older = backend.project_guidance("release").unwrap();
        let ask = page.update(window, |page, cx| {
            page.read_sources(cx);
            page.sources_ask
        });
        window.update(|window, cx| page.update(cx, |page, cx| page.ask(Act::Save("Mine.".into()), window, cx)));
        window.run_until_parked();
        let current = backend.project_guidance("release").unwrap();
        assert_ne!(older, current);
        page.update(window, |page, _| {
            page.sources_answered(ask, Ok(older));
            assert_eq!(page.guidance.as_ref(), Some(&current));
            page.sources_answered(ask, Err(BackendError::Transport("Late.".into())));
            assert_eq!(page.error, None);
        });
    }

    #[gpui::test(iterations = 8)]
    fn a_harness_changed_during_a_request_is_followed_once_the_request_ends(cx: &mut TestAppContext) {
        let (backend, tx, view, window) = open(cx);
        let page = view.read_with(window, |view, _| view.instructions.clone());
        let mut snapshot = view.read_with(window, |view, _| view.state.snapshot().clone());
        type Request = fn(&mut Instructions, &mut Window, &mut Context<Instructions>);
        let requests: [(&str, Request); 3] = [
            ("save", |page, window, cx| {
                page.field.update(cx, |field, cx| field.set_value("Mine.", window, cx));
                page.save(window, cx);
            }),
            ("remove", |page, window, cx| page.ask(Act::Remove, window, cx)),
            ("load", |page, window, cx| page.reset(page.open.clone(), window, cx)),
        ];
        for (name, request) in requests {
            *backend.saved_after_guidance.lock().unwrap() = Some(AgentHomeRequest::Edit {
                path: DefinitionPath::try_from(format!("global/instructions/{name}.md")).unwrap(),
                expected: None,
                text: "Order.".into(),
            });
            window.update(|window, cx| page.update(cx, |page, cx| request(page, window, cx)));
            let config = &mut snapshot.instances[0].config;
            config.enabled = !config.enabled;
            tx.try_send(LiveEvent::Instances(Box::new(snapshot.clone()))).unwrap();
            tx.try_send(LiveEvent::Projects(Ok(vec![sample_project()]))).unwrap();
            window.run_until_parked();
            let current = backend.project_guidance("release").unwrap();
            page.read_with(window, |page, _| {
                assert_eq!(page.guidance.as_ref(), Some(&current), "{name} {:?}", page.error);
            });
        }
    }
}
