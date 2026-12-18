// SPDX-License-Identifier: MIT

use super::*;
use crate::tests::Home;
use crowbar_actions::appearance::AppearancePaths;
use crowbar_ipc::process::Invocation;
use std::time::Duration;

fn terminal(leader: u32) -> Client {
    Client::Person {
        invocation: Invocation::Terminal { leader, started: 31 },
        pid: leader + 1,
    }
}

fn preview(name: &str) -> ThemeTrial {
    let home = Home::new();
    let store = home.store();
    store
        .save_custom_theme(
            name,
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &[],
        )
        .unwrap();
    ThemeTrial::stage(&AppearancePaths::from(&store), &name.to_lowercase(), None).unwrap()
}

fn unlocked() -> Session {
    let mut s = Session::default();
    s.set_locked(false);
    s
}

#[test]
fn a_slow_picture_cannot_replace_a_newer_selection_or_cancel_its_owner() {
    let mut s = unlocked();
    let now = Instant::now();
    let who = terminal(7);
    let first = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    let last = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    assert!(last.sequence > first.sequence);
    let info = s.publish(&last, preview("Second"), now).unwrap();
    assert!(s.publish(&first, preview("First"), now).is_err());
    s.disconnect(&first);
    assert_eq!(s.status(&who, now), Some(info.clone()));
    assert_eq!(s.visible().unwrap().choice.design().id, "second");
    assert!(s.cancel(&who, &first.id).is_err());
    assert!(s.matches(&who, "first", None, Some(&info.trial_id)).is_err());
    assert!(
        s.matches(&who, "second", Some("unknown.png"), Some(&info.trial_id))
            .is_err()
    );
    assert!(s.matches(&who, "second", None, Some(&info.trial_id)).unwrap().is_some());
    s.cancel(&who, &info.trial_id).unwrap();
    assert!(s.matches(&who, "second", None, Some(&info.trial_id)).is_err());
    assert!(s.visible().is_none());
}

