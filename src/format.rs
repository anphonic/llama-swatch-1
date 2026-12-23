//! Number and duration formatting, ported from the web frontend's `format.ts`.

/// `45 s`, `2 m 5 s`, `1 h 3 m`, `2 d 4 h` — the whole-unit form drops a zero remainder.
pub fn format_duration(total_seconds: f64) -> String {
    let s = total_seconds.max(0.0).round() as i64;
    if s < 60 {
        return format!("{s} s");
    }
    let m = s / 60;
    if m < 60 {
        return if s % 60 != 0 { format!("{m} m {} s", s % 60) } else { format!("{m} m") };
    }
    let hr = m / 60;
    if hr < 24 {
        return if m % 60 != 0 { format!("{hr} h {} m", m % 60) } else { format!("{hr} h") };
    }
    let d = hr / 24;
    if hr % 24 != 0 {
        format!("{d} d {} h", hr % 24)
    } else {
        format!("{d} d")
    }
}

/// Token counts in powers of 1000: `812`, `3.4k`, `12.3M`, `1.1B`.
pub fn format_count(n: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("B", 1_000_000_000), ("M", 1_000_000), ("k", 1_000)];
    for (unit, size) in UNITS {
        if n >= size {
            let x = n as f64 / size as f64;
            return if x >= 100.0 { format!("{x:.0}{unit}") } else { format!("{x:.1}{unit}") };
        }
    }
    format!("{n}")
}

/// Byte counts in powers of 1024: `512 B`, `14.2 KB`, `3.1 MB`. Compared after rounding so
/// 1,048,575 B reads "1.0 MB", not "1024.0 KB".
pub fn format_bytes(n: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("GB", 1024u64.pow(3)), ("MB", 1024u64.pow(2)), ("KB", 1024)];
    for (unit, size) in UNITS {
        let x = n as f64 / size as f64;
        if (x * 10.0).round() >= 10.0 {
            return format!("{x:.1} {unit}");
        }
    }
    format!("{n} B")
}

pub fn format_ago(ms: i64, now: i64) -> String {
    format!("{} ago", format_duration((now - ms) as f64 / 1000.0))
}

/// Request durations: milliseconds under a second, one decimal under ten, then `format_duration`.
pub fn format_ms(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{} ms", ms.round() as i64)
    } else if ms < 10_000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else {
        format_duration(ms / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_drop_zero_remainders() {
        assert_eq!(format_duration(45.0), "45 s");
        assert_eq!(format_duration(65.0), "1 m 5 s");
        assert_eq!(format_duration(120.0), "2 m");
        assert_eq!(format_duration(3725.0), "1 h 2 m");
        assert_eq!(format_duration(7200.0), "2 h");
        assert_eq!(format_duration(360_000.0), "4 d 4 h");
        assert_eq!(format_duration(345_600.0), "4 d");
    }

    #[test]
    fn counts_and_bytes() {
        assert_eq!(format_count(812), "812");
        assert_eq!(format_count(3_400), "3.4k");
        assert_eq!(format_count(12_300_000), "12.3M");
        assert_eq!(format_count(1_100_000_000), "1.1B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(14_500), "14.2 KB");
        assert_eq!(format_bytes(3_100_000), "3.0 MB");
        assert_eq!(format_bytes(1_048_575), "1.0 MB");
    }

    #[test]
    fn milliseconds() {
        assert_eq!(format_ms(250.0), "250 ms");
        assert_eq!(format_ms(2_500.0), "2.5 s");
        assert_eq!(format_ms(65_000.0), "1 m 5 s");
    }
}