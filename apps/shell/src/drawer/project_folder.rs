use super::{AgentIntent, AgentSurface};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle, UiPalette};
use gpui::{App, AppContext, Context, Entity, Focusable, ScrollHandle, Subscription, Window, point, px};

pub(super) struct ProjectFolderInput {
    pub(super) remote: Entity<TextInput>,
    pub(super) destination: Entity<TextInput>,
    pub(super) review_scroll: ScrollHandle,
    _remote_sub: Subscription,
    _destination_sub: Subscription,
}

impl ProjectFolderInput {
    pub(super) fn new(palette: UiPalette, cx: &mut Context<AgentSurface>) -> Self {
        let field = |input: TextInput, label| {
            let mut input = input
                .with_aria_label(label)
                .with_style(TextInputStyle::Bare)
                .with_text_size(14.)
                .with_line_height(20.)
                .with_inner_height(24.)
                .with_inner_padding(4.)
                .with_submit_cancel_keys(false);
            input.set_palette(palette);
            input
        };
        let remote = cx.new(|cx| {
            field(
                TextInput::new_masked("https://example.org/team/book.git", 8192, cx),
                "Git remote",
            )
        });
        let destination = cx.new(|cx| field(TextInput::new("~/book", 8192, cx), "Destination folder"));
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
        let destination_sub = cx.subscribe(&destination, |this, field, event, cx| {
            if *event == TextInputEvent::Changed {
                let folder = field.read(cx).text().to_owned();
                this.update_project_field(AgentIntent::ProjectFolderChanged(folder), cx);
            }
        });
        Self {
            remote,
            destination,
            review_scroll: ScrollHandle::new(),
            _remote_sub: remote_sub,
            _destination_sub: destination_sub,
        }
    }

    pub(super) fn set_palette(&self, palette: UiPalette, cx: &mut App) {
        for input in [&self.remote, &self.destination] {
            input.update(cx, |input, _| input.set_palette(palette));
        }
    }

    pub(super) fn scroll_review(&self, key: &str) -> bool {
        let scroll = &self.review_scroll;
        let offset = scroll.offset().y;
        let max = scroll.max_offset().y;
        let line = px(18.);
        let page = (scroll.bounds().size.height - line).max(line);
        let next = match key {
            "home" => px(0.),
            "end" => -max,
            "up" => offset + line,
            "down" => offset - line,
            "pageup" => offset + page,
            "pagedown" => offset - page,
            _ => return false,
        };
        scroll.set_offset(point(px(0.), next.clamp(-max, px(0.))));
        true
    }

    pub(super) fn can_review(&self, window: &Window, cx: &App) -> bool {
        [&self.remote, &self.destination]
            .into_iter()
            .any(|input| input.focus_handle(cx).is_focused(window) && !input.read(cx).is_composing())
    }
}
