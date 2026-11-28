//! The JavaScript semantics the SDK's rules lean on, so a value is read here the way the SDK (and
//! the web editor) reads it: truthiness, `Number()`, `String()`, `===`, deep equality, and number
//! formatting. `None` stands for `undefined` (a key that isn't there).

use serde_json::{Number, Value};

use super::Map;

/// JavaScript truthiness: `false`, `0`, `NaN`, `""`, `null` and `undefined` are false.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `x === y` for what JSON holds: objects and arrays are never the same one.
pub fn strict_eq(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x == y,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x.as_f64() == y.as_f64(),
        (Some(Value::String(x)), Some(Value::String(y))) => x == y,
        _ => false,
    }
}

/// `v === "text"`.
pub fn is(v: Option<&Value>, text: &str) -> bool {
    v.and_then(Value::as_str) == Some(text)
}

/// The string, when it is one (`typeof v === 'string'`).
pub fn str_of(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

/// A whole number (`Number.isInteger`), as i64.
pub fn int_of(v: Option<&Value>) -> Option<i64> {
    let f = v?.as_f64()?;
    (is_integer(f) && f.abs() < 9.0e15).then_some(f as i64)
}

pub fn is_integer(f: f64) -> bool {
    f.is_finite() && f.fract() == 0.0
}

/// A number as JSON: a whole one as an integer (as `JSON.stringify` writes it).
pub fn number_value(f: f64) -> Value {
    if is_integer(f) && f.abs() < 9.0e15 {
        Value::Number(Number::from(f as i64))
    } else {
        Number::from_f64(f).map_or(Value::Null, Value::Number)
    }
}

/// `String(number)`.
pub fn number_string(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else if is_integer(f) && f.abs() < 1e21 {
        format!("{}", f as i128)
    } else {
        format!("{f}")
    }
}

/// `String(v)`: `undefined` and `null` spelled out, lists joined with commas.
pub fn string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => number_string(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items.iter().map(|i| if i.is_null() { String::new() } else { string(Some(i)) }).collect::<Vec<_>>().join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// `String(v ?? '')`.
pub fn string_or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        other => string(other),
    }
}

/// `Number(text)` for a string: blank is 0, hex/octal/binary literals and `Infinity` read as
/// such, anything else that isn't a plain decimal is NaN.
pub fn parse_number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = t.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    if !t.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// `Number(v)`.
pub fn number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => parse_number(s),
        Some(a @ Value::Array(_)) => parse_number(&string(Some(a))),
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// The SDK's `deepEqual`: same values, numbers by value, objects whatever their key order.
/// `undefined` equals only `undefined`.
pub fn deep_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => deep_equal_values(x, y),
        _ => false,
    }
}

pub fn deep_equal_values(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_equal_values(p, q)),
        (Value::Object(x), Value::Object(y)) => maps_equal(x, y),
        _ => a == b,
    }
}

pub fn maps_equal(x: &Map, y: &Map) -> bool {
    x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| deep_equal_values(v, w)))
}

/// A number the way the Studio prints it: `1,000,000`.
pub fn format_count(f: f64) -> String {
    if !f.is_finite() {
        return number_string(f);
    }
    let negative = f < 0.0;
    let rounded = (f.abs() * 1000.0).round() / 1000.0;
    let whole = rounded.trunc() as u128;
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let fraction = rounded.fract();
    if fraction > 0.0 {
        let text = format!("{fraction:.3}");
        grouped.push_str(text.trim_start_matches('0').trim_end_matches('0'));
    }
    if negative { format!("-{grouped}") } else { grouped }
}

/// The length of a string as JavaScript counts it (UTF-16 units).
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `{ ...a, ...b }`.
pub fn spread(a: &Map, b: &Map) -> Map {
    let mut out = a.clone();
    for (k, v) in b {
        out.insert(k.clone(), v.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_read_as_javascript_reads_them() {
        assert_eq!(parse_number("1e5"), 100_000.0);
        assert!(parse_number("12,000").is_nan());
        assert!(parse_number("abc").is_nan());
        assert!(parse_number("inf").is_nan());
        assert_eq!(parse_number("  "), 0.0);
        assert_eq!(parse_number("0x10"), 16.0);
        assert_eq!(number(Some(&json!(null))), 0.0);
        assert!(number(None).is_nan());
        assert_eq!(number_string(200_000.0), "200000");
        assert_eq!(format_count(1_000_000.0), "1,000,000");
        assert_eq!(format_count(48.0), "48");
        assert!(truthy(Some(&json!("x"))) && !truthy(Some(&json!(""))) && !truthy(Some(&json!(0))) && truthy(Some(&json!({}))));
        assert!(deep_equal(Some(&json!({ "a": [1.0, "x"] })), Some(&json!({ "a": [1, "x"] }))));
        assert!(!deep_equal(None, Some(&json!(null))));
    }
}
