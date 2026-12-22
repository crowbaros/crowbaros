// SPDX-License-Identifier: MIT
//! The person's zone suggestions: when the machine joins a network it has not
//! seen, this looks up the network's time zone once, and offers it in a
//! notification when its clocks show another time than the machine's. Only a
//! press of Switch changes the time zone, through the `time-zone set` action.
//! With suggestions off it looks nothing up.

#![forbid(unsafe_code)]

mod memory;
mod network;
mod notice;
mod plan;
mod words;

use crowbar_actions::time_format::{self, TimeFormatPaths};
use crowbar_actions::time_zone::{self, TimeZonePaths};
use crowbar_actions::watch::ZoneSuggestionsWatcher;
use crowbar_actions::zone_suggestions::{self, ZoneSuggestionsPaths};
use memory::{Memory, NetworkId};
use network::Reading;
use notice::{Heard, Notices};
use plan::{Act, Event, Network, Now, Offer, Plan};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

enum Message {
    Event(Event),
    Heard(Heard),
    Broken(io::Error),
}

impl From<Heard> for Message {
    fn from(heard: Heard) -> Self {
        Self::Heard(heard)
    }
}

struct Service {
    plan: Plan,
    state: PathBuf,
    settings: ZoneSuggestionsPaths,
    zones: TimeZonePaths,
    notices: Notices<Message>,
    messages: Sender<Message>,
    started: Instant,
    lookup: Option<Arc<AtomicBool>>,
    due: Option<Instant>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (messages, waiting) = channel();
    let state = state_file()?;
    let settings = ZoneSuggestionsPaths::for_user().map_err(|error| error.message)?;
    let service = Service {
        plan: Plan::new(read_memory(&state)?),
        state,
        settings: settings.clone(),
        zones: TimeZonePaths::system(),
        notices: Notices::new(messages.clone()),
        messages: messages.clone(),
        started: Instant::now(),
        lookup: None,
        due: None,
    };
    follow_routes(messages.clone())?;
    let _setting =
        ZoneSuggestionsWatcher::spawn_with(settings, move |_| messages.send(Message::Event(Event::Woke)).is_ok())
            .map_err(|error| error.message)?;
    service.run(&waiting)
}

fn next_event(
    waiting: &Receiver<Message>,
    due: Option<Instant>,
    mut hear: impl FnMut(&Heard) -> Option<Event>,
) -> Result<Event, Box<dyn std::error::Error>> {
    loop {
        let message = match due.map(|due| due.saturating_duration_since(Instant::now())) {
            Some(Duration::ZERO) => return Ok(Event::Woke),
            Some(wait) => match waiting.recv_timeout(wait) {
                Err(RecvTimeoutError::Timeout) => return Ok(Event::Woke),
                received => received?,
            },
            None => waiting.recv()?,
        };
        match message {
            Message::Event(event) => return Ok(event),
            Message::Heard(heard) => {
                if let Some(event) = hear(&heard) {
                    return Ok(event);
                }
            }
            Message::Broken(error) => return Err(error.into()),
        }
    }
}

fn follow_routes(messages: Sender<Message>) -> io::Result<()> {
    let mut changes = network::Changes::open()?;
    std::thread::Builder::new().name("routes".into()).spawn(move || {
        loop {
            let message = match changes.wait() {
                Ok(()) => Message::Event(Event::RoutesChanged),
                Err(error) => Message::Broken(error),
            };
            let broken = matches!(message, Message::Broken(_));
            if messages.send(message).is_err() || broken {
                return;
            }
        }
    })?;
    Ok(())
}

impl Service {
    fn run(mut self, waiting: &Receiver<Message>) -> Result<(), Box<dyn std::error::Error>> {
        self.step(Event::RoutesChanged);
        loop {
            let event = next_event(waiting, self.due, |heard| self.notices.hear(heard))?;
            self.step(event);
        }
    }

