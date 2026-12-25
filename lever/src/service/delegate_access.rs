use super::proposed::Given;
use super::thread_access::{acts_freely, has_full_access, within};
use crate::factory::{can_leave_out_commands, instances_share_modes};
use crowbar_protocol::lever::{DelegateAccess, HarnessInstanceConfig, HarnessKind, is_known_mode};

pub(super) const UNCONFIRMED: &str =
    "Lever can’t confirm the parent’s access in this folder. Check its mode in the parent thread, then try again.";
const NEEDS_PARENT: &str = "This assignment needs the parent’s access, which Lever can’t give this harness here.";
const UNMATCHED: &str = "Lever can’t match this harness to the parent’s access, so this delegate can only read.";
const FROM_COPY: &str = "A delegate from a project copy can only read for now.";
pub(super) const NO_LIMITED_SESSION: &str = "Lever can’t open a read-only session on this harness.";
const ONLY_READS: &str = "This child can only read. Continue it as it is or start a fresh one.";
const ASKS_OTHERWISE: &str = "This child’s mode and the parent’s differ in when they ask the person, so Lever can’t keep to both. Ask the person to change one, or start fresh.";
const LESS_THAN_PARENT: &str =
    "This child has less access than this thread. Continue it as it is or start a fresh one.";
const NO_LONGER_FITS: &str = "The parent’s access changed after this work was given. Give it again.";
pub(super) const MUST_ASK: &str = "The parent has to ask before work like this starts now. Give it again.";
const HAS_PARENTS: &str = "This child has its parent’s access. Start a fresh one for less.";

pub(super) struct Giver<'a> {
    pub(super) kind: HarnessKind,
    pub(super) mode: &'a str,
    pub(super) in_copy: bool,
}

pub(super) fn give(
    giver: Option<&Giver<'_>>,
    same_harness: bool,
    child: HarnessKind,
    asked: Option<DelegateAccess>,
    offer: Result<DelegateAccess, &str>,
) -> Result<Given, String> {
    let giver = giver.filter(|giver| is_known_mode(giver.mode)).ok_or(UNCONFIRMED)?;
    let offer = offer.and_then(|best| {
        if best.limited() {
            Ok(best)
        } else {
            Err(NO_LIMITED_SESSION)
        }
    });
    if let Some(limit) = asked.filter(|asked| asked.limited()) {
        return Ok(Given::Limited(opened(child, offer?, limit)?, None));
    }
    if !giver.in_copy {
        if same_harness {
            return Ok(Given::Parent(giver.mode.to_owned()));
        }
        if has_full_access(giver.kind, giver.mode) {
            let mode = if child.configured_access() {
                "unrestricted"
            } else {
                "full-access"
            };
            return Ok(Given::Parent(mode.to_owned()));
        }
    }
    if asked.is_some() {
        return Err(NEEDS_PARENT.to_owned());
    }
    let why = if giver.in_copy { FROM_COPY } else { UNMATCHED };
    match offer {
        Ok(best) => Ok(Given::Limited(best, Some(why))),
        Err(reason) => Err(format!("{why} {reason}")),
    }
}

pub(super) fn still_given(
    giver: &Giver<'_>,
    same_harness: bool,
    child: HarnessKind,
    (saved, mode): (DelegateAccess, &str),
    offer: Result<DelegateAccess, &str>,
    allowed: bool,
) -> Result<Given, String> {
    if !is_known_mode(giver.mode) {
        return Err(UNCONFIRMED.into());
    }
    let given = if saved.limited() {
        Given::Limited(opened(child, offer?, saved)?, None)
    } else if !giver.in_copy && fits(giver.kind, giver.mode, same_harness, saved, mode) {
        Given::Parent(mode.to_owned())
    } else {
        return Err(NO_LONGER_FITS.into());
    };
    if allowed || saved.limited() && !saved.runs_commands() || acts_freely(giver.mode) {
        Ok(given)
    } else {
        Err(MUST_ASK.into())
    }
}

