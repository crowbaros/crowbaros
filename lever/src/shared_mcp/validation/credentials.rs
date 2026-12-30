// SPDX-License-Identifier: MIT

use super::private;
pub(super) use crate::credentials::public_label as label;
use crate::credentials::{private_field, public_option, user_option};

fn private_argument(arg: &str, next: Option<&str>) -> bool {
    if private(arg) {
        return true;
    }
    if public_option(arg, next) {
        return false;
    }
    if arg.split_inclusive(['=', ':', ' ', ';', ',', '&']).any(|word| {
        let assignment = word.ends_with('=');
        let option = !word.contains('/') && (word.starts_with('-') || word.ends_with([':', ' ']));
        (assignment || option) && private_field(word)
    }) {
        return true;
    }
    arg.starts_with("-H")
        || arg.split_once('=').is_some_and(|(_, value)| value.starts_with("-H"))
        || arg.to_ascii_lowercase().contains("basic ")
        || user_option(arg, next)
}

pub(super) fn private_arguments(args: &[String]) -> bool {
    args.iter()
        .enumerate()
        .any(|(index, arg)| private_argument(arg, args.get(index + 1).map(String::as_str)))
}
