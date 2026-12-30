use super::*;

impl Render for Instructions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_library(window, cx);
        let palette = self.palette;
        let Some(path) = self.open.clone() else {
            return self.library_list(window, cx);
        };
        let focus = self.handle("instructions-history", cx);
        let history_open = self.history_open;
        let (title, hint) = match &self.library {
            Some(library) => (library.collection.heading(), library.collection.hint()),
            None if path.kind() == DefinitionKind::Skill => ("Personal skill", SKILL_HINT),
            None => ("Instructions", HINT),
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_title(title, palette))
            .child(
                ghost_action(
                    "instructions-history",
                    if history_open { "Hide history" } else { "History" },
                    false,
                    self.loaded && !self.draft_only,
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    Self::act(cx, |this, _, cx| {
                        this.history_open = !this.history_open;
                        cx.notify();
                    }),
                )
                .aria_expanded(history_open),
            );
        let editor = self.editor(&path, window, cx);
        let history = history_open.then(|| self.history(window, cx));
        let also = self.also_applies(&path, window, cx);
        let back = self.library.is_some().then(|| self.library_back(&path, window, cx));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_action(cx.listener(|this, _: &SaveInstructions, window, cx| this.save(window, cx)))
            .child(header)
            .children(back)
            .child(editor)
            .children(history)
            .child(message("instructions-hint", hint.into(), palette.muted, palette))
            .child(also)
    }
}
