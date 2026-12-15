// SPDX-License-Identifier: MIT

use crate::{
    Settings,
    async_state::AsyncState,
    pages::{
        PageId, choices,
        common::{tab_focus, toggled},
    },
    theme::Palette,
};
use crowbar_actions::{
    spelling::{self, Spelling, SpellingPaths, SpellingSetArgs},
    watch::SpellingWatcher,
};
use crowbar_ui::{TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};

const LABEL: &str = "Check spelling as I type";

pub(super) struct SpellingControl {
    paths: SpellingPaths,
    focus: FocusHandle,
    probe: fn() -> bool,
    pub(super) state: AsyncState<Spelling>,
    available: bool,
    refresh_again: bool,
}

impl SpellingControl {
    pub(super) fn new(paths: SpellingPaths, watch: bool, probe: fn() -> bool, cx: &mut Context<Settings>) -> Self {
        if watch {
            Self::watch(paths.clone(), cx);
        }
        Self {
            paths,
            focus: tab_focus(cx),
            probe,
            state: AsyncState::new(),
            available: false,
            refresh_again: false,
        }
    }

    fn watch(paths: SpellingPaths, cx: &mut Context<Settings>) {
        let (tx, rx) = async_channel::bounded(1);
        let subscribe = cx
            .background_executor()
            .spawn(async move { SpellingWatcher::spawn_with(paths, move |_| tx.force_send(()).is_ok()) });
        cx.spawn(async move |this, cx| {
            let Ok(handle) = subscribe.await else { return };
            if this
                .update(cx, |_, cx| cx.on_release(move |_, _| drop(handle)).detach())
                .is_err()
            {
                return;
            }
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.page == PageId::Input {
                            this.pages.input.spelling.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Settings>) {
        if !self.state.begin_refresh() {
            self.refresh_again = true;
        } else {
            self.run(None, cx);
        }
    }

    fn run(&mut self, change: Option<bool>, cx: &mut Context<Settings>) {
        let paths = self.paths.clone();
        let probe = self.probe;
        let task = cx.background_executor().spawn(async move {
            let failed = change.is_some_and(|enabled| spelling::set(&paths, &SpellingSetArgs { enabled }).is_err());
            let saved = spelling::get(&paths).ok();
            (saved, failed, probe())
        });
        cx.spawn(async move |this, cx| {
            let (saved, failed, available) = task.await;
            let _ = this.update(cx, |this, cx| {
                let control = &mut this.pages.input.spelling;
                let state = &mut control.state;
                control.available = available;
                if state.busy {
                    if let Some(value) = saved
                        && !failed
                    {
                        state.finish_mutation_ok(value, "");
                    } else {
                        if let Some(value) = saved {
                            state.sync_value(value);
                        }
                        state.finish_mutation_err("Could not save the spelling setting. Try again.", "");
                    }
                } else if let Some(value) = saved {
                    state.finish_ready(value);
                } else {
                    state.finish_unavailable("Spelling settings unavailable. Choose Refresh to try again.");
                }
                if std::mem::take(&mut control.refresh_again) {
                    control.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let Some(&Spelling { enabled: on }) = self.state.value() else {
            return super::message_card(
                p,
                self.state
                    .unavailable()
                    .unwrap_or("Reading spelling settings…")
                    .to_owned(),
            );
        };
        let detail = self
            .state
            .error()
            .unwrap_or(if !self.available {
                "The US English dictionary is unavailable. Choose Refresh to try again."
            } else {
                "Check US English offline in writing fields. Your saved words stay when checking is off."
            })
            .to_owned();
        let row = choices::control(&self.focus, p, window, self.state.can_refresh())
            .role(Role::Switch)
            .aria_label(LABEL)
            .aria_toggled(toggled(on))
            .aria_description(detail.clone())
            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(LABEL))
            .when(!choices::stacked(window), |d| {
                d.child(div().text_color(rgb(p.muted)).child(if on { "On" } else { "Off" }))
            })
            .child(toggle_pill(on, p));
        card(p)
            .p_2()
            .gap(px(2.))
            .child(choices::activate(row, self.state.can_refresh(), cx, |this, w, cx| {
                let page = &mut this.pages.input;
                let control = &mut page.spelling;
                if let Some(&Spelling { enabled: on }) = control.state.value()
                    && control.state.begin_mutation("")
                {
                    page.choices.hide();
                    w.focus(&control.focus, cx);
                    this.navigation.reveal = true;
                    control.run(Some(!on), cx);
                }
            }))
            .child(
                div()
                    .px(px(9.))
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(detail),
            )
    }
}
