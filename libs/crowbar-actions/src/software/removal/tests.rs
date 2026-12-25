use super::*;
use proptest::prelude::*;
use std::collections::BTreeMap;

type Graph = BTreeMap<usize, BTreeSet<usize>>;

const COUNT: usize = 9;

fn name(at: usize) -> String {
    format!("p{at}")
}

fn names(set: &BTreeSet<usize>) -> BTreeSet<String> {
    set.iter().copied().map(name).collect()
}

fn can_go(going: &BTreeSet<usize>, stay: &BTreeSet<usize>, needed_by: &Graph) -> bool {
    going.is_disjoint(stay)
        && going
            .iter()
            .all(|package| needed_by.get(package).is_none_or(|by| by.is_subset(going)))
}

proptest! {
    #[test]
    fn what_goes_is_every_candidate_that_can_and_never_one_that_stays_or_is_needed(
        candidates in prop::collection::btree_set(0..COUNT, 0..COUNT),
        stay in prop::collection::btree_set(0..COUNT, 0..3),
        needed_by in prop::collection::btree_map(0..COUNT, prop::collection::btree_set(0..COUNT, 0..3), 0..COUNT),
    ) {
        let goes = removable(
            names(&candidates),
            |package| names(&stay).contains(package),
            |package| {
                let at: usize = package[1..].parse().unwrap();
                Ok(needed_by.get(&at).map_or_default(|by| names(by).into_iter().collect()))
            },
        )
        .unwrap();

        let candidates: Vec<usize> = candidates.into_iter().collect();
        let mut most = BTreeSet::new();
        for chosen in 0..1_u32 << candidates.len() {
            let going: BTreeSet<usize> =
                candidates.iter().enumerate().filter(|(bit, _)| chosen & (1 << bit) != 0).map(|(_, at)| *at).collect();
            if can_go(&going, &stay, &needed_by) {
                most.extend(going);
            }
        }
        prop_assert!(can_go(&most, &stay, &needed_by));
        prop_assert_eq!(goes, names(&most));
    }
}

#[test]
fn when_what_needs_a_package_is_not_known_nothing_is_said_to_go() {
    let unknown = |_: &str| Err(ActionError::unavailable("no xbps-query"));
    assert!(removable(["a".to_string()], |_| false, unknown).is_err());
    assert!(removable(["a".to_string()], |_| true, unknown).unwrap().is_empty());
}

#[test]
fn what_xbps_says_needs_a_package_is_read_as_names() {
    assert_eq!(
        parse_needed_by("app-1_1\npython3-foo-2.0~rc1_3\n").unwrap(),
        ["app", "python3-foo"]
    );
    assert!(parse_needed_by("").unwrap().is_empty());
    assert!(parse_needed_by("nonsense\n").is_err());
}
