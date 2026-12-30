use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::thread::{Builder, JoinHandle};

pub(crate) struct DiskWorker<T> {
    running: Option<(SyncSender<T>, JoinHandle<()>)>,
}

impl<T: Send + 'static> DiskWorker<T> {
    pub(crate) fn start(name: &str, limit: usize, mut run: impl FnMut(T) + Send + 'static) -> std::io::Result<Self> {
        let (sender, tasks) = sync_channel(limit);
        let thread = Builder::new().name(name.into()).spawn(move || {
            for task in tasks {
                run(task);
            }
        })?;
        Ok(Self {
            running: Some((sender, thread)),
        })
    }

    pub(crate) fn offer(&self, task: T) -> Result<(), TrySendError<T>> {
        match &self.running {
            Some((sender, _)) => sender.try_send(task),
            None => Err(TrySendError::Disconnected(task)),
        }
    }
}

impl<T> Drop for DiskWorker<T> {
    fn drop(&mut self) {
        if let Some((sender, thread)) = self.running.take() {
            drop(sender);
            let _ = thread.join();
        }
    }
}