    fn step(&mut self, event: Event) {
        let mut next = Some(event);
        while let Some(event) = next.take() {
            let at = now();
            let zones = &self.zones;
            let before = self.plan.memory().clone();
            let on = is_on(&self.settings);
            let machine = Now {
                at,
                up: self.started.elapsed(),
                on,
                network: if on {
                    network_of(network::read(), &before)
                } else {
                    Network::Absent
                },
                zone: zones.current().zone,
                offset: &|zone| offset(zones, zone, at),
            };
            let acts = self.plan.step(event, &machine);
            self.due = self
                .plan
                .wake()
                .and_then(|wait| self.started.checked_add(machine.up + wait));
            if *self.plan.memory() != before
                && let Err(error) = write_memory(&self.state, self.plan.memory())
            {
                eprintln!("could not keep the networks seen in {}: {error}", self.state.display());
            }
            for act in acts {
                if !self.carry_out(act, at) {
                    next = Some(Event::Gone { seen: false });
                }
            }
        }
    }

    fn carry_out(&mut self, act: Act, at: u64) -> bool {
        match act {
            Act::LookUp(id) => self.look_up(id),
            Act::StopLookup => self.stop_lookup(),
            Act::Offer(offer) => return self.offer(&offer, at),
            Act::Withdraw => self.notices.withdraw(),
            Act::Switch(zone) => match time_zone::set(&zone) {
                Ok(_) => eprintln!("switched the time zone, as the person chose"),
                Err(error) => {
                    eprintln!("could not switch the time zone: {}", error.message);
                    self.tell(&words::failed(&error.message));
                }
            },
            Act::Explain(why) => self.tell(&words::stale(why)),
        }
        true
    }

    fn offer(&mut self, offer: &Offer, at: u64) -> bool {
        let (Some(there), Some(here)) = (offset(&self.zones, &offer.to, at), offset(&self.zones, &offer.from, at))
        else {
            return false;
        };
        let format = TimeFormatPaths::for_user().and_then(|paths| time_format::get(&paths));
        let format = format.map(|saved| saved.format).unwrap_or_default();
        match self.notices.offer(&words::offer(offer, at, there, here, format)) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("could not offer the network's time zone: {error}");
                false
            }
        }
    }

    fn tell(&mut self, words: &words::Words) {
        if let Err(error) = self.notices.tell(words) {
            eprintln!("could not say why the time zone was not changed: {error}");
        }
    }

    fn look_up(&mut self, id: NetworkId) {
        self.stop_lookup();
        let stopped = Arc::new(AtomicBool::new(false));
        self.lookup = Some(stopped.clone());
        let (settings, zones) = (self.settings.clone(), self.zones.clone());
        let (messages, network) = (self.messages.clone(), id.clone());
        let started = std::thread::Builder::new().name("lookup".into()).spawn(move || {
            let zone = match zone_suggestions::look_up(&settings, &zones, || stopped.load(Ordering::Acquire)) {
                Ok(zone) => {
                    eprintln!("looked up a new network's time zone");
                    Some(zone)
                }
                Err(error) => {
                    eprintln!("{}", error.message);
                    None
                }
            };
            let _ = messages.send(Message::Event(Event::Answered(network, zone)));
        });
        if let Err(error) = started {
            eprintln!("could not start a lookup: {error}");
            let _ = self.messages.send(Message::Event(Event::Answered(id, None)));
        }
    }

    fn stop_lookup(&mut self) {
        if let Some(stopped) = self.lookup.take() {
            stopped.store(true, Ordering::Release);
        }
    }
}

fn is_on(settings: &ZoneSuggestionsPaths) -> bool {
    zone_suggestions::get(settings).is_ok_and(|setting| setting.enabled)
}

fn network_of(reading: io::Result<Reading>, memory: &Memory) -> Network {
    match reading {
        Ok(Reading::Gateway { address, link }) => Network::Joined(memory.name(address, &link)),
        Ok(Reading::Unnamed) => Network::Unknown,
        Ok(Reading::Tunnel) => Network::Tunnel,
        Ok(Reading::Absent) => Network::Absent,
        Err(error) => {
            eprintln!("could not read the machine's network: {error}");
            Network::Unknown
        }
    }
}

fn offset(zones: &TimeZonePaths, zone: &str, at: u64) -> Option<i32> {
    zones.utc_offset_minutes(zone, i64::try_from(at).ok()?)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn state_file() -> io::Result<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|state| state.join("crowbaros/zone-networks.json"))
        .ok_or_else(|| io::Error::other("Missing state directory"))
}

