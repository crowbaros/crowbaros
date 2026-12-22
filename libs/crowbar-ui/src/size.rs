// SPDX-License-Identifier: MIT

/// A file's size as a person reads it, in powers of a thousand.
pub fn file_size(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;

    let b = bytes as f64;
    if bytes < 1_000 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else if b < TB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.1} TB", b / TB)
    }
}

#[cfg(test)]
mod tests {
    use super::file_size;

    #[test]
    fn sizes_are_in_powers_of_a_thousand_with_one_decimal() {
        for (bytes, shown) in [
            (63, "63 B"),
            (11_800, "11.8 KB"),
            (342_800, "342.8 KB"),
            (3_000_000, "3.0 MB"),
            (4_200_000_000, "4.2 GB"),
        ] {
            assert_eq!(file_size(bytes), shown);
        }
    }
}