pub(super) fn same_harness(one: &HarnessInstanceConfig, other: &HarnessInstanceConfig) -> bool {
    one.kind == other.kind && (one.id == other.id || instances_share_modes(one.kind))
}

pub(super) fn opened(
    child: HarnessKind,
    best: DelegateAccess,
    limit: DelegateAccess,
) -> Result<DelegateAccess, &'static str> {
    match limit {
        limit if limit == best => Ok(limit),
        DelegateAccess::FilesOnly if can_leave_out_commands(child) => Ok(limit),
        DelegateAccess::FilesOnly => {
            Err("This harness cannot disable commands. Choose another harness for files-only.")
        }
        DelegateAccess::Commands if best == DelegateAccess::CommandsWithScratch => Err(
            "This harness runs commands only with private scratch space. Ask for commands-with-scratch or files-only.",
        ),
        DelegateAccess::Commands => {
            Err("This harness cannot run commands with read-only access. Choose one that can run them.")
        }
        DelegateAccess::CommandsWithScratch => {
            Err("This harness cannot run commands with private scratch space. Check the choices for this folder.")
        }
        DelegateAccess::Parent => Err(NEEDS_PARENT),
    }
}

pub(super) fn fits(parent: HarnessKind, ceiling: &str, same_harness: bool, access: DelegateAccess, mode: &str) -> bool {
    is_known_mode(ceiling)
        && (access.limited()
            || has_full_access(parent, ceiling) && is_known_mode(mode)
            || same_harness && within(mode, ceiling))
}

pub(super) fn continued(saved: DelegateAccess, asked: Option<DelegateAccess>) -> Result<DelegateAccess, &'static str> {
    match asked {
        Some(asked) if asked != saved => Err(if saved.limited() { ONLY_READS } else { HAS_PARENTS }),
        _ => Ok(saved),
    }
}

pub(super) fn continued_mode(own: &str, held: String, needed: Option<&str>) -> Result<String, &'static str> {
    if !within(&held, own) {
        Err(ASKS_OTHERWISE)
    } else if needed.is_some_and(|parent| !within(parent, &held)) {
        Err(LESS_THAN_PARENT)
    } else {
        Ok(held)
    }
}

#[cfg(test)]
mod tests {
    use super::{Giver, continued, continued_mode, fits, give, same_harness, still_given};
    use crate::service::proposed::{Given, Proposed};
    use crate::service::sides::limited;
    use crate::service::thread_access::{acts_freely, has_full_access, within};
    use crowbar_protocol::lever::{
        AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, DelegateAccess, HarnessInstanceConfig, HarnessKind, Review,
        WriteScope, is_known_mode,
    };

    const KINDS: [HarnessKind; 5] = [
        HarnessKind::ClaudeCode,
        HarnessKind::Codex,
        HarnessKind::OpenCode,
        HarnessKind::Antigravity,
        HarnessKind::Acp,
    ];
    const UNKNOWN: [&str; 6] = [
        CONFIGURED_ACCESS,
        CHOOSE_ACCESS,
        "",
        "default",
        "Full access",
        "read-only+network",
    ];
    const NO_OFFER: &str = "This harness is off.";

