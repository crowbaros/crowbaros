use std::path::PathBuf;

use super::apply::{Preflight, Readied, preflight_install, refuse_mismatch};
use super::lifecycle::{Lookup, Missed, Newer, look_up, put_if_unchanged, running_now};
use super::side_by_side::side_by_side;
use super::{Context, label, refuse_systems_root, unmet_packages};
use crate::output::Output;
use crate::store::Record;
use crate::{digest, fetch, journal, version};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{OnProgress, Progress};
use crowbar_actions::vendor_apps::{
    PlannedApp, PlannedUpdates, PutInPlace, VendorAppCheckItem, VendorAppCheckStatus, VendorAppProcess,
};
use crowbar_ipc::process::start_time;
use crowbar_ipc::root_helper::OutputStream;

const FETCHED: &str = ".download-";
const RUNS_A_COMMAND_AS_ROOT: &str = "Its recipe runs a command as root. Update it by itself.";

pub(crate) struct Planned {
    cx: Context,
    apps: Vec<PlannedApp>,
    ready: Vec<Ready>,
    missed: Vec<VendorAppCheckItem>,
    reached_a_vendor: bool,
}

struct Ready {
    newer: Newer,
    record: Record,
    expected: digest::Expected,
}

fn said_to(on: OnProgress<'_>) -> impl FnMut(OutputStream, &str) + '_ {
    move |stream, text| on(Progress::Text(stream, text))
}

pub(crate) fn plan_updates(cx: Context, on: OnProgress<'_>) -> Result<Planned, ActionError> {
    refuse_systems_root()?;
    let installed = {
        let _lock = journal::lock(&cx.home, &mut Output::Captured(&mut said_to(on))).map_err(ActionError::io)?;
        cx.home.installed().map_err(ActionError::io)?
    };
    let mut planned = Planned {
        cx,
        apps: Vec::new(),
        ready: Vec::new(),
        missed: Vec::new(),
        reached_a_vendor: false,
    };
    let looked_up = side_by_side(installed.into_iter().collect(), |(name, record)| {
        planned.clear_fetched(&name);
        let found = look_up(&planned.cx, &name, &record);
        let reached = matches!(found, Ok(Lookup::Newer(_) | Lookup::UpToDate { .. }));
        let mut out = Output::Captured(&mut said_to(on));
        let found = found.and_then(|found| planned.get_ready(&name, record, found, &mut out));
        (name, reached, found)
    });
    for (name, reached, found) in looked_up {
        planned.reached_a_vendor |= reached;
        match found {
            Ok(Some((app, ready))) => {
                planned.apps.push(app);
                planned.ready.push(ready);
            }
            Ok(None) => {}
            Err(missed) => {
                let status = match &missed {
                    Missed::Unreached(_) => VendorAppCheckStatus::Unreachable,
                    Missed::Unusable(_) => VendorAppCheckStatus::Failed,
                };
                planned.missed.push(VendorAppCheckItem {
                    label: label(&planned.cx, &name),
                    name,
                    status,
                    release: None,
                    version: None,
                    message: Some(ActionError::from(missed).message),
                    running: Vec::new(),
                    download: None,
                });
            }
        }
    }
    Ok(planned)
}

impl Planned {
    fn get_ready(
        &self,
        name: &str,
        record: Record,
        found: Lookup,
        out: &mut Output<'_>,
    ) -> Result<Option<(PlannedApp, Ready)>, Missed> {
        let Lookup::Newer(newer) = found else {
            return Ok(None);
        };
        let recipe = newer.found.entry.download();
        if recipe.root.as_ref().is_some_and(|root| !root.install.is_empty()) {
            return Err(ActionError::unavailable(RUNS_A_COMMAND_AS_ROOT).into());
        }
        let expected = match preflight_install(
            &self.cx,
            &newer.found,
            &newer.release,
            &newer.machine,
            Some(&record),
            out,
        )? {
            Preflight::Proceed(expected) => expected,
            Preflight::Skipped(_) => return Ok(None),
        };
        let app = PlannedApp {
            name: name.to_string(),
            label: label(&self.cx, name),
            from: newer
                .reported
                .as_ref()
                .ok()
                .map(|line| version::number(line).unwrap_or(line).to_string()),
            release: newer.release.tag.clone(),
            download: newer.asset_size(),
            packages: unmet_packages(recipe, out),
        };
        let ready = Ready {
            newer: *newer,
            record,
            expected,
        };
        Ok(Some((app, ready)))
    }

    fn fetched(&self, name: &str) -> PathBuf {
        self.cx.home.apps().join(format!("{FETCHED}{name}"))
    }

    fn clear_fetched(&self, name: &str) {
        let _ = std::fs::remove_file(self.fetched(name));
    }
}

impl Drop for Planned {
    fn drop(&mut self) {
        for app in &self.apps {
            self.clear_fetched(&app.name);
        }
    }
}

impl PlannedUpdates for Planned {
    fn apps(&self) -> &[PlannedApp] {
        &self.apps
    }

    fn reached_a_vendor(&self) -> bool {
        self.reached_a_vendor
    }

    fn missed(&self) -> &[VendorAppCheckItem] {
        &self.missed
    }

    fn fetch(&self, app: usize, on: OnProgress<'_>, given_up: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError> {
        let ready = &self.ready[app];
        let asset = ready.newer.asset().map_err(ActionError::unavailable)?;
        let to = self.fetched(&self.apps[app].name);
        said_to(on)(OutputStream::Stdout, &format!("Downloading {}\n", asset.url));
        let on_bytes = |done, total: Option<u64>| {
            on(Progress::Bytes {
                done,
                total: total.or(asset.size),
            });
        };
        let got = fetch::download(&asset.url, &to, &ready.newer.release.redirects, &on_bytes, given_up)
            .map_err(ActionError::unavailable)?;
        refuse_mismatch(&ready.expected, &got).map_err(|e| {
            self.clear_fetched(&self.apps[app].name);
            ActionError::io(e)
        })
    }

    fn put(&self, app: usize, on: OnProgress<'_>) -> Result<PutInPlace, ActionError> {
        let ready = &self.ready[app];
        let found = &ready.newer.found;
        let ran: Vec<(VendorAppProcess, Option<u64>)> = running_now(&self.cx, found, &ready.record)
            .into_iter()
            .map(|process| {
                let began = start_time(process.pid);
                (process, began)
            })
            .collect();
        let mut said = said_to(on);
        let mut out = Output::Captured(&mut said);
        let fetched = self.fetched(&found.name);
        let readied = Readied {
            expected: Some(ready.expected.clone()),
            fetched: Some(&fetched),
        };
        let item = put_if_unchanged(
            &self.cx,
            found,
            &ready.newer.release,
            &ready.record,
            0,
            readied,
            &mut out,
        )?;
        let still_running = ran
            .into_iter()
            .filter(|(process, began)| began.is_some() && start_time(process.pid) == *began)
            .map(|(process, _)| process)
            .collect();
        Ok(PutInPlace { item, still_running })
    }
}
