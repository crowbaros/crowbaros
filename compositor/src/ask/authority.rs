use std::{collections::BTreeMap, time::Instant};

use super::*;
use crate::{State, json::Value, log};

impl State {
    /// Why an act as root from `caller` passes with no ask, if it does:
    /// YOLO mode, or that thread's root allowance.
    pub(super) fn root_passes(&self, caller: &AskCaller) -> Option<&'static str> {
        if self.shares.yolo_mode {
            return Some("yolo-mode");
        }
        match caller {
            AskCaller::Thread(thread) if self.asks.root_allowances.contains(thread) => Some("root-allowance"),
            _ => None,
        }
    }

    /// YOLO mode and the threads that hold a root allowance, as the shell is
    /// told of them.
    #[doc(hidden)]
    pub fn root_state(&self) -> RootState {
        RootState {
            yolo: self.shares.yolo_mode,
            allowances: self.asks.root_allowances.iter().cloned().collect(),
        }
    }

    /// Whether an ask of Fulcrum's own for `own` waits or shows.
    fn own_ask_open(&self, matches: impl Fn(&OwnAsk) -> bool) -> bool {
        self.asks
            .active
            .as_ref()
            .and_then(|a| a.own.as_ref())
            .is_some_and(&matches)
            || self.asks.queue.iter().filter_map(|q| q.own.as_ref()).any(&matches)
    }

    /// Raises an ask of Fulcrum's own, drawn at once as the person's own ask
    /// is. A thread's ask that shows waits again behind it.
    fn raise_own_ask(&mut self, own: OwnAsk, id: &str, act: String) -> Result<(), String> {
        if self.locked() {
            return Err("cannot ask while the desktop is locked".into());
        }
        if !self.asks.fonts().has_fonts() {
            return Err("no root-owned system font could be loaded, so Fulcrum can draw no ask".into());
        }
        if self.asks.queue.len() >= MAX_QUEUED_ASKS {
            return Err("too many asks are waiting".into());
        }
        if self.asks.active.as_ref().is_some_and(|a| a.caller.is_thread()) {
            self.demote_active_thread_ask();
        }
        self.asks.queue.push_back(PendingAsk {
            conn_id: OWN_ASK_CONN,
            id: id.to_string(),
            act,
            caller: AskCaller::Person,
            own: Some(own),
        });
        self.ask_pick_next();
        Ok(())
    }

    /// Raises Fulcrum's ask to turn YOLO mode on. Nothing happens while it is
    /// on already, or while its ask is open.
    pub(crate) fn raise_yolo_mode_ask(&mut self) -> Result<(), String> {
        if self.shares.yolo_mode || self.own_ask_open(|own| *own == OwnAsk::YoloMode) {
            return Ok(());
        }
        log::info!("YOLO mode asks for the person's yes");
        self.raise_own_ask(OwnAsk::YoloMode, OWN_YOLO_ID, YOLO_ACT.to_string())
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
        if self.asks.root_allowances.contains(thread)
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
            root_allowance_act(thread),
        )
    }

    /// The person said yes to an ask of Fulcrum's own: what it asked for is
    /// on, and every waiting act it now lets through is answered `yes`.
    pub(super) fn own_ask_granted(&mut self, own: OwnAsk) {
        match own {
            OwnAsk::YoloMode => {
                log::info!("YOLO mode is on");
                self.set_yolo_mode(true);
                self.answer_waiting_asks(|_| true, "yolo-mode");
            }
            OwnAsk::RootAllowance { thread, session } => {
                if self.active_agent_session_id() != Some(session) {
                    log::warning!("gave no root allowance to {thread}: Lever restarted while its ask waited");
                    return;
                }
                log::info!("a root allowance for {thread} is on");
                self.asks.root_allowances.insert(thread.clone());
                self.answer_waiting_asks(|caller| *caller == AskCaller::Thread(thread.clone()), "root-allowance");
            }
        }
    }

    /// Answers `yes` to every root helper's ask that waits, from a caller
    /// `passes` names, as though it had come now.
    fn answer_waiting_asks(&mut self, passes: impl Fn(&AskCaller) -> bool, reason: &str) {
        let mut answered = Vec::new();
        for queue in [&mut self.asks.queue, &mut self.asks.thread_queue] {
            let mut kept = VecDeque::with_capacity(queue.len());
            for ask in queue.drain(..) {
                if ask.own.is_none() && passes(&ask.caller) {
                    answered.push(ask);
                } else {
                    kept.push_back(ask);
                }
            }
            *queue = kept;
        }
        for ask in answered {
            log::info!("a waiting act as root passes with no ask id={} by={reason}", ask.id);
            let reply = decision_reply(&ask.id, "yes", Some(reason), &ask.act);
            self.send_root_helper(ask.conn_id, &reply);
            if !self.flush_root_helper(ask.conn_id) {
                self.close_root_helper(ask.conn_id);
            }
        }
    }

    /// Turns YOLO mode off, with one act and no yes.
    pub(crate) fn yolo_mode_off(&mut self) {
        if self.shares.yolo_mode {
            log::info!("YOLO mode is off");
        }
        self.set_yolo_mode(false);
    }

    /// Ends `thread`'s root allowance, with one act and no yes. Its open ask
    /// for one is withdrawn too, when `withdraw_ask`.
    pub(crate) fn end_root_allowance(&mut self, thread: &str, withdraw_ask: bool) {
        if self.asks.root_allowances.remove(thread) {
            log::info!("a root allowance for {thread} is off");
        }
        if withdraw_ask {
            self.withdraw_own_asks(|own| matches!(own, OwnAsk::RootAllowance { thread: t, .. } if t == thread));
        }
    }

    /// Lever went: every root allowance ends, and every ask for one is
    /// withdrawn.
    pub(crate) fn root_allowances_lever_gone(&mut self) {
        if !self.asks.root_allowances.is_empty() {
            log::info!("every root allowance is off: Lever went");
        }
        self.asks.root_allowances.clear();
        self.withdraw_own_asks(|own| matches!(own, OwnAsk::RootAllowance { .. }));
    }

    fn withdraw_own_asks(&mut self, matches: impl Fn(&OwnAsk) -> bool) {
        self.asks.queue.retain(|q| !q.own.as_ref().is_some_and(&matches));
        if self
            .asks
            .active
            .as_ref()
            .and_then(|a| a.own.as_ref())
            .is_some_and(&matches)
        {
            self.dismiss_active_ask();
        }
    }

    /// Shell control op `ask_yolo_mode`: the person pressed YOLO mode's
    /// switch on the Agent's surface.
    pub(crate) fn control_ask_yolo_mode(&mut self) -> Result<(), String> {
        self.check_ask_from_agents_surface()?;
        self.raise_yolo_mode_ask()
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
        self.shares.clear_human_input();
        Ok(())
    }
}
