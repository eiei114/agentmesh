//! The Python value conversions `repair-stuck-autopilots.py` relies on:
//! `bool()`, `str()`, `str.strip()`, `str.casefold()`, `int()` and the
//! case-insensitive `STUCK_TEXT` search.

use serde_json::Value;

/// `bool(value)`: `None`, `False`, `0`, `0.0`, `""`, `[]` and `{}` are falsey.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `str.isspace()` for one character.
pub fn is_space(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

/// `str.strip()`.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `str(value)`.
pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => repr(other),
    }
}

/// `str(value or "")`.
pub fn py_str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if truthy(Some(value)) => py_str(value),
        _ => String::new(),
    }
}

/// `str(value)` of a value that may be absent (`dict.get` returning `None`).
pub fn py_str_opt(value: Option<&Value>) -> String {
    value.map_or_else(|| "None".to_owned(), py_str)
}

fn repr(value: &Value) -> String {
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
    let mut text = format!("{value}");
    if !text.contains(['.', 'e', 'E']) {
        text.push_str(".0");
    }
    text
}

/// `repr()` of a `str`.
pub fn string_repr(text: &str) -> String {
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
                } else {
                    out.push_str(&format!("\\u{code:04x}"));
                }
            }
            character => out.push(character),
        }
    }
    out.push(quote);
    out
}

/// `json.dumps(value)` for a scalar. Containers are flattened by the caller.
pub fn json_dumps_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// `str.lower()`.
pub fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// `str.casefold()`.
pub fn casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ſ' => out.push('s'),
            'ς' => out.push('σ'),
            other => out.extend(other.to_lowercase()),
        }
    }
    out
}

/// One character as `re.IGNORECASE` folds it for a `str` pattern: the simple
/// lower case plus the four equivalences `sre` adds for the letters the
/// pattern uses (`ı`/`İ` for `i`, `ſ` for `s`, the Kelvin sign for `k`).
fn fold(character: char) -> char {
    match character {
        'ı' | 'İ' => 'i',
        'ſ' => 's',
        '\u{212a}' => 'k',
        other => {
            let mut lowered = other.to_lowercase();
            match (lowered.next(), lowered.next()) {
                (Some(first), None) => first,
                _ => other,
            }
        }
    }
}

fn matches_word(chars: &[char], at: usize, word: &str) -> Option<usize> {
    let mut index = at;
    for expected in word.chars() {
        if fold(*chars.get(index)?) != expected {
            return None;
        }
        index += 1;
    }
    Some(index)
}

fn skip_space(chars: &[char], mut at: usize) -> usize {
    while chars.get(at).is_some_and(|c| is_space(*c)) {
        at += 1;
    }
    at
}

/// `re.search(r'"status"\s*:\s*"(blocked|failed|error)"|"ok"\s*:\s*false', text, re.I)`.
pub fn stuck_text(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).any(|start| {
        if chars[start] != '"' {
            return false;
        }
        status_match(&chars, start + 1) || ok_false_match(&chars, start + 1)
    })
}

fn colon(chars: &[char], at: usize) -> Option<usize> {
    let at = skip_space(chars, at);
    (chars.get(at) == Some(&':')).then(|| skip_space(chars, at + 1))
}

fn status_match(chars: &[char], at: usize) -> bool {
    let Some(after_key) = matches_word(chars, at, "status") else {
        return false;
    };
    if chars.get(after_key) != Some(&'"') {
        return false;
    }
    let Some(after_colon) = colon(chars, after_key + 1) else {
        return false;
    };
    if chars.get(after_colon) != Some(&'"') {
        return false;
    }
    ["blocked", "failed", "error"].iter().any(|word| {
        matches_word(chars, after_colon + 1, word).is_some_and(|end| chars.get(end) == Some(&'"'))
    })
}

fn ok_false_match(chars: &[char], at: usize) -> bool {
    let Some(after_key) = matches_word(chars, at, "ok") else {
        return false;
    };
    if chars.get(after_key) != Some(&'"') {
        return false;
    }
    let Some(after_colon) = colon(chars, after_key + 1) else {
        return false;
    };
    matches_word(chars, after_colon, "false").is_some()
}

/// `int(value)` with CPython's error text. A magnitude past `i64` saturates.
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
            Ok(float.trunc().clamp(-9.2e18, 9.2e18) as i64)
        }
        Value::String(text) => int_from_text(text),
        Value::Null => Err(type_error("NoneType")),
        Value::Array(_) => Err(type_error("list")),
        Value::Object(_) => Err(type_error("dict")),
    }
}

fn type_error(name: &str) -> String {
    format!("int() argument must be a string, a bytes-like object or a real number, not '{name}'")
}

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
    fn stuck_text_matches_the_python_pattern() {
        for text in [
            r#"{"status":"blocked"}"#,
            r#"x "STATUS" :  "Failed" y"#,
            r#""status"	:
"error""#,
            r#"{"ok": false}"#,
            r#""OK":FALSE"#,
            r#""ok":falsey"#,
            r#""status":"faıled""#,
        ] {
            assert!(stuck_text(text), "{text}");
        }
        for text in [
            r#"{"status":"ok"}"#,
            r#""status":"blockedx""#,
            r#"status: blocked"#,
            r#""ok": true"#,
            r#""ok" false"#,
            "",
        ] {
            assert!(!stuck_text(text), "{text}");
        }
    }

    #[test]
    fn conversions_match_python() {
        assert_eq!(casefold("  ſS Ä "), "  ss ä ");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(["a"])), "['a']");
        assert_eq!(int_of(&json!(" 3 ")), Ok(3));
        assert!(int_of(&json!("abc")).is_err());
        assert_eq!(int_of(&json!(2.9)), Ok(2));
    }
}
