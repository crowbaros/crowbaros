// SPDX-License-Identifier: MIT
//! The wire contract of the settings bridge, through which settings for
//! displays, input, and power reach Fulcrum, clients can read its frame capabilities
//! and the person's programs can lock the desktop. Nothing here unlocks it.
//!
//! The shell listens on the socket the environment variable
//! `CROWBAR_DISPLAY_SOCKET` names. A client writes one [`Request`] as a line
//! of JSON, the shell passes it to Fulcrum over its control channel, and
//! Fulcrum's [`Reply`] goes back the same way. Fulcrum owns the messages:
//! each is written once, in the `settings-bridge` and `shell-control` fixtures.
//! This module's tests hold these types to those files.
//!
//! A client builds a [`Request`] and serializes it. The shell reads one with
//! [`Request::read`], which judges each value by its [`FieldKind`] and names
//! what it refused as a [`Refusal`], so the shell can refuse in words of its
//! own. An op or a field added here is one the shell passes on.
//!
//! A `configure_*` request is a partial update. A field its caller left out
//! is not written, and Fulcrum keeps what it had for it.
//!
//! A request's numbers are of any size, since the shell passes them on and
//! Fulcrum holds each to its range. A reply's are the sizes Fulcrum writes.
//! `refresh` is in millihertz and `scale` in 120ths.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The key under which a request names its [`Op`].
const OP_KEY: &str = "op";

/// The key under which a reply names its [`ReplyKind`].
const REPLY_KEY: &str = "reply";

const MESSAGE_KEY: &str = "message";

/// What a request asks of Fulcrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Asks for the connected displays.
    Outputs,
    /// Sets one display's mode, place, and scale.
    ConfigureOutput,
    TrialOutput,
    ConfirmOutput,
    RevertOutput,
    /// Asks for the keyboard and pointer settings.
    InputConfig,
    /// Sets keyboard and pointer settings.
    ConfigureInput,
    /// Asks for the lock and suspend timers.
    PowerConfig,
    /// Sets the lock and suspend timers.
    ConfigurePower,
    /// Locks the desktop, for the person's own programs alone. The reply says that the session is locked.
    Lock,
    /// Asks which frame and cursor choices Fulcrum supports.
    FrameCapabilities,
    /// Asks for the saved window opening placement rules.
    WindowPlacementConfig,
    /// Sets or clears the global opening placement rule.
    ConfigureWindowDefault,
    /// Sets one app's opening placement rule.
    ConfigureWindowApp,
    /// Clears one or all opening placement rules.
    ClearWindowPlacement,
}

impl Op {
    /// Every op the settings bridge carries.
    pub const ALL: [Self; 15] = [
        Self::Outputs,
        Self::ConfigureOutput,
        Self::TrialOutput,
        Self::ConfirmOutput,
        Self::RevertOutput,
        Self::InputConfig,
        Self::ConfigureInput,
        Self::PowerConfig,
        Self::ConfigurePower,
        Self::Lock,
        Self::FrameCapabilities,
        Self::WindowPlacementConfig,
        Self::ConfigureWindowDefault,
        Self::ConfigureWindowApp,
        Self::ClearWindowPlacement,
    ];

    /// The op's name on the wire, the value of its `op` key.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Outputs => "outputs",
            Self::ConfigureOutput => "configure_output",
            Self::TrialOutput => "trial_output",
            Self::ConfirmOutput => "confirm_output",
            Self::RevertOutput => "revert_output",
            Self::InputConfig => "input_config",
            Self::ConfigureInput => "configure_input",
            Self::PowerConfig => "power_config",
            Self::ConfigurePower => "configure_power",
            Self::Lock => "lock",
            Self::FrameCapabilities => "frame_capabilities",
            Self::WindowPlacementConfig => "window_placement_config",
            Self::ConfigureWindowDefault => "configure_window_default",
            Self::ConfigureWindowApp => "configure_window_app",
            Self::ClearWindowPlacement => "clear_window_placement",
        }
    }

    /// The op with this name on the wire, if the settings bridge carries one.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.name() == name)
    }

    /// The fields a request for this op may carry beside `op`, in the
    /// order they are written. A query takes none, and neither does `lock`.
    pub const fn fields(self) -> &'static [Field] {
        match self {
            Self::Outputs
            | Self::InputConfig
            | Self::PowerConfig
            | Self::Lock
            | Self::FrameCapabilities
            | Self::WindowPlacementConfig => &[],
            Self::ConfigureOutput => &ConfigureOutput::FIELDS,
            Self::TrialOutput => &TrialOutput::FIELDS,
            Self::ConfirmOutput | Self::RevertOutput => &OutputTrial::FIELDS,
            Self::ConfigureInput => &INPUT_SETTINGS,
            Self::ConfigurePower => &POWER_SETTINGS,
            Self::ConfigureWindowDefault => &ConfigureWindowDefault::FIELDS,
            Self::ConfigureWindowApp => &ConfigureWindowApp::FIELDS,
            Self::ClearWindowPlacement => &ClearWindowPlacement::FIELDS,
        }
    }
}