#[test]
fn a_person_can_interrupt_an_agent_but_another_terminal_cannot_take_the_trial() {
    let mut s = unlocked();
    let now = Instant::now();
    let agent = Client::Agent("thread-a".into());
    let other = Client::Agent("thread-b".into());
    let who = terminal(21);
    let neighbor = terminal(34);
    let first = s.reserve(&agent, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    s.publish(&first, preview("First"), now).unwrap();
    assert!(s.reserve(&other, Mode::OneShot, now, trial_id().unwrap()).is_err());
    let next = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    assert!(s.reserve(&agent, Mode::OneShot, now, trial_id().unwrap()).is_err());
    let info = s.publish(&next, preview("Second"), now).unwrap();
    for client in [&agent, &neighbor, &Client::Shell] {
        assert_eq!(s.status(client, now), None);
        assert!(s.reserve(client, Mode::Connected, now, trial_id().unwrap()).is_err());
        assert!(s.cancel(client, &info.trial_id).is_err());
        assert!(s.matches(client, "second", None, Some(&info.trial_id)).is_err());
    }
    let again = Client::Person {
        invocation: Invocation::Terminal {
            leader: 21,
            started: 31,
        },
        pid: 503,
    };
    assert_eq!(s.status(&again, now), Some(info.clone()));
    let reused = Client::Person {
        invocation: Invocation::Terminal {
            leader: 21,
            started: 32,
        },
        pid: 504,
    };
    assert_eq!(s.status(&reused, now), None);
    s.cancel(&again, &info.trial_id).unwrap();
    assert!(s.visible().is_none());
}

#[test]
fn disconnect_expiry_lock_and_a_new_service_each_drop_the_overlay() {
    let who = terminal(2);
    let now = Instant::now();
    let mut s = Session::default();
    assert!(s.reserve(&who, Mode::Connected, now, trial_id().unwrap()).is_err());
    s.set_locked(false);
    let connected = s.reserve(&who, Mode::Connected, now, trial_id().unwrap()).unwrap();
    s.publish(&connected, preview("One"), now).unwrap();
    let neighbor = Client::Person {
        invocation: Invocation::Terminal { leader: 2, started: 31 },
        pid: 900,
    };
    assert!(s.reserve(&neighbor, Mode::OneShot, now, trial_id().unwrap()).is_err());
    assert!(s.cancel(&neighbor, &connected.id).is_err());
    s.disconnect(&connected);
    assert!(s.visible().is_none());
    let timed = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    let info = s.publish(&timed, preview("Two"), now).unwrap();
    assert_eq!(info.expires_in_seconds, ONE_SHOT_TRIAL.as_secs());
    s.expire((now + ONE_SHOT_TRIAL).checked_sub(Duration::from_millis(1)).unwrap());
    assert!(s.visible().is_some());
    s.expire(now + ONE_SHOT_TRIAL);
    assert!(s.visible().is_none());
    let locked = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    s.publish(&locked, preview("Three"), now).unwrap();
    let pending = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    s.set_locked(true);
    assert!(s.visible().is_none());
    s.set_locked(false);
    assert!(s.publish(&pending, preview("Late"), now).is_err());
    let mut restarted = unlocked();
    let fresh = restarted
        .reserve(&who, Mode::OneShot, now, trial_id().unwrap())
        .unwrap();
    assert_eq!(fresh.sequence, connected.sequence);
    assert_ne!(fresh.id, connected.id);
    restarted.publish(&fresh, preview("New"), now).unwrap();
    assert!(restarted.cancel(&who, &connected.id).is_err());
}

#[test]
fn stale_disconnects_and_failed_replacements_leave_the_latest_good_preview() {
    let mut s = unlocked();
    let now = Instant::now();
    let first = s
        .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
        .unwrap();
    s.publish(&first, preview("One"), now).unwrap();
    let second = s
        .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
        .unwrap();
    let info = s.publish(&second, preview("Two"), now).unwrap();
    s.disconnect(&first);
    let broken = s
        .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
        .unwrap();
    s.abort(&broken);
    assert_eq!(s.status(&Client::Shell, now), Some(info));
    let pending = s
        .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
        .unwrap();
    s.cancel(&Client::Shell, &second.id).unwrap();
    assert!(s.publish(&pending, preview("Rejected"), now).is_err());
    assert!(s.visible().is_none());
}

#[test]
fn a_personal_apply_can_overtake_an_unattended_decode_but_no_one_can_keep_an_older_ticket() {
    let mut s = unlocked();
    let now = Instant::now();
    let agent = Client::Agent("background".into());
    let who = terminal(2);
    let first = s.reserve(&agent, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    let info = s.publish(&first, preview("One"), now).unwrap();
    let pending = s.reserve(&agent, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    assert!(s.matches(&agent, "one", None, Some(&info.trial_id)).is_err());
    assert!(s.matches(&who, "one", None, Some(&info.trial_id)).is_err());
    assert!(s.matches(&agent, "other", None, None).is_err());
    assert!(s.preparing(&pending));
    assert!(s.begin_apply(&who, "other", None, None).unwrap().is_none());
    assert!(s.applying);
    assert!(!s.preparing(&pending));
    assert!(s.publish(&pending, preview("Late"), now).is_err());
    s.applying = false;
    let personal = s.reserve(&who, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    assert!(s.matches(&terminal(9), "two", None, None).is_err());
    assert!(s.matches(&agent, "one", None, None).is_err());
    assert!(s.preparing(&personal));
}

#[test]
fn recovery_discards_both_the_visible_picture_and_a_slow_replacement() {
    let mut s = unlocked();
    let now = Instant::now();
    let owner = terminal(7);
    let old = s.reserve(&owner, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    s.publish(&old, preview("First"), now).unwrap();
    let pending = s.reserve(&owner, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    let staged = preview("Second");
    s.observe_reset(1);
    assert!(s.visible().is_none());
    assert!(!s.preparing(&pending));
    assert!(s.publish(&pending, staged, now).is_err());
    let fresh = s.reserve(&owner, Mode::OneShot, now, trial_id().unwrap()).unwrap();
    s.observe_reset(1);
    s.observe_reset(0);
    assert!(s.preparing(&fresh));
    assert!(s.publish(&fresh, preview("Old"), now).is_err());
}

#[test]
fn customize_transfers_only_the_connected_shell_preview_to_one_editor() {
    let mut session = unlocked();
    let now = Instant::now();
    let ticket = session
        .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
        .unwrap();
    session.publish(&ticket, preview("Harbor"), now).unwrap();
    let choice = session.visible().unwrap().choice.clone();
    let key = trial_id().unwrap();
    let accepted = session.invite(&ticket.id, key.clone(), now).unwrap();
    assert!(session.invite(&ticket.id, trial_id().unwrap(), now).is_err());
    for other in [Client::Shell, Client::Agent("other".into())] {
        assert!(session.accept(&other, &key, now, trial_id().unwrap()).is_err());
    }
    let editor = terminal(26);
    assert!(session.accept(&editor, "wrong", now, trial_id().unwrap()).is_err());
    assert!(accepted.try_recv().is_err());
    let received = session.accept(&editor, &key, now, trial_id().unwrap()).unwrap();
    assert!(Arc::ptr_eq(&received.choice, &choice));
    assert_eq!(accepted.try_recv(), Ok(()));
    assert!(received.ticket.sequence > ticket.sequence);
    assert_ne!(received.ticket.id, ticket.id);
    assert_eq!(received.ticket.until, ticket.until);
    session.disconnect(&ticket);
    assert!(session.status(&Client::Shell, now).is_none());
    assert!(session.status(&editor, now).is_some());
    assert!(session.accept(&editor, &key, now, trial_id().unwrap()).is_err());
    session.disconnect(&received.ticket);
    assert!(session.visible().is_none());
}

#[test]
fn a_stale_or_abandoned_invitation_cannot_displace_the_current_owner() {
    let now = Instant::now();
    for change in [
        "lock",
        "withdraw",
        "reset",
        "expiry",
        "replacement",
        "disconnect",
        "abandon",
    ] {
        let mut s = unlocked();
        let shell = s
            .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
            .unwrap();
        s.publish(&shell, preview("Harbor"), now).unwrap();
        let key = trial_id().unwrap();
        assert!(s.invite("wrong", key.clone(), now).is_err());
        let mut receiver = Some(s.invite(&shell.id, key.clone(), now).unwrap());
        let mut at = now;
        match change {
            "lock" => s.set_locked(true),
            "withdraw" => s.withdraw(&key),
            "reset" => s.observe_reset(1),
            "expiry" => at += crowbar_protocol::launcher::LAUNCH_TIMEOUT,
            "replacement" => {
                let ticket = s
                    .reserve(&Client::Shell, Mode::Connected, now, trial_id().unwrap())
                    .unwrap();
                s.publish(&ticket, preview("Dusk"), now).unwrap();
            }
            "disconnect" => s.disconnect(&shell),
            _ => receiver = None,
        }
        let before = s.status(&Client::Shell, at);
        assert!(
            s.accept(&terminal(10), &key, at, trial_id().unwrap()).is_err(),
            "{change}"
        );
        assert_eq!(s.status(&Client::Shell, at), before);
        assert!(receiver.is_none_or(|rx| rx.try_recv().is_err()));
    }
}
