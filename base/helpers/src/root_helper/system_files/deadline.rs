use std::io;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub(super) struct Deadline {
    at: Option<Instant>,
    allowed: Duration,
}

impl Deadline {
    pub(super) const NONE: Self = Self {
        at: None,
        allowed: Duration::ZERO,
    };

    pub(super) fn after(allowed: Duration) -> Self {
        Self {
            at: Some(Instant::now() + allowed),
            allowed,
        }
    }

    pub(super) fn check(self) -> io::Result<()> {
        if self.at.is_none_or(|at| Instant::now() < at) {
            return Ok(());
        }
        let minutes = self.allowed.as_secs() / 60;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("it took longer than {minutes} minutes"),
        ))
    }
}
