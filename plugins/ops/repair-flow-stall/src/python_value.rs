//! The Python value conversions this port needs.
//!
//! `repair-flow-stall.py` reads issue metadata through `autopilot_common.metadata`
//! (ported in `plugins/ops/autopilot-common`) and then stringifies with `str()`
//! and tests with `bool()`. Those two conversions decide `ai_owned()`,
//! `eligible()` and `rank()`.
//!
//! `repr()` is exact for strings, which is the only case that can match a
//! target: the values compared against are the fixed words `ai`/`agent`/
//! `multica`/`true`, open issue ids and ISO timestamps, so a float exponent
//! spelling or a rare unprintable escape can only change a string that matches
//! none of them. The container and float forms below are therefore
//! Python-shaped rather than byte-identical.

use serde_json::Value;

/// `str(value)`.
#[must_use]
pub fn str_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => repr(other),
    }
}

/// `str(value or "")`, the guard the Python functions use before comparing.
#[must_use]
pub fn str_or_empty(value: &Value) -> String {
    if truthy(Some(value)) {
        str_of(value)
    } else {
        String::new()
    }
}

/// `bool(value)`: `None`, `False`, `0`, `0.0`, `""`, `[]` and `{}` are falsey.
#[must_use]
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `repr(value)`.
#[must_use]
pub fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number_text(number),
        Value::String(text) => string_repr(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("{}: {}", string_repr(key), repr(value)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    let value = number.as_f64().unwrap_or_default();
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        }
        .to_owned();
    }
    let mut text = format!("{value}");
    if !text.contains(['.', 'e', 'E']) {
        text.push_str(".0");
    }
    text
}

/// `repr()` of a `str`: single quotes unless the text holds one and no double
/// quote, with Python's escapes for the quote, the backslash and control
/// characters.
fn string_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character == quote => {
                out.push('\\');
                out.push(quote);
            }
            character if character.is_control() => {
                let code = u32::from(character);
                if code < 0x100 {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x1_0000 {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            character => out.push(character),
        }
    }
    out.push(quote);
    out
}

/// `str.strip()`: whitespace plus the four ASCII information separators.
#[must_use]
pub fn strip(text: &str) -> &str {
    text.trim_matches(|character: char| {
        character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
    })
}

/// `int(value)`. The error text is CPython's, so a rejected policy value keeps
/// the message Python raises.
pub fn int_of(value: &Value) -> Result<i64, String> {
    match value {
        Value::Bool(flag) => Ok(i64::from(*flag)),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                return Ok(value);
            }
            if let Some(value) = number.as_u64() {
                return Ok(i64::try_from(value).unwrap_or(i64::MAX));
            }
            let float = number.as_f64().unwrap_or_default();
            if float.is_nan() {
                return Err("cannot convert float NaN to integer".to_owned());
            }
            if float.is_infinite() {
                return Err("cannot convert float infinity to integer".to_owned());
            }
            // Python truncates toward zero; a magnitude past `i64` saturates,
            // which keeps every policy ceiling out of range.
            Ok(float.trunc().clamp(-9.2e18, 9.2e18) as i64)
        }
        Value::String(text) => int_from_text(text),
        Value::Null => Err(
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"
                .to_owned(),
        ),
        Value::Array(_) => Err(
            "int() argument must be a string, a bytes-like object or a real number, not 'list'"
                .to_owned(),
        ),
        Value::Object(_) => Err(
            "int() argument must be a string, a bytes-like object or a real number, not 'dict'"
                .to_owned(),
        ),
    }
}

/// `int(text, 10)`: surrounding whitespace, one optional sign, and digits that
/// may be split by single underscores between digits.
fn int_from_text(text: &str) -> Result<i64, String> {
    let invalid = || {
        format!(
            "invalid literal for int() with base 10: {}",
            string_repr(text)
        )
    };
    let trimmed = strip(text);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() {
        return Err(invalid());
    }
    let mut total: i128 = 0;
    let mut previous_underscore = true;
    for character in digits.chars() {
        if character == '_' {
            if previous_underscore {
                return Err(invalid());
            }
            previous_underscore = true;
            continue;
        }
        let Some(digit) = character.to_digit(10) else {
            return Err(invalid());
        };
        previous_underscore = false;
        total = total.saturating_mul(10) + i128::from(digit);
    }
    if previous_underscore {
        return Err(invalid());
    }
    let total = if negative { -total } else { total };
    Ok(i64::try_from(total).unwrap_or(if negative { i64::MIN } else { i64::MAX }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn truthiness_matches_python() {
        for (value, expected) in [
            (json!(null), false),
            (json!(false), false),
            (json!(0), false),
            (json!(0.0), false),
            (json!(""), false),
            (json!([]), false),
            (json!({}), false),
            (json!("0"), true),
            (json!("false"), true),
            (json!([0]), true),
            (json!({"a": null}), true),
            (json!(1), true),
        ] {
            assert_eq!(truthy(Some(&value)), expected, "{value}");
        }
        assert!(!truthy(None));
    }

    #[test]
    fn strings_stringify_like_python() {
        assert_eq!(str_or_empty(&json!("ai")), "ai");
        assert_eq!(str_or_empty(&json!("")), "");
        assert_eq!(str_or_empty(&json!(null)), "");
        assert_eq!(str_or_empty(&json!(true)), "True");
        assert_eq!(str_or_empty(&json!(0)), "");
        assert_eq!(str_or_empty(&json!(["a"])), "['a']");
        assert_eq!(str_of(&json!("it's")), "it's");
        assert_eq!(repr(&json!("it's")), "\"it's\"");
        assert_eq!(repr(&json!("a\tb")), "'a\\tb'");
        assert_eq!(repr(&json!({"k": "v"})), "{'k': 'v'}");
        assert_eq!(repr(&json!(1.0)), "1.0");
    }

    #[test]
    fn int_conversion_matches_python() {
        assert_eq!(int_of(&json!(true)), Ok(1));
        assert_eq!(int_of(&json!(5)), Ok(5));
        assert_eq!(int_of(&json!(5.9)), Ok(5));
        assert_eq!(int_of(&json!(-5.9)), Ok(-5));
        assert_eq!(int_of(&json!("5")), Ok(5));
        assert_eq!(int_of(&json!("  -1_0 ")), Ok(-10));
        assert_eq!(
            int_of(&json!("5x")),
            Err("invalid literal for int() with base 10: '5x'".to_owned())
        );
        assert_eq!(
            int_of(&json!("1_")),
            Err("invalid literal for int() with base 10: '1_'".to_owned())
        );
        assert!(int_of(&json!(null)).unwrap_err().contains("NoneType"));
    }

    #[test]
    fn strip_removes_pythons_separators() {
        assert_eq!(strip("  a\t"), "a");
        assert_eq!(strip("\u{1c}a\u{1f}"), "a");
        assert_eq!(strip(" a b "), "a b");
    }
}
