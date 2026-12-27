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

fn settle_file(book: &Book, places: &Places<'_>, change: &Change, point: &Point) -> Result<Swapped, Trouble> {
    let Some(temporary) = change.temporary.as_deref().map(OsStr::new) else {
        return Ok(Swapped::Done);
    };
    let step = Progress::load(book, &point.id, &change.path)?;
    let missing =
        || lost("The folder for this file is missing or was replaced. Return the original folder and review again.");
    let Some(mut place) = places.place(&change.path, None)? else {
        if point.staged {
            return Err(missing().into());
        }
        return Ok(Swapped::Left);
    };
    if let Some(folder) = step.as_ref().and_then(|step| step.folder.as_ref())
        && *folder != DirectoryIdentity::of(&place.folder)?.0
    {
        return Err(missing().into());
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

fn settle_one(book: &mut Book, point: &Point, scope: &Scope, registered: &[String]) -> Result<(), Trouble> {
    let mut places = Places::open(point.base()?, &point.scope, scope, registered)?;
    places.integration = book.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM integrations WHERE point=?1)",
        [&point.parent],
        |row| row.get(0),
    )?;
    let (mut done, mut kept, mut ended) = (Done::default(), Vec::new(), Ended::Interrupted);
    for change in book.changes(&point.id)? {
        match settle_file(book, &places, &change, point) {
            Ok(swapped) => done.record(
                swapped,
                change.path,
                change.temporary.as_deref().unwrap_or_default(),
                &mut kept,
            ),
            Err(_) => ended = Ended::NotYet,
        }
    }
    finish(book, &point.id, &done, &kept, ended)?;
    Ok(())
}

pub(in crate::project::recovery) fn settle(
    book: &mut Book,
    turn: &str,
    scope: &Scope,
    registered: &[String],
) -> Result<(), ProjectError> {
    let unfinished: Vec<String> = book
        .conn
        .prepare("SELECT id FROM points WHERE parent=?1 AND ended=0")
        .and_then(|mut query| query.query_map([turn], |row| row.get(0))?.collect())
        .map_err(|error| storage(&error))?;
    for id in unfinished {
        if let Some(point) = book.point(&id)? {
            let _ = settle_one(book, &point, scope, registered);
        }
    }
    Ok(())
}
