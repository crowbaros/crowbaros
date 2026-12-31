use crate::sys::{self, PidFd};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct ProcessId {
    pub(super) started: u64,
    pub(super) pid: u32,
}

pub(super) struct Process {
    pub(super) id: ProcessId,
    pub(super) fd: PidFd,
}

impl Process {
    pub(super) fn open(pid: u32) -> Option<Self> {
        let fd = PidFd::open(pid).ok()?;
        let id = ProcessId {
            started: sys::start_time(pid)?,
            pid,
        };
        (!fd.has_exited()).then_some(Self { id, fd })
    }
}

pub(super) struct ReportedProcess(pub(super) Option<Process>);

impl ReportedProcess {
    pub(super) fn id(&self) -> Option<ProcessId> {
        self.0.as_ref().map(|process| process.id)
    }
}

impl From<u32> for ReportedProcess {
    fn from(pid: u32) -> Self {
        Self(Process::open(pid))
    }
}
