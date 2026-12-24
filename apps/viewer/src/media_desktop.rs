// SPDX-License-Identifier: MIT
use async_channel::{Receiver, Sender};
use crowbar_actions::windows::SocketWindows;
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};
use zbus::{
    blocking::Connection,
    fdo::{Properties, RequestNameFlags},
    names::InterfaceName,
    zvariant::{ObjectPath, OwnedValue, Value},
};

const MPRIS_NAME: &str = "org.mpris.MediaPlayer2.crowbaros_viewer";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DesktopCommand {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    Seek(i64),
    SetPosition(u64),
    SetVolume(f64),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct PlayerState {
    title: String,
    track: String,
    next_available: bool,
    previous_available: bool,
    status: &'static str,
    duration_us: i64,
    position_us: i64,
    seeked_us: Option<i64>,
    volume: f64,
}

fn track_id() -> String {
    static TRACK: AtomicU64 = AtomicU64::new(1);
    format!("{MPRIS_PATH}/Track/{}", TRACK.fetch_add(1, Ordering::Relaxed))
}

impl PlayerState {
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut metadata = HashMap::new();
        if let Ok(title) = OwnedValue::try_from(Value::from(self.title.clone())) {
            metadata.insert("xesam:title".into(), title);
        }
        if let Ok(id) = ObjectPath::try_from(self.track.as_str()) {
            metadata.insert("mpris:trackid".into(), OwnedValue::from(id));
        }
        metadata.insert("mpris:length".into(), OwnedValue::from(self.duration_us));
        metadata
    }
}

type SharedState = Arc<Mutex<PlayerState>>;

#[derive(Debug)]
struct MprisCore {
    commands: Sender<DesktopCommand>,
}
#[derive(Debug)]
struct MprisPlayer {
    commands: Sender<DesktopCommand>,
    state: SharedState,
}