/// One field of a message: its key and what its value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub kind: FieldKind,
}

impl Field {
    const fn new(name: &'static str, kind: FieldKind) -> Self {
        Self { name, kind }
    }

    /// Whether `sent`, this field's value in a request or `None` where the
    /// request leaves the field out, is one the field takes.
    pub fn holds(self, sent: Option<&Value>) -> bool {
        match (self.kind, sent) {
            (FieldKind::OutputName, sent) => sent.and_then(Value::as_str).is_some_and(|name| !name.is_empty()),
            (FieldKind::RequiredAppId, sent) => sent.and_then(Value::as_str).is_some_and(valid_app_id),
            (FieldKind::RequiredPlacementMode, sent) => sent
                .and_then(Value::as_str)
                .is_some_and(|mode| matches!(mode, "custom" | "app_default")),
            (FieldKind::RequiredWholeNumber, sent) => sent.and_then(Value::as_i64).is_some(),
            (_, None) => true,
            (FieldKind::LayoutName, Some(sent)) => sent
                .as_str()
                .is_some_and(|name| !name.is_empty() && name.len() <= MAX_LAYOUT_NAME_BYTES),
            (FieldKind::WholeNumber, Some(sent)) => sent.as_i64().is_some(),
            (FieldKind::NonNegativeInteger, Some(sent)) => sent.as_u64().is_some(),
            (FieldKind::AppId, Some(sent)) => sent.as_str().is_some_and(valid_app_id),
            (FieldKind::BasisPoints, Some(sent)) => sent.as_u64().is_some_and(|value| value <= 10_000),
            (FieldKind::Boolean, Some(sent)) => sent.as_bool().is_some(),
        }
    }

    fn read<T: DeserializeOwned>(self, reply: &Value) -> Result<T, Self> {
        reply
            .get(self.name)
            .and_then(|value| T::deserialize(value).ok())
            .ok_or(self)
    }
}

/// What a field's value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// The name of the display a request is about, as text. A request with
    /// this field must carry it.
    OutputName,
    /// A keyboard layout's name, as text of at most
    /// [`MAX_LAYOUT_NAME_BYTES`] bytes.
    LayoutName,
    /// A whole number, negative or not.
    WholeNumber,
    RequiredWholeNumber,
    /// A whole number, zero or more.
    NonNegativeInteger,
    /// A required printable application identifier.
    RequiredAppId,
    /// An optional printable application identifier.
    AppId,
    /// A required opening placement mode.
    RequiredPlacementMode,
    /// An integer basis point in the inclusive range 0..=10,000.
    BasisPoints,
    /// `true` or `false`.
    Boolean,
}

/// The app ID of the Agent's surface when it is a window of its own. Fulcrum
/// takes a window with it for the Agent's surface only from the shell.
pub const AGENT_APP_ID: &str = "com.crowbaros.Agent";

pub fn valid_app_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
}

/// The longest keyboard layout name a request may carry, in bytes.
pub const MAX_LAYOUT_NAME_BYTES: usize = 32;

/// The keyboard and pointer settings, as `configure_input` takes them and
/// the `input_config` reply carries them.
pub const INPUT_SETTINGS: [Field; 5] = [
    Field::new("layout", FieldKind::LayoutName),
    Field::new("repeat_rate", FieldKind::WholeNumber),
    Field::new("repeat_delay", FieldKind::WholeNumber),
    Field::new("pointer_speed", FieldKind::WholeNumber),
    Field::new("natural_scroll", FieldKind::Boolean),
];

/// The lock and suspend timers, as `configure_power` takes them and the
/// `power_config` reply carries them.
pub const POWER_SETTINGS: [Field; 2] = [
    Field::new("lock_after_secs", FieldKind::NonNegativeInteger),
    Field::new("suspend_after_secs", FieldKind::NonNegativeInteger),
];

/// One request on the settings bridge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Outputs,
    ConfigureOutput(ConfigureOutput),
    TrialOutput(TrialOutput),
    ConfirmOutput(OutputTrial),
    RevertOutput(OutputTrial),
    InputConfig,
    ConfigureInput(ConfigureInput),
    PowerConfig,
    ConfigurePower(ConfigurePower),
    Lock,
    FrameCapabilities,
    WindowPlacementConfig,
    ConfigureWindowDefault(ConfigureWindowDefault),
    ConfigureWindowApp(ConfigureWindowApp),
    ClearWindowPlacement(ClearWindowPlacement),
}

/// What a `configure_output` request carries: the display it is about and
/// whichever of its mode, place, and scale to set.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureOutput {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<i64>,
}

