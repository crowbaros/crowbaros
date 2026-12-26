use crowbar_actions::job::{OnProgress, Progress, StepName};
use crowbar_actions::software::PendingPackage;
use crowbar_actions::vendor_apps::VendorAppUpdateItem;
use crowbar_ipc::root_helper::OutputStream;

#[derive(Clone, Copy)]
pub(crate) enum Output<'a> {
    Discard,
    Reported(OnProgress<'a>),
}

impl Output<'_> {
    fn report(&self, progress: Progress<'_>) {
        match self {
            Self::Discard => {}
            Self::Reported(on) => on(progress),
        }
    }

    pub(crate) fn chunk(&self, stream: OutputStream, text: &str) {
        self.report(Progress::Text(stream, text));
    }

    pub(crate) fn step(&self, step: StepName) {
        self.report(Progress::Step(step));
    }

    pub(crate) fn bytes(&self, done: u64, total: Option<u64>) {
        self.report(Progress::Bytes { done, total });
    }

    pub(crate) fn packages(&self, packages: &[String], noted: &[String]) {
        self.report(Progress::Packages { packages, noted });
    }

    pub(crate) fn plan(&self, pending: &[PendingPackage]) {
        self.report(Progress::Plan(pending));
    }

    pub(crate) fn updated(&self, app: &VendorAppUpdateItem) {
        let updated_to = match app.status.as_str() {
            "updated" => app.release.as_deref(),
            "up_to_date" => None,
            _ => return,
        };
        self.report(Progress::UpToDate {
            app: &app.name,
            updated_to,
        });
    }

    pub(crate) fn out_line(&self, line: &str) {
        self.chunk(OutputStream::Stdout, &format!("{line}\n"));
    }

    pub(crate) fn err_line(&self, line: &str) {
        self.chunk(OutputStream::Stderr, &format!("{line}\n"));
    }
}
