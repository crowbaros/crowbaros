use super::*;

fn preserved(written: bool, present: bool) -> Swapped {
    match (written, present) {
        (true, true) => Swapped::DoneBeside,
        (true, false) => Swapped::Done,
        (false, true) => Swapped::Beside,
        (false, false) => Swapped::Left,
    }
}

fn recorded(book: &Book, point: &Point, change: &Change, place: &Place, temporary: &OsStr) -> Result<Swapped, Trouble> {
    let step = &place.progress;
    let beside = progress::at(place, temporary)?;
    if step.written {
        return match change.before {
            Some(before) => place.release_original(temporary, before),
            None => Ok(preserved(true, beside.is_some())),
        };
    }
    if step.created.is_some() && beside == step.created {
        return place.discard(temporary, change.after);
    }
    let displaced = step.original.is_some() && beside == step.original;
    let at = progress::at(place, &place.name)?;
    let installed = step.created.is_some() && step.created == at;
    if displaced && let Some(before) = change.before {
        if place.read(temporary).matches(Some(before)) {
            Progress::mark_written(book, &point.id, &change.path)?;
            return place.release_original(temporary, before);
        }
        if (installed || change.after.is_none() && at.is_none()) && place.read(&place.name).matches(change.after) {
            let rollback = put_back(place, temporary, change.after);
            if rollback == Swapped::Left {
                return Ok(rollback);
            }
        }
    }
    let earlier = progress::earlier_inode(step.original, beside) && place.read(temporary).matches(change.before)
        || progress::earlier_inode(step.created, at) && place.read(&place.name).matches(change.after);
    let written = installed || displaced || earlier;
    if written {
        Progress::mark_written(book, &point.id, &change.path)?;
    }
    Ok(preserved(written, beside.is_some()))
}

fn settle_file(
    book: &Book,
    places: &Places<'_>,
    change: &Change,
    point: &Point,
    applying: bool,
) -> Result<Swapped, Trouble> {
    let Some(temporary) = change.temporary.as_deref().map(OsStr::new) else {
        return Ok(Swapped::Done);
    };
    let step = Progress::load(book, &point.id, &change.path)?;
    let unavailable = || {
        if !point.staged {
            if places.integration
                && change.before.is_none()
                && change.path.contains('/')
                && step
                    .as_ref()
                    .is_some_and(|step| step.folder.is_none() && step.created.is_none())
                && access::saved_folders(book, &point.id, &change.path)?.is_empty()
            {
                return Ok(Swapped::Left);
            }
            return Ok(preserved(false, change.after.is_some()));
        }
        if step.as_ref().is_some_and(|step| step.written) {
            if applying && change.before.is_some() {
                return Ok(Swapped::AwaitingCleanup);
            }
            return Ok(preserved(true, change.before.is_some()));
        }
        Err(
            lost("The folder for this file is missing or was replaced. Return the original folder and review again.")
                .into(),
        )
    };
    let Ok(Some(mut place)) = places.place(&change.path, None) else {
        return unavailable();
    };
    if let Some(folder) = step.as_ref().and_then(|step| step.folder.as_ref())
        && *folder != DirectoryIdentity::of(&place.folder)?.0
    {
        return unavailable();
    }
    if !point.staged {
        if let Some(step) = step
            && let Some(after) = change.after
            && let Some(bytes) = book.contents(&after.digest)?
        {
            place.progress = step;
            return place.clean_partial(temporary, &bytes);
        }
        return Ok(preserved(false, progress::at(&place, temporary)?.is_some()));
    }
    if let Some(step) = step {
        place.progress = step;
        return recorded(book, point, change, &place, temporary);
    }
    let beside = place.read(temporary);
    let now = place.read(&place.name);
    let deleted = !places.integration
        && change.before.is_some()
        && change.after.is_none()
        && matches!(now, Now::Absent)
        && matches!(beside, Now::Absent);
    let written = deleted
        || change.before.is_some() && beside.matches(change.before)
        || change.after.is_some() && !now.holds(change.before) && !beside.matches(change.after);
    Ok(preserved(written, !matches!(beside, Now::Absent)))
}

fn settle_one(
    book: &mut Book,
    point: &Point,
    scopes: &[&Scope],
    registered: &[String],
    application: Option<&str>,
    settlement: &Arc<Settlement>,
) -> Result<(), Trouble> {
    let base = point.base()?;
    let available =
        (application.is_none() && point.scope.folders.len() > 1).then(|| available_scope(&point.scope, scopes));
    let saved = available.as_ref().unwrap_or(&point.scope);
    if saved.folders.is_empty() {
        return Ok(());
    }
    let mut places = Places::open(base, saved, scopes, registered)?;
    places.integration = application.is_some();
    places.settlement = Some(settlement.clone());
    let applying = application == Some(point.id.as_str());
    let (mut done, mut kept, mut ended) = (Done::default(), Vec::new(), Ended::Interrupted);
    for change in book.changes(&point.id)? {
        if change.temporary.is_some()
            && saved.folders.len() < point.scope.folders.len()
            && !point.covered_by(saved, &base.join(&change.path))
        {
            ended = Ended::NotYet;
            continue;
        }
        match settle_file(book, &places, &change, point, applying) {
            Ok(swapped) => done.record(
                swapped,
                change.path,
                change.temporary.as_deref().unwrap_or_default(),
                &mut kept,
            ),
            Err(_) => ended = Ended::NotYet,
        }
    }
    if let Some(apply) = application.filter(|_| !applying) {
        if !done.left.is_empty() {
            record_left(book, &point.id, &done.left, &kept)?;
        }
        access::remove_unused(book, &places, &point.id, apply)?;
        access::open_created(book, &places, &point.id, &done)?;
    }
    finish(book, &point.id, &done, &kept, ended, places.integration)?;
    let finished = ended != Ended::NotYet;
    if places.integration && point.ended != finished {
        settlement.record_receipt_change();
    }
    Ok(())
}

pub(in crate::project::recovery) fn settle(
    book: &mut Book,
    turn: &str,
    scopes: &[&Scope],
    registered: &[String],
    application: Option<&str>,
    settlement: &Arc<Settlement>,
) -> Result<(), ProjectError> {
    let unfinished: Vec<String> = book
        .conn
        .prepare(
            "SELECT id FROM points WHERE parent=?1 AND (NOT ended OR (id=?2 AND EXISTS(
               SELECT 1 FROM files f JOIN restore_steps s USING(point,path)
               WHERE f.point=?2 AND f.after AND f.temporary IS NOT NULL AND s.written)))",
        )
        .and_then(|mut query| {
            query
                .query_map(rusqlite::params![turn, application], |row| row.get(0))?
                .collect()
        })
        .map_err(|error| storage(&error))?;
    for id in unfinished {
        if let Some(point) = book.point(&id)? {
            let _ = settle_one(book, &point, scopes, registered, application, settlement);
        }
    }
    Ok(())
}
