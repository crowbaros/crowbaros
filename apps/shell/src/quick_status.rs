// SPDX-License-Identifier: MIT
//! Quick Settings data model, volume/brightness clamping, and OSD timeout
//! state.

use crowbar_protocol::{
    launcher::{self as wire, AudioStatus, BluetoothStatus, BrightnessStatus, WifiStatus},
    settings_bridge::OutputInfo,
};
use crowbar_theme::typography::TextSize;
use std::time::{Duration, Instant};

pub(crate) const OSD_DURATION: Duration = Duration::from_millis(1600);
pub(crate) const DISPLAY_SCALE_MIN_120: u32 = 120;
pub(crate) const DISPLAY_SCALE_MAX_120: u32 = 360;
pub(crate) const DISPLAY_SCALE_STEP_120: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Level {
    Volume,
    Brightness,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Level(Level, u32),
    Mute,
    Microphone,
    Wifi(bool),
    Bluetooth(bool),
    Transfer(bool),
    DisplayScale { output: String, scale_120: u32 },
    TextSize(TextSize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeviceRequest {
    Read,
    ReadTransfer,
    ReadOutputs,
    Set(Change),
    Step(Level, i32),
}

/// Where a request's caller learns whether Base or Fulcrum carried it out.
pub(crate) type Done = async_channel::Sender<Result<(), String>>;

#[derive(Default)]
pub(crate) struct DeviceRequests {
    queue: std::collections::VecDeque<(DeviceRequest, Option<Done>)>,
}

impl DeviceRequests {
    pub(crate) fn enqueue(&mut self, request: DeviceRequest) -> bool {
        let idle = self.queue.is_empty();
        if !idle && request == DeviceRequest::ReadTransfer {
            return false;
        }
        if self.queue.len() > 1
            && let Some((queued, None)) = self.queue.back_mut()
        {
            match (queued, &request) {
                (
                    DeviceRequest::Set(Change::Level(level, percent)),
                    DeviceRequest::Set(Change::Level(target, value)),
                ) if *level == *target => {
                    *percent = *value;
                    return false;
                }
                (
                    DeviceRequest::Set(Change::DisplayScale {
                        output: queued,
                        scale_120,
                    }),
                    DeviceRequest::Set(Change::DisplayScale {
                        output: target,
                        scale_120: next,
                    }),
                ) if *queued == *target => {
                    *scale_120 = *next;
                    return false;
                }
                (DeviceRequest::Set(Change::TextSize(queued)), DeviceRequest::Set(Change::TextSize(next))) => {
                    *queued = *next;
                    return false;
                }
                (DeviceRequest::Read, DeviceRequest::Read) => return false,
                (DeviceRequest::ReadOutputs, DeviceRequest::ReadOutputs) => return false,
                _ => {}
            }
        }
        self.queue.push_back((request, None));
        idle
    }

    /// Queues `request` on its own, never merged with another, and tells
    /// `done` how it ended once its turn comes. True if the queue was idle.
    pub(crate) fn enqueue_waiting(&mut self, request: DeviceRequest, done: Done) -> bool {
        let idle = self.queue.is_empty();
        if request == DeviceRequest::Read
            && self.queue.len() > 1
            && let Some((DeviceRequest::Read, Some(previous))) = self.queue.back_mut()
            && previous.is_closed()
        {
            *previous = done;
            return false;
        }
        self.queue.push_back((request, Some(done)));
        idle
    }

    /// Ends the request in front, telling whoever waits on it `result`, and
    /// returns the next.
    pub(crate) fn finish(&mut self, result: Result<(), String>) -> Option<DeviceRequest> {
        if let Some((_, Some(done))) = self.queue.pop_front() {
            let _ = done.try_send(result);
        }
        self.requests().next().cloned()
    }

    pub(crate) fn advance(&mut self) -> Option<DeviceRequest> {
        self.finish(Ok(()))
    }

    fn requests(&self) -> impl DoubleEndedIterator<Item = &DeviceRequest> {
        self.queue.iter().map(|(request, _)| request)
    }

    pub(crate) fn level(&self, level: Level, status: &QuickStatus) -> u32 {
        let current = match level {
            Level::Volume => status.audio.volume,
            Level::Brightness => status.brightness.percent,
        };
        self.requests().fold(current, |value, request| match request {
            DeviceRequest::Set(Change::Level(target, percent)) if *target == level => *percent,
            DeviceRequest::Step(target, delta) if *target == level => {
                let next = value.saturating_add_signed(*delta);
                match level {
                    Level::Volume => clamp_volume_percent(next),
                    Level::Brightness => clamp_brightness_percent(next),
                }
            }
            _ => value,
        })
    }

    pub(crate) fn display_scale_120(&self, output: &str, status: &QuickStatus) -> Option<u32> {
        let current = status.display_scale.scale_of(output)?;
        Some(self.requests().fold(current, |value, request| match request {
            DeviceRequest::Set(Change::DisplayScale {
                output: target,
                scale_120,
            }) if target == output => *scale_120,
            _ => value,
        }))
    }

    /// The text size once every queued change lands, starting from `current`.
    pub(crate) fn text_size(&self, current: TextSize) -> TextSize {
        self.requests().fold(current, |size, request| match request {
            DeviceRequest::Set(Change::TextSize(next)) => *next,
            _ => size,
        })
    }

    pub(crate) fn reading(&self) -> bool {
        self.requests().any(|request| *request == DeviceRequest::Read)
    }

    pub(crate) fn pending(&self) -> Option<&Change> {
        self.requests().rev().find_map(|request| match request {
            DeviceRequest::Set(change) => Some(change),
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioQuickState {
    pub(crate) available: bool,
    pub(crate) volume: u32,
    pub(crate) muted: bool,
    pub(crate) sink_name: String,
    pub(crate) mic_available: bool,
    pub(crate) mic_muted: bool,
}

impl Default for AudioQuickState {
    fn default() -> Self {
        Self {
            available: false,
            volume: 0,
            muted: false,
            sink_name: "Audio Output".into(),
            mic_available: false,
            mic_muted: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WifiQuickState {
    pub(crate) available: bool,
    pub(crate) powered: bool,
    pub(crate) ssid: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BluetoothQuickState {
    pub(crate) available: bool,
    pub(crate) powered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TransferQuickState {
    pub(crate) available: bool,
    pub(crate) discoverable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BrightnessState {
    pub(crate) available: bool,
    pub(crate) percent: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutputScale {
    pub(crate) name: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) scale_120: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DisplayScaleQuickState {
    pub(crate) outputs: Vec<OutputScale>,
}

impl DisplayScaleQuickState {
    pub(crate) fn from_outputs(outputs: Vec<OutputInfo>) -> Self {
        Self {
            outputs: outputs
                .into_iter()
                .filter(|o| !o.name.trim().is_empty())
                .map(|o| OutputScale {
                    name: o.name,
                    x: o.x,
                    y: o.y,
                    width: o.width,
                    height: o.height,
                    scale_120: clamp_display_scale_120(o.scale.max(0) as u32),
                })
                .collect(),
        }
    }

    pub(crate) fn available(&self) -> bool {
        !self.outputs.is_empty()
    }

    pub(crate) fn scale_of(&self, name: &str) -> Option<u32> {
        self.outputs.iter().find(|o| o.name == name).map(|o| o.scale_120)
    }

    pub(crate) fn update_scale(&mut self, name: &str, scale_120: u32) -> bool {
        let clamped = clamp_display_scale_120(scale_120);
        if let Some(output) = self.outputs.iter_mut().find(|o| o.name == name)
            && output.scale_120 != clamped
        {
            output.scale_120 = clamped;
            return true;
        }
        false
    }

    pub(crate) fn retain_outputs(&mut self, names: &[String]) -> bool {
        let before = self.outputs.len();
        self.outputs.retain(|o| names.iter().any(|n| n == &o.name));
        self.outputs.len() != before
    }

    pub(crate) fn resolve_target(
        &self,
        preferred_name: Option<&str>,
        origin: Option<(i32, i32)>,
        physical: Option<(i32, i32)>,
    ) -> Option<&OutputScale> {
        if let Some(name) = preferred_name
            && let Some(found) = self.outputs.iter().find(|o| o.name == name)
        {
            return Some(found);
        }
        if let (Some((ox, oy)), Some((pw, ph))) = (origin, physical)
            && let Some(found) = self
                .outputs
                .iter()
                .find(|o| (o.x, o.y) == (ox, oy) && (o.width, o.height) == (pw, ph))
        {
            return Some(found);
        }
        if let Some((ox, oy)) = origin
            && let Some(found) = self.outputs.iter().find(|o| (o.x, o.y) == (ox, oy))
        {
            return Some(found);
        }
        if let Some((pw, ph)) = physical {
            let mut matches = self.outputs.iter().filter(|o| (o.width, o.height) == (pw, ph));
            if let Some(first) = matches.next()
                && matches.next().is_none()
            {
                return Some(first);
            }
        }
        self.outputs.first()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct QuickStatus {
    pub(crate) audio: AudioQuickState,
    pub(crate) wifi: WifiQuickState,
    pub(crate) bluetooth: BluetoothQuickState,
    pub(crate) transfer: TransferQuickState,
    pub(crate) brightness: BrightnessState,
    pub(crate) display_scale: DisplayScaleQuickState,
    /// A text size the shell saved that the appearance it shows has not reached yet.
    pub(crate) text_size: Option<SavedTextSize>,
}

/// A text size and the revision of the saved appearance that carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SavedTextSize {
    pub(crate) size: TextSize,
    pub(crate) revision: u64,
}

impl QuickStatus {
    /// Notes a size the launcher saved at `revision`, unless the appearance
    /// already shown, at `shown`, is as new.
    pub(crate) fn text_size_saved(&mut self, size: TextSize, revision: u64, shown: u64) {
        if revision > shown && self.text_size.is_none_or(|noted| revision > noted.revision) {
            self.text_size = Some(SavedTextSize { size, revision });
        }
    }

    /// Forgets the noted size once the appearance shown has reached it.
    pub(crate) fn appearance_shown(&mut self, revision: u64) {
        if self.text_size.is_some_and(|noted| revision >= noted.revision) {
            self.text_size = None;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OsdKind {
    Volume,
    Microphone,
    Brightness,
    DisplayScale,
}

impl OsdKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::Microphone => "Microphone",
            Self::Brightness => "Brightness",
            Self::DisplayScale => "Display Scale",
        }
    }

    pub(crate) fn log_name(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Microphone => "microphone",
            Self::Brightness => "brightness",
            Self::DisplayScale => "display_scale",
        }
    }
}

impl QuickStatus {
    pub(crate) fn with_transfer(mut self, transfer: TransferQuickState) -> Self {
        self.transfer = transfer;
        self
    }

    pub(crate) fn with_display_scale(mut self, display_scale: DisplayScaleQuickState) -> Self {
        self.display_scale = display_scale;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OsdState {
    pub(crate) kind: OsdKind,
    pub(crate) percent: u32,
    pub(crate) muted: bool,
    pub(crate) detail: Option<String>,
    pub(crate) expires_at: Instant,
    pub(crate) sequence: u64,
}

impl OsdState {
    pub(crate) fn new(kind: OsdKind, percent: u32, muted: bool, now: Instant, sequence: u64) -> Self {
        let clamped = match kind {
            OsdKind::Brightness => clamp_brightness_percent(percent),
            OsdKind::Volume | OsdKind::Microphone => clamp_volume_percent(percent),
            OsdKind::DisplayScale => clamp_display_scale_percent(percent),
        };
        Self {
            kind,
            percent: clamped,
            muted,
            detail: None,
            expires_at: now + OSD_DURATION,
            sequence,
        }
    }

    pub(crate) fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail.filter(|d| !d.trim().is_empty());
        self
    }

    pub(crate) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(crate) fn level(&self) -> Option<u32> {
        match self.kind {
            OsdKind::Microphone => None,
            OsdKind::Volume if self.muted => None,
            _ => Some(self.percent),
        }
    }

    pub(crate) fn bar_fraction(&self) -> Option<f32> {
        let percent = self.level()?;
        Some(match self.kind {
            OsdKind::DisplayScale => ((percent.saturating_sub(100)) as f32 / 200.).clamp(0., 1.),
            _ => (percent as f32 / 100.).clamp(0., 1.),
        })
    }

    pub(crate) fn value_text(&self) -> String {
        match self.level() {
            Some(percent) => format!("{percent}%"),
            None if self.muted => "Muted".into(),
            None => "On".into(),
        }
    }
}

pub(crate) fn clamp_volume_percent(percent: u32) -> u32 {
    percent.min(100)
}

pub(crate) fn clamp_brightness_percent(percent: u32) -> u32 {
    percent.clamp(5, 100)
}

pub(crate) fn clamp_display_scale_percent(percent: u32) -> u32 {
    percent.clamp(100, 300)
}

pub(crate) fn clamp_display_scale_120(scale_120: u32) -> u32 {
    let clamped = scale_120.clamp(DISPLAY_SCALE_MIN_120, DISPLAY_SCALE_MAX_120);
    ((clamped + DISPLAY_SCALE_STEP_120 / 2) / DISPLAY_SCALE_STEP_120) * DISPLAY_SCALE_STEP_120
}

pub(crate) fn scale_120_to_percent(scale_120: u32) -> u32 {
    clamp_display_scale_percent(((u64::from(scale_120) * 100 + 60) / 120) as u32)
}

pub(crate) fn step_display_scale_120(scale_120: u32, steps: i32) -> u32 {
    let current = clamp_display_scale_120(scale_120);
    let next = i64::from(current) + i64::from(steps) * i64::from(DISPLAY_SCALE_STEP_120);
    next.clamp(i64::from(DISPLAY_SCALE_MIN_120), i64::from(DISPLAY_SCALE_MAX_120)) as u32
}

pub(crate) fn parse_audio(v: &AudioStatus) -> AudioQuickState {
    if !v.available {
        return AudioQuickState::default();
    }
    AudioQuickState {
        available: true,
        volume: clamp_volume_percent(v.volume.unwrap_or(0) as u32),
        muted: v.muted.unwrap_or(false),
        sink_name: v
            .sink_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Audio Output")
            .to_string(),
        mic_available: v.mic_available.unwrap_or(false),
        mic_muted: v.mic_muted.unwrap_or(false),
    }
}

pub(crate) fn parse_wifi(v: &WifiStatus) -> WifiQuickState {
    if !v.available {
        return WifiQuickState::default();
    }
    WifiQuickState {
        available: true,
        powered: v.powered.unwrap_or(false),
        ssid: v.ssid.clone().flatten(),
    }
}

pub(crate) fn parse_bluetooth(v: &BluetoothStatus) -> BluetoothQuickState {
    if !v.available {
        return BluetoothQuickState::default();
    }
    BluetoothQuickState {
        available: true,
        powered: v.powered.unwrap_or(false),
    }
}

pub(crate) fn parse_brightness(v: &BrightnessStatus) -> BrightnessState {
    if !v.available {
        return BrightnessState::default();
    }
    BrightnessState {
        available: true,
        percent: clamp_brightness_percent(v.percent.unwrap_or(50) as u32),
    }
}

pub(crate) fn parse_quick_status(reply: &wire::QuickStatus) -> QuickStatus {
    QuickStatus {
        audio: parse_audio(&reply.audio),
        wifi: parse_wifi(&reply.wifi),
        bluetooth: parse_bluetooth(&reply.bluetooth),
        transfer: TransferQuickState::default(),
        brightness: parse_brightness(&reply.brightness),
        display_scale: DisplayScaleQuickState::default(),
        text_size: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Queue(Sample),
        Wait(Sample),
        Finish(bool),
    }

    #[derive(Clone, Copy, Debug)]
    enum Sample {
        Volume(u32),
        Scale(u32),
        Read,
        Wifi(bool),
    }

    impl Sample {
        fn request(self) -> DeviceRequest {
            match self {
                Self::Volume(percent) => DeviceRequest::Set(Change::Level(Level::Volume, percent)),
                Self::Scale(scale_120) => DeviceRequest::Set(Change::DisplayScale {
                    output: "DP-1".into(),
                    scale_120,
                }),
                Self::Read => DeviceRequest::Read,
                Self::Wifi(on) => DeviceRequest::Set(Change::Wifi(on)),
            }
        }
    }

    fn sequences<const N: usize>(alphabet: &[Op]) -> impl Iterator<Item = [Op; N]> {
        (0..alphabet.len().pow(N as u32)).map(|mut index| {
            std::array::from_fn(|_| {
                let op = alphabet[index % alphabet.len()];
                index /= alphabet.len();
                op
            })
        })
    }

    #[test]
    fn a_waited_request_runs_unchanged_and_hears_exactly_its_own_outcome() {
        use Sample::{Read, Scale, Volume, Wifi};
        let alphabet = [
            Op::Queue(Volume(40)),
            Op::Queue(Volume(60)),
            Op::Queue(Scale(150)),
            Op::Queue(Read),
            Op::Wait(Volume(50)),
            Op::Wait(Scale(180)),
            Op::Wait(Read),
            Op::Wait(Wifi(false)),
            Op::Finish(true),
            Op::Finish(false),
        ];
        for ops in sequences::<6>(&alphabet) {
            let mut queue = DeviceRequests::default();
            let mut running: Option<DeviceRequest> = None;
            let mut unheard = std::collections::VecDeque::new();
            for op in &ops {
                let mut finished = None;
                match *op {
                    Op::Queue(request) => {
                        if queue.enqueue(request.request()) {
                            assert!(running.replace(request.request()).is_none(), "{ops:?}");
                        }
                    }
                    Op::Wait(request) => {
                        let (done, outcome) = async_channel::bounded(1);
                        if queue.enqueue_waiting(request.request(), done) {
                            assert!(running.replace(request.request()).is_none(), "{ops:?}");
                        }
                        unheard.push_back((request.request(), outcome));
                    }
                    Op::Finish(ok) => {
                        if let Some(current) = running.take() {
                            let result = if ok { Ok(()) } else { Err("Base refused".to_owned()) };
                            running = queue.finish(result.clone());
                            finished = Some((current, result));
                        }
                    }
                }
                let heard: Vec<_> = unheard
                    .iter()
                    .enumerate()
                    .filter_map(|(at, (request, outcome))| outcome.try_recv().ok().map(|r| (at, request.clone(), r)))
                    .collect();
                assert!(heard.len() <= 1, "{ops:?}: one finish told {} waiters", heard.len());
                if let Some((at, request, result)) = heard.into_iter().next() {
                    assert_eq!(at, 0, "{ops:?}: a waiter heard before an older one");
                    assert_eq!(
                        finished,
                        Some((request, result)),
                        "{ops:?}: a waiter heard another request's outcome, or its request was merged"
                    );
                    unheard.pop_front();
                }
            }
            let queued = queue
                .queue
                .iter()
                .filter_map(|(request, done)| done.as_ref().map(|_| request));
            assert!(
                queued.eq(unheard.iter().map(|(request, _)| request)),
                "{ops:?}: a waiter lost its place"
            );
            assert_eq!(running.as_ref(), queue.requests().next(), "{ops:?}");
        }
    }

    #[test]
    fn plain_requests_still_merge_behind_the_one_running_but_never_into_a_waited_one() {
        let volume = |percent| DeviceRequest::Set(Change::Level(Level::Volume, percent));
        let mut queue = DeviceRequests::default();
        assert!(queue.enqueue(DeviceRequest::Read));
        assert!(!queue.enqueue(volume(40)));
        assert!(!queue.enqueue(volume(45)));
        assert_eq!(
            queue.requests().cloned().collect::<Vec<_>>(),
            [DeviceRequest::Read, volume(45)]
        );

        let (done, outcome) = async_channel::bounded(1);
        assert!(!queue.enqueue_waiting(volume(50), done));
        assert!(!queue.enqueue(volume(55)));
        assert_eq!(
            queue.requests().cloned().collect::<Vec<_>>(),
            [DeviceRequest::Read, volume(45), volume(50), volume(55)]
        );
        assert_eq!(queue.level(Level::Volume, &QuickStatus::default()), 55);
        assert_eq!(queue.pending(), Some(&Change::Level(Level::Volume, 55)));

        assert_eq!(queue.advance(), Some(volume(45)));
        assert_eq!(queue.advance(), Some(volume(50)));
        assert!(outcome.try_recv().is_err());
        assert_eq!(queue.finish(Err("No output".into())), Some(volume(55)));
        assert_eq!(outcome.try_recv(), Ok(Err("No output".into())));
        assert_eq!(queue.advance(), None);
        assert!(!queue.reading() && queue.pending().is_none());
    }

    #[test]
    fn reopening_search_never_piles_up_abandoned_device_reads() {
        let mut queue = DeviceRequests::default();
        assert!(queue.enqueue(DeviceRequest::Set(Change::Mute)));
        for _ in 0..256 {
            let (done, outcome) = async_channel::bounded(1);
            assert!(!queue.enqueue_waiting(DeviceRequest::Read, done));
            drop(outcome);
        }
        let (done, outcome) = async_channel::bounded(1);
        assert!(!queue.enqueue_waiting(DeviceRequest::Read, done));
        assert_eq!(queue.advance(), Some(DeviceRequest::Read));
        assert_eq!(queue.finish(Err("Service offline".into())), None);
        assert_eq!(outcome.try_recv(), Ok(Err("Service offline".into())));
    }

    #[test]
    fn a_waiter_that_stopped_listening_does_not_hold_up_the_queue() {
        let mut queue = DeviceRequests::default();
        let (done, outcome) = async_channel::bounded(1);
        drop(outcome);
        assert!(queue.enqueue_waiting(DeviceRequest::Set(Change::Mute), done));
        assert!(!queue.enqueue(DeviceRequest::Set(Change::Microphone)));
        assert_eq!(queue.finish(Ok(())), Some(DeviceRequest::Set(Change::Microphone)));
        assert_eq!(queue.advance(), None);
    }

    #[test]
    fn volume_and_brightness_clamping() {
        assert_eq!(clamp_volume_percent(0), 0);
        assert_eq!(clamp_volume_percent(150), 100);

        assert_eq!(clamp_brightness_percent(0), 5);
        assert_eq!(clamp_brightness_percent(120), 100);
    }

    #[test]
    fn osd_timeout_state_tracks_expiry_and_clamps_values() {
        let start = Instant::now();
        let osd = OsdState::new(OsdKind::Volume, 140, false, start, 1);
        assert_eq!(osd.percent, 100);
        assert_eq!(osd.value_text(), "100%");
        assert!(!osd.is_expired(start + Duration::from_millis(800)));
        assert!(osd.is_expired(start + OSD_DURATION));

        let muted = OsdState::new(OsdKind::Volume, 60, true, start, 2);
        assert_eq!(muted.kind.label(), "Volume");
        assert_eq!(muted.value_text(), "Muted");

        let microphone = OsdState::new(OsdKind::Microphone, 85, true, start, 3);
        assert_eq!(microphone.kind.label(), "Microphone");
        assert_eq!(microphone.level(), None);
        assert_eq!(muted.level(), None);
        let live = OsdState::new(OsdKind::Microphone, 85, false, start, 4);
        assert_eq!(live.level(), None);
        assert_eq!(live.value_text(), "On");
        assert_eq!(microphone.value_text(), "Muted");

        let bright = OsdState::new(OsdKind::Brightness, 0, false, start, 3);
        assert_eq!(bright.percent, 5);
        assert_eq!(bright.value_text(), "5%");

        let scale_low = OsdState::new(OsdKind::DisplayScale, 50, false, start, 5);
        assert_eq!(scale_low.kind.label(), "Display Scale");
        assert_eq!(scale_low.percent, 100);
        assert_eq!(scale_low.value_text(), "100%");
        assert_eq!(scale_low.bar_fraction(), Some(0.0));
        assert_eq!(scale_low.detail, None);

        let scale_mid = OsdState::new(OsdKind::DisplayScale, 200, false, start, 6).with_detail(Some("HDMI-A-1".into()));
        assert_eq!(scale_mid.percent, 200);
        assert_eq!(scale_mid.value_text(), "200%");
        assert_eq!(scale_mid.bar_fraction(), Some(0.5));
        assert_eq!(scale_mid.detail.as_deref(), Some("HDMI-A-1"));
        assert!(!scale_mid.is_expired(start + Duration::from_millis(800)));
        assert!(scale_mid.is_expired(start + OSD_DURATION));

        let scale_high = OsdState::new(OsdKind::DisplayScale, 450, false, start, 7);
        assert_eq!(scale_high.percent, 300);
        assert_eq!(scale_high.value_text(), "300%");
        assert_eq!(scale_high.bar_fraction(), Some(1.0));
    }

    #[test]
    fn display_scale_step_clamp_and_multi_monitor_target_resolution() {
        assert_eq!(scale_120_to_percent(120), 100);
        assert_eq!(scale_120_to_percent(126), 105);
        assert_eq!(scale_120_to_percent(156), 130);
        assert_eq!(scale_120_to_percent(360), 300);

        assert_eq!(step_display_scale_120(120, -1), 120);
        assert_eq!(step_display_scale_120(120, 1), 126);
        assert_eq!(step_display_scale_120(354, 2), 360);
        assert_eq!(step_display_scale_120(360, 1), 360);

        let mut state = DisplayScaleQuickState {
            outputs: vec![
                OutputScale {
                    name: "DP-1".into(),
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                    scale_120: 150,
                },
                OutputScale {
                    name: "HDMI-A-1".into(),
                    x: 2048,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    scale_120: 126,
                },
            ],
        };
        assert_eq!(
            state
                .resolve_target(None, Some((2048, 0)), Some((1920, 1080)))
                .unwrap()
                .name,
            "HDMI-A-1"
        );
        assert_eq!(
            state
                .resolve_target(Some("HDMI-A-1"), Some((0, 0)), Some((2560, 1440)))
                .unwrap()
                .name,
            "HDMI-A-1"
        );
        assert_eq!(
            state.resolve_target(None, Some((9999, 9999)), None).unwrap().name,
            "DP-1"
        );
        assert!(state.retain_outputs(&["DP-1".into()]));
        assert_eq!(state.resolve_target(Some("HDMI-A-1"), None, None).unwrap().name, "DP-1");
    }

    #[test]
    fn parses_quick_status_with_absent_optional_hardware() {
        let reply = json!({
            "ok": true,
            "audio": {
                "available": true,
                "volume": 65,
                "muted": false,
                "sink_name": "Dummy Output",
                "mic_available": false,
                "mic_muted": false
            },
            "wifi": {"available": false},
            "bluetooth": {"available": false},
            "brightness": {"available": false}
        });
        let status = parse_quick_status(&serde_json::from_value(reply).unwrap());
        assert!(status.audio.available);
        assert_eq!(status.audio.volume, 65);
        assert_eq!(status.audio.sink_name, "Dummy Output");
        assert!(!status.audio.mic_available);
        assert!(!status.wifi.available);
        assert!(!status.bluetooth.available);
        assert!(!status.brightness.available);
    }
}
