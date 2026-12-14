use std::collections::BTreeMap;

use serde_json::{value::RawValue, Value};
use sha2::{Digest as _, Sha256};

/// SHA-256 over Python's compact, key-sorted, UTF-8 JSON representation.
pub fn digest(value: &Value) -> serde_json::Result<String> {
    raw_digest(&value.to_string())
}

pub(crate) fn raw_digest(value: &str) -> serde_json::Result<String> {
    let mut text = String::new();
    canonical(value, &mut text, 0)?;
    Ok(hex::encode(Sha256::digest(text.as_bytes())))
}

fn canonical(value: &str, text: &mut String, depth: usize) -> serde_json::Result<()> {
    if depth >= 128 {
        return Err(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "digest input nesting limit exceeded",
        )));
    }
    match value.as_bytes().first() {
        Some(b'{') => {
            let fields = serde_json::from_str::<BTreeMap<String, &RawValue>>(value)?;
            text.push('{');
            for (i, (key, nested)) in fields.into_iter().enumerate() {
                if i > 0 {
                    text.push(',');
                }
                text.push_str(&serde_json::to_string(&key)?);
                text.push(':');
                canonical(nested.get(), text, depth + 1)?;
            }
            text.push('}');
        }
        Some(b'[') => {
            let items = serde_json::from_str::<Vec<&RawValue>>(value)?;
            text.push('[');
            for (i, nested) in items.iter().enumerate() {
                if i > 0 {
                    text.push(',');
                }
                canonical(nested.get(), text, depth + 1)?;
            }
            text.push(']');
        }
        Some(b'-' | b'0'..=b'9') => text.push_str(&python_number(value)),
        _ => text.push_str(&serde_json::from_str::<Value>(value)?.to_string()),
    }
    Ok(())
}

fn python_number(raw: &str) -> String {
    if !raw.contains(['.', 'e', 'E']) {
        return if raw == "-0" { "0" } else { raw }.to_owned();
    }
    let float: f64 = raw.parse().expect("JSON number");
    if float.is_infinite() {
        return if float.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .to_owned();
    }

    // Start with the shortest round-trip precision. Explicit precision breaks
    // ties toward even (as Python does), unlike Rust's shortest formatter.
    let shortest = format!("{float:e}");
    let (mantissa, exponent) = shortest.split_once('e').expect("scientific notation");
    let exponent: i32 = exponent.parse().expect("decimal exponent");
    let precision = mantissa.split_once('.').map_or(0, |(_, tail)| tail.len());
    if (-4..16).contains(&exponent) {
        let places = (precision as i32 - exponent).max(1) as usize;
        let fixed = format!("{float:.places$}");
        if fixed.parse::<f64>() == Ok(float) {
            return fixed;
        }
        return format!("{float:?}");
    }
    let rounded = format!("{float:.precision$e}");
    let (mantissa, exponent) = if rounded.parse::<f64>() == Ok(float) {
        let (mantissa, exponent) = rounded.split_once('e').expect("scientific notation");
        (mantissa, exponent.parse().expect("decimal exponent"))
    } else {
        (mantissa, exponent)
    };
    format!("{mantissa}e{exponent:+03}")
}
