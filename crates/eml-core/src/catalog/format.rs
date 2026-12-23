//! Decimal quantities rendered in the source language.

/// Format decimal storage units, promoting a rounded value across a unit boundary.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let value = u128::from(bytes) * 10;
    let mut scale = 1000;
    for (index, unit) in UNITS.iter().enumerate().skip(1) {
        let tenths = (value + scale / 2) / scale;
        if tenths < 10_000 || index + 1 == UNITS.len() {
            return format!("{}.{:01} {unit}", tenths / 10, tenths % 10);
        }
        scale *= 1000;
    }
    unreachable!("bytes always have a storage unit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_promotes_only_at_the_display_boundary() {
        assert_eq!(format_bytes(999_949), "999.9 kB");
        assert_eq!(format_bytes(999_950), "1.0 MB");
        assert_eq!(format_bytes(999_950_000), "1.0 GB");
    }
}
