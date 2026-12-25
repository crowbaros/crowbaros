// SPDX-License-Identifier: MIT

use super::{Studio, controls::quiet};
use crowbar_actions::appearance::library::{Progress, Watch};
use crowbar_ui::{UiPalette, compact};
use gpui::{prelude::*, *};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Fetch {
    stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    _redraw: Task<()>,
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(super) struct Worker {
    stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    moved: async_channel::Sender<()>,
}

impl Worker {
    pub(super) fn watch<R>(&self, read: impl FnOnce(Watch<'_>) -> R) -> R {
        read(Watch {
            cancelled: &|| self.stop.load(Ordering::Acquire),
            progress: &|progress| {
                *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
                let _ = self.moved.try_send(());
            },
        })
    }
}

impl Fetch {
    pub(super) fn start(cx: &mut Context<Studio>) -> (Self, Worker) {
        let (moved, redraws) = async_channel::bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress::Colors));
        let fetch = Self {
            stop: stop.clone(),
            progress: progress.clone(),
            _redraw: cx.spawn(async move |this, cx| {
                while redraws.recv().await.is_ok() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        };
        (fetch, Worker { stop, progress, moved })
    }

    pub(super) fn stop(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    pub(super) fn stops_with(&self, stop: &Arc<AtomicBool>) -> bool {
        Arc::ptr_eq(&self.stop, stop)
    }

    pub(super) fn progress(&self) -> Progress {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) fn apart<T: Send + 'static>(
    read: impl FnOnce(&async_channel::Sender<T>) + Send + 'static,
) -> async_channel::Receiver<T> {
    let (tx, rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new().name("theme-import".into());
    let _ = thread.spawn(move || read(&tx));
    rx
}

pub(super) fn megabytes(bytes: u64) -> String {
    if bytes < 10_000_000 {
        format!("{:.1}", bytes as f64 / 1_000_000.)
    } else {
        (bytes / 1_000_000).to_string()
    }
}

pub(super) const BAR: f32 = 8.;

pub(super) fn view(id: &'static str, p: UiPalette, name: &str, progress: Progress, narrow: bool) -> Div {
    let (step, share) = match progress {
        Progress::Colors => ("Reading the colors…".to_owned(), None),
        Progress::Pictures { read, total } if read >= total => ("Almost done…".to_owned(), Some(1.)),
        Progress::Pictures { read, total } => (
            format!("{} of {} MB", megabytes(read), megabytes(total)),
            Some(read as f32 / total as f32),
        ),
    };
    let spoken = match progress {
        Progress::Colors => format!("{name}. Reading the colors."),
        Progress::Pictures { .. } => format!("{name}. Downloading the wallpapers."),
    };
    let told = div()
        .id(id)
        .role(Role::Status)
        .aria_label(spoken)
        .min_w_0()
        .truncate()
        .child(name.to_owned());
    let step = quiet(p, step);
    let lines = if narrow {
        div().flex().flex_col().pb(px(BAR)).child(told).child(step.truncate())
    } else {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(told.flex_1())
            .child(step.flex_none())
    };
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .when(!narrow, |d| d.h(p.grow(32.)))
        .flex()
        .flex_col()
        .justify_center()
        .child(lines)
        .children(share.map(|share| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(4.))
                .rounded_full()
                .bg(rgba((p.text << 8) | 0x24))
                .child(
                    div()
                        .h_full()
                        .w(relative(share))
                        .rounded_full()
                        .bg(rgb(compact::signal(p))),
                )
        }))
}
