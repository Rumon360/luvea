//! Numbers as people read them.

/// `1536` becomes `1.5 KB`. Uses 1024 steps, like Windows Explorer.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    // 999.5 would round to "1000 KB", so step up before that.
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 if bytes == 1 => "1 byte".into(),
        0 => format!("{bytes} bytes"),
        _ if value < 9.95 => format!("{value:.1} {}", UNITS[unit]),
        _ => format!("{value:.0} {}", UNITS[unit]),
    }
}

pub fn speed(bytes_per_second: u64) -> String {
    format!("{}/s", size(bytes_per_second))
}

/// Two units at most: `45s`, `1m 22s`, `3h 5m`, `2d 4h`.
pub fn duration(seconds: u64) -> String {
    let (d, h, m, s) = (
        seconds / 86400,
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
    );
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {s}s"),
        (0, _, _) => format!("{h}h {m}m"),
        (1..=99, _, _) => format!("{d}d {h}h"),
        _ => "over 99 days".into(),
    }
}

/// Never says 100% before the last byte has arrived.
pub fn percent(received: u64, total: u64) -> u8 {
    if total == 0 || received >= total {
        return 100;
    }
    ((received as u128 * 100 / total as u128) as u8).min(99)
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(1000), "1.0 KB");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(1024 * 1023), "1.0 MB");
        assert_eq!(size(96 * 1024 * 1024), "96 MB");
        assert_eq!(size(6227702579), "5.8 GB");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(82), "1m 22s");
        assert_eq!(duration(3600 * 3 + 300), "3h 5m");
        assert_eq!(duration(86400 * 2 + 3600 * 4), "2d 4h");
        assert_eq!(duration(u64::MAX), "over 99 days");
    }

    #[test]
    fn percent_waits_for_the_last_byte() {
        assert_eq!(percent(999, 1000), 99);
        assert_eq!(percent(1000, 1000), 100);
        assert_eq!(percent(0, 0), 100);
        assert_eq!(percent(u64::MAX - 1, u64::MAX), 99);
    }
}
