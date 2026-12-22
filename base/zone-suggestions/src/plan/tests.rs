// SPDX-License-Identifier: MIT

use super::*;
use crate::memory::FIRST_RETRY;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

const NEW_YORK: &str = "America/New_York";
const TORONTO: &str = "America/Toronto";
const PARIS: &str = "Europe/Paris";
const ZONES: [&str; 3] = [NEW_YORK, TORONTO, PARIS];

fn offset(zone: &str) -> Option<i32> {
    match zone {
        NEW_YORK | TORONTO => Some(-300),
        PARIS => Some(60),
        _ => None,
    }
}

struct Machine {
    plan: Plan,
    at: u64,
    up: Duration,
    on: bool,
    network: Network,
    zone: Option<String>,
    lookups: Vec<(NetworkId, u64)>,
}

fn id(n: u8) -> NetworkId {
    Memory::new(&[9; 16]).name([192, 0, 2, n], &[n; 6])
}

fn on_network(n: u8) -> Machine {
    Machine {
        plan: Plan::new(Memory::new(&[9; 16])),
        at: 1_800_000_000,
        up: Duration::ZERO,
        on: true,
        network: Network::Joined(id(n)),
        zone: Some(NEW_YORK.into()),
        lookups: Vec::new(),
    }
}

impl Machine {
    fn tell(&mut self, event: Event) -> Vec<Act> {
        let acts = self.plan.step(
            event,
            &Now {
                at: self.at,
                up: self.up,
                on: self.on,
                network: self.network.clone(),
                zone: self.zone.clone(),
                offset: &offset,
            },
        );
        for act in &acts {
            match act {
                Act::LookUp(id) => self.lookups.push((id.clone(), self.at)),
                Act::Switch(zone) => self.zone = Some(zone.clone()),
                Act::StopLookup | Act::Offer(_) | Act::Withdraw | Act::Explain(_) => {}
            }
        }
        acts
    }

    fn pass(&mut self, time: Duration) -> Vec<Act> {
        self.up += time;
        self.at += time.as_secs();
        self.tell(Event::Woke)
    }

    fn join(&mut self, network: Network) -> Vec<Act> {
        self.network = network;
        let mut acts = self.tell(Event::RoutesChanged);
        acts.extend(self.pass(SETTLE));
        acts
    }

    fn answer(&mut self, zone: Option<&str>) -> Vec<Act> {
        let Network::Joined(id) = self.network.clone() else {
            panic!("no network to answer for");
        };
        self.tell(Event::Answered(id, zone.map(str::to_owned)))
    }

    fn offered(&mut self) -> Offer {
        let network = self.network.clone();
        assert!(matches!(self.join(network).as_slice(), [Act::LookUp(_)]));
        let acts = self.answer(Some(PARIS));
        let [Act::Offer(offer)] = acts.as_slice() else {
            panic!("no offer: {acts:?}");
        };
        assert_eq!((offer.from.as_str(), offer.to.as_str()), (NEW_YORK, PARIS));
        offer.clone()
    }
}

#[test]
fn a_new_network_in_another_zone_is_looked_up_once_and_offered() {
    let mut machine = on_network(1);
    machine.offered();
    assert_eq!(
        machine.tell(Event::Pressed(Choice::Switch)),
        [Act::Switch(PARIS.into())]
    );
    assert_eq!(machine.zone.as_deref(), Some(PARIS));
    machine.join(Network::Absent);
    machine.join(Network::Joined(id(1)));
    assert_eq!(machine.lookups.len(), 1);
}

#[test]
fn a_zone_that_shows_the_same_time_is_not_offered() {
    let mut machine = on_network(1);
    machine.join(Network::Joined(id(1)));
    assert_eq!(machine.answer(Some(TORONTO)), []);
}

