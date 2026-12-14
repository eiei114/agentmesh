//! Preserve member order and Python's distinction between integers and floats
//! without changing the workspace's serde_json features.

use std::collections::hash_map::{Entry, HashMap};

use serde_json::{value::RawValue, Deserializer};

pub(crate) enum Value<'a> {
    Null,
    Bool(bool),
    Number(Number<'a>),
    String(String),
    Array(Vec<Self>),
    Object(Object<'a>),
}

pub(crate) enum Number<'a> {
    Integer(&'a str),
    Float(f64),
}

impl Number<'_> {
    fn equal(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Integer(i), Self::Float(f)) | (Self::Float(f), Self::Integer(i)) => {
                // Expand the integral float to the exact integer it represents,
                // never round the integer to the nearest float for comparison.
                f.fract() == 0.0
                    && (if *f == 0.0 {
                        *i == "0"
                    } else {
                        format!("{f:.0}") == *i
                    })
            }
        }
    }
}

impl<'a> Value<'a> {
    pub(crate) fn parse(input: &'a str) -> Result<Self, String> {
        let raw = serde_json::from_str::<&RawValue>(input).map_err(|err| err.to_string())?;
        Self::read(raw, 0)
    }

    fn read(raw: &'a RawValue, depth: usize) -> Result<Self, String> {
        // RawValue delimits subtrees without serde_json's typed depth guard.
        if depth >= 128 {
            return Err("recursion limit exceeded".into());
        }
        let text = raw.get();
        match text.as_bytes()[0] {
            b'{' => Object::read(text, depth).map(Self::Object),
            b'[' => serde_json::from_str::<Vec<&RawValue>>(text)
                .map_err(|err| err.to_string())?
                .into_iter()
                .map(|value| Self::read(value, depth + 1))
                .collect::<Result<_, _>>()
                .map(Self::Array),
            b'"' => serde_json::from_str(text)
                .map(Self::String)
                .map_err(|err| err.to_string()),
            b'n' => Ok(Self::Null),
            b't' => Ok(Self::Bool(true)),
            b'f' => Ok(Self::Bool(false)),
            _ if text.contains(['.', 'e', 'E']) => text
                .parse()
                .map(|f| Self::Number(Number::Float(f)))
                .map_err(|err: std::num::ParseFloatError| err.to_string()),
            // Strict JSON integer syntax has no leading zeros; only -0 needs
            // normalization. Keep all the digits, even outside the f64 range.
            _ => Ok(Self::Number(Number::Integer(if text == "-0" {
                "0"
            } else {
                text
            }))),
        }
    }

    pub(crate) fn as_object(&self) -> Option<&Object<'a>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    fn numeric(&self) -> Option<Number<'_>> {
        match self {
            Self::Number(Number::Integer(i)) => Some(Number::Integer(i)),
            Self::Number(Number::Float(f)) => Some(Number::Float(*f)),
            // Python bools are also integers for equality.
            Self::Bool(b) => Some(Number::Integer(if *b { "1" } else { "0" })),
            _ => None,
        }
    }

    pub(crate) fn equal(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Array(a), Self::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.equal(b))
            }
            (Self::Object(a), Self::Object(b)) => a.equal_except(b, &[]),
            (Self::Null, Self::Null) => true,
            (Self::String(a), Self::String(b)) => a == b,
            _ => self
                .numeric()
                .zip(other.numeric())
                .is_some_and(|(a, b)| a.equal(&b)),
        }
    }

    pub(crate) fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Number(n) => !n.equal(&Number::Integer("0")),
            Self::String(s) => !s.is_empty(),
            Self::Array(a) => !a.is_empty(),
            Self::Object(o) => !o.entries.is_empty(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Object<'a> {
    entries: Vec<(String, Value<'a>)>,
    positions: HashMap<String, usize>,
}

impl<'a> Object<'a> {
    fn read(raw: &'a str, depth: usize) -> Result<Self, String> {
        // RawValue already validated JSON syntax. Let serde_json delimit
        // members and decode keys; handle only this object's separators here.
        fn take<'a, T>(text: &mut &'a str, read: impl FnOnce(&'a str) -> (T, usize)) -> T {
            let (value, end) = read(text);
            *text = text[end..].trim_start_matches([' ', '\t', '\r', '\n']);
            value
        }

        let mut object = Self::default();
        let mut text = &raw[1..];
        while !text.trim_start().starts_with('}') {
            let key = take(&mut text, |text| {
                let mut values = Deserializer::from_str(text).into_iter::<String>();
                (values.next().unwrap(), values.byte_offset())
            })
            .map_err(|err| err.to_string())?;
            text = text.strip_prefix(':').expect("validated object separator");
            let value = take(&mut text, |text| {
                let mut values = Deserializer::from_str(text).into_iter::<&RawValue>();
                (values.next().unwrap().unwrap(), values.byte_offset())
            });
            let value = Value::read(value, depth + 1)?;
            // Like json.loads: last value wins, first position is retained.
            match object.positions.entry(key.clone()) {
                Entry::Occupied(pos) => object.entries[*pos.get()].1 = value,
                Entry::Vacant(pos) => {
                    pos.insert(object.entries.len());
                    object.entries.push((key, value));
                }
            }
            let Some(rest) = text.strip_prefix(',') else {
                break;
            };
            text = rest;
        }
        Ok(object)
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Value<'a>> {
        self.positions.get(key).map(|&pos| &self.entries[pos].1)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Value<'a>)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value))
    }

    pub(crate) fn same_keys(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .positions
                .keys()
                .all(|k| other.positions.contains_key(k))
    }

    pub(crate) fn equal_except(&self, other: &Self, ignored: &[&str]) -> bool {
        self.iter()
            .filter(|(k, _)| !ignored.contains(k))
            .all(|(k, v)| other.get(k).is_some_and(|other| v.equal(other)))
            && other
                .iter()
                .all(|(k, _)| ignored.contains(&k) || self.positions.contains_key(k))
    }
}
