// SPDX-License-Identifier: MIT

use super::{Dictionary, SaveError};
use crate::{TextBuffer, UiPalette};
use crowbar_protocol::launcher::SpellingEdit;
use crowbar_spelling::{Check, IgnoredWords};
use gpui::{prelude::*, *};
use std::{ops::Range, rc::Rc};

mod panel;

/// Editing commands available for the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Editing {
    pub can_cut: bool,
    pub can_copy: bool,
    pub can_paste: bool,
    pub can_select_all: bool,
}

fn text_offered(types: Option<Vec<String>>, fallback: impl FnOnce() -> bool) -> bool {
    types.map_or_else(fallback, |offers| {
        offers
            .iter()
            .any(|mime| matches!(mime.as_str(), "text/plain;charset=utf-8" | "UTF8_STRING"))
    })
}

impl Editing {
    /// Check for text GPUI can paste without transferring the Wayland selection.
    pub fn can_paste_text(cx: &App) -> bool {
        text_offered(cx.clipboard_mime_types(), || {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|s| !s.is_empty())
        })
    }

    pub fn for_buffer(state: &TextBuffer, can_paste: bool) -> Self {
        let selection = !state.selected_range().is_empty() && !state.is_sensitive();
        Self {
            can_cut: selection,
            can_copy: selection,
            can_paste,
            can_select_all: !state.is_empty(),
        }
    }
}

/// A pointer must hit a glyph. A caret may also follow the last letter.
#[derive(Clone, Copy)]
pub enum WordAt {
    Caret(usize),
    Character(usize),
}

impl WordAt {
    pub fn matches(self, range: &Range<usize>) -> bool {
        match self {
            Self::Caret(at) => range.start <= at && at <= range.end,
            Self::Character(at) => range.contains(&at),
        }
    }
}

/// A complete eligible word and its byte range in the field.
pub struct Word {
    pub range: Range<usize>,
    pub text: String,
}

/// The field applies a replacement only if the same word still occupies the requested range.
pub enum EditAction {
    Replace(Word, String),
    Ignore,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// A field keeps the menu with the edit it belongs to and drops it on any change.
pub trait MenuHost: Sized + 'static {
    fn edit_menu(&mut self) -> Option<&mut EditMenu>;
    fn dismiss_edit_menu(&mut self);
    fn apply_edit(&mut self, action: EditAction, window: &mut Window, cx: &mut Context<Self>);
}

#[derive(Clone, PartialEq, Eq)]
enum Choice {
    Replace(String),
    Ignore,
    Add,
    Remove,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

struct Item {
    choice: Choice,
    enabled: bool,
}

impl Item {
    fn enabled(choice: Choice) -> Self {
        Self { choice, enabled: true }
    }
}

struct Target {
    word: Word,
    dictionary: Dictionary,
    ignored: IgnoredWords,
}

struct Options {
    target: Target,
    items: Vec<Item>,
}

/// The shared editing menu for prose fields. Suggestions are computed only when requested.
pub struct EditMenu {
    anchor: Point<Pixels>,
    items: Vec<Item>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    identity: Rc<()>,
    target: Option<Target>,
    lookup: Option<Task<()>>,
    saving: bool,
    failed: bool,
}

impl EditMenu {
    pub fn new(anchor: Point<Pixels>, editing: Editing, cx: &mut App) -> Self {
        bind(cx);
        let items: Vec<_> = [
            (Choice::Cut, editing.can_cut),
            (Choice::Copy, editing.can_copy),
            (Choice::Paste, editing.can_paste),
            (Choice::SelectAll, editing.can_select_all),
        ]
        .into_iter()
        .map(|(choice, enabled)| Item { choice, enabled })
        .collect();
        Self {
            anchor,
            selected: items.iter().position(|item| item.enabled),
            items,
            scroll: ScrollHandle::new(),
            identity: Rc::default(),
            target: None,
            lookup: None,
            saving: false,
            failed: false,
        }
    }

    /// Hold the default choice until the field knows whether the menu has spelling actions.
    pub fn set_word_pending(&mut self, pending: bool) {
        if pending {
            self.selected = None;
        } else if self.selected.is_none() {
            self.selected = self.items.iter().position(|item| item.enabled);
        }
    }