#[test]
fn off_makes_no_lookup_and_ends_the_one_under_way_and_the_one_waiting() {
    let mut machine = on_network(1);
    machine.on = false;
    assert_eq!(machine.join(Network::Joined(id(1))), []);
    assert_eq!(machine.pass(Duration::from_secs(1_000_000)), []);

    machine.on = true;
    assert!(matches!(machine.tell(Event::Woke).as_slice(), [Act::LookUp(_)]));
    machine.on = false;
    assert_eq!(machine.tell(Event::Woke), [Act::StopLookup]);
    assert_eq!(machine.answer(Some(PARIS)), [], "an answer that came anyway");
    assert_eq!(
        machine.pass(Duration::from_secs(FIRST_RETRY)),
        [],
        "the retry that waited"
    );

    machine.on = true;
    machine.join(Network::Joined(id(2)));
    machine.on = false;
    machine.network = Network::Joined(id(3));
    machine.tell(Event::RoutesChanged);
    assert_eq!(machine.pass(SETTLE), [], "the network that was settling");
}

#[test]
fn off_takes_the_card_down_and_a_late_press_changes_nothing() {
    let mut machine = on_network(1);
    machine.offered();
    machine.on = false;
    assert_eq!(machine.tell(Event::Pressed(Choice::Switch)), []);
    machine.on = true;
    assert!(matches!(machine.tell(Event::Woke).as_slice(), [Act::Offer(_)]));
    machine.on = false;
    assert_eq!(machine.tell(Event::Woke), [Act::Withdraw]);
}

#[test]
fn a_tunnel_is_no_new_place() {
    let mut machine = on_network(1);
    assert_eq!(machine.join(Network::Tunnel), []);
    assert_eq!(machine.pass(Duration::from_secs(1_000_000)), []);
    assert!(machine.lookups.is_empty());
}

#[test]
fn a_change_that_leaves_the_machine_on_its_network_leaves_the_lookup_running() {
    let mut machine = on_network(1);
    assert!(matches!(
        machine.join(Network::Joined(id(1))).as_slice(),
        [Act::LookUp(_)]
    ));
    assert_eq!(machine.tell(Event::RoutesChanged), []);
    assert_eq!(machine.answer(Some(PARIS)), [], "the routes are settling");
    assert!(matches!(machine.pass(SETTLE).as_slice(), [Act::Offer(_)]));
    assert_eq!(machine.lookups.len(), 1);
}

#[test]
fn a_tunnel_that_comes_up_ends_a_lookup_and_takes_the_card_down() {
    let mut machine = on_network(1);
    assert!(matches!(
        machine.join(Network::Joined(id(1))).as_slice(),
        [Act::LookUp(_)]
    ));
    assert_eq!(machine.join(Network::Tunnel), [Act::StopLookup]);
    assert_eq!(machine.tell(Event::Answered(id(1), Some(PARIS.into()))), []);

    let mut machine = on_network(2);
    machine.offered();
    assert_eq!(machine.join(Network::Tunnel), [Act::Withdraw]);
}

#[test]
fn a_network_or_zone_that_changed_before_switch_was_pressed_is_left_alone() {
    let mut machine = on_network(1);
    machine.offered();
    machine.network = Network::Joined(id(2));
    assert_eq!(
        machine.tell(Event::Pressed(Choice::Switch))[0],
        Act::Explain(Stale::Network)
    );
    assert_eq!(machine.zone.as_deref(), Some(NEW_YORK));

    for (zone, acts) in [
        (Some(TORONTO), vec![Act::Explain(Stale::Zone)]),
        (None, vec![Act::Explain(Stale::Zone)]),
        (Some(PARIS), vec![]),
    ] {
        let mut machine = on_network(1);
        machine.offered();
        machine.zone = zone.map(str::to_owned);
        assert_eq!(machine.tell(Event::Pressed(Choice::Switch)), acts, "{zone:?}");
        assert_eq!(machine.zone.as_deref(), zone);
    }
}

#[test]
fn keep_is_remembered_for_that_network_and_that_pair_and_no_other() {
    let mut machine = on_network(1);
    machine.offered();
    assert_eq!(machine.tell(Event::Pressed(Choice::Keep)), []);
    let kept = machine.plan.memory().clone();
    machine.plan = Plan::new(kept);
    assert_eq!(machine.join(Network::Joined(id(1))), [], "the same network and pair");

    machine.zone = Some(TORONTO.into());
    assert!(
        matches!(machine.tell(Event::Woke).as_slice(), [Act::Offer(offer)] if offer.from == TORONTO),
        "the same network and another pair"
    );
    machine.tell(Event::Gone { seen: true });

    machine.zone = Some(NEW_YORK.into());
    machine.join(Network::Joined(id(2)));
    assert!(
        matches!(machine.answer(Some(PARIS)).as_slice(), [Act::Offer(_)]),
        "another network and the same pair"
    );
}

