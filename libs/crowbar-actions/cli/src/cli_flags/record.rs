// SPDX-License-Identifier: MIT
use super::split_flag;
use crowbar_actions::error::ActionError;
use serde_json::{Map, Value, json};

fn region(value: &str) -> Option<Value> {
    let (display, place) = value.rsplit_once(':')?;
    let (corner, size) = place.rsplit_once(',')?;
    let (x, y) = corner.split_once(',')?;
    let (width, height) = size.split_once('x')?;
    let number = |text: &str| text.parse::<i32>().ok();
    (!display.is_empty()).then_some(json!({
        "display": display,
        "x": number(x)?,
        "y": number(y)?,
        "width": number(width)?,
        "height": number(height)?,
    }))
}

pub(super) fn start_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut map = Map::new();
    let mut rest = flags.iter();
    while let Some(arg) = rest.next() {
        let (flag, inline) = split_flag(arg);
        let key = match flag {
            "--display" => "display",
            "--window" => "window",
            "--region" => "region",
            "--no-pointer" if inline.is_none() => {
                map.insert("pointer".into(), false.into());
                continue;
            }
            "--no-sound" if inline.is_none() => {
                map.insert("desktop_sound".into(), false.into());
                continue;
            }
            "--microphone" if inline.is_none() => {
                map.insert("microphone".into(), true.into());
                continue;
            }
            _ => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{flag}' for record start."
                )));
            }
        };
        let value = inline
            .or_else(|| rest.next().map(String::as_str))
            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))?;
        let value = if key == "region" {
            region(value).ok_or_else(|| {
                ActionError::invalid_input("Give --region as <display>:<x>,<y>,<width>x<height>, as DP-1:0,0,1280x720.")
            })?
        } else {
            value.into()
        };
        if map.insert(key.into(), value).is_some() {
            return Err(ActionError::invalid_input(format!("Give {flag} once.")));
        }
    }
    Ok(Value::Object(map))
}