    /// Locate the word on a worker, then rank only replacements that fit the field's limit.
    pub fn lookup<T: MenuHost>(
        &mut self,
        ignored: IgnoredWords,
        space: usize,
        locate: impl FnOnce() -> Option<Word> + Send + 'static,
        cx: &mut Context<T>,
    ) {
        let Some(dictionary) = Dictionary::current(cx) else {
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let word = locate()?;
            let checker = dictionary.checker().ok()?;
            let mut items = Vec::new();
            match checker.check(&word.text) {
                Check::Misspelled if !ignored.contains(&word.text) => {
                    let limit = space.saturating_add(word.range.len());
                    for correction in checker.suggestions(&word.text) {
                        if correction.len() <= limit {
                            items.push(Item::enabled(Choice::Replace(correction)));
                        }
                    }
                    items.push(Item::enabled(Choice::Ignore));
                    items.push(Item::enabled(Choice::Add));
                }
                Check::Learned => items.push(Item::enabled(Choice::Remove)),
                _ => return None,
            }
            Some(Options {
                target: Target {
                    word,
                    dictionary,
                    ignored,
                },
                items,
            })
        });
        let id = self.identity.clone();
        self.set_word_pending(true);
        self.lookup = Some(cx.spawn(async move |this, cx| {
            let options = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(menu) = this.edit_menu().filter(|m| Rc::ptr_eq(&id, &m.identity)) else {
                    return;
                };
                menu.lookup = None;
                if let Some(options) = options.filter(|opts| opts.target.dictionary.is_current()) {
                    menu.target = Some(options.target);
                    menu.selected = menu.selected.map(|index| index + options.items.len());
                    menu.items.splice(0..0, options.items);
                }
                menu.set_word_pending(false);
                if let Some(index) = menu.selected {
                    menu.scroll.scroll_to_item(index);
                }
                cx.notify();
            });
        }));
    }

    fn step(&mut self, down: bool) {
        let count = self.items.len();
        let mut index = self.selected.unwrap_or(if down { count - 1 } else { 0 });
        for _ in 0..count {
            index = if down {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            };
            if self.items[index].enabled {
                self.selected = Some(index);
                self.scroll.scroll_to_item(index);
                break;
            }
        }
    }

    fn pick<T: MenuHost>(host: &mut T, choice: Choice, window: &mut Window, cx: &mut Context<T>) {
        let Some(menu) = host.edit_menu() else { return };
        if menu.saving || !menu.items.iter().any(|item| item.enabled && item.choice == choice) {
            return;
        }
        if let Choice::Add | Choice::Remove = choice {
            let Some(target) = &menu.target else { return };
            let word = target.word.text.clone();
            let edit = if choice == Choice::Add {
                SpellingEdit::Add(word)
            } else {
                SpellingEdit::Remove(word)
            };
            menu.saving = true;
            menu.failed = false;
            let id = menu.identity.clone();
            let save = target.dictionary.change(edit, cx);
            cx.spawn(async move |this, cx| {
                let result = save.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(menu) = this.edit_menu().filter(|m| Rc::ptr_eq(&id, &m.identity)) {
                        if result == Err(SaveError::Failed) {
                            menu.saving = false;
                            menu.failed = true;
                        } else {
                            this.dismiss_edit_menu();
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let target = menu.target.take().filter(|t| t.dictionary.is_current());
        host.dismiss_edit_menu();
        cx.notify();
        let action = match choice {
            Choice::Cut => EditAction::Cut,
            Choice::Copy => EditAction::Copy,
            Choice::Paste => EditAction::Paste,
            Choice::SelectAll => EditAction::SelectAll,
            Choice::Replace(text) => {
                let Some(target) = target else { return };
                EditAction::Replace(target.word, text)
            }
            Choice::Ignore => {
                let Some(target) = target else { return };
                target.ignored.ignore(&target.word.text);
                EditAction::Ignore
            }
            Choice::Add | Choice::Remove => return,
        };
        host.apply_edit(action, window, cx);
    }

    pub fn confirm<T: MenuHost>(host: &mut T, window: &mut Window, cx: &mut Context<T>) {
        if let Some(menu) = host.edit_menu()
            && let Some(index) = menu.selected
        {
            let choice = menu.items[index].choice.clone();
            Self::pick(host, choice, window, cx);
        }
    }

    pub fn overlay<T: MenuHost>(&self, owner: &Entity<T>, p: UiPalette, window: &Window) -> Deferred {
        panel::render(self, owner, p, window)
    }
}

actions!(writing_menu, [Next, Previous, Choose, Dismiss]);

struct Bound;
impl Global for Bound {}

fn bind(cx: &mut App) {
    if !cx.has_global::<Bound>() {
        cx.set_global(Bound);
        cx.bind_keys(["WritingMenu", "WritingMenu > Input"].into_iter().flat_map(|context| {
            [
                KeyBinding::new("up", Previous, Some(context)),
                KeyBinding::new("down", Next, Some(context)),
                KeyBinding::new("enter", Choose, Some(context)),
                KeyBinding::new("shift-enter", Choose, Some(context)),
                KeyBinding::new("ctrl-enter", Choose, Some(context)),
                KeyBinding::new("escape", Dismiss, Some(context)),
                KeyBinding::new("tab", Dismiss, Some(context)),
            ]
        }));
    }
}

/// Route keys in the `WritingMenu` context before the field or its containing form.
pub fn menu_keys<T: MenuHost, E: InteractiveElement>(element: E, cx: &mut Context<T>) -> E {
    element
        .on_action(cx.listener(|host, _: &Previous, _, cx| {
            if let Some(menu) = host.edit_menu() {
                menu.step(false);
                cx.notify();
            }
        }))
        .on_action(cx.listener(|host, _: &Next, _, cx| {
            if let Some(menu) = host.edit_menu() {
                menu.step(true);
                cx.notify();
            }
        }))
        .on_action(cx.listener(|host, _: &Choose, w, cx| EditMenu::confirm(host, w, cx)))
        .on_action(cx.listener(|host, _: &Dismiss, _, cx| {
            host.dismiss_edit_menu();
            cx.notify();
        }))
}
