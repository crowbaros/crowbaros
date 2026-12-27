use serde::{Deserialize, Serialize};

/// How the person reads a time of day: `3:05 PM` or `15:05`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimeFormat {
    #[default]
    #[serde(rename = "12-hour")]
    TwelveHour,
    #[serde(rename = "24-hour")]
    TwentyFourHour,
}

impl TimeFormat {
    pub const ALL: [Self; 2] = [Self::TwelveHour, Self::TwentyFourHour];

    /// The name on the wire, in the settings file and on the command line.
    pub const fn name(self) -> &'static str {
        match self {
            Self::TwelveHour => "12-hour",
            Self::TwentyFourHour => "24-hour",
        }
    }

    pub fn clock(self, hour: u32, minute: u32, second: Option<u32>) -> String {
        let seconds = second.map_or_else(String::new, |s| format!(":{s:02}"));
        match self {
            Self::TwelveHour => {
                let half = if hour < 12 { "AM" } else { "PM" };
                let hour = match hour % 12 {
                    0 => 12,
                    h => h,
                };
                format!("{hour}:{minute:02}{seconds} {half}")
            }
            Self::TwentyFourHour => format!("{hour:02}:{minute:02}{seconds}"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTimeFormat {
    pub schema_version: u32,
    pub format: TimeFormat,
}

impl SavedTimeFormat {
    pub const FILE_NAME: &str = "time-format.json";
    pub const MAX_BYTES: u64 = 4 * 1024;
    pub const SCHEMA: u32 = 1;
}
