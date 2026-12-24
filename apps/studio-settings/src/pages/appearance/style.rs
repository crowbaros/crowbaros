// SPDX-License-Identifier: MIT
//! Desktop-wide style, fonts, text size, icons, cursors and motion.

mod desktop;
mod editor;
mod icons;
mod motion;
mod typography;

use super::{AppearanceState, Tools, edit};
use crate::{
    Settings,
    pages::{
        choices::{Choices, Field, Rows},
        common::{tab_focus, toggled},
    },
};
use crowbar_actions::fulcrum::FulcrumBridge;
use editor::Editor;
use gpui::{Context, Div, FocusHandle, RenderImage, ScrollHandle, Stateful, Window};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Desktop,
    Typography,
    Icons,
    Cursor,
}

pub(super) struct Controls {
    choices: Choices,
    desktop: desktop::Controls,
    typography: typography::Controls,
    icons: icons::Controls,
    motion: FocusHandle,
    bridge: Arc<dyn FulcrumBridge>,
}

fn controls(this: &mut Settings) -> &mut Controls {
    &mut this.pages.appearance.style
}

impl Controls {
    pub(super) fn new(bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            choices: Choices::default(),
            desktop: desktop::Controls::new(cx),
            typography: typography::Controls::new(cx),
            icons: icons::Controls::new(cx),
            motion: tab_focus(cx),
            bridge,
        }
    }

    pub(super) fn open(&mut self, section: Section, window: &mut Window, cx: &mut Context<Settings>) {
        self.choices.hide();
        match section {
            Section::Desktop => self.desktop.focus(window, cx),
            Section::Typography => self.typography.focus(window, cx),
            Section::Icons | Section::Cursor => {
                self.icons.open(section == Section::Cursor, window, cx);
            }
        }
    }

    pub(super) fn check_cursor(&mut self, cx: &mut Context<Settings>) {
        self.icons.check_cursor(self.bridge.clone(), cx);
    }

    pub(super) fn hide_choices(&mut self) {
        self.choices.hide();
    }

    pub(super) fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx)
    }

    pub(super) fn step_back(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.choices.close(window, cx) || self.desktop.collapse(window, cx)
    }

    pub(super) fn prepare(&mut self, state: &AppearanceState, window: &mut Window, cx: &mut Context<Settings>) {
        self.choices.prepare(window);
        self.typography.prepare(state, window, cx);
    }

    pub(super) fn render(
        &self,
        section: Section,
        state: &AppearanceState,
        image: Option<Arc<RenderImage>>,
        (scroll, reader): (&ScrollHandle, &FocusHandle),
        tools: &Tools<'_, '_>,
    ) -> Div {
        let editable = state.editable();
        let editor = Editor {
            state,
            tools,
            reader,
            editable,
            rows: self
                .choices
                .rows(
                    |this| &mut controls(this).choices,
                    editable,
                    tools.palette,
                    tools.window,
                    tools.cx,
                )
                .within(scroll, reader),
        };
        match section {
            Section::Desktop => self.desktop.render(&editor, image),
            Section::Typography => self.typography.render(&editor),
            Section::Icons | Section::Cursor => self.icons.render(&editor),
        }
    }

    pub(super) fn motion(&self, state: &AppearanceState, tools: &Tools<'_, '_>) -> Stateful<Div> {
        motion::switch(&self.motion, state, tools)
    }
}
