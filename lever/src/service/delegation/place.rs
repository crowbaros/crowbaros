use super::super::proposed::{Place, Proposed};
use super::super::workspace::copy_request;
use super::ordinary::CHANGED;
use super::refusal::{Refusal, denied};
use crate::project::copies::launch_start;
use crate::store::{full_path, meeting};
use crowbar_protocol::lever::{Assignment, CopyStart, LaunchCopy, LaunchWorkspace, SHARE_INSTEAD};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) const ONLY_READS: &str = "This assignment asks for its own copy, and a delegate here could only read.";
pub(super) const NO_PROJECT: &str = "This folder is in no project, so Lever can’t keep a copy of it. Work in the folder, or ask the person to add it as a project.";
pub(super) const ANOTHER_PROJECT: &str = "This thread works in a copy of one project but belongs to another, so Lever can’t give it a further copy. Work in the folder.";
const BY_DEFAULT: &str = "This project starts work in copies.";

pub(super) struct Member<'a> {
    after: &'a [u32],
    gets_these_files: bool,
    shares: Vec<(&'a str, String)>,
    may_copy: Option<String>,
}

impl<'a> Member<'a> {
    pub(super) fn of<E>(
        choice: &'a Assignment,
        proposed: &Proposed,
        cwd: &'a str,
        copied: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<Self, E> {
        let place = proposed.writes_in();
        let shares = place == Some(&Place::Folder);
        let nobody_chose = shares && choice.workspace.is_none() && choice.continue_child.is_none();
        Ok(Self {
            after: &choice.after,
            gets_these_files: proposed.place() == Some(&Place::Folder) || place.is_some_and(copies_current_work),
            shares: files_named(cwd, choice).filter(|_| shares).collect(),
            may_copy: if nobody_chose { copied()? } else { None }.filter(|root| root == cwd),
        })
    }

    pub(super) fn is_open(&self) -> bool {
        self.may_copy.is_some()
    }
}

pub(super) struct AtWork {
    pub(super) thread: String,
    pub(super) name: String,
    pub(super) files: BTreeSet<String>,
}

pub(super) struct Around {
    pub(super) by_default: bool,
    pub(super) not_counted: Vec<String>,
    pub(super) beginning: Vec<String>,
    pub(super) at_work: Vec<AtWork>,
}

pub(super) fn files_named<'a>(cwd: &'a str, choice: &'a Assignment) -> impl Iterator<Item = (&'a str, String)> {
    let full = move |file: &'a String| Some((file.as_str(), full_path(Path::new(cwd), Path::new(file))?));
    choice.files.iter().filter_map(full)
}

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
        Place::Copy { options, why, .. } => {
            own_copy(options, why.as_ref(), writes, copied).map_err(|refusal| match refusal {
                Refusal::Access(reason) => denied(with_way_out(reason, why.is_some())),
                refusal => refusal,
            })
        }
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
        return Err(denied(if why.is_some() { CHANGED } else { ONLY_READS }));
    }
    let of = copied()?;
    copy_request("project", &of, options).map_err(Refusal::Request)?;
    Ok(Place::Copy {
        of,
        options: Box::new(options.clone()),
        why: why.cloned(),
    })
}

pub(super) fn with_way_out(reason: String, lever_chose: bool) -> String {
    if lever_chose {
        format!("{reason} {SHARE_INSTEAD}")
    } else {
        reason
    }
}

pub(super) fn follows(after: &[&[u32]], later: usize, earlier: usize) -> bool {
    after[later]
        .iter()
        .filter_map(|position| (*position as usize).checked_sub(1))
        .filter(|before| *before < later)
        .any(|before| before == earlier || follows(after, before, earlier))
}

