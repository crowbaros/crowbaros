// SPDX-License-Identifier: MIT

use super::{Head, MAX_JSON_BYTES, SavedAppearance, files, valid_id, wallpaper};
use rustix::fs::{AtFlags, unlinkat};
use std::{collections::BTreeSet, fs, io, ops::RangeInclusive, path::Path};

const RETAINED: usize = 30;
pub(super) const MAX_PINS: usize = 2048;

fn oldest_recent(head: &Head) -> u64 {
    head.revision.saturating_sub(RETAINED as u64) + 1
}

pub(super) fn page(head: &Head, before: Option<u64>, limit: usize) -> Option<(RangeInclusive<u64>, Option<u64>)> {
    let upper = before.map_or(head.revision, |n| n.saturating_sub(1).min(head.revision));
    let oldest = oldest_recent(head);
    let pins = head
        .pins
        .range(..=upper.min(oldest - 1))
        .rev()
        .map(|(&number, _)| number);
    let mut numbers = (oldest..=upper).rev().chain(pins);
    let lower = numbers.by_ref().take(limit).last()?;
    let next = numbers.next().map(|_| lower);
    Some((lower..=upper, next))
}

pub(super) fn retained(
    dir: &Path,
    head: &Head,
    range: RangeInclusive<u64>,
) -> io::Result<Vec<(String, SavedAppearance)>> {
    let mut entries = Vec::new();
    let oldest = oldest_recent(head);
    if *range.end() >= oldest && *range.start() <= head.revision {
        let mut record = head.record.clone();
        for revision in ((*range.start()).max(oldest)..=head.revision).rev() {
            if head.pins.get(&revision).is_some_and(|pin| pin != &record) {
                return Err(files::invalid(
                    "The pinned appearance does not match the committed change.",
                ));
            }
            let saved = Head::load_record(dir, revision, &record)?;
            let previous = saved.previous.clone();
            if range.contains(&revision) {
                entries.push((record, saved));
            }
            let Some(previous) = previous else {
                break;
            };
            record = previous;
        }
    }
    for (&number, id) in head.pins.range(range).rev().filter(|&(&number, _)| number < oldest) {
        let saved = Head::load_record(dir, number, id).map_err(|_| {
            files::invalid(format!(
                "Cannot verify pinned revision {number}. Restore its record from a backup or remove the pin."
            ))
        })?;
        entries.push((id.clone(), saved));
    }
    Ok(entries)
}

fn reachable(dir: &Path, head: &Head) -> io::Result<BTreeSet<String>> {
    let mut keep = BTreeSet::new();
    for (record, saved) in retained(dir, head, 1..=head.revision)? {
        keep.insert(format!("revision-{record}.json"));
        if let Some(image) = saved.artwork.picture {
            keep.insert(format!("wallpaper-{}.rgba", image.id));
        }
        if let Some(image) = saved.before.artwork.and_then(|artwork| artwork.picture) {
            keep.insert(format!("wallpaper-{}.rgba", image.id));
        }
    }
    Ok(keep)
}

fn is_object(dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    if let Some(id) = name
        .strip_prefix("revision-")
        .and_then(|name| name.strip_suffix(".json"))
    {
        return valid_id(id)
            && files::checked(&path, id, MAX_JSON_BYTES).is_ok_and(|bytes| {
                serde_json::from_slice::<SavedAppearance>(&bytes)
                    .is_ok_and(|saved| saved.schema_version == super::VERSION)
            });
    }
    if let Some(id) = name
        .strip_prefix("wallpaper-")
        .and_then(|name| name.strip_suffix(".rgba"))
    {
        return valid_id(id)
            && files::checked(&path, id, wallpaper::MAX_FILE_BYTES as u64)
                .is_ok_and(|bytes| wallpaper::decode(&bytes).is_ok());
    }
    false
}

pub(super) fn prune(dir: &Path, head: &Head) -> io::Result<()> {
    let keep = reachable(dir, head)?;
    let handle = fs::File::open(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(name) = name.to_str()
            && !keep.contains(name)
            && entry.file_type()?.is_file()
            && is_object(dir, name)
        {
            unlinkat(&handle, name, AtFlags::empty())?;
        }
    }
    Ok(())
}