fn notify(commands: &Sender<DesktopCommand>, command: DesktopCommand) {
    let _ = commands.try_send(command);
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl MprisCore {
    fn raise(&self) {}
    fn quit(&self) {
        notify(&self.commands, DesktopCommand::Stop);
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        "CrowbarOS Viewer"
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl MprisPlayer {
    fn next(&self) {
        notify(&self.commands, DesktopCommand::Next);
    }
    fn previous(&self) {
        notify(&self.commands, DesktopCommand::Previous);
    }
    fn play_pause(&self) {
        notify(&self.commands, DesktopCommand::PlayPause);
    }
    fn play(&self) {
        notify(&self.commands, DesktopCommand::Play);
    }
    fn pause(&self) {
        notify(&self.commands, DesktopCommand::Pause);
    }
    fn stop(&self) {
        notify(&self.commands, DesktopCommand::Stop);
    }
    #[zbus(signal)]
    async fn seeked(emitter: &zbus::object_server::SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    fn seek(&self, offset_us: i64) {
        notify(&self.commands, DesktopCommand::Seek(offset_us));
    }
    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        if self
            .state
            .lock()
            .is_ok_and(|state| state.track == track.as_str() && (0..=state.duration_us).contains(&position))
        {
            notify(&self.commands, DesktopCommand::SetPosition(position as u64 / 1000));
        }
    }
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.state
            .lock()
            .map_or_else(|_| "Stopped".into(), |state| state.status.to_owned())
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.state
            .lock()
            .map_or_else(|_| HashMap::new(), |state| state.metadata())
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.state.lock().map_or(0, |state| state.position_us)
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.state.lock().map_or(1., |state| state.volume / 100.)
    }
    #[zbus(property)]
    fn set_volume(&self, value: f64) {
        if !value.is_finite() {
            return;
        }
        notify(
            &self.commands,
            DesktopCommand::SetVolume((value * 100.).clamp(0., 150.)),
        );
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.next_available)
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.previous_available)
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub(crate) struct MediaActivity {
    pending_track: Option<(bool, bool)>,
    pub(crate) commands: Receiver<DesktopCommand>,
    state: SharedState,
    signals: async_channel::Sender<()>,
    playing: async_channel::Sender<bool>,
}

fn hold_inhibitor<G>(playing: Receiver<bool>, mut acquire: impl FnMut() -> Option<G>) {
    let mut guard = None;
    while let Ok(active) = playing.recv_blocking() {
        if playing.is_closed() {
            break;
        }
        if !active {
            guard = None;
        } else {
            while guard.is_none() && playing.is_empty() && !playing.is_closed() {
                guard = acquire();
                if guard.is_none() {
                    thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        }
    }
}

fn serve_mpris(bus: Connection, player: MprisPlayer, signals: Receiver<()>) -> zbus::Result<()> {
    if signals.is_closed() {
        return Ok(());
    }
    let state = player.state.clone();
    bus.object_server().at(
        MPRIS_PATH,
        MprisCore {
            commands: player.commands.clone(),
        },
    )?;
    bus.object_server().at(MPRIS_PATH, player)?;
    let player_ref = bus.object_server().interface::<_, MprisPlayer>(MPRIS_PATH)?;
    let emitter = player_ref.signal_emitter();
    let flags = RequestNameFlags::DoNotQueue.into();
    match bus.request_name_with_flags(MPRIS_NAME, flags) {
        Err(zbus::Error::NameTaken) => {
            let unique = bus
                .unique_name()
                .ok_or_else(|| zbus::Error::Failure("Missing bus identity".into()))?;
            let instance = unique.as_str().replace([':', '.', '-'], "_");
            bus.request_name_with_flags(format!("{MPRIS_NAME}.instance{instance}"), flags)?;
        }
        result => {
            result?;
        }
    }
    while signals.recv_blocking().is_ok() && !signals.is_closed() {
        let Ok(snapshot) = state.lock().map(|mut state| {
            let snapshot = state.clone();
            state.seeked_us = None;
            snapshot
        }) else {
            break;
        };
        if let Some(position) = snapshot.seeked_us {
            futures_lite::future::block_on(MprisPlayer::seeked(emitter, position))?;
        }
        futures_lite::future::block_on(emit_properties(emitter, &snapshot))?;
    }
    Ok(())
}

impl MediaActivity {
    pub(crate) fn start(title: &str, next_available: bool, previous_available: bool) -> Self {
        let (activity, player, signals, playing) = Self::channels(title, next_available, previous_available);
        let _ = thread::Builder::new()
            .name("viewer-idle-inhibit".into())
            .spawn(move || {
                let windows = SocketWindows::from_env();
                hold_inhibitor(playing, || windows.inhibit_idle().ok());
            });
        let _ = thread::Builder::new().name("viewer-mpris".into()).spawn(move || {
            let _ = Connection::session().and_then(|bus| serve_mpris(bus, player, signals));
        });
        activity
    }

    fn channels(
        title: &str,
        next_available: bool,
        previous_available: bool,
    ) -> (Self, MprisPlayer, Receiver<()>, Receiver<bool>) {
        let state = Arc::new(Mutex::new(PlayerState {
            track: track_id(),
            next_available,
            previous_available,
            volume: 100.,
            title: title.to_owned(),
            status: "Paused",
            ..Default::default()
        }));
        let (commands, received) = async_channel::bounded(32);
        let (signals, signal_rx) = async_channel::bounded(1);
        let (playing, playing_rx) = async_channel::bounded(1);
        let player = MprisPlayer {
            commands,
            state: state.clone(),
        };
        let activity = Self {
            pending_track: None,
            commands: received,
            state,
            signals,
            playing,
        };
        (activity, player, signal_rx, playing_rx)
    }

    pub(crate) fn seeked(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.seeked_us = Some(state.position_us);
            let _ = self.signals.try_send(());
        }
    }

    pub(crate) fn change_track(&mut self, next: bool, previous: bool) {
        self.pending_track = Some((next, previous));
    }

    pub(crate) fn update(
        &mut self,
        title: &str,
        duration_ms: u64,
        position_ms: u64,
        paused: bool,
        ended: bool,
        volume: f64,
    ) {
        let Ok(mut state) = self.state.lock() else { return };
        let micros = |ms: u64| i64::try_from(ms.saturating_mul(1000)).unwrap_or(i64::MAX);
        let status = if ended {
            "Stopped"
        } else if paused {
            "Paused"
        } else {
            "Playing"
        };
        state.position_us = micros(position_ms);
        let duration_us = micros(duration_ms);
        if let Some((next, previous)) = self.pending_track.take() {
            state.track = track_id();
            state.seeked_us = None;
            state.next_available = next;
            state.previous_available = previous;
        } else if state.title == title
            && state.status == status
            && state.duration_us == duration_us
            && state.volume.to_bits() == volume.to_bits()
        {
            return;
        }
        if (state.status == "Playing") != (status == "Playing") {
            let _ = self.playing.force_send(status == "Playing");
        }
        title.clone_into(&mut state.title);
        state.duration_us = duration_us;
        state.status = status;
        state.volume = volume;
        let _ = self.signals.try_send(());
    }
}

async fn emit_properties(emitter: &zbus::object_server::SignalEmitter<'_>, state: &PlayerState) -> zbus::Result<()> {
    let metadata = state.metadata();
    let mut changed = HashMap::new();
    changed.insert("PlaybackStatus", Value::from(state.status.to_owned()));
    changed.insert("Metadata", Value::from(metadata));
    changed.insert("CanGoNext", Value::from(state.next_available));
    changed.insert("CanGoPrevious", Value::from(state.previous_available));
    changed.insert("Volume", Value::from(state.volume / 100.));
    Properties::properties_changed(
        emitter,
        InterfaceName::try_from(MPRIS_PLAYER).map_err(|error| zbus::Error::Failure(error.to_string()))?,
        changed,
        Cow::Borrowed(&[]),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    struct Guard(mpsc::Sender<bool>);

    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.send(false).unwrap();
        }
    }

    #[test]
    fn pause_end_and_drop_release_the_guard_even_without_mpris() {
        let (mut activity, player, signals, playing) = MediaActivity::channels("fixture", true, false);
        drop((player, signals));
        let (events, observed) = mpsc::channel();
        let worker = thread::spawn(move || {
            hold_inhibitor(playing, || {
                events.send(true).unwrap();
                Some(Guard(events.clone()))
            });
        });
        let event = || observed.recv_timeout(Duration::from_secs(30)).unwrap();
        for (paused, ended) in [(true, false), (false, true)] {
            activity.update("fixture", 600_000, 0, false, false, 100.);
            assert!(event());
            activity.update("fixture", 600_000, 1000, paused, ended, 100.);
            assert!(!event());
        }
        activity.update("fixture", 600_000, 0, false, false, 100.);
        assert!(event());
        drop(activity);
        assert!(!event());
        worker.join().unwrap();
    }

    #[test]
    fn a_temporary_inhibitor_failure_recovers_during_the_same_track() {
        let (mut activity, _player, _signals, playing) = MediaActivity::channels("fixture", false, false);
        let (events, observed) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut attempts = 0;
            hold_inhibitor(playing, || {
                attempts += 1;
                events.send(true).unwrap();
                (attempts == 2).then(|| Guard(events.clone()))
            });
        });
        let event = || observed.recv_timeout(Duration::from_secs(30)).unwrap();
        activity.update("fixture", 600_000, 0, false, false, 100.);
        assert!(event());
        assert!(event());
        activity.update("fixture", 600_000, 3_000, true, false, 100.);
        assert!(!event());
        drop(activity);
        worker.join().unwrap();
    }

    #[test]
    fn a_slow_service_sees_the_latest_transition_and_no_position_ticks() {
        let (mut activity, player, signals, playing) = MediaActivity::channels("fixture", true, false);
        for position in 0..100 {
            activity.update("fixture", 600_000, position, false, false, 100.);
            activity.update("fixture", 600_000, position, true, false, 100.);
        }
        assert!(!playing.try_recv().unwrap());
        signals.try_recv().unwrap();
        activity.update("fixture", 600_000, 1_000, true, false, 100.);
        assert!(signals.is_empty());
        assert!(playing.is_empty());
        assert_eq!(player.position(), 1_000_000);
        assert_eq!(player.playback_status(), "Paused");
        let track = player.metadata().remove("mpris:trackid").unwrap();
        let id = zbus::zvariant::OwnedObjectPath::try_from(track).unwrap();
        player.set_position(ObjectPath::try_from("/other").unwrap(), 500_000);
        player.set_position(id.as_ref().clone(), -1);
        assert!(activity.commands.is_empty());
        player.set_position(id.as_ref().clone(), 500_000);
        assert_eq!(activity.commands.try_recv().unwrap(), DesktopCommand::SetPosition(500));
        assert!(player.can_go_next());
        assert!(!player.can_go_previous());
        activity.change_track(false, true);
        activity.update("fixture", 600_000, 1_000, true, false, 100.);
        signals.try_recv().unwrap();
        assert!(!player.can_go_next());
        assert!(player.can_go_previous());
        player.set_position(id.as_ref().clone(), 500_000);
        assert!(activity.commands.is_empty());
        player.play();
        assert_eq!(activity.commands.try_recv().unwrap(), DesktopCommand::Play);
        activity.update("fixture", 600_000, 1_000, false, false, 150.);
        signals.try_recv().unwrap();
        assert_eq!(player.volume().to_bits(), 1.5_f64.to_bits());
        assert_eq!(player.playback_status(), "Playing");
        assert!(playing.try_recv().unwrap());
        activity.update("fixture", 600_000, 600_000, false, true, 150.);
        assert_eq!(player.playback_status(), "Stopped");
        assert!(!playing.try_recv().unwrap());
    }

    #[test]
    fn simultaneous_players_have_independent_controls_and_bus_lifetimes() {
        if std::env::var("CROWBAR_HOST_BUS_TESTS").as_deref() != Ok("1") {
            return;
        }
        struct Bus(std::process::Child);
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", dir.path().join("bus").display());
        let config = dir.path().join("bus.conf");
        std::fs::write(&config, format!(
            r#"<busconfig><type>session</type><listen>{address}</listen><auth>EXTERNAL</auth>
            <policy context="default"><allow send_destination="*"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#
        )).unwrap();
        let _bus = Bus(std::process::Command::new("/usr/bin/dbus-daemon")
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--nopidfile"])
            .spawn()
            .unwrap());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let wait = || {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        let connect = || {
            zbus::blocking::connection::Builder::address(address.as_str())
                .unwrap()
                .method_timeout(Duration::from_secs(2))
                .build()
        };
        let observer = loop {
            if let Ok(client) = connect() {
                break client;
            }
            wait();
        };
        let dbus = zbus::blocking::fdo::DBusProxy::new(&observer).unwrap();
        let names = |count| loop {
            let names = dbus
                .list_names()
                .unwrap()
                .into_iter()
                .filter(|name| name.as_str().starts_with(MPRIS_NAME))
                .collect::<Vec<_>>();
            if names.len() == count {
                break names;
            }
            wait();
        };
        let start = |title| {
            let (activity, player, signals, _) = MediaActivity::channels(title, false, true);
            let bus = connect().unwrap();
            let worker = thread::spawn(move || serve_mpris(bus, player, signals));
            (activity, worker)
        };
        let (first, one) = start("first");
        assert_eq!(names(1)[0].as_str(), MPRIS_NAME);
        let (mut second, two) = start("second");
        let instance = names(2).into_iter().find(|name| name.as_str() != MPRIS_NAME).unwrap();
        let proxy = zbus::blocking::Proxy::new(&observer, instance.as_str(), MPRIS_PATH, MPRIS_PLAYER).unwrap();
        assert_eq!(proxy.get_property::<String>("PlaybackStatus").unwrap(), "Paused");
        assert_eq!(proxy.get_property::<f64>("Volume").unwrap().to_bits(), 1_f64.to_bits());
        proxy.call::<_, _, ()>("Play", &()).unwrap();
        assert_eq!(second.commands.try_recv().unwrap(), DesktopCommand::Play);
        assert!(first.commands.try_recv().is_err());
        second.update("second", 600_000, 1_000, false, false, 150.);
        while proxy.get_property::<String>("PlaybackStatus").unwrap() != "Playing" {
            wait();
        }
        assert_eq!(
            proxy.get_property::<f64>("Volume").unwrap().to_bits(),
            1.5_f64.to_bits()
        );
        drop(first);
        one.join().unwrap().unwrap();
        assert_eq!(names(1), vec![instance.clone()]);
        drop(second);
        two.join().unwrap().unwrap();
        names(0);
    }
}
