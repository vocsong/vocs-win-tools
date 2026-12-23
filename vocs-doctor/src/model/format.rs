//! Numbers as people read them. Sizes are 1024-based with the short names Windows uses.

/// `1.4 GB`, `812 MB`, `0 B`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = n as f64;
    let mut unit = 0;
    // Step up at 1000 rather than 1024 so nothing ever reads "1,012 MB".
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match value {
        v if unit == 0 => format!("{v:.0} B"),
        v if v >= 99.95 => format!("{v:.0} {}", UNITS[unit]),
        v if v >= 9.995 => format!("{v:.1} {}", UNITS[unit]),
        v => format!("{v:.2} {}", UNITS[unit]),
    }
}

/// `3.2 MB/s`, or nothing when idle so busy rows stand out.
pub fn rate(bytes_per_second: f64) -> String {
    if bytes_per_second < 1.0 {
        return String::new();
    }
    format!("{}/s", bytes(bytes_per_second as u64))
}

/// Network speeds are quoted in bits.
pub fn bits(bits_per_second: f64) -> String {
    const UNITS: [&str; 5] = ["bps", "Kbps", "Mbps", "Gbps", "Tbps"];
    let mut value = bits_per_second.max(0.0);
    let mut unit = 0;
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 99.95 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `12.3`, `0.4`, and nothing for a true zero.
pub fn percent(value: f32) -> String {
    match value {
        v if v < 0.005 => String::new(),
        v if v < 0.1 => format!("{v:.2}"),
        v if v >= 99.95 => "100".into(),
        v => format!("{v:.1}"),
    }
}

/// `1,234,567`.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The two largest units: `45 s`, `12 min 5 s`, `3 h 20 min`, `9 d 4 h`.
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let pair = |big: u64, a: &str, small: u64, b: &str| match small {
        0 => format!("{big} {a}"),
        _ => format!("{big} {a} {small} {b}"),
    };
    match s {
        0..60 => format!("{s} s"),
        60..3600 => pair(s / 60, "min", s % 60, "s"),
        3600..86_400 => pair(s / 3600, "h", s / 60 % 60, "min"),
        _ => pair(s / 86_400, "d", s / 3600 % 24, "h"),
    }
}

/// CPU time as `h:mm:ss`, or with hundredths while it is short.
pub fn cpu_time(ticks: i64) -> String {
    let hundredths = ticks.max(0) / 100_000;
    let (s, h) = (hundredths / 100, hundredths % 100);
    if s < 60 {
        format!("0:{s:02}.{h:02}")
    } else {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

pub fn ghz(mhz: u32) -> String {
    format!("{:.2} GHz", mhz as f64 / 1000.0)
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", count(n as u64), if n == 1 { one } else { many })
}

/// Explains the exit codes worth knowing. Plain numbers are left to the caller.
pub fn exit_code(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_0005 => "crashed: invalid memory access",
        0xC000_001D => "crashed: illegal instruction",
        0xC000_0094 => "crashed: division by zero",
        0xC000_00FD => "crashed: stack overflow",
        0xC000_0135 => "failed to start: a DLL is missing",
        0xC000_0139 => "failed to start: wrong DLL version",
        0xC000_013A => "stopped with Ctrl+C",
        0xC000_0142 => "failed to start: DLL initialisation failed",
        0xC000_0374 => "crashed: heap corruption",
        0xC000_0409 => "crashed: stack corruption or abort",
        0xC000_0417 => "crashed: invalid argument to the C library",
        0xE043_4352 => "crashed: unhandled .NET exception",
        0xE06D_7363 => "crashed: unhandled C++ exception",
        0x8000_0003 => "crashed: breakpoint or assertion",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1000), "0.98 KB");
        assert_eq!(bytes(1536), "1.50 KB");
        assert_eq!(bytes(10 << 20), "10.0 MB");
        assert_eq!(bytes(1012 << 20), "0.99 GB");
        assert_eq!(bytes(64 << 30), "64.0 GB");
        assert_eq!(bytes(u64::MAX), "16384 PB");
        assert_eq!(rate(0.4), "");
        assert_eq!(rate(2048.0), "2.00 KB/s");
        assert_eq!(bits(2_500_000_000.0), "2.5 Gbps");
        assert_eq!(bits(-1.0), "0 bps");
    }

    #[test]
    fn small_percentages_do_not_vanish() {
        assert_eq!(percent(0.0), "");
        assert_eq!(percent(0.04), "0.04");
        assert_eq!(percent(12.34), "12.3");
        assert_eq!(percent(99.96), "100");
    }

    #[test]
    fn times_and_counts() {
        assert_eq!(duration(5.9), "5 s");
        assert_eq!(duration(3600.0), "1 h");
        assert_eq!(duration(3_725.0), "1 h 2 min");
        assert_eq!(duration(90_000.0), "1 d 1 h");
        assert_eq!(cpu_time(12_345_678), "0:01.23");
        assert_eq!(cpu_time(36_610_000_000), "1:01:01");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(count(999), "999");
        assert_eq!(plural(1, "process", "processes"), "1 process");
        assert_eq!(exit_code(0xC000_0005), Some("crashed: invalid memory access"));
        assert_eq!(exit_code(1), None);
    }
}
