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

/// A row of an app's own. Choosing it closes the menu and dispatches the action from the focused element.
pub struct MenuCommand {
    label: &'static str,
    shortcut: &'static str,
    enabled: bool,
    action: Box<dyn Action>,
}

impl MenuCommand {
    /// `shortcut` is shown beside the label, as in `Ctrl+Shift+A`. Leave it empty for a key the menu itself uses.
    pub fn new(label: &'static str, shortcut: &'static str, enabled: bool, action: impl Action) -> Self {
        Self {
            label,
            shortcut,
            enabled,
            action: Box::new(action),
        }
    }
}

/// A field keeps the menu with the edit it belongs to and drops it on any change.
pub trait MenuHost: Sized + 'static {
    fn edit_menu(&mut self) -> Option<&mut EditMenu>;
    fn dismiss_edit_menu(&mut self);
    /// Edit the field. A host that opens only [`EditMenu::of_commands`] never gets one.
    fn apply_edit(&mut self, _action: EditAction, _window: &mut Window, _cx: &mut Context<Self>) {}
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
    Command(usize),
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

/// The shared menu for text and for what a view shows. Suggestions are computed only when requested.
pub struct EditMenu {
    name: &'static str,
    anchor: Point<Pixels>,
    items: Vec<Item>,
    commands: Vec<MenuCommand>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    identity: Rc<()>,
    target: Option<Target>,
    lookup: Option<Task<()>>,
    word_pending: bool,
    saving: bool,
    failed: bool,
}

impl EditMenu {
    pub fn new(anchor: Point<Pixels>, editing: Editing, cx: &mut App) -> Self {
        let items = [
            (Choice::Cut, editing.can_cut),
            (Choice::Copy, editing.can_copy),
            (Choice::Paste, editing.can_paste),
            (Choice::SelectAll, editing.can_select_all),
        ]
        .into_iter()
        .map(|(choice, enabled)| Item { choice, enabled })
        .collect();
        Self::with_items("Text editing", anchor, items, cx)
    }

    /// Open on something other than editable text, with nothing but the app's commands.
    pub fn of_commands(
        name: &'static str,
        anchor: Point<Pixels>,
        commands: impl IntoIterator<Item = MenuCommand>,
        cx: &mut App,
    ) -> Self {
        commands
            .into_iter()
            .fold(Self::with_items(name, anchor, Vec::new(), cx), Self::command)
    }

    /// Add an app's own command below the other choices.
    pub fn command(mut self, command: MenuCommand) -> Self {
        self.push(command);
        self.mark_enabled();
        self
    }

    /// Replace the app's own commands with those for what the view holds now. The marked row stays marked while it
    /// can be chosen.
    pub fn follow(&mut self, commands: impl IntoIterator<Item = MenuCommand>) {
        let first = self.items.len() - self.commands.len();
        let marked = self
            .selected
            .and_then(|index| index.checked_sub(first))
            .map(|index| self.commands[index].action.boxed_clone());
        self.items.truncate(first);
        self.commands.clear();
        for command in commands {
            self.push(command);
        }
        if let Some(action) = marked {
            let same = |command: &MenuCommand| command.action.partial_eq(action.as_ref());
            self.selected = self.commands.iter().position(same).map(|index| first + index);
        }
        self.mark_enabled();
    }

    fn push(&mut self, command: MenuCommand) {
        self.items.push(Item {
            choice: Choice::Command(self.commands.len()),
            enabled: command.enabled,
        });
        self.commands.push(command);
    }

    fn mark_enabled(&mut self) {
        if !self.word_pending && !self.selected.is_some_and(|index| self.items[index].enabled) {
            self.selected = self.items.iter().position(|item| item.enabled);
        }
    }

    fn with_items(name: &'static str, anchor: Point<Pixels>, items: Vec<Item>, cx: &mut App) -> Self {
        bind(cx);
        Self {
            name,
            anchor,
            selected: items.iter().position(|item| item.enabled),
            items,
            commands: Vec::new(),
            scroll: ScrollHandle::new(),
            identity: Rc::default(),
            target: None,
            lookup: None,
            word_pending: false,
            saving: false,
            failed: false,
        }
    }