impl ConfigureOutput {
    /// The fields of a `configure_output` request.
    pub const FIELDS: [Field; 7] = [
        Field::new("name", FieldKind::OutputName),
        Field::new("width", FieldKind::WholeNumber),
        Field::new("height", FieldKind::WholeNumber),
        Field::new("refresh", FieldKind::WholeNumber),
        Field::new("x", FieldKind::WholeNumber),
        Field::new("y", FieldKind::WholeNumber),
        Field::new("scale", FieldKind::WholeNumber),
    ];
}

/// A temporary display mode. Fulcrum chooses when it expires.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialOutput {
    pub name: String,
    pub width: i64,
    pub height: i64,
    pub refresh: i64,
}

impl TrialOutput {
    const FIELDS: [Field; 4] = [
        Field::new("name", FieldKind::OutputName),
        Field::new("width", FieldKind::RequiredWholeNumber),
        Field::new("height", FieldKind::RequiredWholeNumber),
        Field::new("refresh", FieldKind::RequiredWholeNumber),
    ];
}

/// Fulcrum identifies a trial by its display and deadline on CLOCK_MONOTONIC.
/// A decision echoes both fields so it cannot affect a later trial.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OutputTrial {
    pub name: String,
    pub deadline_ns: i64,
}

impl OutputTrial {
    const FIELDS: [Field; 2] = [
        Field::new("name", FieldKind::OutputName),
        Field::new("deadline_ns", FieldKind::RequiredWholeNumber),
    ];
}

/// What a `configure_input` request carries: whichever of
/// [`INPUT_SETTINGS`] to set.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_rate: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_delay: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_speed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_scroll: Option<bool>,
}

/// What a `configure_power` request carries: whichever of
/// [`POWER_SETTINGS`] to set.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigurePower {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend_after_secs: Option<u64>,
}

/// A global opening placement update. `clear` removes the global rule.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureWindowDefault {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_size: Option<bool>,
}

impl ConfigureWindowDefault {
    pub const FIELDS: [Field; 6] = [
        Field::new("clear", FieldKind::Boolean),
        Field::new("x_bp", FieldKind::BasisPoints),
        Field::new("y_bp", FieldKind::BasisPoints),
        Field::new("width_bp", FieldKind::BasisPoints),
        Field::new("height_bp", FieldKind::BasisPoints),
        Field::new("apply_size", FieldKind::Boolean),
    ];
}

/// An app-specific opening placement update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureWindowApp {
    pub app_id: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_bp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_size: Option<bool>,
}

impl ConfigureWindowApp {
    pub const FIELDS: [Field; 7] = [
        Field::new("app_id", FieldKind::RequiredAppId),
        Field::new("mode", FieldKind::RequiredPlacementMode),
        Field::new("x_bp", FieldKind::BasisPoints),
        Field::new("y_bp", FieldKind::BasisPoints),
        Field::new("width_bp", FieldKind::BasisPoints),
        Field::new("height_bp", FieldKind::BasisPoints),
        Field::new("apply_size", FieldKind::Boolean),
    ];
}

/// Clears one app rule, the global rule, or every rule when `all` is true.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClearWindowPlacement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
}

impl ClearWindowPlacement {
    pub const FIELDS: [Field; 2] = [
        Field::new("app_id", FieldKind::AppId),
        Field::new("all", FieldKind::Boolean),
    ];
}

/// Why [`Request::read`] refused a request, checked in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The request is not a JSON object.
    NotAnObject,
    /// The request names no op as text.
    NoOp,
    /// The request names an op the settings bridge does not carry.
    UnknownOp,
    /// An op that takes no fields came with one.
    QueryWithFields(Op),
    /// The request carries a field its op does not take.
    UnknownField(Op, String),
    /// A field's value is not one the field takes, or a field the op needs
    /// is missing. The first such field of [`Op::fields`].
    BadValue(Op, Field),
    InvalidPlacement(&'static str),
}

