//! `10 km in miles`, `72f`, `5 gb to mb`.

struct Unit {
    /// The first is the one to show.
    names: &'static [&'static str],
    kind: Kind,
    /// How many of the basic unit of its kind one of these is.
    size: f64,
    /// Added after multiplying. Only temperatures need it.
    shift: f64,
    /// What to convert to if nothing was asked for.
    usual: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Length,
    Weight,
    Temperature,
    Data,
    Time,
    Speed,
    Volume,
    Area,
    Energy,
    Pressure,
    Angle,
}

const fn unit(kind: Kind, size: f64, usual: &'static str, names: &'static [&'static str]) -> Unit {
    Unit { names, kind, size, shift: 0.0, usual }
}

const fn degrees(
    size: f64,
    shift: f64,
    usual: &'static str,
    names: &'static [&'static str],
) -> Unit {
    Unit { names, kind: Kind::Temperature, size, shift, usual }
}

use Kind::*;

const KB: f64 = 1024.0;

static UNITS: &[Unit] = &[
    unit(Length, 0.001, "in", &["mm", "millimetre", "millimeter"]),
    unit(Length, 0.01, "in", &["cm", "centimetre", "centimeter"]),
    unit(Length, 1.0, "ft", &["m", "metre", "meter"]),
    unit(Length, 1000.0, "mi", &["km", "kilometre", "kilometer"]),
    unit(Length, 0.0254, "cm", &["in", "inch", "inches", "\""]),
    unit(Length, 0.3048, "m", &["ft", "foot", "feet", "'"]),
    unit(Length, 0.9144, "m", &["yd", "yard"]),
    unit(Length, 1609.344, "km", &["mi", "mile"]),
    unit(Length, 1852.0, "km", &["nmi", "nautical mile"]),
    unit(Weight, 0.001, "g", &["mg", "milligram"]),
    unit(Weight, 1.0, "oz", &["g", "gram"]),
    unit(Weight, 1000.0, "lb", &["kg", "kilo", "kilogram"]),
    unit(Weight, 1_000_000.0, "lb", &["t", "tonne", "ton"]),
    unit(Weight, 28.349523125, "g", &["oz", "ounce"]),
    unit(Weight, 453.59237, "kg", &["lb", "lbs", "pound"]),
    unit(Weight, 6350.29318, "kg", &["st", "stone"]),
    degrees(1.0, 0.0, "°F", &["°C", "c", "celsius"]),
    degrees(5.0 / 9.0, -160.0 / 9.0, "°C", &["°F", "f", "fahrenheit"]),
    degrees(1.0, -273.15, "°C", &["K", "kelvin"]),
    unit(Data, 0.125, "B", &["bit", "bits"]),
    unit(Data, 1.0, "KB", &["B", "byte"]),
    unit(Data, KB, "MB", &["KB", "kib", "kilobyte"]),
    unit(Data, KB * KB, "GB", &["MB", "mib", "megabyte"]),
    unit(Data, KB * KB * KB, "MB", &["GB", "gib", "gigabyte"]),
    unit(Data, KB * KB * KB * KB, "GB", &["TB", "tib", "terabyte"]),
    unit(Time, 0.001, "s", &["ms", "millisecond"]),
    unit(Time, 1.0, "min", &["s", "sec", "second"]),
    unit(Time, 60.0, "h", &["min", "minute"]),
    unit(Time, 3600.0, "min", &["h", "hr", "hour"]),
    unit(Time, 86_400.0, "h", &["days", "day"]),
    unit(Time, 604_800.0, "days", &["weeks", "week"]),
    unit(Time, 31_557_600.0, "days", &["years", "year"]),
    unit(Speed, 1.0, "km/h", &["m/s", "mps"]),
    unit(Speed, 1.0 / 3.6, "mph", &["km/h", "kmh", "kph"]),
    unit(Speed, 0.44704, "km/h", &["mph"]),
    unit(Speed, 1852.0 / 3600.0, "km/h", &["kn", "knot"]),
    unit(Volume, 0.001, "fl oz", &["ml", "millilitre", "milliliter"]),
    unit(Volume, 1.0, "gal", &["l", "litre", "liter"]),
    unit(Volume, 3.785411784, "l", &["gal", "gallon"]),
    unit(Volume, 0.473176473, "ml", &["pt", "pint"]),
    unit(Volume, 0.2365882365, "ml", &["cups", "cup"]),
    unit(Volume, 0.0295735295625, "ml", &["fl oz", "floz"]),
    unit(Volume, 0.01478676478125, "ml", &["tbsp", "tablespoon"]),
    unit(Volume, 0.00492892159375, "ml", &["tsp", "teaspoon"]),
    unit(Area, 1.0, "sq ft", &["m²", "m2", "sqm"]),
    unit(Area, 0.09290304, "m²", &["sq ft", "sqft", "ft2"]),
    unit(Area, 10_000.0, "acres", &["ha", "hectare"]),
    unit(Area, 4046.8564224, "ha", &["acres", "acre"]),
    unit(Area, 1_000_000.0, "sq mi", &["km²", "km2", "sqkm"]),
    unit(Area, 2_589_988.110336, "km²", &["sq mi", "sqmi", "mi2"]),
    unit(Energy, 1.0, "cal", &["J", "joule"]),
    unit(Energy, 1000.0, "kcal", &["kJ", "kilojoule"]),
    unit(Energy, 4.184, "J", &["cal", "calorie"]),
    unit(Energy, 4184.0, "kJ", &["kcal", "kilocalorie"]),
    unit(Energy, 3_600_000.0, "kJ", &["kWh"]),
    unit(Pressure, 100_000.0, "psi", &["bar"]),
    unit(Pressure, 6894.757293168, "bar", &["psi"]),
    unit(Pressure, 1000.0, "psi", &["kPa"]),
    unit(Pressure, 101_325.0, "bar", &["atm"]),
    unit(Angle, 1.0, "rad", &["deg", "degree", "°"]),
    unit(Angle, 180.0 / std::f64::consts::PI, "deg", &["rad", "radian"]),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Converted {
    pub from: (f64, &'static str),
    pub to: (f64, &'static str),
}

fn named(name: &str) -> Option<&'static Unit> {
    let name = name.trim();
    let same = |n: &str| {
        n.eq_ignore_ascii_case(name)
            // miles, pounds
            || (n.len() > 3
                && name.len() == n.len() + 1
                && name.ends_with('s')
                && name.get(..n.len()).is_some_and(|short| short.eq_ignore_ascii_case(n)))
    };
    UNITS.iter().find(|u| u.names.iter().any(|n| same(n)))
}

pub fn convert(text: &str) -> Option<Converted> {
    let text = text.trim();
    let end = text
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || matches!(c, '.' | ',') || (i == 0 && c == '-')))?
        .0;
    let (sign, digits) = match text[..end].strip_prefix('-') {
        Some(digits) => (-1.0, digits),
        None => (1.0, &text[..end]),
    };
    let number = sign * super::calc::number(digits)?;
    let rest = text[end..].trim_start();
    let split = [" in ", " to ", " as ", " = ", "->", "→"].iter().find_map(|by| {
        // Only ASCII is lowered, so positions stay the same.
        let at = rest.to_ascii_lowercase().find(by)?;
        Some((&rest[..at], &rest[at + by.len()..]))
    });
    let (from, to) = match split {
        Some((from, to)) => (named(from)?, named(to)?),
        None => {
            let from = named(rest)?;
            (from, named(from.usual)?)
        }
    };
    if from.kind != to.kind || std::ptr::eq(from, to) {
        return None;
    }
    let basic = number * from.size + from.shift;
    let value = (basic - to.shift) / to.size;
    Some(Converted { from: (number, from.names[0]), to: (value, to.names[0]) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn gives(text: &str, value: f64, unit: &str) {
        let to = convert(text).unwrap_or_else(|| panic!("{text} is not understood")).to;
        assert_eq!(to.1, unit, "{text}");
        assert!((to.0 - value).abs() < 1e-6 * value.abs().max(1.0), "{text} = {}", to.0);
    }

    #[test]
    fn converts_what_was_asked_for() {
        gives("10 km in miles", 6.213711922, "mi");
        gives("6 feet to cm", 182.88, "cm");
        gives("1 inch -> mm", 25.4, "mm");
        gives("1,500 m to km", 1.5, "km");
    }

    #[test]
    fn converts_to_the_usual_unit_by_itself() {
        gives("10km", 6.213711922, "mi");
        gives("180 lbs", 81.6466266, "kg");
        gives("100 mph", 160.9344, "km/h");
    }

    #[test]
    fn temperatures_have_different_zeros() {
        gives("72f", 22.2222222, "°C");
        gives("-40 c to f", -40.0, "°F");
        gives("0 K in celsius", -273.15, "°C");
        gives("100 celsius to kelvin", 373.15, "K");
    }

    #[test]
    fn data_counts_in_1024_like_windows() {
        gives("5 gb to mb", 5120.0, "MB");
        gives("1.5 TB in GB", 1536.0, "GB");
    }

    #[test]
    fn everything_else_is_left_alone() {
        for text in [
            "",
            "10",
            "km",
            "10 km to kg",
            "10 apples",
            "10 km in km",
            "10 km to",
            "é 5",
            "1,5 km to m",
        ] {
            assert_eq!(convert(text), None, "{text}");
        }
    }

    #[test]
    fn every_unit_can_be_found_and_knows_where_to_go() {
        for u in UNITS {
            for name in u.names {
                assert!(std::ptr::eq(named(name).unwrap(), u), "{name} is taken");
            }
            let usual = named(u.usual).unwrap_or_else(|| panic!("{}", u.usual));
            assert!(usual.kind == u.kind && !std::ptr::eq(usual, u), "{}", u.names[0]);
        }
    }
}