    /// Hold the default choice until the field knows whether the menu has spelling actions.
    pub fn set_word_pending(&mut self, pending: bool) {
        self.word_pending = pending;
        if pending {
            self.selected = None;
        } else {
            self.mark_enabled();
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
        let Some(last) = count.checked_sub(1) else { return };
        let mut index = self.selected.unwrap_or(if down { last } else { 0 });
        for _ in 0..count {
            index = if down {
                (index + 1) % count
            } else {
                (index + last) % count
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
        if let Choice::Command(index) = choice {
            let action = menu.commands.swap_remove(index).action;
            host.dismiss_edit_menu();
            cx.notify();
            window.dispatch_action(action, cx);
            return;
        }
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
            Choice::Add | Choice::Remove | Choice::Command(_) => return,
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
                KeyBinding::new("space", Choose, Some(context)),
                KeyBinding::new("shift-enter", Choose, Some(context)),
                KeyBinding::new("ctrl-enter", Choose, Some(context)),
                KeyBinding::new("escape", Dismiss, Some(context)),
                KeyBinding::new("tab", Dismiss, Some(context)),
                KeyBinding::new("shift-tab", Dismiss, Some(context)),
            ]
        }));
    }
}

/// Close the menu after any shortcut runs under it, so no row outlives what it was opened on. The keys the menu uses
/// and `opener`, the host's action that opens it, leave it open.
pub fn close_menu_on_shortcuts<T: MenuHost>(opener: impl Action, cx: &mut Context<T>) {
    cx.observe_keystrokes(move |host, event, _, cx| {
        if host.edit_menu().is_none() {
            return;
        }
        let unhandled = || {
            let keys = cx.key_bindings();
            let (bound, _) = keys
                .borrow()
                .bindings_for_input(std::slice::from_ref(&event.keystroke), &event.context_stack);
            bound.first().map(|binding| binding.action().boxed_clone())
        };
        let action = event.action.as_ref().map(|action| action.boxed_clone());
        let kept: [&dyn Action; 5] = [&Next, &Previous, &Choose, &Dismiss, &opener];
        if let Some(action) = action.or_else(unhandled)
            && !kept.into_iter().any(|kept| action.partial_eq(kept))
        {
            host.dismiss_edit_menu();
            cx.notify();
        }
    })
    .detach();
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

#[cfg(test)]
mod tests {
    use super::{Dismiss, EditMenu, Editing, MenuCommand, Next, Previous};
    use gpui::{Action, Point, TestAppContext};

    fn command(label: &'static str, enabled: bool, action: impl Action) -> MenuCommand {
        MenuCommand::new(label, "", enabled, action)
    }

    #[gpui::test]
    fn the_arrows_do_nothing_in_a_menu_with_no_commands(cx: &mut TestAppContext) {
        let mut menu = cx.update(|cx| EditMenu::of_commands("Empty", Point::default(), [], cx));
        for down in [true, false] {
            menu.step(down);
            assert_eq!(menu.selected, None);
        }
    }

    #[gpui::test]
    fn commands_that_follow_the_view_keep_the_marked_row_while_it_can_be_chosen(cx: &mut TestAppContext) {
        let editing = Editing {
            can_cut: false,
            can_copy: false,
            can_paste: false,
            can_select_all: false,
        };
        let mut menu = cx
            .update(|cx| EditMenu::new(Point::default(), editing, cx))
            .command(command("One", false, Next));
        assert_eq!(menu.selected, None);
        menu.follow([command("One", true, Next), command("Two", true, Previous)]);
        assert_eq!(menu.selected, Some(4));
        menu.step(true);
        menu.follow([
            command("New", true, Dismiss),
            command("One", true, Next),
            command("Two", true, Previous),
        ]);
        assert_eq!(menu.selected, Some(6));
        menu.follow([command("One", true, Next), command("Two", false, Previous)]);
        assert_eq!(menu.selected, Some(4));
        menu.set_word_pending(true);
        menu.follow([command("One", true, Next)]);
        assert_eq!(menu.selected, None);
        menu.set_word_pending(false);
        assert_eq!(menu.selected, Some(4));
        assert_eq!(menu.items.len(), 5);
    }
}
