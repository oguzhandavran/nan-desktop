//! Unit conversion for the launcher: "10 km in mi", "100 f to c",
//! "5 kg lb", "2.5 h min", "1 GiB to MB".

/// (names, kind, factor to the kind's base unit)
const UNITS: &[(&[&str], &str, f64)] = &[
    (&["mm", "millimeter", "millimeters"], "len", 0.001),
    (&["cm", "centimeter", "centimeters"], "len", 0.01),
    (&["m", "meter", "meters", "metre"], "len", 1.0),
    (&["km", "kilometer", "kilometers"], "len", 1000.0),
    (&["in", "inch", "inches", "\""], "len", 0.0254),
    (&["ft", "foot", "feet", "'"], "len", 0.3048),
    (&["yd", "yard", "yards"], "len", 0.9144),
    (&["mi", "mile", "miles"], "len", 1609.344),
    (&["nmi"], "len", 1852.0),
    (&["mg"], "mass", 1e-6),
    (&["g", "gram", "grams"], "mass", 0.001),
    (&["kg", "kilo", "kilogram", "kilograms"], "mass", 1.0),
    (&["t", "ton", "tonne"], "mass", 1000.0),
    (&["oz", "ounce", "ounces"], "mass", 0.028349523125),
    (&["lb", "lbs", "pound", "pounds"], "mass", 0.45359237),
    (&["ml"], "vol", 0.001),
    (&["l", "liter", "litre", "liters"], "vol", 1.0),
    (&["gal", "gallon", "gallons"], "vol", 3.785411784),
    (&["floz"], "vol", 0.0295735295625),
    (&["cup", "cups"], "vol", 0.2365882365),
    (&["ms"], "time", 0.001),
    (&["s", "sec", "second", "seconds", "sn"], "time", 1.0),
    (&["min", "minute", "minutes", "dk"], "time", 60.0),
    (&["h", "hr", "hour", "hours", "sa"], "time", 3600.0),
    (&["d", "day", "days", "gün"], "time", 86400.0),
    (&["week", "weeks", "hafta"], "time", 604800.0),
    (&["b", "byte", "bytes"], "data", 1.0),
    (&["kb"], "data", 1e3),
    (&["mb"], "data", 1e6),
    (&["gb"], "data", 1e9),
    (&["tb"], "data", 1e12),
    (&["kib"], "data", 1024.0),
    (&["mib"], "data", 1048576.0),
    (&["gib"], "data", 1073741824.0),
    (&["tib"], "data", 1099511627776.0),
    (&["kmh", "km/h", "kph"], "speed", 1.0 / 3.6),
    (&["mph"], "speed", 0.44704),
    (&["m/s", "mps"], "speed", 1.0),
    (&["kn", "knot", "knots"], "speed", 0.514444),
    (&["m2", "sqm"], "area", 1.0),
    (&["km2"], "area", 1e6),
    (&["ha", "hectare"], "area", 1e4),
    (&["acre", "acres"], "area", 4046.8564224),
    (&["ft2", "sqft"], "area", 0.09290304),
];

fn unit(name: &str) -> Option<(&'static str, f64)> {
    let n = name.to_lowercase();
    UNITS.iter().find(|(names, ..)| names.contains(&n.as_str())).map(|(_, k, f)| (*k, *f))
}

/// Temperatures: to kelvin and back.
fn temp(name: &str) -> Option<(fn(f64) -> f64, fn(f64) -> f64)> {
    Some(match name.to_lowercase().trim_start_matches('°') {
        "c" | "celsius" => (|v| v + 273.15, |k| k - 273.15),
        "f" | "fahrenheit" => (|v| (v - 32.0) * 5.0 / 9.0 + 273.15, |k| (k - 273.15) * 9.0 / 5.0 + 32.0),
        "k" | "kelvin" => (|v| v, |k| k),
        _ => return None,
    })
}

/// "10 km in mi" → (value, "mi").
pub fn convert(q: &str) -> Option<(f64, String)> {
    let q = q.trim().replace(',', ".");
    // the number may touch its unit: "10km to mi"
    let split = q.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))?;
    let value: f64 = q[..split].trim().parse().ok()?;
    let words: Vec<&str> = q[split..].split_whitespace().filter(|w| !matches!(w.to_lowercase().as_str(), "in" | "to" | "=" | "->" | "kaç")).collect();
    // "in" is also inches: "10 in to cm" leaves ["to"...] filtered, so take
    // the first two words of the original when only one is left
    let (from, to) = match words.as_slice() {
        [a, b] => (*a, *b),
        [b] if q[split..].trim_start().to_lowercase().starts_with("in ") => ("in", *b),
        _ => return None,
    };
    if let (Some(a), Some(b)) = (temp(from), temp(to)) {
        return Some(((b.1)((a.0)(value)), to.to_string()));
    }
    let ((ka, fa), (kb, fb)) = (unit(from)?, unit(to)?);
    (ka == kb).then(|| (value * fa / fb, to.to_string()))
}

#[cfg(test)]
mod tests {
    use super::convert;

    fn near(q: &str, want: f64) {
        let (v, _) = convert(q).unwrap_or_else(|| panic!("{q}"));
        assert!((v - want).abs() < 1e-6 * want.abs().max(1.0), "{q}: {v} != {want}");
    }

    #[test]
    fn conversions() {
        near("10 km in mi", 6.2137119224);
        near("100 f to c", 37.7777777778);
        near("0 c k", 273.15);
        near("5 kg lb", 11.0231131092);
        near("2.5 h min", 150.0);
        near("1 GiB to MB", 1073.741824);
        near("10km to m", 10000.0);
        near("12 in to cm", 30.48);
        near("3,5 l ml", 3500.0);
        assert!(convert("10 km to kg").is_none());
        assert!(convert("hello").is_none());
        assert!(convert("10").is_none());
    }
}
