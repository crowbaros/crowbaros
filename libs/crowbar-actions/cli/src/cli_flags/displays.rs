// SPDX-License-Identifier: MIT
use super::{parse_i32, split_flag};
use crowbar_actions::describe::ActionId;
use crowbar_actions::error::ActionError;
use serde_json::{Map, Value, json};

fn millihertz(rate: &str) -> Option<i32> {
    let (whole, part) = rate.split_once('.').unwrap_or((rate, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(part) || part.len() > 3 {
        return None;
    }
    let part = format!("{part:0<3}").parse::<i32>().ok()?;
    whole.parse::<i32>().ok()?.checked_mul(1000)?.checked_add(part)
}

fn mode(value: &str) -> Option<(i32, i32, Option<i32>)> {
    let (size, rate) = match value.split_once('@') {
        Some((size, rate)) => (size, Some(millihertz(rate)?)),
        None => (value, None),
    };
    let (width, height) = size.split_once('x')?;
    let pixels = |text: &str| text.parse::<i32>().ok().filter(|pixels| *pixels > 0);
    Some((pixels(width)?, pixels(height)?, rate))
}

fn place(value: &str) -> Option<(i32, i32)> {
    let (x, y) = value.split_once(',')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

pub(super) fn configure_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut map = Map::new();
    let mut rest = flags.iter();
    while let Some(arg) = rest.next() {
        if !arg.starts_with('-') {
            if map.insert("name".into(), arg.as_str().into()).is_some() {
                return Err(ActionError::invalid_input("Name one display to configure."));
            }
            continue;
        }
        let (flag, inline) = split_flag(arg);
        if !matches!(flag, "--mode" | "--place" | "--scale") {
            return Err(ActionError::invalid_input(format!(
                "Unknown option '{flag}' for displays configure."
            )));
        }
        let value = inline
            .or_else(|| rest.next().map(String::as_str))
            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))?;
        let key = match flag {
            "--mode" => "width",
            "--place" => "x",
            _ => "scale_percent",
        };
        if map.contains_key(key) {
            return Err(ActionError::invalid_input(format!("Give {flag} once.")));
        }
        match flag {
            "--mode" => {
                let (width, height, refresh) = mode(value).ok_or_else(|| {
                    ActionError::invalid_input(format!(
                        "Invalid mode '{value}'. Use WIDTHxHEIGHT or WIDTHxHEIGHT@HZ, such as 1920x1080@59.951."
                    ))
                })?;
                map.insert("width".into(), width.into());
                map.insert("height".into(), height.into());
                if let Some(refresh) = refresh {
                    map.insert("refresh".into(), refresh.into());
                }
            }
            "--place" => {
                let (x, y) = place(value).ok_or_else(|| {
                    ActionError::invalid_input(format!("Invalid place '{value}'. Use X,Y, such as 2560,0."))
                })?;
                map.insert("x".into(), x.into());
                map.insert("y".into(), y.into());
            }
            _ => {
                let percent = parse_i32(flag, value.strip_suffix('%').unwrap_or(value))?;
                map.insert("scale_percent".into(), percent.into());
            }
        }
    }
    if !map.contains_key("name") {
        return Err(ActionError::invalid_input("Name the display to configure."));
    }
    Ok(Value::Object(map))
}

pub(super) fn trial_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let usage = || {
        ActionError::invalid_input(format!(
            "Use crowbar displays {} <name> <trial_id>, as displays configure printed it.",
            id.act()
        ))
    };
    match flags {
        [name, trial_id] if !name.starts_with('-') && !trial_id.starts_with('-') => {
            Ok(json!({"name": name, "trial_id": trial_id}))
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_in_hertz_keeps_its_three_decimals() {
        for (rate, expected) in [
            ("60", Some(60_000)),
            ("59.951", Some(59_951)),
            ("59.9", Some(59_900)),
            ("59.05", Some(59_050)),
            ("59.9511", None),
            ("-60", None),
            ("60.", None),
            (".5", None),
            ("9999999", None),
        ] {
            assert_eq!(millihertz(rate), expected, "{rate}");
        }
    }

    #[test]
    fn every_whole_and_fractional_rate_a_mode_prints_is_read_back() {
        for refresh in (0..=240_000).step_by(7) {
            assert_eq!(millihertz(&format!("{}", f64::from(refresh) / 1000.)), Some(refresh));
        }
    }
}