impl Request {
    /// Reads one request from a line of JSON, refusing a field its op does
    /// not take and a value its [`FieldKind`] does not hold.
    pub fn read(line: &str) -> Result<Self, Refusal> {
        let Ok(Value::Object(sent)) = serde_json::from_str::<Value>(line) else {
            return Err(Refusal::NotAnObject);
        };
        let name = sent.get(OP_KEY).and_then(Value::as_str).ok_or(Refusal::NoOp)?;
        let op = Op::named(name).ok_or(Refusal::UnknownOp)?;
        let fields = op.fields();
        if fields.is_empty() && sent.len() != 1 {
            return Err(Refusal::QueryWithFields(op));
        }
        if let Some(extra) = sent
            .keys()
            .find(|key| *key != OP_KEY && fields.iter().all(|field| field.name != *key))
        {
            return Err(Refusal::UnknownField(op, extra.clone()));
        }
        if let Some(field) = fields.iter().find(|field| !field.holds(sent.get(field.name))) {
            return Err(Refusal::BadValue(op, *field));
        }
        if matches!(op, Op::ConfigureWindowDefault | Op::ConfigureWindowApp) {
            let clear = sent.get("clear") == Some(&Value::Bool(true));
            let opt_out = sent.get("mode").and_then(Value::as_str) == Some("app_default");
            let coord = |key: &str| sent.get(key).and_then(Value::as_u64);
            let valid = |position: &str, size: &str| {
                matches!(
                    (coord(position), coord(size)), (Some(start), Some(length)) if length > 0 && start + length <= 10_000
                )
            };
            if clear || opt_out {
                if ["x_bp", "y_bp", "width_bp", "height_bp", "apply_size"]
                    .iter()
                    .any(|key| sent.contains_key(*key))
                {
                    return Err(Refusal::InvalidPlacement(
                        "Clearing or opting out takes no placement fields",
                    ));
                }
            } else if !valid("x_bp", "width_bp") || !valid("y_bp", "height_bp") {
                return Err(Refusal::InvalidPlacement(
                    "Set a complete positive rectangle inside the usable area",
                ));
            }
        }
        if op == Op::ClearWindowPlacement && sent.get("all") == Some(&Value::Bool(true)) && sent.contains_key("app_id")
        {
            return Err(Refusal::InvalidPlacement("Choose one app or all placement rules"));
        }
        let text = |name: &str| sent.get(name).and_then(Value::as_str).map(str::to_owned);
        let whole = |name: &str| sent.get(name).and_then(Value::as_i64);
        let count = |name: &str| sent.get(name).and_then(Value::as_u64);
        let basis = |name: &str| sent.get(name).and_then(Value::as_u64).map(|value| value as u16);
        Ok(match op {
            Op::Outputs => Self::Outputs,
            Op::InputConfig => Self::InputConfig,
            Op::PowerConfig => Self::PowerConfig,
            Op::Lock => Self::Lock,
            Op::FrameCapabilities => Self::FrameCapabilities,
            Op::WindowPlacementConfig => Self::WindowPlacementConfig,
            Op::ConfigureOutput => Self::ConfigureOutput(ConfigureOutput {
                name: text("name").unwrap_or_default(),
                width: whole("width"),
                height: whole("height"),
                refresh: whole("refresh"),
                x: whole("x"),
                y: whole("y"),
                scale: whole("scale"),
            }),
            Op::TrialOutput => Self::TrialOutput(TrialOutput {
                name: text("name").unwrap_or_default(),
                width: whole("width").unwrap_or_default(),
                height: whole("height").unwrap_or_default(),
                refresh: whole("refresh").unwrap_or_default(),
            }),
            Op::ConfirmOutput | Op::RevertOutput => {
                let trial = OutputTrial {
                    name: text("name").unwrap_or_default(),
                    deadline_ns: whole("deadline_ns").unwrap_or_default(),
                };
                if op == Op::ConfirmOutput {
                    Self::ConfirmOutput(trial)
                } else {
                    Self::RevertOutput(trial)
                }
            }
            Op::ConfigureInput => Self::ConfigureInput(ConfigureInput {
                layout: text("layout"),
                repeat_rate: whole("repeat_rate"),
                repeat_delay: whole("repeat_delay"),
                pointer_speed: whole("pointer_speed"),
                natural_scroll: sent.get("natural_scroll").and_then(Value::as_bool),
            }),
            Op::ConfigurePower => Self::ConfigurePower(ConfigurePower {
                lock_after_secs: count("lock_after_secs"),
                suspend_after_secs: count("suspend_after_secs"),
            }),
            Op::ConfigureWindowDefault => Self::ConfigureWindowDefault(ConfigureWindowDefault {
                clear: sent.get("clear").and_then(Value::as_bool),
                x_bp: basis("x_bp"),
                y_bp: basis("y_bp"),
                width_bp: basis("width_bp"),
                height_bp: basis("height_bp"),
                apply_size: sent.get("apply_size").and_then(Value::as_bool),
            }),
            Op::ConfigureWindowApp => Self::ConfigureWindowApp(ConfigureWindowApp {
                app_id: text("app_id").unwrap_or_default(),
                mode: text("mode").unwrap_or_default(),
                x_bp: basis("x_bp"),
                y_bp: basis("y_bp"),
                width_bp: basis("width_bp"),
                height_bp: basis("height_bp"),
                apply_size: sent.get("apply_size").and_then(Value::as_bool),
            }),
            Op::ClearWindowPlacement => Self::ClearWindowPlacement(ClearWindowPlacement {
                app_id: text("app_id"),
                all: sent.get("all").and_then(Value::as_bool),
            }),
        })
    }
}

/// One reply on the settings bridge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// A `configure_*` request was taken, or the desktop is locked.
    Ok,
    /// The request was refused, by the shell or by Fulcrum.
    Error {
        message: String,
    },
    Outputs(Outputs),
    OutputTrial(OutputTrial),
    InputConfig(InputConfig),
    PowerConfig(PowerConfig),
    FrameCapabilities(FrameCapabilities),
    WindowPlacementConfig(serde_json::Value),
}

