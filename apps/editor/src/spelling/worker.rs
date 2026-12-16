// SPDX-License-Identifier: MIT

use super::scan::{Batch, Document, Scan};
use crowbar_spelling::{IgnoredWords, prose::Prose};
use crowbar_ui::spelling::Dictionary;
use gpui::App;
use gpui_component::{Rope, RopeExt, input::InputEdit};
use std::ops::Range;

pub(super) struct Request {
    pub text: Rope,
    pub edits: Option<Vec<InputEdit>>,
    pub view: Range<usize>,
    pub need_page: bool,
    pub refresh: bool,
}

type Job = (Request, async_channel::Sender<Batch>);

#[derive(Clone)]
pub(crate) struct Worker {
    format: Prose,
    dictionary: Dictionary,
    jobs: async_channel::Sender<Job>,
}

impl Worker {
    pub(super) fn start(format: Prose, ignored: IgnoredWords, cx: &App) -> Option<Self> {
        let dictionary = Dictionary::current(cx)?;
        let source = dictionary.clone();
        let (jobs, requests) = async_channel::bounded::<Job>(1);
        cx.background_executor()
            .spawn(async move {
                let mut scan: Option<Scan> = None;
                while let Ok((request, reply)) = requests.recv().await {
                    let Ok(checker) = source.checker() else {
                        scan = None;
                        continue;
                    };
                    if let Some(index) = &mut scan
                        && request
                            .edits
                            .is_none_or(|edits| edits.into_iter().any(|edit| index.edited(edit).is_none()))
                    {
                        scan = None;
                    }
                    let scan = scan.get_or_insert_with(|| Scan::new(format, request.text.lines_len()));
                    if request.refresh {
                        scan.refresh();
                    }
                    let page = scan.batch(
                        Document {
                            text: &request.text,
                            checker: &checker,
                            ignored: &ignored,
                        },
                        request.view,
                        request.need_page,
                    );
                    let _ = reply.try_send(page);
                }
            })
            .detach();
        Some(Self {
            format,
            dictionary,
            jobs,
        })
    }

    pub(super) fn matches(&self, format: Prose) -> bool {
        self.format == format && self.current()
    }

    pub(super) fn current(&self) -> bool {
        self.dictionary.is_current() && !self.jobs.is_closed()
    }

    pub(super) fn run(&self, request: Request) -> async_channel::Receiver<Batch> {
        let (reply, result) = async_channel::bounded(1);
        let _ = self.jobs.try_send((request, reply));
        result
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.jobs.same_channel(&other.jobs)
    }
}
