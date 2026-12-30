use super::goals::GoalForm;
use super::notes::NoteForm;
use super::{AgentIntent, AgentSurface, PROJECT_NAME_FIELD};
use crate::composer::Composer;
use crate::theme::Palette;
use crowbar_fs::new_folder::PROJECTS_PLACE;
use crowbar_ui::{TextInput, TextInputEvent};
use gpui::{App, AppContext, Context, Entity, FocusHandle, Focusable, Pixels, ScrollHandle, Subscription, Window};

pub(super) struct ProjectFolderInput {
    pub(super) remote: Entity<TextInput>,
    pub(super) parent: Entity<TextInput>,
    pub(super) review_scroll: ScrollHandle,
    pub(super) branches: FocusHandle,
    pub(super) recovery_points: FocusHandle,
    pub(super) work_place: FocusHandle,
    pub(super) work_place_focused: bool,
    pub(super) goals: GoalForm,
    pub(super) note: NoteForm,
    pub(super) linked: Entity<Composer>,
    _linked_sub: Subscription,
    _remote_sub: Subscription,
    _parent_sub: Subscription,
}

impl ProjectFolderInput {
    pub(super) fn new(palette: Palette, cx: &mut Context<AgentSurface>) -> Self {
        let ui_palette = palette.to_ui_palette();
        let field = |input: TextInput, label| {
            PROJECT_NAME_FIELD.fit(input.with_aria_label(label).with_submit_cancel_keys(false), ui_palette)
        };
        let remote = cx.new(|cx| {
            field(
                TextInput::new_masked("https://example.org/team/book.git", 8192, cx),
                "Git remote",
            )
        });
        let parent = cx.new(|cx| field(TextInput::new(PROJECTS_PLACE, 8192, cx), "Parent folder"));
        let remote_sub = cx.subscribe(&remote, |this, field, event, cx| {
            if *event == TextInputEvent::Changed {
                let remote = field.update(cx, |input, cx| {
                    let valid = crowbar_actions::git::repository_name(input.text()).is_ok();
                    if input.is_masked() == valid {
                        input.set_masked(!valid, cx);
                    }
                    if valid { input.text().to_owned() } else { String::new() }
                });
                this.update_project_field(AgentIntent::ProjectRemoteChanged(remote), cx);
            }
        });
        let parent_sub = cx.subscribe(&parent, |this, field, event, cx| {
            if *event == TextInputEvent::Changed {
                let place = field.read(cx).text().to_owned();
                this.update_project_field(AgentIntent::ProjectPlaceChanged(place), cx);
            }
        });
        let review_scroll = ScrollHandle::new();
        let linked = cx.new(|cx| {
            let mut field = Composer::for_note(
                "Message for the owning machine",
                "Write a message",
                16 * 1024,
                review_scroll.clone(),
                cx,
            );
            field.palette = palette;
            field
        });
        let linked_sub = cx.observe(&linked, |this, _, cx| this.linked_typed(cx));
        Self {
            remote,
            parent,
            linked,
            _linked_sub: linked_sub,
            goals: GoalForm::new(palette, review_scroll.clone(), cx),
            note: NoteForm::new(palette, review_scroll.clone(), AgentSurface::note_typed, cx),
            review_scroll,
            branches: cx.focus_handle().tab_stop(true),
            recovery_points: cx.focus_handle().tab_stop(true),
            work_place: cx.focus_handle(),
            work_place_focused: false,
            _remote_sub: remote_sub,
            _parent_sub: parent_sub,
        }
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for input in [&self.remote, &self.parent] {
            input.update(cx, |input, _| input.set_palette(palette.to_ui_palette()));
        }
        self.goals.set_palette(palette, cx);
        self.note.set_palette(palette, cx);
        self.linked.update(cx, |field, _| field.palette = palette);
    }

    pub(super) fn scroll_review(&self, key: &str, line: Pixels) -> bool {
        super::reading::scroll_by_key(&self.review_scroll, key, line)
    }

    pub(super) fn can_review(&self, name: &Entity<TextInput>, window: &Window, cx: &App) -> bool {
        [&self.remote, &self.parent, name]
            .into_iter()
            .any(|input| input.focus_handle(cx).is_focused(window) && !input.read(cx).is_composing())
    }
}
