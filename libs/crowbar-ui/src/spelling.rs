// SPDX-License-Identifier: MIT
//! A process-local dictionary for writing fields. Apps supply snapshots and own persistence.

use crowbar_protocol::launcher::{SpellingEdit, SpellingSnapshot};
use crowbar_spelling::{Checker, Unavailable};
use gpui::{App, Context, Global};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

type Save = Arc<dyn Fn(SpellingEdit) + Send + Sync>;

struct Vocabulary {
    words: Vec<String>,
    checker: Mutex<Option<Checker>>,
    current: AtomicBool,
    save: Save,
}

/// A worker's view of one enabled vocabulary. A settings change retires every copy.
#[derive(Clone)]
pub struct Dictionary(Arc<Vocabulary>);

impl Dictionary {
    /// The latest enabled vocabulary, if this app participates.
    pub fn current(cx: &App) -> Option<Self> {
        cx.try_global::<Settings>()?.dictionary.clone()
    }

    /// Observe changes, including disable and disconnect. The subscription lasts as long as the field.
    pub fn observe<T: 'static>(cx: &mut Context<T>, mut changed: impl FnMut(&mut T, &mut Context<T>) + 'static) {
        let subscription = cx.observe_global::<Settings>(move |field, cx| changed(field, cx));
        cx.on_release(move |_, _| drop(subscription)).detach();
    }

    pub fn is_current(&self) -> bool {
        self.0.current.load(Ordering::Acquire)
    }

    /// Load on the first background check. A later check can retry a failed load.
    pub fn checker(&self) -> Result<Checker, Unavailable> {
        if !self.is_current() {
            return Err(Unavailable);
        }
        let mut slot = self.0.checker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(checker) = slot.as_ref() {
            return Ok(checker.clone());
        }
        let checker = Checker::load()?.with_personal(self.0.words.iter().map(String::as_str));
        *slot = Some(checker.clone());
        Ok(checker)
    }

    /// Save an explicit menu choice off the UI thread. Only a published snapshot changes the checker.
    pub fn change(&self, edit: SpellingEdit, cx: &App) {
        if self.is_current() {
            let save = self.0.save.clone();
            cx.background_executor().spawn(async move { save(edit) }).detach();
        }
    }
}

struct Settings {
    dictionary: Option<Dictionary>,
    _subscription: gpui::Task<()>,
}

impl Global for Settings {}

impl Settings {
    fn retire(&mut self) {
        if let Some(old) = self.dictionary.take() {
            old.0.current.store(false, Ordering::Release);
        }
    }

    fn replace(&mut self, snapshot: Option<SpellingSnapshot>, save: &Save) {
        self.retire();
        self.dictionary = snapshot.filter(|s| s.enabled).map(|snapshot| {
            Dictionary(Arc::new(Vocabulary {
                words: snapshot.words,
                checker: Mutex::default(),
                current: AtomicBool::new(true),
                save: save.clone(),
            }))
        });
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        self.retire();
    }
}

/// Follow one process-wide subscription. `None` clears marks during an outage.
/// Hold `watch` until the app closes. A fresh connection must send a complete snapshot.
pub fn install<W: 'static>(
    watch: W,
    updates: async_channel::Receiver<Option<SpellingSnapshot>>,
    save: impl Fn(SpellingEdit) + Send + Sync + 'static,
    cx: &mut App,
) {
    let save: Save = Arc::new(save);
    let initial = updates.try_recv().ok().flatten();
    let write = save.clone();
    let subscription = cx.spawn(async move |cx| {
        let _watch = watch;
        loop {
            let next = updates.recv().await;
            let disconnected = next.is_err();
            cx.update(|cx| cx.global_mut::<Settings>().replace(next.ok().flatten(), &save));
            if disconnected {
                break;
            }
        }
    });
    let mut settings = Settings {
        dictionary: None,
        _subscription: subscription,
    };
    settings.replace(initial, &write);
    cx.set_global(settings);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    #[gpui::test]
    fn a_field_open_before_the_subscription_receives_every_change(cx: &mut gpui::TestAppContext) {
        let field = cx.new(|cx| {
            Dictionary::observe(cx, |states: &mut Vec<bool>, cx| {
                states.push(Dictionary::current(cx).is_some());
            });
            Vec::new()
        });
        let (tx, rx) = async_channel::bounded(1);
        let state = |enabled| Some(SpellingSnapshot { enabled, words: vec![] });
        tx.try_send(state(true)).unwrap();
        cx.update(|cx| install((), rx, |_| {}, cx));
        cx.run_until_parked();
        for enabled in [true, false, true] {
            tx.try_send(state(enabled)).unwrap();
            cx.run_until_parked();
        }
        drop(tx);
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| field.read(cx).clone()), [true, true, false, true, false]);
    }

    #[gpui::test]
    fn vocabulary_changes_cancel_old_results_and_only_published_edits_take_effect(cx: &mut gpui::TestAppContext) {
        let (tx, rx) = async_channel::bounded(1);
        let (save, edits) = async_channel::unbounded();
        let state = |enabled, words: &[&str]| {
            Some(SpellingSnapshot {
                enabled,
                words: words.iter().map(ToString::to_string).collect(),
            })
        };
        tx.try_send(state(true, &[])).unwrap();
        cx.update(|cx| install((), rx, move |edit| save.try_send(edit).unwrap(), cx));
        let first = cx.update(|cx| Dictionary::current(cx).unwrap());
        cx.update(|cx| first.change(SpellingEdit::Add("Northwind".into()), cx));
        cx.run_until_parked();
        assert_eq!(edits.try_recv().unwrap(), SpellingEdit::Add("Northwind".into()));
        assert!(first.is_current());
        assert!(first.0.words.is_empty());
        tx.try_send(state(true, &["Northwind"])).unwrap();
        cx.run_until_parked();
        let second = cx.update(|cx| Dictionary::current(cx).unwrap());
        assert!(!first.is_current());
        assert_eq!(second.0.words, ["Northwind"]);
        tx.try_send(state(false, &[])).unwrap();
        cx.run_until_parked();
        assert!(!second.is_current());
        assert!(cx.update(|cx| Dictionary::current(cx)).is_none());
        cx.update(|cx| second.change(SpellingEdit::Remove("Northwind".into()), cx));
        cx.run_until_parked();
        assert!(edits.try_recv().is_err());
        tx.try_send(state(true, &["Northwind"])).unwrap();
        cx.run_until_parked();
        let third = cx.update(|cx| Dictionary::current(cx).unwrap());
        assert!(third.is_current());
        assert!(!second.is_current());
        tx.try_send(None).unwrap();
        cx.run_until_parked();
        assert!(!third.is_current());
    }
}
