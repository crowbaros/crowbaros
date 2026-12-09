// SPDX-License-Identifier: MIT
//! One spelling for a window's ID, so the `target` of a Share and the `id`
//! of a window in the desktop context match however each end wrote it.

/// A window's ID as both ends compare it: `0x` and the number in lower-case
/// hex with no leading zeros. Space around it is taken off, and `0X` reads
/// as `0x`. An ID that is no `0x` and a hex number of at most 64 bits comes
/// back as it was, less the space around it.
pub fn normalize_window_id(id: &str) -> String {
    let trimmed = id.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
        && let Ok(number) = u64::from_str_radix(hex, 16)
    {
        return format!("0x{number:x}");
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hex_window_id_is_written_one_way() {
        for (id, expected) in [
            ("0x2a", "0x2a"),
            ("0x2A", "0x2a"),
            ("0X2a", "0x2a"),
            ("0X2A", "0x2a"),
            (" 0X002A ", "0x2a"),
            ("\t0x2a\n", "0x2a"),
            ("0x0000000000000007", "0x7"),
            ("0x0", "0x0"),
            ("0x000", "0x0"),
            ("0xDEADBEEF", "0xdeadbeef"),
            ("0xffffffffffffffff", "0xffffffffffffffff"),
            ("0x0ffffffffffffffff", "0xffffffffffffffff"),
            ("0x+2A", "0x2a"),
        ] {
            assert_eq!(normalize_window_id(id), expected, "{id:?}");
        }
    }

    #[test]
    fn an_id_that_is_no_hex_number_keeps_its_text_less_the_space_around_it() {
        for (id, expected) in [
            ("", ""),
            ("   ", ""),
            ("2a", "2a"),
            ("2A", "2A"),
            (" 42 ", "42"),
            ("0x", "0x"),
            ("0X", "0X"),
            ("0xZZ", "0xZZ"),
            ("0X2G", "0X2G"),
            ("0x 2a", "0x 2a"),
            ("0x-2a", "0x-2a"),
            ("0x10000000000000000", "0x10000000000000000"),
            ("0X1FFFFFFFFFFFFFFFF", "0X1FFFFFFFFFFFFFFFF"),
            ("x2a", "x2a"),
            ("00x2a", "00x2a"),
            ("HDMI-A-1", "HDMI-A-1"),
        ] {
            assert_eq!(normalize_window_id(id), expected, "{id:?}");
        }
    }
}
