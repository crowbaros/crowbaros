use super::super::ProjectError;
use super::keep::{Book, Ending, Start};
use crate::sys::{WakePipe, WakeSender};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_WAITING: usize = 16;
const SETTLE_TIME: Duration = Duration::from_secs(4);

enum Task {
    Start(Box<Start>),
    End(String, Box<Ending>),
    Prune(BTreeSet<String>),
    CheckLinks(Vec<String>, Option<WakeSender>),
    Settled(SyncSender<()>),
}

pub(crate) enum KeeperNotice {
    Failed(String),
    Expired(Vec<String>),
}

/// Saves recovery points in their own database, in the order they came, away
/// from the thread that serves requests.
#[derive(Clone)]
pub(crate) struct Keeper {
    tasks: SyncSender<Task>,
    notices: mpsc::Sender<KeeperNotice>,
    path: Arc<PathBuf>,
    pub(super) restoring: Arc<Mutex<()>>,
}

impl Keeper {
    pub(crate) fn file(state: &Path) -> PathBuf {
        state.join("recovery.db")
    }

    pub(crate) fn start(state: &Path) -> Option<(Self, Receiver<KeeperNotice>)> {
        let path = Arc::new(Self::file(state));
        let (tasks, work) = mpsc::sync_channel(MAX_WAITING);
        let (notices, incoming) = mpsc::channel();
        let send = notices.clone();
        let restoring = Arc::new(Mutex::new(()));
        let (at, lock) = (path.clone(), restoring.clone());
        std::thread::Builder::new()
            .name("recovery-points".into())
            .spawn(move || {
                let mut book = None;
                let mut run = |task: &Task| -> Result<(), ProjectError> {
                    let book = match &mut book {
                        Some(book) => book,
                        none => none.insert(Book::open(&at)?),
                    };
                    match task {
                        Task::Start(start) => {
                            book.save_start(start)?;
                            let _restoring = lock.lock();
                            book.retain()
                        }
                        Task::End(point, ending) => book.save_end(point, ending),
                        Task::Prune(live) => {
                            let _restoring = lock.lock();
                            book.prune(live)
                        }
                        Task::CheckLinks(points, _) => {
                            let expired = book.expired_links(points)?;
                            if !expired.is_empty() {
                                let _ = send.send(KeeperNotice::Expired(expired));
                            }
                            Ok(())
                        }
                        Task::Settled(_) => Ok(()),
                    }
                };
                let report = |result: Result<(), ProjectError>| {
                    if let Err(error) = result {
                        let _ = send.send(KeeperNotice::Failed(error.message().to_owned()));
                    }
                };
                while let Ok(task) = work.recv() {
                    match task {
                        Task::Settled(done) => drop(done),
                        task => {
                            report(run(&task));
                            if let Task::CheckLinks(_, Some(wake)) = task {
                                wake.wake();
                            }
                        }
                    }
                }
            })
            .ok()?;
        let keeper = Self {
            tasks,
            notices,
            path,
            restoring,
        };
        Some((keeper, incoming))
    }

    fn send(&self, task: Task) -> bool {
        self.tasks.try_send(task).is_ok()
    }

    pub(crate) fn save_start(&self, start: Start) -> bool {
        self.send(Task::Start(Box::new(start)))
    }

    pub(crate) fn save_end(&self, point: String, ending: Ending) -> bool {
        self.send(Task::End(point, Box::new(ending)))
    }

    /// Forgets every point whose turn is gone.
    pub(crate) fn prune(&self, live: BTreeSet<String>) -> bool {
        self.send(Task::Prune(live))
    }

    pub(crate) fn check_links(&self, points: Vec<String>) -> Option<WakePipe> {
        if points.is_empty() {
            return None;
        }
        let wake = WakePipe::new().ok();
        self.send(Task::CheckLinks(points, wake.as_ref().map(WakePipe::sender)))
            .then_some(wake)
            .flatten()
    }

    pub(super) fn expired(&self, points: Vec<String>) {
        if !points.is_empty() {
            let _ = self.notices.send(KeeperNotice::Expired(points));
        }
    }

    /// Waits until everything sent so far is saved.
    pub(crate) fn settled(&self) -> bool {
        let (done, wait) = mpsc::sync_channel(1);
        self.send(Task::Settled(done))
            && matches!(
                wait.recv_timeout(SETTLE_TIME),
                Err(mpsc::RecvTimeoutError::Disconnected)
            )
    }

    pub(super) fn open(&self) -> Result<Book, ProjectError> {
        Book::open(&self.path)
    }

    pub(super) fn read_only(&self) -> Result<Option<Book>, ProjectError> {
        Book::read_only(&self.path)
    }
}