#[test]
fn a_card_ignored_is_not_shown_again_until_another_network_was_joined() {
    let mut machine = on_network(1);
    machine.offered();
    assert_eq!(machine.tell(Event::Gone { seen: true }), []);
    assert_eq!(machine.join(Network::Absent), []);
    assert_eq!(machine.join(Network::Joined(id(1))), []);
    machine.join(Network::Joined(id(2)));
    assert_eq!(machine.answer(Some(NEW_YORK)), []);
    assert!(matches!(
        machine.join(Network::Joined(id(1))).as_slice(),
        [Act::Offer(_)]
    ));
}

#[test]
fn a_card_that_went_unseen_is_shown_again_after_a_wait_that_grows() {
    let mut machine = on_network(1);
    machine.offered();
    let mut waits = Vec::new();
    for _ in 0..6 {
        assert_eq!(machine.tell(Event::Gone { seen: false }), []);
        let wait = machine.plan.wake().unwrap();
        waits.push(wait.as_secs());
        assert_eq!(machine.pass(wait.checked_sub(Duration::from_secs(1)).unwrap()), []);
        assert!(matches!(
            machine.pass(Duration::from_secs(1)).as_slice(),
            [Act::Offer(_)]
        ));
    }
    assert_eq!(waits, [60, 120, 240, 480, 900, 900]);
}

#[test]
fn a_card_that_went_unseen_on_one_network_holds_back_no_other() {
    let mut machine = on_network(1);
    machine.offered();
    for _ in 0..5 {
        machine.tell(Event::Gone { seen: false });
        let wait = machine.plan.wake().unwrap();
        machine.pass(wait);
    }
    machine.tell(Event::Gone { seen: false });
    machine.join(Network::Joined(id(2)));
    assert!(matches!(machine.answer(Some(PARIS)).as_slice(), [Act::Offer(_)]));
    machine.tell(Event::Gone { seen: false });
    assert_eq!(
        machine.plan.wake(),
        Some(FIRST_RESEND),
        "the other network's own first wait"
    );
}

#[test]
fn a_flap_of_the_same_network_does_not_shorten_the_wait_for_a_card_that_went_unseen() {
    let mut machine = on_network(1);
    machine.offered();
    for wait in [60, 120, 240] {
        machine.tell(Event::Gone { seen: false });
        let shown_at = machine.up + Duration::from_secs(wait);
        for flap in [Network::Absent, Network::Tunnel, Network::Unknown] {
            assert_eq!(machine.join(flap), []);
            assert_eq!(machine.join(Network::Joined(id(1))), []);
        }
        assert_eq!(machine.plan.wake(), shown_at.checked_sub(machine.up), "after {wait} s");
        let wait = machine.plan.wake().unwrap();
        assert!(matches!(machine.pass(wait).as_slice(), [Act::Offer(_)]));
    }
}

#[test]
fn a_network_joined_every_day_is_kept_with_its_choice_however_many_others_are_seen() {
    let mut machine = on_network(1);
    machine.offered();
    machine.tell(Event::Pressed(Choice::Keep));
    for n in 2..=200 {
        machine.join(Network::Joined(id(n)));
        machine.answer(Some(NEW_YORK));
        assert_eq!(machine.join(Network::Joined(id(1))), [], "forgotten after {n} networks");
    }
    let joined = machine.plan.memory().clone();
    machine.tell(Event::Woke);
    machine.join(Network::Absent);
    machine.join(Network::Joined(id(1)));
    assert_eq!(
        *machine.plan.memory(),
        joined,
        "joined again, with nothing new to write"
    );
}

#[test]
fn a_burst_of_route_changes_settles_first_but_not_for_ever() {
    let mut machine = on_network(1);
    machine.tell(Event::RoutesChanged);
    let mut waited = Duration::ZERO;
    while machine.lookups.is_empty() {
        waited += Duration::from_secs(1);
        machine.pass(Duration::from_secs(1));
        if machine.lookups.is_empty() {
            machine.tell(Event::RoutesChanged);
        }
    }
    assert_eq!(waited, SETTLE_AT_MOST);
}

