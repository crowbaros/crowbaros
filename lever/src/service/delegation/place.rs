use super::super::proposed::Place;
use super::super::workspace::copy_request;
use super::refusal::{Refusal, denied};
use crowbar_protocol::lever::{LaunchCopy, LaunchWorkspace};

pub(super) const ONLY_READS: &str = "This assignment asks for its own copy, and a delegate here could only read.";
pub(super) const NO_PROJECT: &str = "This folder is in no project, so Lever can’t keep a copy of it. Work in the folder, or ask the person to add it as a project.";

pub(super) fn chosen_place(
    asked: Option<&LaunchWorkspace>,
    writes: bool,
    copied: impl FnOnce() -> Result<String, Refusal>,
) -> Result<Place, Refusal> {
    match asked {
        Some(LaunchWorkspace::Copy(options)) => own_copy(options, None, writes, copied),
        _ => Ok(Place::Folder),
    }
}

pub(super) fn still_possible(
    place: &Place,
    writes: bool,
    copied: impl FnOnce() -> Result<String, Refusal>,
) -> Result<Place, Refusal> {
    match place {
        Place::Copy { options, why, .. } => own_copy(options, why.as_ref(), writes, copied),
        _ => Ok(place.clone()),
    }
}

fn own_copy(
    options: &LaunchCopy,
    why: Option<&String>,
    writes: bool,
    copied: impl FnOnce() -> Result<String, Refusal>,
) -> Result<Place, Refusal> {
    if !writes {
        return Err(denied(ONLY_READS));
    }
    let of = copied()?;
    copy_request("project", &of, options).map_err(Refusal::Request)?;
    Ok(Place::Copy {
        of,
        options: Box::new(options.clone()),
        why: why.cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::{NO_PROJECT, ONLY_READS, Place, chosen_place, denied, still_possible};
    use crate::service::delegation::refusal::Refusal;
    use crowbar_protocol::lever::{LaunchCopy, LaunchWorkspace};

    #[test]
    fn a_copy_that_was_asked_for_is_given_or_refused_and_nothing_else_is_ever_copied() {
        let copy = LaunchCopy {
            branch: Some("draft".into()),
            ..LaunchCopy::default()
        };
        let own = Place::Copy {
            of: "/work/Book".into(),
            options: Box::new(copy.clone()),
            why: Some("Because.".into()),
        };
        let asked = [
            None,
            Some(LaunchWorkspace::Root { folder: None }),
            Some(LaunchWorkspace::Copy(Box::new(copy))),
        ];
        for writes in [false, true] {
            for possible in [false, true] {
                let copied = || {
                    let folder = possible.then(|| "/work/Book".to_owned());
                    folder.ok_or_else(|| denied(NO_PROJECT))
                };
                let first = asked.iter().map(|asked| {
                    let wants = matches!(asked, Some(LaunchWorkspace::Copy(_)));
                    (wants, chosen_place(asked.as_ref(), writes, copied))
                });
                let again = [
                    (false, still_possible(&Place::Folder, writes, copied)),
                    (true, still_possible(&own, writes, copied)),
                ];
                for (wants, place) in first.chain(again) {
                    let case = format!("wants a copy: {wants}, writes: {writes}, possible: {possible}");
                    match place {
                        Ok(Place::Folder) => assert!(!wants, "{case}"),
                        Ok(Place::Copy { of, options, .. }) => {
                            assert!(wants && writes && possible, "{case}");
                            assert_eq!((of.as_str(), options.branch.as_deref()), ("/work/Book", Some("draft")));
                        }
                        Err(Refusal::Access(reason)) => {
                            assert!(wants, "{case}");
                            assert_eq!(reason, if writes { NO_PROJECT } else { ONLY_READS }, "{case}");
                        }
                        _ => panic!("{case}"),
                    }
                }
                if writes && possible {
                    assert!(still_possible(&own, writes, copied).is_ok_and(|place| place == own));
                }
            }
        }
    }
}