fn read_memory(path: &Path) -> io::Result<Memory> {
    let kept = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Memory>(&bytes).ok())
        .filter(Memory::is_salted);
    if let Some(memory) = kept {
        return Ok(memory);
    }
    let mut salt = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    Ok(Memory::new(&salt))
}

fn write_memory(path: &Path, memory: &Memory) -> io::Result<()> {
    let bytes = serde_json::to_vec(memory).map_err(io::Error::other)?;
    crowbar_fs::config::write_private_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::zone_suggestions::{ZONE_SUGGESTIONS_FILE_NAME, ZoneSuggestionsSetArgs};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_message_that_means_nothing_here_does_not_put_off_what_is_due() {
        let (messages, waiting) = channel();
        let started = Instant::now();
        let others = std::thread::spawn(move || {
            while started.elapsed() < Duration::from_secs(3) {
                if messages.send(Message::Heard(Heard::of_another_app())).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let mut ignored = 0;
        let due = started + Duration::from_millis(300);
        let event = next_event(&waiting, Some(due), |_| {
            ignored += 1;
            None
        });
        assert_eq!(event.unwrap(), Event::Woke);
        let took = started.elapsed();
        assert!(ignored > 0, "no message arrived in the wait");
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(2),
            "{took:?}"
        );
        drop(waiting);
        others.join().unwrap();
    }

    #[test]
    fn an_event_comes_before_what_is_due_and_a_broken_link_ends_the_service() {
        let (messages, waiting) = channel();
        let due = Instant::now().checked_add(Duration::from_secs(60));
        messages.send(Message::Event(Event::RoutesChanged)).unwrap();
        assert_eq!(next_event(&waiting, due, |_| None).unwrap(), Event::RoutesChanged);
        messages.send(Message::Broken(io::Error::other("gone"))).unwrap();
        assert!(next_event(&waiting, due, |_| None).is_err());
    }

    #[test]
    fn a_failed_read_of_the_network_is_read_again_and_an_absent_one_is_not() {
        let memory = Memory::new(&[1; 16]);
        let up = Duration::from_secs(100);
        let wake = |network| {
            let mut plan = Plan::new(memory.clone());
            let now = Now {
                at: 1_800_000_000,
                up,
                on: true,
                network,
                zone: None,
                offset: &|_| None,
            };
            assert_eq!(plan.step(Event::Woke, &now), []);
            plan.wake()
        };
        let failed = network_of(Err(io::Error::from(io::ErrorKind::WouldBlock)), &memory);
        assert_eq!(wake(failed), Some(Duration::from_secs(5)));
        assert_eq!(wake(network_of(Ok(Reading::Absent), &memory)), None);
    }

    #[test]
    fn suggestions_are_on_until_turned_off_and_off_when_the_setting_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let settings = ZoneSuggestionsPaths::in_dir(dir.path().to_path_buf());
        assert!(is_on(&settings));
        zone_suggestions::set(&settings, &ZoneSuggestionsSetArgs { enabled: false }).unwrap();
        assert!(!is_on(&settings));
        std::fs::write(dir.path().join(ZONE_SUGGESTIONS_FILE_NAME), "{").unwrap();
        assert!(!is_on(&settings));
    }

    #[test]
    fn the_networks_are_kept_privately_with_no_address_and_a_broken_file_starts_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/crowbaros/zone-networks.json");
        let mut memory = read_memory(&path).unwrap();
        assert_ne!(memory, read_memory(&path).unwrap(), "each has a salt of its own");
        let id = memory.name([192, 0, 2, 1], &[2, 0, 0, 0, 0, 1]);
        memory.found(&id, "Europe/Paris".into());
        write_memory(&path, &memory).unwrap();
        assert_eq!(read_memory(&path).unwrap(), memory);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("192.0.2.1") && !text.contains("020000000001"), "{text}");
        for broken in ["{", "{}"] {
            std::fs::write(&path, broken).unwrap();
            assert!(read_memory(&path).unwrap().is_salted());
        }
    }
}