#[test]
fn a_change_long_after_the_last_settles_afresh_though_suggestions_were_off() {
    let mut machine = on_network(1);
    machine.on = false;
    machine.tell(Event::RoutesChanged);
    machine.pass(Duration::from_secs(1000));
    machine.on = true;
    machine.network = Network::Joined(id(2));
    assert_eq!(machine.tell(Event::RoutesChanged), []);
    assert_eq!(machine.plan.wake(), Some(SETTLE));
}

#[test]
fn a_failed_lookup_is_tried_again_after_a_wait_and_a_restart_does_not_shorten_it() {
    let mut machine = on_network(1);
    machine.join(Network::Joined(id(1)));
    assert_eq!(machine.answer(None), []);
    assert_eq!(machine.plan.wake(), Some(Duration::from_secs(FIRST_RETRY)));
    machine.plan = Plan::new(machine.plan.memory().clone());
    assert_eq!(machine.join(Network::Joined(id(1))), []);
    assert!(matches!(
        machine.pass(Duration::from_secs(FIRST_RETRY)).as_slice(),
        [Act::LookUp(_)]
    ));
}

#[test]
fn a_gateway_with_no_link_address_yet_is_read_again_less_and_less_often() {
    let mut machine = on_network(1);
    assert_eq!(machine.join(Network::Unknown), []);
    let mut waits = Vec::new();
    for _ in 0..8 {
        let wait = machine.plan.wake().unwrap();
        waits.push(wait.as_secs());
        assert_eq!(machine.pass(wait), []);
    }
    assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300]);
    machine.network = Network::Joined(id(1));
    assert!(matches!(machine.tell(Event::Woke).as_slice(), [Act::LookUp(_)]));
}

