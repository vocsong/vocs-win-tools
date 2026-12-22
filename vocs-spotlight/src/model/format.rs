//! Numbers and times the way people write them.

/// `1,234.5`. Rounded to what a calculator would show.
pub fn number(value: f64) -> String {
    let size = value.abs();
    if size != 0.0 && !(1e-6..1e15).contains(&size) {
        return format!("{value:e}");
    }
    let whole = if size < 1.0 { 0 } else { size.log10() as usize + 1 };
    let text = format!("{:.*}", 12usize.saturating_sub(whole).min(10), value);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    };
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) if rest != "0" => ("-", rest),
        Some(rest) => ("", rest),
        None => ("", text.as_str()),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let dot = if part.is_empty() { "" } else { "." };
    format!("{sign}{}{dot}{part}", grouped(whole))
}

fn grouped(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn count(n: usize) -> String {
    grouped(&n.to_string())
}

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = if unit == 0 || value >= 99.95 { 0 } else { 1 };
    format!("{value:.decimals$} {}", UNITS[unit])
}

/// `5 min ago`, from seconds.
pub fn ago(seconds: i64) -> String {
    let some = |n: i64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match seconds {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => some(seconds / 3600, "hour"),
        86_400..2_592_000 => some(seconds / 86_400, "day"),
        2_592_000..31_536_000 => some(seconds / 2_592_000, "month"),
        _ => some(seconds / 31_536_000, "year"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped_and_tidy() {
        let cases = [
            (0.1 + 0.2, "0.3"),
            (1_234_567.0, "1,234,567"),
            (-1234.5, "-1,234.5"),
            (1.0 / 3.0, "0.3333333333"),
            (0.0, "0"),
            (-0.0, "0"),
            (999.0, "999"),
            (2f64.powi(60), "1.152921504606847e18"),
            (1e-9, "1e-9"),
            (100.0, "100"),
        ];
        for (value, text) in cases {
            assert_eq!(number(value), text);
        }
        assert_eq!(count(1_000_000), "1,000,000");
    }

    #[test]
    fn sizes_and_ages() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(5 << 30), "5.0 GB");
        assert_eq!(bytes(300 << 20), "300 MB");
        assert_eq!((ago(5), ago(150)), ("just now".into(), "2 min ago".into()));
        assert_eq!((ago(3600), ago(200_000)), ("1 hour ago".into(), "2 days ago".into()));
    }
}
