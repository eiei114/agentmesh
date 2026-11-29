//! Read object member order without changing the workspace's JSON map type.

use std::collections::hash_map::{Entry, HashMap};

use serde_json::{value::RawValue, Deserializer};

#[derive(Default)]
pub(crate) struct Fields<'a> {
    entries: Vec<(String, &'a RawValue)>,
    positions: HashMap<String, usize>,
}

impl<'a> Fields<'a> {
    // The kit has already validated the input. Let serde_json delimit and
    // decode keys/values; only handle the separators of this one object here.
    pub(crate) fn read(raw: &'a str) -> Self {
        fn take<'a, T>(text: &mut &'a str, read: impl FnOnce(&'a str) -> (T, usize)) -> T {
            let (value, end) = read(text);
            *text = text[end..].trim_start_matches([' ', '\t', '\r', '\n']);
            value
        }

        let mut fields = Self::default();
        let Some(mut text) = raw.trim().strip_prefix('{') else {
            return fields;
        };
        while !text.trim_start().starts_with('}') {
            let key = take(&mut text, |text| {
                let mut values = Deserializer::from_str(text).into_iter::<String>();
                (values.next().unwrap().unwrap(), values.byte_offset())
            });
            text = text.strip_prefix(':').expect("validated object separator");
            let value = take(&mut text, |text| {
                let mut values = Deserializer::from_str(text).into_iter::<&RawValue>();
                (values.next().unwrap().unwrap(), values.byte_offset())
            });
            // Like json.loads: last value wins, first position is retained.
            match fields.positions.entry(key.clone()) {
                Entry::Occupied(pos) => fields.entries[*pos.get()].1 = value,
                Entry::Vacant(pos) => {
                    pos.insert(fields.entries.len());
                    fields.entries.push((key, value));
                }
            }
            let Some(rest) = text.strip_prefix(',') else {
                break;
            };
            text = rest;
        }
        fields
    }

    pub(crate) fn get(&self, key: &str) -> &'a str {
        self.positions
            .get(key)
            .map_or("{}", |&pos| self.entries[pos].1.get())
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &'a str)> {
        self.entries
            .iter()
            .map(|(key, raw)| (key.as_str(), raw.get()))
    }
}