/// Features Fulcrum advertises for this frame protocol version.
/// Older peers omit the icon, cursor and Agent flags when they lack those features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct FrameCapabilities {
    pub version: u8,
    pub blur: bool,
    pub shadows: bool,
    #[serde(default)]
    pub icons: bool,
    #[serde(default)]
    pub cursor: bool,
    #[serde(default)]
    pub agent: bool,
}

impl FrameCapabilities {
    pub const VERSION: u8 = 1;
}

/// Which reply a message is, the value of its `reply` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    Ok,
    Error,
    Outputs,
    OutputTrial,
    InputConfig,
    PowerConfig,
    FrameCapabilities,
    WindowPlacementConfig,
}

impl ReplyKind {
    /// Every kind of reply the settings bridge carries.
    pub const ALL: [Self; 8] = [
        Self::Ok,
        Self::Error,
        Self::Outputs,
        Self::OutputTrial,
        Self::InputConfig,
        Self::PowerConfig,
        Self::FrameCapabilities,
        Self::WindowPlacementConfig,
    ];

    /// The kind's name on the wire.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::OutputTrial => "output_trial",
            Self::Outputs => "outputs",
            Self::InputConfig => "input_config",
            Self::PowerConfig => "power_config",
            Self::FrameCapabilities => "frame_capabilities",
            Self::WindowPlacementConfig => "window_placement_config",
        }
    }

    /// The kind `reply` names, when it is an object that names one of these.
    /// Nothing else about the reply is read.
    pub fn of(reply: &Value) -> Option<Self> {
        let name = reply.get(REPLY_KEY)?.as_str()?;
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// The message of an `error` reply, when it carries one as text.
pub fn error_message(reply: &Value) -> Option<&str> {
    reply.get(MESSAGE_KEY)?.as_str()
}

/// What an `outputs` reply carries: the connected displays.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Outputs {
    pub outputs: Vec<OutputInfo>,
}

/// A connected display as Fulcrum reports it: its current mode, its place in
/// the layout, its scale in 120ths, and the modes it offers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OutputInfo {
    pub name: String,
    #[serde(default)]
    pub identity: String,
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
    pub x: i32,
    pub y: i32,
    pub scale: i32,
    #[serde(default)]
    pub modes: Vec<DisplayMode>,
}

/// One mode a display offers: its size in pixels and its refresh rate in
/// millihertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
}

/// What an `input_config` reply carries: every one of [`INPUT_SETTINGS`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct InputConfig {
    pub layout: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub pointer_speed: i32,
    pub natural_scroll: bool,
}

impl InputConfig {
    /// Reads the settings out of an `input_config` reply, or names the first
    /// field that is missing or is not what this type holds. A field the
    /// reply carries beside them is not read.
    pub fn from_reply(reply: &Value) -> Result<Self, Field> {
        let [layout, repeat_rate, repeat_delay, pointer_speed, natural_scroll] = INPUT_SETTINGS;
        Ok(Self {
            layout: layout.read(reply)?,
            repeat_rate: repeat_rate.read(reply)?,
            repeat_delay: repeat_delay.read(reply)?,
            pointer_speed: pointer_speed.read(reply)?,
            natural_scroll: natural_scroll.read(reply)?,
        })
    }
}

/// What a `power_config` reply carries: every one of [`POWER_SETTINGS`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PowerConfig {
    pub lock_after_secs: u32,
    pub suspend_after_secs: u32,
}