#[derive(Clone, Debug)]
enum Happens {
    Passes(u64),
    Joins(Network),
    Slips(Network),
    Turns(bool),
    SetsZone(Option<&'static str>),
    Answers(u8, Option<&'static str>),
    Presses(Choice),
    CardGoes(bool),
    Restarts,
}

fn networks() -> impl Strategy<Value = Network> {
    prop_oneof![
        1 => Just(Network::Absent),
        1 => Just(Network::Tunnel),
        1 => Just(Network::Unknown),
        5 => (1u8..4).prop_map(|n| Network::Joined(id(n))),
    ]
}

fn happenings() -> impl Strategy<Value = Happens> {
    let zone = prop::sample::select(ZONES.to_vec());
    prop_oneof![
        4 => prop_oneof![0u64..10, 60u64..1000, 1000u64..200_000].prop_map(Happens::Passes),
        3 => networks().prop_map(Happens::Joins),
        1 => networks().prop_map(Happens::Slips),
        1 => prop::bool::weighted(0.7).prop_map(Happens::Turns),
        1 => prop::option::weighted(0.9, zone.clone()).prop_map(Happens::SetsZone),
        6 => (1u8..4, prop::option::weighted(0.8, zone)).prop_map(|(n, zone)| Happens::Answers(n, zone)),
        3 => prop_oneof![Just(Choice::Switch), Just(Choice::Keep)].prop_map(Happens::Presses),
        2 => any::<bool>().prop_map(Happens::CardGoes),
        1 => Just(Happens::Restarts),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn whatever_happens_the_clock_changes_only_at_a_press_that_still_holds(
        happenings in prop::collection::vec(happenings(), 1..80),
    ) {
        let mut machine = on_network(1);
        machine.tell(Event::RoutesChanged);
        let mut card: Option<Offer> = None;
        let mut looking: Option<NetworkId> = None;
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        let mut kept: BTreeSet<(String, String, String)> = BTreeSet::new();
        let (mut burst, mut last_change) = (machine.up, machine.up);
        for happening in happenings {
            let zone_before = machine.zone.clone();
            let asked_before = machine.lookups.len();
            let mut pressed = None;
            let acts = match happening {
                Happens::Passes(secs) => machine.pass(Duration::from_secs(secs)),
                Happens::Joins(network) => {
                    machine.network = network;
                    if machine.up >= last_change + SETTLE {
                        burst = machine.up;
                    }
                    last_change = machine.up;
                    machine.tell(Event::RoutesChanged)
                }
                Happens::Slips(network) => {
                    machine.network = network;
                    machine.tell(Event::Woke)
                }
                Happens::Turns(on) => {
                    machine.on = on;
                    machine.tell(Event::Woke)
                }
                Happens::SetsZone(zone) => {
                    machine.zone = zone.map(str::to_owned);
                    machine.tell(Event::Woke)
                }
                Happens::Answers(n, zone) => {
                    if let (Some(zone), true) = (zone, looking == Some(id(n)) && machine.on && machine.network == Network::Joined(id(n))) {
                        found.insert(format!("{:?}", id(n)), zone.to_owned());
                    }
                    if looking == Some(id(n)) {
                        looking = None;
                    }
                    machine.tell(Event::Answered(id(n), zone.map(str::to_owned)))
                }
                Happens::Presses(choice) => {
                    pressed = card.take().map(|offer| (choice, offer));
                    if let Some((Choice::Keep, offer)) = &pressed {
                        kept.insert((format!("{:?}", offer.network), offer.from.clone(), offer.to.clone()));
                    }
                    machine.tell(Event::Pressed(choice))
                }
                Happens::CardGoes(seen) => {
                    card = None;
                    machine.tell(Event::Gone { seen })
                }
                Happens::Restarts => {
                    (card, looking) = (None, None);
                    machine.plan = Plan::new(machine.plan.memory().clone());
                    (burst, last_change) = (machine.up, machine.up);
                    machine.tell(Event::RoutesChanged)
                }
            };
            for act in &acts {
                match act {
                    Act::LookUp(id) => {
                        prop_assert!(machine.on, "a lookup while off");
                        prop_assert_eq!(&machine.network, &Network::Joined(id.clone()));
                        prop_assert!(machine.up >= (last_change + SETTLE).min(burst + SETTLE_AT_MOST), "looked up before the routes settled");
                        prop_assert!(!found.contains_key(&format!("{id:?}")), "looked up again once known");
                        prop_assert!(looking.is_none(), "two lookups at once");
                        looking = Some(id.clone());
                    }
                    Act::StopLookup => looking = None,
                    Act::Offer(offer) => {
                        prop_assert!(machine.on && card.is_none());
                        prop_assert_eq!(&machine.network, &Network::Joined(offer.network.clone()));
                        prop_assert_eq!(machine.zone.as_deref(), Some(offer.from.as_str()));
                        prop_assert_ne!(offset(&offer.from), offset(&offer.to));
                        prop_assert_eq!(found.get(&format!("{:?}", offer.network)), Some(&offer.to));
                        let pair = (format!("{:?}", offer.network), offer.from.clone(), offer.to.clone());
                        prop_assert!(!kept.contains(&pair), "offered again after Keep");
                        card = Some(offer.clone());
                    }
                    Act::Withdraw => card = None,
                    Act::Switch(zone) => {
                        let Some((Choice::Switch, offer)) = &pressed else {
                            return Err(TestCaseError::fail("switched with no press"));
                        };
                        prop_assert!(machine.on);
                        prop_assert_eq!(&machine.network, &Network::Joined(offer.network.clone()));
                        prop_assert_eq!(zone_before.as_deref(), Some(offer.from.as_str()));
                        prop_assert_eq!(zone, &offer.to);
                    }
                    Act::Explain(_) => prop_assert!(matches!(pressed, Some((Choice::Switch, _)))),
                }
            }
            prop_assert!(machine.lookups.len() <= asked_before + 1);
            if !machine.on {
                prop_assert!(looking.is_none() && card.is_none(), "something is left while off");
            }
        }
        for (n, (network, at)) in machine.lookups.iter().enumerate() {
            for (_, later) in machine.lookups[n + 1..].iter().filter(|(other, _)| other == network) {
                prop_assert!(later - at >= FIRST_RETRY, "a network looked up again after {} s", later - at);
            }
        }
    }
}
