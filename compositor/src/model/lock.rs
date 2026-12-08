use std::time::{Duration, Instant};

#[derive(Debug)]
pub(crate) struct Lock {
    pub locked: bool,
    /// For each output there was when the session locked, the first draw
    /// that shows it locked.
    pub(crate) locked_from: Vec<(u64, u64)>,
    /// How long without input before the session locks itself.
    pub(crate) idle_after: Option<Duration>,
    /// Optional suspend timeout in seconds (emits `idle_suspend` to the shell).
    pub(crate) suspend_after: Option<Duration>,
    pub(crate) last_input: Instant,
    pub(crate) timer: Option<crate::event_loop::TimerId>,
}

impl Default for Lock {
    fn default() -> Self {
        Lock {
            locked: false,
            locked_from: Vec::new(),
            idle_after: None,
            suspend_after: None,
            last_input: Instant::now(),
            timer: None,
        }
    }
}