impl PowerConfig {
    /// Reads the timers out of a `power_config` reply, or names the first
    /// field that is missing or is not what this type holds. A field the
    /// reply carries beside them is not read.
    pub fn from_reply(reply: &Value) -> Result<Self, Field> {
        let [lock_after_secs, suspend_after_secs] = POWER_SETTINGS;
        Ok(Self {
            lock_after_secs: lock_after_secs.read(reply)?,
            suspend_after_secs: suspend_after_secs.read(reply)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    use serde_json::json;
    use std::fmt;

    macro_rules! contract {
        ($message:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../compositor/tests/fixtures/settings-bridge/",
                $message,
                ".json"
            ))
        };
    }

    struct Exchange {
        op: Op,
        request: &'static str,
        reply: &'static str,
        answered_with: ReplyKind,
    }

    const CONTRACT: [Exchange; 15] = [
        Exchange {
            op: Op::Outputs,
            request: contract!("outputs.request"),
            reply: contract!("outputs.reply"),
            answered_with: ReplyKind::Outputs,
        },
        Exchange {
            op: Op::ConfigureOutput,
            request: contract!("configure_output.request"),
            reply: contract!("configure_output.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::TrialOutput,
            request: contract!("trial_output.request"),
            reply: contract!("trial_output.reply"),
            answered_with: ReplyKind::OutputTrial,
        },
        Exchange {
            op: Op::ConfirmOutput,
            request: contract!("confirm_output.request"),
            reply: contract!("confirm_output.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::RevertOutput,
            request: contract!("revert_output.request"),
            reply: contract!("revert_output.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::InputConfig,
            request: contract!("input_config.request"),
            reply: contract!("input_config.reply"),
            answered_with: ReplyKind::InputConfig,
        },
        Exchange {
            op: Op::ConfigureInput,
            request: contract!("configure_input.request"),
            reply: contract!("configure_input.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::PowerConfig,
            request: contract!("power_config.request"),
            reply: contract!("power_config.reply"),
            answered_with: ReplyKind::PowerConfig,
        },
        Exchange {
            op: Op::ConfigurePower,
            request: contract!("configure_power.request"),
            reply: contract!("configure_power.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::Lock,
            request: include_str!("../../../compositor/tests/fixtures/shell-control/lock.request.json"),
            reply: include_str!("../../../compositor/tests/fixtures/shell-control/lock.reply.json"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::FrameCapabilities,
            request: include_str!("../../../compositor/tests/fixtures/shell-control/frame_capabilities.request.json"),
            reply: include_str!("../../../compositor/tests/fixtures/shell-control/frame_capabilities.reply.json"),
            answered_with: ReplyKind::FrameCapabilities,
        },
        Exchange {
            op: Op::WindowPlacementConfig,
            request: contract!("window_placement_config.request"),
            reply: contract!("window_placement_config.reply"),
            answered_with: ReplyKind::WindowPlacementConfig,
        },
        Exchange {
            op: Op::ConfigureWindowDefault,
            request: contract!("configure_window_default.request"),
            reply: contract!("configure_window_default.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::ConfigureWindowApp,
            request: contract!("configure_window_app.request"),
            reply: contract!("configure_window_app.reply"),
            answered_with: ReplyKind::Ok,
        },
        Exchange {
            op: Op::ClearWindowPlacement,
            request: contract!("clear_window_placement.request"),
            reply: contract!("clear_window_placement.reply"),
            answered_with: ReplyKind::Ok,
        },
    ];

    fn json(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn keys_as_written(text: &str) -> Vec<String> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = Vec<String>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, IgnoredAny)) = map.next_entry::<String, IgnoredAny>()? {
                    keys.push(key);
                }
                Ok(keys)
            }
        }
        serde_json::Deserializer::from_str(text).deserialize_map(Keys).unwrap()
    }

    #[test]
    fn every_message_of_the_contract_is_read_into_its_type_and_written_back_as_it_was() {
        for exchange in &CONTRACT {
            let request: Request = serde_json::from_str(exchange.request).unwrap();
            assert_eq!(
                serde_json::to_value(&request).unwrap(),
                json(exchange.request),
                "the {} request",
                exchange.op.name()
            );

            let reply: Reply = serde_json::from_str(exchange.reply).unwrap();
            assert_eq!(
                serde_json::to_value(&reply).unwrap(),
                json(exchange.reply),
                "the reply to {}",
                exchange.op.name()
            );
        }
    }

    #[test]
    fn a_request_the_contract_writes_is_read_as_serde_reads_it() {
        for exchange in &CONTRACT {
            let deserialized: Request = serde_json::from_str(exchange.request).unwrap();
            assert_eq!(
                Request::read(exchange.request),
                Ok(deserialized),
                "{}",
                exchange.request
            );
        }
    }

    #[test]
    fn a_request_is_refused_for_the_first_thing_wrong_with_it() {
        let output_name = ConfigureOutput::FIELDS[0];
        let layout = INPUT_SETTINGS[0];
        let repeat_rate = INPUT_SETTINGS[1];
        let lock_after = POWER_SETTINGS[0];
        let long_layout = format!(
            r#"{{"op":"configure_input","layout":"{}"}}"#,
            "a".repeat(MAX_LAYOUT_NAME_BYTES + 1)
        );
        let cases: [(&str, Refusal); 13] = [
            ("not json", Refusal::NotAnObject),
            (r#"["op","outputs"]"#, Refusal::NotAnObject),
            (r#"{"op":7}"#, Refusal::NoOp),
            (r#"{"op":"unlock"}"#, Refusal::UnknownOp),
            (r#"{"op":"outputs","extra":1}"#, Refusal::QueryWithFields(Op::Outputs)),
            (r#"{"op":"lock","locked":false}"#, Refusal::QueryWithFields(Op::Lock)),
            (
                r#"{"op":"configure_power","lock_after_secs":-1,"extra":1}"#,
                Refusal::UnknownField(Op::ConfigurePower, "extra".to_owned()),
            ),
            (
                r#"{"op":"configure_output"}"#,
                Refusal::BadValue(Op::ConfigureOutput, output_name),
            ),
            (
                r#"{"op":"configure_output","name":""}"#,
                Refusal::BadValue(Op::ConfigureOutput, output_name),
            ),
            (
                r#"{"op":"configure_input","layout":"","repeat_rate":"fast"}"#,
                Refusal::BadValue(Op::ConfigureInput, layout),
            ),
            (&long_layout, Refusal::BadValue(Op::ConfigureInput, layout)),
            (
                r#"{"op":"configure_input","repeat_rate":1.5}"#,
                Refusal::BadValue(Op::ConfigureInput, repeat_rate),
            ),
            (
                r#"{"op":"configure_power","lock_after_secs":-1}"#,
                Refusal::BadValue(Op::ConfigurePower, lock_after),
            ),
        ];
        for (line, refusal) in cases {
            assert_eq!(Request::read(line), Err(refusal), "{line}");
        }
        let longest = format!(
            r#"{{"op":"configure_input","layout":"{}"}}"#,
            "a".repeat(MAX_LAYOUT_NAME_BYTES)
        );
        assert!(Request::read(&longest).is_ok());
    }

    #[test]
    fn opening_placement_requires_exact_intervals_or_a_single_explicit_reset_scope() {
        for line in [
            r#"{"op":"configure_window_default","clear":true,"apply_size":true}"#,
            r#"{"op":"configure_window_default","x_bp":0.5,"y_bp":0,"width_bp":1,"height_bp":1}"#,
            r#"{"op":"configure_window_default","x_bp":0,"y_bp":10,"width_bp":0,"height_bp":1}"#,
            r#"{"op":"configure_window_default","x_bp":0,"y_bp":10,"width_bp":1,"height_bp":10000}"#,
            r#"{"op":"configure_window_app","app_id":"foot","mode":"custom","x_bp":2000}"#,
            r#"{"op":"configure_window_app","app_id":"foot","mode":"app_default","width_bp":1}"#,
            r#"{"op":"configure_window_app","app_id":"bad id","mode":"app_default"}"#,
            r#"{"op":"clear_window_placement","app_id":"foot","all":true}"#,
            r#"{"op":"clear_window_placement","app_id":null}"#,
            r#"{"op":"window_placement_config","app_id":"foot"}"#,
        ] {
            assert!(Request::read(line).is_err(), "{line}");
        }
        for line in [
            r#"{"op":"configure_window_default","clear":true}"#,
            r#"{"op":"configure_window_default","x_bp":9999,"y_bp":0,"width_bp":1,"height_bp":10000}"#,
            r#"{"op":"configure_window_app","app_id":"foot","mode":"app_default"}"#,
            r#"{"op":"clear_window_placement","all":true}"#,
        ] {
            assert!(Request::read(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn mode_trials_require_an_exact_mode_and_decisions_require_the_issued_deadline() {
        for request in [
            r#"{"op":"trial_output","name":"DP-1","height":1080,"refresh":60000}"#,
            r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080}"#,
            r#"{"op":"confirm_output","name":"DP-1"}"#,
            r#"{"op":"revert_output","name":"DP-1","deadline_ns":1.5}"#,
            r#"{"op":"revert_output","deadline_ns":400}"#,
            r#"{"op":"confirm_output","name":"DP-1","deadline_ns":400,"scale":180}"#,
        ] {
            assert!(Request::read(request).is_err(), "{request}");
            assert!(serde_json::from_str::<Request>(request).is_err(), "{request}");
        }
    }

    #[test]
    fn the_contract_has_a_request_for_every_op_under_the_name_the_op_has_here() {
        assert_eq!(CONTRACT.map(|exchange| exchange.op), Op::ALL);
        for exchange in &CONTRACT {
            let named = json(exchange.request)[OP_KEY].as_str().and_then(Op::named);
            assert_eq!(named, Some(exchange.op), "{}", exchange.request);
        }
        assert_eq!(Op::named("unlock"), None);
    }

    #[test]
    fn a_request_is_written_as_its_op_and_then_the_fields_that_op_takes_in_their_order() {
        for exchange in &CONTRACT {
            let request: Request = serde_json::from_str(exchange.request).unwrap();
            let written = keys_as_written(&serde_json::to_string(&request).unwrap());
            let mut takes = vec![OP_KEY];
            takes.extend(exchange.op.fields().iter().map(|field| field.name));
            assert_eq!(written, takes, "the {} request", exchange.op.name());
        }
    }

    #[test]
    fn a_configure_request_writes_only_the_fields_its_caller_set() {
        let scale_alone = Request::ConfigureOutput(ConfigureOutput {
            name: "Virtual-1".into(),
            width: None,
            height: None,
            refresh: None,
            x: None,
            y: None,
            scale: Some(150),
        });
        assert_eq!(
            serde_json::to_string(&scale_alone).unwrap(),
            r#"{"op":"configure_output","name":"Virtual-1","scale":150}"#
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"op":"configure_output","name":"Virtual-1","scale":150}"#).unwrap(),
            scale_alone
        );

        let nothing_set = Request::ConfigureInput(ConfigureInput {
            layout: None,
            repeat_rate: None,
            repeat_delay: None,
            pointer_speed: None,
            natural_scroll: None,
        });
        assert_eq!(
            serde_json::to_string(&nothing_set).unwrap(),
            r#"{"op":"configure_input"}"#
        );

        let suspend_alone = Request::ConfigurePower(ConfigurePower {
            lock_after_secs: None,
            suspend_after_secs: Some(0),
        });
        assert_eq!(
            serde_json::to_string(&suspend_alone).unwrap(),
            r#"{"op":"configure_power","suspend_after_secs":0}"#
        );
    }

    #[test]
    fn a_configure_request_with_a_field_its_op_does_not_take_is_not_read() {
        for request in [
            r#"{"op":"configure_output","name":"Virtual-1","layout":"gb"}"#,
            r#"{"op":"configure_input","scale":150}"#,
            r#"{"op":"configure_power","natural_scroll":true}"#,
            r#"{"op":"configure_output","scale":150}"#,
            r#"{"op":"unlock"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(request).is_err(), "{request}");
        }
    }

    #[test]
    fn a_reply_names_its_kind_under_the_reply_key_before_anything_it_carries() {
        for exchange in &CONTRACT {
            assert_eq!(
                ReplyKind::of(&json(exchange.reply)),
                Some(exchange.answered_with),
                "the reply to {}",
                exchange.op.name()
            );
        }

        let refusal = Reply::Error {
            message: "no such output".into(),
        };
        assert_eq!(
            serde_json::to_string(&refusal).unwrap(),
            r#"{"reply":"error","message":"no such output"}"#
        );
        let refusal = serde_json::to_value(&refusal).unwrap();
        assert_eq!(ReplyKind::of(&refusal), Some(ReplyKind::Error));
        assert_eq!(error_message(&refusal), Some("no such output"));
        assert_eq!(serde_json::to_string(&Reply::Ok).unwrap(), r#"{"reply":"ok"}"#);

        assert_eq!(error_message(&json!({ "reply": "error" })), None);
        assert_eq!(error_message(&json!({ "reply": "error", "message": 7 })), None);
        for unnamed in [
            json!({ "reply": "locked" }),
            json!({ "reply": 1 }),
            json!({ "op": "outputs" }),
            json!(["reply", "ok"]),
            json!("ok"),
        ] {
            assert_eq!(ReplyKind::of(&unnamed), None, "{unnamed}");
        }
    }

    #[test]
    fn a_settings_reply_is_read_field_by_field_as_its_type_reads_it() {
        let input = json(contract!("input_config.reply"));
        assert_eq!(
            Reply::InputConfig(InputConfig::from_reply(&input).unwrap()),
            serde_json::from_value(input).unwrap()
        );
        let power = json(contract!("power_config.reply"));
        assert_eq!(
            Reply::PowerConfig(PowerConfig::from_reply(&power).unwrap()),
            serde_json::from_value(power).unwrap()
        );
    }

    #[test]
    fn a_settings_reply_that_cannot_be_read_names_its_first_unreadable_field() {
        let input = |field: &str, value: Value| {
            let mut reply = json(contract!("input_config.reply"));
            reply[field] = value;
            InputConfig::from_reply(&reply).map_err(|field| field.name)
        };
        assert_eq!(input("layout", json!(7)), Err("layout"));
        assert_eq!(input("repeat_rate", json!(35.5)), Err("repeat_rate"));
        assert_eq!(input("repeat_delay", json!("300")), Err("repeat_delay"));
        assert_eq!(input("pointer_speed", json!(5_000_000_000_i64)), Err("pointer_speed"));
        assert_eq!(input("natural_scroll", json!("yes")), Err("natural_scroll"));
        assert_eq!(
            input("an_added_field", json!(1)).map(|read| read.layout),
            Ok("gb".to_string())
        );

        let mut two_wrong = json(contract!("input_config.reply"));
        two_wrong["natural_scroll"] = json!(1);
        two_wrong.as_object_mut().unwrap().remove("repeat_delay");
        assert_eq!(
            InputConfig::from_reply(&two_wrong),
            Err(Field::new("repeat_delay", FieldKind::WholeNumber))
        );

        let power = |field: &str, value: Value| {
            let mut reply = json(contract!("power_config.reply"));
            reply[field] = value;
            PowerConfig::from_reply(&reply).map_err(|field| field.name)
        };
        assert_eq!(power("lock_after_secs", json!(-5)), Err("lock_after_secs"));
        assert_eq!(
            power("suspend_after_secs", json!(5_000_000_000_u64)),
            Err("suspend_after_secs")
        );
        assert_eq!(
            PowerConfig::from_reply(&json!({ "reply": "power_config" })),
            Err(Field::new("lock_after_secs", FieldKind::NonNegativeInteger))
        );
    }
}
