// SPDX-License-Identifier: MIT

mod render;
mod view;

use super::{Action, AppearancePaths, PICTURE_LIMIT, Studio, StudioControl as Control, WorkingTheme};
use crowbar_theme::artwork::{Composition, Generator, Level, Recipe};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use render::{Frame, Work};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Open,
    Back,
    Use,
    Another,
    Style(Generator),
    NextSeed,
    Composition,
    Contrast,
    Complexity,
    Palette,
}

impl Command {
    fn control(self) -> Control {
        Control::Artwork(self)
    }
}

fn step<T: Copy + Eq>(choices: &[T], current: T, forward: bool) -> T {
    let index = choices.iter().position(|&v| v == current).unwrap_or_default();
    let offset = if forward { 1 } else { choices.len() - 1 };
    choices[(index + offset) % choices.len()]
}

struct Session {
    replace: Option<usize>,
    can_add: bool,
    original: Recipe,
    palette: Recipe,
    working: Recipe,
    frame: Option<Frame>,
    failure: Option<String>,
    scroll: ScrollHandle,
    resume: Option<FocusHandle>,
}

impl Session {
    fn start(theme: &WorkingTheme) -> Self {
        let selected = theme
            .selected()
            .and_then(|i| theme.pictures()[i].recipe().map(|r| (i, r)));
        let settings = selected.map_or_default(|(_, r)| r.settings);
        let palette = Recipe::new(settings, &theme.colors());
        let original = selected.map_or(palette, |(_, r)| r);
        Self {
            can_add: theme.pictures().len() < PICTURE_LIMIT,
            replace: selected.map(|(i, _)| i),
            original,
            palette,
            working: original,
            frame: None,
            failure: None,
            scroll: ScrollHandle::new(),
            resume: None,
        }
    }

    fn style(&self) -> Command {
        Command::Style(self.working.settings.generator)
    }

    fn uses_palette(&self) -> bool {
        let mut palette = self.palette;
        palette.settings = self.working.settings;
        self.working == palette
    }

    fn change(&mut self, command: Command, forward: bool) {
        let settings = &mut self.working.settings;
        match command {
            Command::Style(generator) => settings.generator = generator,
            Command::Composition => settings.composition = step(&Composition::ALL, settings.composition, forward),
            Command::Contrast => settings.contrast = step(&Level::ALL, settings.contrast, forward),
            Command::Complexity => settings.complexity = step(&Level::ALL, settings.complexity, forward),
            Command::Palette => {
                let settings = self.working.settings;
                self.working = if self.uses_palette() {
                    self.original
                } else {
                    self.palette
                };
                self.working.settings = settings;
            }
            _ => (),
        }
        self.failure = None;
    }
}

pub(super) struct Workspace {
    session: Option<Session>,
    running: Option<Work>,
    seed: Entity<InputState>,
    _subscription: Subscription,
}