    fn known_modes() -> Vec<String> {
        let mut modes: Vec<String> = ["plan", "ask-first", "accept-edits", "auto", "full-access"]
            .map(str::to_owned)
            .into();
        for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
            for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
                for bits in 0..16 {
                    let mode = AccessMode {
                        writes,
                        review,
                        automatic: bits & 1 != 0,
                        network: bits & 2 != 0,
                        exclude_tmp: bits & 4 != 0,
                        exclude_tmpdir: bits & 8 != 0,
                    };
                    if AccessMode::parse(&mode.id()) == Some(mode) {
                        modes.push(mode.id());
                    }
                }
            }
        }
        modes
    }

    fn asks() -> impl Iterator<Item = Option<DelegateAccess>> {
        std::iter::once(None).chain(DelegateAccess::ALL.map(Some))
    }

    fn offers() -> impl Iterator<Item = Result<DelegateAccess, &'static str>> {
        std::iter::once(Err(NO_OFFER)).chain(DelegateAccess::ALL.map(Ok))
    }

    struct Case {
        parent: HarnessKind,
        mode: String,
        in_copy: bool,
        same: bool,
        child: HarnessKind,
        asked: Option<DelegateAccess>,
        offer: Result<DelegateAccess, &'static str>,
        given: Result<Given, String>,
    }

    impl std::fmt::Display for Case {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "{:?} {:?} copy={} same={} {:?} asked={:?} offer={:?} given={:?}",
                self.parent, self.mode, self.in_copy, self.same, self.child, self.asked, self.offer, self.given
            )
        }
    }

    fn every_case(mut check: impl FnMut(&Case)) {
        let modes: Vec<String> = known_modes().into_iter().chain(UNKNOWN.map(str::to_owned)).collect();
        for parent in KINDS {
            for child in KINDS {
                for same in [true, false] {
                    if same && parent != child {
                        continue;
                    }
                    for in_copy in [false, true] {
                        for mode in &modes {
                            for asked in asks() {
                                for offer in offers() {
                                    let giver = Giver {
                                        kind: parent,
                                        mode,
                                        in_copy,
                                    };
                                    check(&Case {
                                        parent,
                                        mode: mode.clone(),
                                        in_copy,
                                        same,
                                        child,
                                        asked,
                                        offer,
                                        given: give(Some(&giver), same, child, asked, offer),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_delegate_never_starts_with_access_it_could_not_keep() {
        every_case(|case| {
            let (access, mode) = match &case.given {
                Ok(Given::Parent(mode)) => (DelegateAccess::Parent, mode.as_str()),
                Ok(Given::Limited(access, _)) => (*access, ""),
                Err(_) => return,
            };
            assert!(fits(case.parent, &case.mode, case.same, access, mode), "{case}");
        });
    }

    #[test]
    fn a_read_only_delegate_fits_under_every_known_mode_and_nothing_fits_an_unknown_one() {
        let known = known_modes();
        for parent in KINDS {
            for same in [true, false] {
                for access in DelegateAccess::ALL {
                    for mode in &known {
                        for ceiling in &known {
                            assert!(
                                !access.limited() || fits(parent, ceiling, same, access, mode),
                                "{parent:?} {ceiling} {access:?}"
                            );
                        }
                        for ceiling in UNKNOWN {
                            assert!(
                                !fits(parent, ceiling, same, access, mode),
                                "{parent:?} {ceiling} {mode}"
                            );
                        }
                    }
                    for (mode, ceiling) in UNKNOWN
                        .iter()
                        .flat_map(|mode| known.iter().map(move |known| (mode, known)))
                    {
                        assert!(
                            access.limited() || !fits(parent, ceiling, same, access, mode),
                            "{parent:?} {ceiling} {mode}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn asking_for_less_gives_exactly_that_or_nothing() {
        every_case(|case| {
            let Some(limit) = case.asked.filter(|asked| asked.limited()) else {
                return;
            };
            let Ok(given) = &case.given else { return };
            assert_eq!(*given, Given::Limited(limit, None), "{case}");
            assert_eq!(continued(limit, Some(limit)), Ok(limit), "{case}");
        });
    }

    #[test]
    fn a_limit_is_refused_only_where_the_harness_cannot_open_it() {
        use DelegateAccess::{Commands, CommandsWithScratch, FilesOnly};
        every_case(|case| {
            if !is_known_mode(&case.mode) {
                return;
            }
            let Some(limit) = case.asked.filter(|asked| asked.limited()) else {
                return;
            };
            let opens = match (case.offer, limit) {
                (Err(_) | Ok(DelegateAccess::Parent), _) => false,
                (Ok(best), FilesOnly) => best == FilesOnly || case.child == HarnessKind::ClaudeCode,
                (Ok(best), Commands | CommandsWithScratch | DelegateAccess::Parent) => best == limit,
            };
            assert_eq!(case.given.is_ok(), opens, "{case}");
        });
    }

    #[test]
    fn an_assignment_that_needs_the_parents_access_never_falls_back() {
        every_case(|case| {
            if case.asked == Some(DelegateAccess::Parent) {
                assert!(matches!(case.given, Ok(Given::Parent(_)) | Err(_)), "{case}");
            }
        });
    }

    #[test]
    fn the_same_harness_gets_the_parents_very_mode() {
        every_case(|case| {
            let nothing_less = case.asked.is_none_or(|asked| !asked.limited());
            if case.same && !case.in_copy && nothing_less && is_known_mode(&case.mode) {
                assert_eq!(case.given, Ok(Given::Parent(case.mode.clone())), "{case}");
            }
        });
    }

    #[test]
    fn another_harness_gets_the_parents_access_only_from_full_access() {
        every_case(|case| {
            if case.same {
                return;
            }
            let full = match case.parent {
                HarnessKind::Codex => matches!(case.mode.as_str(), "unrestricted" | "unrestricted+automatic"),
                _ => case.mode == "full-access",
            };
            let expected = if case.child == HarnessKind::Codex {
                "unrestricted"
            } else {
                "full-access"
            };
            let nothing_less = case.asked.is_none_or(|asked| !asked.limited());
            if full && !case.in_copy && nothing_less {
                assert_eq!(case.given, Ok(Given::Parent(expected.into())), "{case}");
            } else {
                assert!(!matches!(case.given, Ok(Given::Parent(_))), "{case}");
            }
        });
    }

    #[test]
    fn a_project_copy_gives_no_delegate_the_parents_access() {
        every_case(|case| {
            if case.in_copy {
                assert!(!matches!(case.given, Ok(Given::Parent(_))), "{case}");
            }
        });
    }

    #[test]
    fn less_access_comes_with_a_reason_exactly_when_nobody_asked_for_it() {
        every_case(|case| match &case.given {
            Ok(Given::Limited(_, why)) => assert_eq!(why.is_some(), case.asked.is_none(), "{case}"),
            Ok(Given::Parent(_)) => {}
            Err(reason) => {
                assert!(!reason.is_empty(), "{case}");
                if case.asked.is_none() && case.offer == Err(NO_OFFER) && is_known_mode(&case.mode) {
                    assert!(reason.contains("can only read") && reason.ends_with(NO_OFFER), "{case}");
                }
            }
        });
    }

    #[test]
    fn a_parent_lever_cannot_confirm_gives_nothing() {
        every_case(|case| {
            if !is_known_mode(&case.mode) {
                assert!(case.given.is_err(), "{case}");
            }
        });
        for child in KINDS {
            for asked in asks() {
                for offer in offers() {
                    for same in [true, false] {
                        assert!(give(None, same, child, asked, offer).is_err(), "{child:?} {asked:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_delegate_that_fits_lower_access_fits_the_access_it_was_lowered_from() {
        let modes = known_modes();
        for old in &modes {
            for new in modes.iter().filter(|new| within(new, old)) {
                for parent in KINDS {
                    assert!(
                        !has_full_access(parent, new) || has_full_access(parent, old),
                        "{parent:?} {new} {old}"
                    );
                    for (same, access) in [true, false].into_iter().flat_map(|same| {
                        [DelegateAccess::Parent, DelegateAccess::FilesOnly].map(|access| (same, access))
                    }) {
                        for mode in &modes {
                            assert!(
                                !fits(parent, new, same, access, mode) || fits(parent, old, same, access, mode),
                                "{parent:?} {new} {old} {same} {access:?} {mode}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn work_that_waited_starts_with_what_was_approved_or_not_at_all() {
        let saved: Vec<_> = known_modes()
            .into_iter()
            .map(|mode| (DelegateAccess::Parent, mode))
            .chain(DelegateAccess::LIMITS.map(|limit| (limit, "read-only+never".to_owned())))
            .collect();
        every_case(|case| {
            if case.asked.is_some() {
                return;
            }
            let giver = Giver {
                kind: case.parent,
                mode: &case.mode,
                in_copy: case.in_copy,
            };
            let start = |access, mode: &str, allowed| {
                still_given(&giver, case.same, case.child, (access, mode), case.offer, allowed)
            };
            for (access, mode) in &saved {
                let approved = if access.limited() {
                    Given::Limited(*access, None)
                } else {
                    Given::Parent(mode.clone())
                };
                let needs_yes = Proposed::Start {
                    given: approved.clone(),
                    chosen: None,
                }
                .needs_the_person(acts_freely(&case.mode));
                for allowed in [false, true] {
                    let starts = start(*access, mode, allowed);
                    if let Ok(given) = &starts {
                        assert_eq!(*given, approved, "{case}");
                        assert!(fits(case.parent, &case.mode, case.same, *access, mode), "{case} {mode}");
                        assert!(access.limited() || !case.in_copy, "{case} {mode}");
                    }
                    assert!(starts.is_err() || allowed || !needs_yes, "{case} {mode}");
                    assert_eq!(
                        starts.is_ok(),
                        (allowed || !needs_yes) && start(*access, mode, true).is_ok(),
                        "{case} {mode}"
                    );
                }
            }
            if let Ok(given) = &case.given {
                let mode = match given {
                    Given::Parent(mode) => mode,
                    Given::Limited(..) => "read-only+never",
                };
                let unchanged = start(given.access(), mode, true).map(|again| again.access());
                assert_eq!(unchanged, Ok(given.access()), "{case}");
            }
        });
    }

    #[test]
    fn continuing_a_child_keeps_the_access_it_has_or_refuses() {
        for saved in DelegateAccess::ALL {
            assert_eq!(continued(saved, None), Ok(saved));
            for asked in DelegateAccess::ALL {
                let kept = asked == saved;
                assert_eq!(
                    continued(saved, Some(asked)).ok(),
                    kept.then_some(saved),
                    "{saved:?} {asked:?}"
                );
            }
        }
    }

    #[test]
    fn a_continued_child_stays_within_its_own_mode_and_its_parents_or_is_refused() {
        let modes = known_modes();
        for parent in KINDS {
            let own_words: Vec<_> = modes
                .iter()
                .filter(|mode| AccessMode::parse(mode).is_some() == parent.configured_access())
                .collect();
            for ceiling in &own_words {
                for own in &own_words {
                    let held = limited(own, ceiling).unwrap();
                    let common = modes.iter().any(|mode| within(mode, own) && within(mode, ceiling));
                    let whole = continued_mode(own, held.clone(), Some(ceiling));
                    let mode = continued_mode(own, held, None);
                    assert_eq!(
                        whole.is_ok(),
                        within(ceiling, own),
                        "{parent:?} {ceiling} {own} {whole:?}"
                    );
                    assert!(whole.is_err() || whole == mode, "{whole:?} {mode:?}");
                    assert_eq!(mode.is_ok(), common, "{parent:?} {ceiling} {own} {mode:?}");
                    if let Ok(mode) = mode {
                        assert!(
                            within(&mode, own) && within(&mode, ceiling),
                            "{parent:?} {ceiling} {own} {mode}"
                        );
                    }
                }
                for own in &modes {
                    if fits(parent, ceiling, false, DelegateAccess::Parent, own) {
                        assert_eq!(continued_mode(own, own.clone(), None), Ok(own.clone()));
                    }
                }
            }
        }
    }

    #[test]
    fn two_generic_harnesses_match_only_as_the_same_instance() {
        for one in KINDS {
            for other in KINDS {
                for (id, same_id) in [("one", true), ("two", false)] {
                    let instance = |id: &str, kind| HarnessInstanceConfig {
                        id: id.into(),
                        kind,
                        ..crate::factory::builtin_codex()
                    };
                    let same = same_harness(&instance("one", one), &instance(id, other));
                    let expected = one == other && (same_id || one != HarnessKind::Acp);
                    assert_eq!(same, expected, "{one:?} {other:?} {id}");
                }
            }
        }
    }
}