pub(super) fn set_apart(members: &[Member<'_>], around: &Around) -> Vec<Option<Place>> {
    let after: Vec<_> = members.iter().map(|member| member.after).collect();
    let stays = |at: usize| {
        let mut others = members.iter().enumerate();
        others.any(|(other, member)| {
            member.gets_these_files && follows(&after, other, at) || member.is_open() && follows(&after, at, other)
        })
    };
    let in_order = |at: usize, other: usize| follows(&after, at, other) || follows(&after, other, at);
    let shared = |at: usize| {
        let meets = |theirs: &str| {
            let mut own = members[at].shares.iter();
            own.find(|(_, full)| meeting(full, theirs).is_some())
                .map(|(named, _)| *named)
        };
        let here = members.iter().enumerate();
        let here = here
            .filter(|(other, _)| *other != at && !in_order(at, *other))
            .flat_map(|(_, other)| other.shares.iter().map(|(_, full)| full));
        let delegate = here.chain(&around.beginning).find_map(|file| meets(file));
        delegate.map(|file| (file, "another delegate here")).or_else(|| {
            let counted = around
                .at_work
                .iter()
                .filter(|other| !around.not_counted.contains(&other.thread));
            counted
                .flat_map(|other| other.files.iter().map(move |file| (file, other.name.as_str())))
                .find_map(|(file, name)| Some((meets(file)?, name)))
        })
    };
    let apart = |(at, member): (usize, &Member<'_>)| {
        let of = member.may_copy.clone()?;
        if stays(at) {
            return None;
        }
        let why = if around.by_default {
            BY_DEFAULT.to_owned()
        } else {
            let (file, name) = shared(at)?;
            let file = if file == "." { "This folder" } else { file };
            format!("{file} is also expected to be changed by {name}.")
        };
        Some(Place::Copy {
            of,
            options: Box::default(),
            why: Some(why),
        })
    };
    members.iter().enumerate().map(apart).collect()
}

fn copies_current_work(place: &Place) -> bool {
    match place {
        Place::Copy { options, .. } => launch_start(options).is_ok_and(|start| start == CopyStart::Current),
        _ => false,
    }
}

pub(super) fn elsewhere(places: &[Place], copy_of: impl Fn(usize) -> Option<String>) -> Option<Vec<Place>> {
    if places.contains(&Place::Folder) {
        let apart = |(at, place): (usize, &Place)| match place {
            Place::Folder => Some(Place::Copy {
                of: copy_of(at)?,
                options: Box::default(),
                why: None,
            }),
            place => Some(place.clone()),
        };
        return places.iter().enumerate().map(apart).collect();
    }
    (!places.is_empty() && places.iter().all(copies_current_work)).then(|| vec![Place::Folder; places.len()])
}

#[cfg(test)]
mod tests {
    use super::{
        Around, AtWork, CHANGED, Member, NO_PROJECT, ONLY_READS, Place, chosen_place, denied, elsewhere, set_apart,
        still_possible,
    };
    use crate::service::delegation::refusal::Refusal;
    use crate::service::proposed::{Given, Proposed};
    use crate::store::{full_path, meeting};
    use crowbar_protocol::lever::{Assignment, CopyStart, DelegateAccess, LaunchCopy, LaunchWorkspace, ProjectCopy};
    use std::convert::Infallible;
    use std::path::Path;

    #[test]
    fn a_copy_that_was_asked_for_is_given_or_refused_and_nothing_else_is_ever_copied() {
        let copy = LaunchCopy {
            branch: Some("draft".into()),
            ..LaunchCopy::default()
        };
        let own = |why: Option<&str>| Place::Copy {
            of: "/work/Book".into(),
            options: Box::new(copy.clone()),
            why: why.map(str::to_owned),
        };
        let asked = [
            None,
            Some(LaunchWorkspace::Root { folder: None }),
            Some(LaunchWorkspace::Copy(Box::new(copy.clone()))),
        ];
        for writes in [false, true] {
            for possible in [false, true] {
                let copied = || {
                    let folder = possible.then(|| "/work/Book".to_owned());
                    folder.ok_or_else(|| denied(NO_PROJECT))
                };
                let first = asked.iter().map(|asked| {
                    let wants = matches!(asked, Some(LaunchWorkspace::Copy(_)));
                    (wants, None, chosen_place(asked.as_ref(), writes, copied))
                });
                let again = [None, Some("Because.")].map(|why| (true, why, still_possible(&own(why), writes, copied)));
                let folder = (false, None, still_possible(&Place::Folder, writes, copied));
                for (wants, chosen, place) in first.chain(again).chain([folder]) {
                    let case = format!("wants a copy: {wants}, {chosen:?}, writes: {writes}, possible: {possible}");
                    match place {
                        Ok(Place::Folder) => assert!(!wants, "{case}"),
                        Ok(place) => {
                            assert!(wants && writes && possible, "{case}");
                            assert_eq!(place, own(chosen), "{case}");
                        }
                        Err(Refusal::Access(reason)) => {
                            assert!(wants && !(writes && possible), "{case}");
                            let why = match (writes, chosen) {
                                (true, _) => NO_PROJECT,
                                (false, None) => ONLY_READS,
                                (false, Some(_)) => CHANGED,
                            };
                            let way_out = " Give workspace as root to share the folder.";
                            let expected = format!("{why}{}", if chosen.is_some() { way_out } else { "" });
                            assert_eq!(reason, expected, "{case}");
                        }
                        _ => panic!("{case}"),
                    }
                }
            }
        }
    }

    const ROOT: &str = "/work/Book";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Asked {
        Nothing,
        Root,
        Copy,
        CopyOfACommit,
        GoesOnHere,
        GoesOnInItsCopy,
    }

    const ASKED: [Asked; 6] = [
        Asked::Nothing,
        Asked::Root,
        Asked::Copy,
        Asked::CopyOfACommit,
        Asked::GoesOnHere,
        Asked::GoesOnInItsCopy,
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Possible {
        No,
        OnlyIfAsked,
        Yes,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Order {
        AtOnce,
        After,
        ThroughAReader,
    }

    fn own_copy() -> Box<ProjectCopy> {
        let folder = serde_json::json!({"path":"/copies/one","identity":"one"});
        let copy = serde_json::json!({"id":"one","project":"p","key":"k","source":folder,"working":folder,
            "start":"current","created_at":1,"files":0,"bytes":0,"exclusions":[]});
        serde_json::from_value(copy).unwrap()
    }

    fn assignment(asked: Asked, file: Option<&str>, after: &[u32]) -> Assignment {
        let goes_on = matches!(asked, Asked::GoesOnHere | Asked::GoesOnInItsCopy);
        Assignment {
            role: None,
            instance: "fake".into(),
            model: "example".into(),
            effort: "high".into(),
            purpose: None,
            brief: "Write.".into(),
            access: None,
            replaces_task: None,
            continue_child: goes_on.then(|| "t-one".into()),
            context: None,
            files: file.map(str::to_owned).into_iter().collect(),
            done_when: None,
            stop_when: None,
            deadline: None,
            after: after.to_vec(),
            workspace: match asked {
                Asked::Root => Some(LaunchWorkspace::Root { folder: None }),
                Asked::Copy => Some(LaunchWorkspace::Copy(Box::default())),
                Asked::CopyOfACommit => Some(LaunchWorkspace::Copy(Box::new(LaunchCopy {
                    start: Some(CopyStart::Revision("HEAD".into())),
                    ..LaunchCopy::default()
                }))),
                _ => None,
            },
        }
    }

    fn first_place(asked: Asked, choice: &Assignment, writes: bool, possible: Possible) -> Proposed {
        let copied = || match possible {
            Possible::No => Err(denied(NO_PROJECT)),
            _ => Ok(ROOT.to_owned()),
        };
        let place = match asked {
            Asked::GoesOnHere => Ok(Place::Folder),
            Asked::GoesOnInItsCopy => Ok(Place::Own(own_copy())),
            _ => chosen_place(choice.workspace.as_ref(), writes, copied),
        };
        match place {
            Ok(place) => Proposed::Start {
                given: if writes {
                    Given::Parent("full-access".into())
                } else {
                    Given::Limited(DelegateAccess::Commands, None)
                },
                chosen: None,
                less: None,
                place,
            },
            Err(_) => Proposed::Refused {
                access: DelegateAccess::Parent,
                reason: "No.".into(),
                unavailable: false,
            },
        }
    }

    fn placed(choices: &[Assignment], proposed: &mut [Proposed], possible: Possible, around: &Around) {
        let cwd = if possible == Possible::OnlyIfAsked {
            "/work/Book/part"
        } else {
            ROOT
        };
        let copied = || Ok::<_, Infallible>((possible != Possible::No).then(|| ROOT.to_owned()));
        let members: Vec<_> = choices
            .iter()
            .zip(&*proposed)
            .map(|(choice, member)| Member::of(choice, member, cwd, copied).unwrap())
            .collect();
        let apart = set_apart(&members, around);
        for (member, place) in proposed.iter_mut().zip(apart) {
            if let Some(place) = place {
                member.moved_to(place);
            }
        }
    }

    fn at_work(thread: &str, file: &str) -> AtWork {
        AtWork {
            thread: thread.into(),
            name: format!("“{thread}”"),
            files: [full_path(Path::new(ROOT), Path::new(file)).unwrap()].into(),
        }
    }

    #[test]
    fn only_a_fresh_writer_nobody_chose_for_is_set_apart_and_only_for_the_project_or_a_likely_overlap() {
        let files = [None, Some("src"), Some("src/one.rs"), Some("notes")];
        let mut set = 0;
        for case in 0..6 * 6 * 4 * 4 * 4 * 3 * 3 * 2 * 5 {
            let mut rest = case;
            let mut next = |of: usize| {
                let at = rest % of;
                rest /= of;
                at
            };
            let asked = [ASKED[next(6)], ASKED[next(6)]];
            let named = [files[next(4)], files[next(4)]];
            let can_write = next(4);
            let writes = [can_write & 1 == 1, can_write & 2 == 2];
            let possible = [Possible::No, Possible::OnlyIfAsked, Possible::Yes][next(3)];
            let order = [Order::AtOnce, Order::After, Order::ThroughAReader][next(3)];
            let by_default = next(2) == 1;
            let others = next(5);
            let after: [&[u32]; 3] = match order {
                Order::AtOnce => [&[], &[], &[]],
                Order::After => [&[], &[], &[1]],
                Order::ThroughAReader => [&[], &[1], &[2]],
            };
            let choices = [
                assignment(asked[0], named[0], after[0]),
                assignment(Asked::Nothing, None, after[1]),
                assignment(asked[1], named[1], after[2]),
            ];
            let mut proposed = [
                first_place(asked[0], &choices[0], writes[0], possible),
                first_place(Asked::Nothing, &choices[1], false, possible),
                first_place(asked[1], &choices[2], writes[1], possible),
            ];
            let before = proposed.clone();
            let around = Around {
                by_default,
                not_counted: vec!["giver".into(), "above".into()],
                beginning: (others == 4)
                    .then(|| full_path(Path::new(ROOT), Path::new("src")).unwrap())
                    .into_iter()
                    .collect(),
                at_work: match others {
                    1 => vec![at_work("stranger", "src")],
                    2 => vec![at_work("giver", "src")],
                    3 => vec![at_work("above", "src")],
                    _ => Vec::new(),
                },
            };
            placed(&choices, &mut proposed, possible, &around);
            let case = format!(
                "{asked:?} {named:?} {writes:?} {possible:?} {order:?} {by_default} {others}: {before:?} {proposed:?}"
            );
            assert_eq!(proposed[1], before[1], "{case}");
            let meets = |one: Option<&str>, other: Option<&str>| {
                one.zip(other).is_some_and(|(one, other)| meeting(one, other).is_some())
            };
            for (at, other) in [(0, 2), (2, 0)] {
                let index = |at: usize| at / 2;
                let (mine, theirs) = (named[index(at)], named[index(other)]);
                let open =
                    before[at].shares_the_folder() && asked[index(at)] == Asked::Nothing && possible == Possible::Yes;
                let beside = before[other].shares_the_folder();
                let sibling = beside && order == Order::AtOnce && meets(mine, theirs);
                let around_it = matches!(others, 1 | 4) && meets(mine, Some("src"));
                let checks_the_folder = before[other].place() == Some(&Place::Folder);
                let checked_in_a_copy =
                    asked[index(other)] == Asked::Copy && matches!(before[other].place(), Some(Place::Copy { .. }));
                let stays = order != Order::AtOnce
                    && if at == 0 {
                        order == Order::ThroughAReader || checks_the_folder || checked_in_a_copy
                    } else {
                        beside && asked[index(other)] == Asked::Nothing
                    };
                if !(open && !stays && (by_default || sibling || around_it)) {
                    assert_eq!(proposed[at], before[at], "{case}");
                    continue;
                }
                set += 1;
                let Some(Place::Copy { of, options, why }) = proposed[at].place() else {
                    panic!("{case}");
                };
                assert_eq!((of.as_str(), &**options), (ROOT, &LaunchCopy::default()), "{case}");
                let named = mine.unwrap_or_default();
                let expected = match (by_default, sibling || others == 4) {
                    (true, _) => "This project starts work in copies.".to_owned(),
                    (false, true) => format!("{named} is also expected to be changed by another delegate here."),
                    (false, false) => format!("{named} is also expected to be changed by “stranger”."),
                };
                assert_eq!(why.as_ref(), Some(&expected), "{case}");
            }
        }
        assert!(set > 1000, "{set}");
    }

    #[test]
    fn the_other_answer_moves_every_writer_or_is_not_offered_and_gives_the_first_places_back() {
        let copy = |start: Option<CopyStart>| Place::Copy {
            of: ROOT.into(),
            options: Box::new(LaunchCopy {
                start,
                ..LaunchCopy::default()
            }),
            why: None,
        };
        let kinds = [
            Place::Folder,
            copy(None),
            copy(Some(CopyStart::Revision("HEAD".into()))),
            copy(Some(CopyStart::Branch("draft".into()))),
            copy(Some(CopyStart::RecoveryPoint(crowbar_protocol::lever::RecoveryStart {
                thread: "t-book".into(),
                turn: 1,
            }))),
        ];
        let choices = kinds.len();
        assert_eq!(elsewhere(&[], |_| Some(ROOT.into())), None);
        for count in 1..=3_u32 {
            for case in 0..choices.pow(count) {
                for unable in 0..=count as usize {
                    let places: Vec<_> = (0..count)
                        .map(|at| kinds[case / choices.pow(at) % choices].clone())
                        .collect();
                    let can = |at: usize| (at != unable).then(|| ROOT.to_owned());
                    let moved = elsewhere(&places, can);
                    let shares = |place: &Place| *place == Place::Folder;
                    let any = places.iter().any(shares);
                    let stuck = places.get(unable).is_some_and(shares);
                    let current = places.iter().all(|place| *place == kinds[1]);
                    let Some(moved) = moved else {
                        assert!(any && stuck || !any && !current, "{places:?} {unable}");
                        continue;
                    };
                    assert!(any && !stuck || current, "{places:?} {unable}");
                    for (before, after) in places.iter().zip(&moved) {
                        let expected = match (any, before) {
                            (true, Place::Folder) => &kinds[1],
                            (true, before) => before,
                            (false, _) => &Place::Folder,
                        };
                        assert_eq!(after, expected, "{places:?}");
                    }
                    if places.iter().all(|place| *place == places[0]) {
                        assert_eq!(elsewhere(&moved, |_| Some(ROOT.into())), Some(places));
                    }
                }
            }
        }
    }
}