impl Workspace {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let seed = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Seed")
                .validate(|text, _| text.len() <= 64)
        });
        let subscription = cx.subscribe_in(&seed, w, |s, _, event, w, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(session) = &mut s.art.session
            {
                session.failure = None;
                s.art.request(w, cx);
                cx.notify();
            }
        });
        Self {
            session: None,
            running: None,
            seed,
            _subscription: subscription,
        }
    }

    pub(super) fn open(&self) -> bool {
        self.session.is_some()
    }

    pub(super) fn preview(&self) -> Option<&crowbar_actions::appearance::library::WallpaperStudy> {
        let session = self.session.as_ref()?;
        let frame = self.frame()?;
        (session.replace.is_none() || frame.study.recipe() != session.original).then_some(&frame.study)
    }

    fn frame(&self) -> Option<&Frame> {
        self.session.as_ref()?.frame.as_ref()
    }

    fn requested(&self, cx: &App) -> Option<Recipe> {
        let mut recipe = self.session.as_ref()?.working;
        let text = self.seed.read(cx).value();
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        recipe.settings.seed = text.parse().ok()?;
        Some(recipe)
    }

    pub(super) fn pending(&self, cx: &App) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| self.requested(cx) != Some(s.original))
    }

    pub(super) fn remember_focus(&mut self, w: &Window, cx: &App) {
        if let Some(session) = &mut self.session
            && session.resume.is_none()
        {
            session.resume = w.focused(cx);
        }
    }

    pub(super) fn resume(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        if let Some(session) = &mut self.session {
            session
                .resume
                .take()
                .unwrap_or_else(|| self.seed.read(cx).focus_handle(cx))
                .focus(w, cx);
        }
    }

    fn ready(&self, cx: &App) -> Option<&Frame> {
        let session = self.session.as_ref()?;
        let frame = self.frame()?;
        let recipe = self.requested(cx)?;
        (frame.study.recipe() == recipe && (session.replace.is_none() || recipe != session.original)).then_some(frame)
    }

    fn close(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        if let Some(frame) = self.session.take().and_then(|s| s.frame) {
            frame.release(w);
        }
        self.request(w, cx);
    }

    pub(super) fn key(
        &self,
        event: &KeyDownEvent,
        controls: &crowbar_ui::FocusPool<Control>,
        w: &Window,
    ) -> Option<(Command, bool)> {
        let session = self.session.as_ref()?;
        let key = &event.keystroke;
        if key.modifiers.modified() {
            return None;
        }
        let forward = match key.key.as_str() {
            "left" | "up" => false,
            "right" | "down" => true,
            _ => return None,
        };
        let focused = |command: Command| controls.get(&command.control()).is_some_and(|h| h.is_focused(w));
        let command = if focused(session.style()) {
            Command::Style(step(&Generator::ALL, session.working.settings.generator, forward))
        } else {
            [Command::Composition, Command::Contrast, Command::Complexity]
                .into_iter()
                .find(|&cmd| focused(cmd))?
        };
        Some((command, forward))
    }

    fn request(&mut self, w: &mut Window, cx: &mut Context<Studio>) {
        let requested = self.requested(cx);
        if let Some(work) = &self.running {
            work.keep_only(requested);
            return;
        }
        let Some(recipe) = requested else { return };
        if self.frame().is_some_and(|f| f.study.recipe() == recipe) {
            return;
        }
        let (work, task) = Work::start(recipe, cx);
        self.running = Some(work);
        cx.spawn_in(w, async move |entity, cx| {
            let result = task.await;
            let _ = entity.update_in(cx, |s, w, cx| {
                let art = &mut s.art;
                let Some(work) = art.running.take() else { return };
                if work.cancelled() || Some(recipe) != art.requested(cx) {
                    art.request(w, cx);
                } else if let Some(session) = &mut art.session {
                    if let Some(frame) = result {
                        if let Some(previous) = session.frame.replace(frame) {
                            previous.release(w);
                        }
                    } else {
                        session.failure = Some("Could not draw this wallpaper. Try another setting.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn page(&self, event: &KeyDownEvent) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| crowbar_ui::scroll::page(&s.scroll, event))
    }

    pub(super) fn command(
        &mut self,
        command: Command,
        forward: bool,
        theme: &mut WorkingTheme,
        paths: &AppearancePaths,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Option<Outcome> {
        let focus = match command {
            Command::Open if !self.open() => {
                let session = Session::start(theme);
                if session.replace.is_none() && !session.can_add {
                    return None;
                }
                let seed = session.original.settings.seed;
                let focus = session.style();
                self.seed
                    .update(cx, |field, cx| field.set_value(seed.to_string(), w, cx));
                self.session = Some(session);
                focus
            }
            Command::Open => return None,
            _ if !self.open() => return None,
            Command::Back => {
                self.close(w, cx);
                return Some(Outcome::Focus(Command::Open));
            }
            Command::Use | Command::Another => return self.accept(theme, command == Command::Another, paths, w, cx),
            Command::NextSeed => {
                let next = self.requested(cx).map_or(0, |r| r.settings.seed.wrapping_add(1));
                self.seed
                    .update(cx, |field, cx| field.set_value(next.to_string(), w, cx));
                command
            }
            _ => {
                self.session.as_mut()?.change(command, forward);
                command
            }
        };
        self.request(w, cx);
        Some(Outcome::Focus(focus))
    }

    fn accept(
        &mut self,
        theme: &mut WorkingTheme,
        another: bool,
        paths: &AppearancePaths,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Option<Outcome> {
        let frame = self.ready(cx)?;
        let session = self.session.as_ref()?;
        let replace = if another {
            if session.replace.is_none() || !session.can_add {
                return None;
            }
            None
        } else {
            session.replace
        };
        if let Err(error) = theme.use_wallpaper(paths, &frame.study, replace) {
            self.session.as_mut()?.failure = Some(error.message);
            cx.notify();
            return None;
        }
        let tile = frame.tile.clone();
        self.close(w, cx);
        Some(Outcome::Accepted { replace, tile })
    }
}

pub(super) enum Outcome {
    Focus(Command),
    Accepted {
        replace: Option<usize>,
        tile: Arc<RenderImage>,
    },
}
