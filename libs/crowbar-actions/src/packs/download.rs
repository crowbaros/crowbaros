// SPDX-License-Identifier: MIT

use super::{Pack, Progress, catalog::Download};
use crate::{
    ActionError,
    curl::{self, Curl, Failure, Request},
};
use sha2::{Digest, Sha256};

pub(super) fn cancelled() -> ActionError {
    ActionError::conflict("Stopped. Nothing was installed.")
}

fn request(download: &Download) -> Request<'static> {
    Request {
        url: download.url,
        accept: "Accept: application/octet-stream",
        user_agent: "CrowbarOS",
        limit: download.bytes,
        connect_secs: 15,
        total_secs: 60 * 60,
        ipv4_only: false,
        redirects: true,
        compressed: false,
    }
}

pub(super) fn fetch_checked(
    curl: &Curl,
    pack: &Pack,
    download: &Download,
    before: u64,
    progress: &Progress<'_>,
) -> Result<Vec<u8>, ActionError> {
    let check = |received| {
        (progress.downloaded)(before + received);
        if (progress.cancelled)() {
            Err(cancelled())
        } else {
            Ok(())
        }
    };
    let bytes = curl::read_https(curl, request(download), check).map_err(|failure| match failure {
        Failure::Stopped(error) => error,
        Failure::TooLong => mismatch(pack),
        Failure::Refused(status) => ActionError::unavailable(format!(
            "{} answered with status {status}. {} was not installed.",
            pack.site, pack.name
        )),
        Failure::Unavailable => ActionError::unavailable(format!(
            "Could not download {}. Check the connection and try again.",
            pack.name
        )),
    })?;
    if bytes.len() as u64 != download.bytes || format!("{:x}", Sha256::digest(&bytes)) != download.sha256 {
        return Err(mismatch(pack));
    }
    Ok(bytes)
}

fn mismatch(pack: &Pack) -> ActionError {
    ActionError::conflict(format!(
        "The download is not the release of {} that CrowbarOS knows. Nothing was installed.",
        pack.name
    ))
}
