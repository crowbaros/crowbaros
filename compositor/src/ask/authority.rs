use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use super::*;
use crate::{
    State,
    event_loop::TimerKey,
    json::Value,
    log,
    model::{
        ask_act::{microphone_act, shortened},
        shares::recordings::{RecordedTarget, RecordingRefusal, Stage, WantedRecording},
    },
};

/// The longest Fulcrum waits before it looks at the wall clock again for a
/// timed YOLO mode's deadline, so a suspend or a clock change cannot hold
/// it on for long past its deadline.
const YOLO_DEADLINE_CHECK: Duration = Duration::from_secs(60);

impl State {
    pub(crate) fn thread_allowances_covered(&self, caller: &str, target: &str, alias: Option<&str>) -> bool {
        is_valid_thread_id(caller)
            && is_valid_thread_id(target)
            && caller != target
            && !self.agent_input_stopped()
            && (self.shares.yolo_mode()
                || (!self.asks.holds_root_allowance(target) || self.asks.holds_root_allowance(caller))
                    && self.shares.covered_by(target, caller)
                    && alias.is_none_or(|id| self.shares.covered_by(id, caller)))
    }

    /// Why an act as root from `caller` passes with no ask, if it does:
    /// YOLO mode, or that thread's root allowance.
    pub(super) fn root_passes(&self, caller: &AskCaller) -> Option<&'static str> {
        if self.shares.yolo_mode() {
            return Some("yolo-mode");
        }
        match caller {
            AskCaller::Thread(thread) if self.asks.holds_root_allowance(thread) => Some("root-allowance"),
            _ => None,
        }
    }

    /// YOLO mode and the threads that hold a root allowance, as the shell is
    /// told of them.
    #[doc(hidden)]
    pub fn root_state(&self) -> RootState {
        let yolo = self.shares.yolo().current();
        RootState {
            yolo: yolo.is_on(),
            until: yolo.until(),
            allowances: self.asks.root_allowances(),
        }
    }

    /// Whether an ask of Fulcrum's own for `own` waits or shows.
    fn own_ask_open(&self, matches: impl Fn(&OwnAsk) -> bool) -> bool {
        self.asks.own_ask_open(matches)
    }

    /// Raises an ask of Fulcrum's own, drawn at once as the person's own ask
    /// is. A thread's ask that shows waits again behind it.
    fn raise_own_ask(&mut self, own: OwnAsk, id: &str, act: AskAct) -> Result<(), String> {
        if self.locked() {
            return Err("cannot ask while the desktop is locked".into());
        }
        if !self.asks.fonts().has_fonts() {
            return Err("no root-owned system font could be loaded, so Fulcrum can draw no ask".into());
        }
        if self.asks.person_asks_waiting() >= MAX_QUEUED_ASKS {
            return Err("too many asks are waiting".into());
        }
        if self.asks.shows_thread_ask() {
            self.demote_active_thread_ask();
        }
        self.asks.person_ask_waits(PendingAsk {
            tone: None,
            conn_id: OWN_ASK_CONN,
            id: id.to_string(),
            act,
            caller: AskCaller::Person,
            own: Some(own),
        });
        self.ask_pick_next();
        Ok(())
    }

    /// Raises Fulcrum's ask to turn YOLO mode on for `duration`. Nothing
    /// happens while it is on already, or while its ask is open.
    pub(crate) fn raise_yolo_mode_ask(&mut self, duration: YoloDuration) -> Result<(), String> {
        if self.shares.yolo_mode() || self.own_ask_open(|own| matches!(own, OwnAsk::YoloMode(_))) {
            return Ok(());
        }
        log::info!("YOLO mode asks for the person's yes");
        self.raise_own_ask(
            OwnAsk::YoloMode(duration),
            OWN_YOLO_ID,
            AskAct::Own(yolo_words(duration)),
        )
    }

    /// The shell told `thread`'s title, or that it has none: Fulcrum keeps
    /// it for the asks that name the thread, and an ask that shows naming
    /// it is set again in the new words and waits its half second afresh.
    pub(crate) fn set_thread_title(&mut self, thread: &str, title: &str) -> Result<(), String> {
        if !is_valid_thread_id(thread) {
            return Err("thread must be a thread's ID".into());
        }
        let Some(title) = thread_title_words(title) else {
            return Err(format!(
                "a thread's title is at most {MAX_THREAD_TITLE_CHARS} characters"
            ));
        };
        if !self.asks.set_thread_title(thread, &title) {
            return Ok(());
        }
        let act = AskAct::Own(root_allowance_words(thread, self.asks.thread_title(thread)));
        let shows_allowance = self.asks.reword_root_allowance(thread, &act);
        let names_thread = shows_allowance
            || self
                .asks
                .active()
                .is_some_and(|active| active.caller == AskCaller::Thread(thread.to_string()));
        if names_thread {
            self.reset_active_ask_dwell();
            self.rebuild_active_ask_layout_and_render();
            self.reconcile_ask_dwell();
            self.queue_redraw_all();
        }
        Ok(())
    }

    /// Raises Fulcrum's ask to give `thread` a root allowance, while Lever is
    /// connected. Nothing happens while the thread holds one, or while its
    /// ask is open.
    pub(crate) fn raise_root_allowance_ask(&mut self, thread: &str) -> Result<(), String> {
        if !is_valid_thread_id(thread) {
            return Err("names no valid thread".into());
        }
        let Some(session) = self.active_agent_session_id() else {
            return Err("cannot give a root allowance while no Agent is connected".into());
        };
        if self.asks.holds_root_allowance(thread)
            || self.own_ask_open(|own| matches!(own, OwnAsk::RootAllowance { thread: t, .. } if t == thread))
        {
            return Ok(());
        }
        log::info!("a root allowance for {thread} asks for the person's yes");
        self.raise_own_ask(
            OwnAsk::RootAllowance {
                thread: thread.to_string(),
                session,
            },
            OWN_ALLOWANCE_ID,
            AskAct::Own(root_allowance_words(thread, self.asks.thread_title(thread))),
        )
    }

    /// The person said yes to an ask of Fulcrum's own: what it asked for is
    /// on, and every waiting act it now lets through is answered `yes`.
    pub(super) fn own_ask_granted(&mut self, own: OwnAsk) {
        match own {
            OwnAsk::Microphone { recording } => self.recording_microphone_answered(recording, true),
            OwnAsk::YoloMode(duration) => self.yolo_mode_granted(duration),
            OwnAsk::RootAllowance { thread, session } => {
                if self.active_agent_session_id() != Some(session) {
                    log::warning!("gave no root allowance to {thread}: Lever restarted while its ask waited");
                    return;
                }
                log::info!("a root allowance for {thread} is on");
                self.asks.give_root_allowance(thread.clone());
                self.answer_waiting_asks(|caller| *caller == AskCaller::Thread(thread.clone()), "root-allowance");
            }
        }
    }

    /// Answers `yes` to every root helper's ask that waits, from a caller
    /// `passes` names, as though it had come now.
    fn answer_waiting_asks(&mut self, passes: impl Fn(&AskCaller) -> bool, reason: &str) {
        for ask in self.asks.take_waiting_asks(passes) {
            let Some(act) = ask.act.sent() else {
                continue;
            };
            log::info!("a waiting act as root passes with no ask id={} by={reason}", ask.id);
            let reply = decision_reply(&ask.id, "yes", Some(reason), act);
            self.send_root_helper(ask.conn_id, &reply);
            if !self.flush_root_helper(ask.conn_id) {
                self.close_root_helper(ask.conn_id);
            }
        }
    }

    /// Ends `thread`'s root allowance, with one act and no yes. Its open ask
    /// for one is withdrawn too, when `withdraw_ask`.
    pub(crate) fn end_root_allowance(&mut self, thread: &str, withdraw_ask: bool) {
        if self.asks.end_root_allowance(thread) {
            log::info!("a root allowance for {thread} is off");
        }
        if withdraw_ask {
            self.withdraw_own_asks(|own| matches!(own, OwnAsk::RootAllowance { thread: t, .. } if t == thread));
        }
    }

    /// Lever went: every root allowance ends, and every ask for one is
    /// withdrawn.
    pub(crate) fn root_allowances_lever_gone(&mut self) {
        if self.asks.any_root_allowance() {
            log::info!("every root allowance is off: Lever went");
        }
        self.asks.end_every_root_allowance();
        self.withdraw_own_asks(|own| matches!(own, OwnAsk::RootAllowance { .. }));
    }

    fn withdraw_own_asks(&mut self, matches: impl Fn(&OwnAsk) -> bool) {
        self.asks.withdraw_waiting_own(&matches);
        if self.asks.shows_own(&matches) {
            self.dismiss_active_ask();
        }
    }

    /// Shell control op `ask_yolo_mode`: the person picked how long YOLO
    /// mode lasts, with a press on the shell.
    pub(crate) fn control_ask_yolo_mode(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let duration = match request.get("duration") {
            Some(Value::String(name)) => YoloDuration::named(name),
            _ => None,
        }
        .ok_or("ask_yolo_mode names its duration: \"15-minutes\", \"1-hour\", \"1-day\", or \"until-off\"")?;
        self.check_ask_from_shell()?;
        self.raise_yolo_mode_ask(duration)
    }

    /// Shell control op `ask_root_allowance`: the person pressed a thread's
    /// root allowance control on the Agent's surface.
    pub(crate) fn control_ask_root_allowance(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let thread = match request.get("thread") {
            Some(Value::String(thread)) if is_valid_thread_id(thread) => thread.clone(),
            _ => return Err("ask_root_allowance names no valid thread".into()),
        };
        self.check_ask_from_agents_surface()?;
        self.raise_root_allowance_ask(&thread)
    }

    /// Shell control op `end_root_allowance`.
    pub(crate) fn control_end_root_allowance(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let thread = match request.get("thread") {
            Some(Value::String(thread)) if is_valid_thread_id(thread) => thread.clone(),
            _ => return Err("end_root_allowance names no valid thread".into()),
        };
        self.end_root_allowance(&thread, true);
        Ok(())
    }

    /// The shell raises an ask of Fulcrum's own only on the person's own
    /// press on the Agent's surface, as it grants a share: each press is
    /// good for one.
    fn check_ask_from_agents_surface(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("cannot ask while the desktop is locked".into());
        }
        if !self.is_agent_surface_visible() {
            return Err("cannot ask while the Agent's surface is not shown".into());
        }
        if !self.shares.has_recent_human_input(Instant::now()) {
            return Err("asking requires recent real human input on the Agent's surface".into());
        }
        self.shares.spend_human_input();
        Ok(())
    }

    /// The shell asks for YOLO mode only on the person's own press on one of
    /// its surfaces, the bar's switch or its menu: each press is good for
    /// one.
    fn check_ask_from_shell(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("cannot ask while the desktop is locked".into());
        }
        if !self.shares.has_recent_human_input_on_shell(Instant::now()) {
            return Err("asking for YOLO mode requires a recent real press on the shell".into());
        }
        self.shares.spend_human_input();
        Ok(())
    }

    /// Turns YOLO mode on until it is turned off, or off, as the person's
    /// word: the root helper that keeps its record is told to record it.
    pub fn set_yolo_mode(&mut self, enabled: bool) {
        self.yolo_word(if enabled { Yolo::On { until: None } } else { Yolo::Off });
    }

    /// Turns YOLO mode on until the Unix time `until`.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_yolo_mode_until_for_tests(&mut self, until: i64) {
        self.yolo_word(Yolo::On { until: Some(until) });
    }

    /// Holds the wall clock YOLO mode's deadline is read against at the
    /// Unix time `now`, or lets it run with `None`.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_wall_clock_for_tests(&mut self, now: Option<i64>) {
        self.shares.yolo_mut().fix_clock(now);
    }

    /// Turns YOLO mode off, with one act and no yes.
    pub(crate) fn yolo_mode_off(&mut self) {
        if self.shares.yolo().held().is_on() {
            log::info!("YOLO mode is off");
        }
        self.yolo_word(Yolo::Off);
    }

    /// The person said yes to YOLO mode for `duration`.
    fn yolo_mode_granted(&mut self, duration: YoloDuration) {
        let until = duration
            .seconds()
            .map(|seconds| self.shares.yolo().now().saturating_add(seconds));
        match until {
            Some(until) => log::info!("YOLO mode is on until {until}"),
            None => log::info!("YOLO mode is on until it is turned off"),
        }
        self.yolo_word(Yolo::On { until });
    }

    /// YOLO mode is `to` by the person's word, or by its deadline, and the
    /// root helper that keeps its record, if one is connected, is told.
    fn yolo_word(&mut self, to: Yolo) {
        if let Some(Some(keeper)) = self.shares.yolo_mut().word(to) {
            self.tell_yolo_keeper(keeper, to);
        }
        self.yolo_changed();
    }

    /// The root helper's connection `conn` says what YOLO mode's record
    /// holds, and keeps the record from now on.
    pub(super) fn yolo_recorded(&mut self, conn: u64, record: Yolo) {
        let was_on = self.shares.yolo().held().is_on();
        match self.shares.yolo_mut().recorded(conn, record) {
            Recorded::Adopted => {
                let on = self.shares.yolo_mode();
                if on != was_on {
                    log::info!("YOLO mode is {}, as its record says", if on { "on" } else { "off" });
                }
                if on {
                    self.withdraw_own_asks(|own| matches!(own, OwnAsk::YoloMode(_)));
                }
            }
            Recorded::Refused => {
                let on = self.shares.yolo_mode();
                log::warning!(
                    "the root helper could not record the person's word on YOLO mode: YOLO mode is {}, as its record says",
                    if on { "on" } else { "off" }
                );
                if on {
                    self.withdraw_own_asks(|own| matches!(own, OwnAsk::YoloMode(_)));
                }
            }
            Recorded::Kept => {}
            Recorded::Tell(word) => {
                log::info!("the root helper is told to record YOLO mode as Fulcrum holds it");
                self.tell_yolo_keeper(conn, word);
            }
        }
        self.yolo_changed();
    }

    fn tell_yolo_keeper(&mut self, keeper: u64, word: Yolo) {
        self.send_root_helper(keeper, &word.event());
        if !self.flush_root_helper(keeper) {
            self.close_root_helper(keeper);
        }
    }

    /// YOLO mode may have changed. The Agent's input lets go of what only
    /// YOLO mode let it use at the end of the turn.
    fn yolo_changed(&mut self) {
        if self.shares.yolo_mode() {
            self.answer_waiting_asks(|_| true, "yolo-mode");
        }
        self.arm_yolo_deadline();
    }

    fn arm_yolo_deadline(&mut self) {
        if let Some(timer) = self.shares.yolo_mut().take_deadline_timer() {
            self.cancel_timer(timer);
        }
        let Some(until) = self.shares.yolo().held().until() else {
            return;
        };
        let left = u64::try_from(until.saturating_sub(self.shares.yolo().now())).unwrap_or(0);
        let wait = Duration::from_secs(left).min(YOLO_DEADLINE_CHECK);
        let timer = self.set_timer(Instant::now() + wait, TimerKey::YoloDeadline);
        self.shares.yolo_mut().set_deadline_timer(timer);
    }

    /// A timed YOLO mode's deadline may have come: it ends, and the root
    /// helper that keeps its record is told.
    pub(crate) fn yolo_deadline_timer(&mut self) {
        if self
            .shares
            .yolo()
            .deadline_timer()
            .is_some_and(|timer| self.timer_is_set(timer))
        {
            return;
        }
        let yolo = self.shares.yolo();
        if yolo.held().is_on() && !yolo.is_on() {
            log::info!("YOLO mode is off: its time is up");
            self.yolo_word(Yolo::Off);
        } else {
            self.arm_yolo_deadline();
        }
    }

    /// Raises the asks for a microphone that threads' recordings wait for, and
    /// withdraws those none waits for any more. The person's own chord or press
    /// alone answers one: YOLO mode and a root allowance let through what the
    /// root helper asks, and never this.
    pub(crate) fn reconcile_microphone_asks(&mut self) {
        self.refuse_moot_recordings();
        let waiting: Vec<(u64, WantedRecording)> = self
            .shares
            .recordings()
            .iter()
            .filter(|recording| recording.stage == Stage::Asking)
            .map(|recording| (recording.id, recording.wanted.clone()))
            .collect();
        self.withdraw_own_asks(
            |own| matches!(own, OwnAsk::Microphone { recording } if waiting.iter().all(|(id, _)| id != recording)),
        );
        for (recording, wanted) in waiting {
            if self.own_ask_open(|own| *own == OwnAsk::Microphone { recording }) {
                continue;
            }
            if !self.asks.fonts().has_fonts() || self.asks.thread_asks_waiting() >= MAX_QUEUED_THREAD_ASKS {
                let refused = Stage::Refused(RecordingRefusal::Unavailable);
                self.shares.recordings_mut().set_stage(recording, refused);
                continue;
            }
            log::info!("a recording's microphone asks for the person's yes");
            let act = AskAct::Rows(microphone_act(&wanted, &self.recorded_picture(&wanted.target)));
            self.asks.thread_ask_waits(PendingAsk {
                tone: None,
                conn_id: OWN_ASK_CONN,
                id: format!("{OWN_MICROPHONE_ID}-{recording}"),
                act,
                caller: AskCaller::Thread(wanted.thread),
                own: Some(OwnAsk::Microphone { recording }),
            });
            self.ask_pick_next();
        }
    }

    fn recorded_picture(&self, target: &RecordedTarget) -> String {
        match target {
            RecordedTarget::Window(surface) => {
                let title = self
                    .xdg_surface(*surface)
                    .map(|xdg| xdg.toplevel.title.trim())
                    .filter(|title| !title.is_empty());
                title.map_or_else(
                    || "One window".into(),
                    |title| format!("The window \u{201c}{}\u{201d}", shortened(title)),
                )
            }
            RecordedTarget::Display(name) => format!("The whole display {name}"),
        }
    }
}
