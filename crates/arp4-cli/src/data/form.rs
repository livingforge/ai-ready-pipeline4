//! Files of a form a Rust type gives, refused with the place of what does not
//! have it: serde tells the fault and not where it is.
use super::*;
use serde::de::{DeserializeOwned, DeserializeSeed, IntoDeserializer};
use std::cell::RefCell;

/// The file at `path` as a `T`.
pub fn read_as<T: DeserializeOwned>(path: &Path) -> Result<T> {
    formed(path, read(path, None)?)
}

/// `value`, read from the file at `path`, as a `T`.
pub(crate) fn formed<T: DeserializeOwned>(path: &Path, value: Value) -> Result<T> {
    serde_json::from_value(value).or_else(|error| {
        // Only a fault is looked for by its place, in the file read again: a
        // right input, which may be long, is neither copied nor read twice.
        let value = read(path, None)?;
        let (at, message) =
            fault::<T>(&value).unwrap_or_else(|| (String::new(), error.to_string()));
        let at = if at.is_empty() {
            String::new()
        } else {
            format!(" at {at}")
        };
        bail!("{}: {message}{at}", path.display())
    })
}

/// The first fault that keeps `value` from being a `T`: the JSON pointer of
/// the value that has it, and what it is.
pub(crate) fn fault<'v, T: Deserialize<'v>>(value: &'v Value) -> Option<(String, String)> {
    let track = RefCell::default();
    let error = T::deserialize(At {
        value,
        track: &track,
    })
    .err()?;
    let place = track.into_inner().fault.unwrap_or_default();
    Some((place, error.to_string()))
}

/// The way to the value being read, and to the innermost one that failed.
#[derive(Default)]
struct Track {
    way: Vec<String>,
    fault: Option<String>,
}

/// A value read as serde_json reads it, noting where a member fails.
#[derive(Clone, Copy)]
struct At<'v, 't> {
    value: &'v Value,
    track: &'t RefCell<Track>,
}

impl<'v> At<'v, '_> {
    fn member<T: DeserializeSeed<'v>>(
        self,
        name: String,
        value: &'v Value,
        seed: T,
    ) -> Result<T::Value, serde_json::Error> {
        self.track.borrow_mut().way.push(name);
        let read = seed.deserialize(At { value, ..self });
        let mut track = self.track.borrow_mut();
        if read.is_err() && track.fault.is_none() {
            let steps = track.way.iter();
            let place = steps
                .map(|step| format!("/{}", step.replace('~', "~0").replace('/', "~1")))
                .collect();
            track.fault = Some(place);
        }
        track.way.pop();
        read
    }
}

impl<'v> Deserializer<'v> for At<'v, '_> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'v>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.value {
            Value::Object(members) => visitor.visit_map(Members {
                of: self,
                rest: members.iter(),
                value: None,
            }),
            Value::Array(items) => visitor.visit_seq(Items {
                of: self,
                rest: items.iter().enumerate(),
            }),
            value => value.deserialize_any(visitor),
        }
    }
    fn deserialize_option<V: Visitor<'v>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.value.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }
    fn deserialize_enum<V: Visitor<'v>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.value.deserialize_enum(name, variants, visitor)
    }
    fn deserialize_newtype_struct<V: Visitor<'v>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }
    serde::forward_to_deserialize_any! {
        <V: Visitor<'v>>
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

struct Members<'v, 't> {
    of: At<'v, 't>,
    rest: serde_json::map::Iter<'v>,
    value: Option<(&'v String, &'v Value)>,
}
impl<'v> MapAccess<'v> for Members<'v, '_> {
    type Error = serde_json::Error;

    fn next_key_seed<K: DeserializeSeed<'v>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        self.value = self.rest.next();
        self.value
            .map(|(name, _)| seed.deserialize(name.as_str().into_deserializer()))
            .transpose()
    }
    fn next_value_seed<S: DeserializeSeed<'v>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, Self::Error> {
        let (name, value) = self
            .value
            .take()
            .ok_or_else(|| de::Error::custom("a value without its name"))?;
        self.of.member(name.clone(), value, seed)
    }
}

struct Items<'v, 't> {
    of: At<'v, 't>,
    rest: std::iter::Enumerate<std::slice::Iter<'v, Value>>,
}
impl<'v> SeqAccess<'v> for Items<'v, '_> {
    type Error = serde_json::Error;

    fn next_element_seed<S: DeserializeSeed<'v>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Self::Error> {
        self.rest
            .next()
            .map(|(at, value)| self.of.member(at.to_string(), value, seed))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry {
        kind: Kind,
        #[serde(default)]
        names: Vec<String>,
        #[serde(default)]
        value: Option<Quantity>,
    }
    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Kind {
        Requirement,
    }
    #[derive(Debug, Deserialize)]
    #[serde(tag = "basis", rename_all = "snake_case", deny_unknown_fields)]
    enum Quantity {
        Stated { number: u32 },
    }

    #[test]
    fn a_fault_is_told_with_the_place_of_the_value_that_has_it() {
        type Entries = BTreeMap<String, Entry>;
        let right = json!({"a/b":{"kind":"requirement","names":["x"],
            "value":{"basis":"stated","number":1}},"c":{"kind":"requirement","value":null}});
        assert_eq!(fault::<Entries>(&right), None);
        let entries: Entries = serde_json::from_value(right).unwrap();
        assert!(matches!(
            entries["a/b"],
            Entry { kind: Kind::Requirement, ref names, value: Some(Quantity::Stated { number: 1 }) }
                if names == &["x"]
        ));
        for (value, place, told) in [
            (json!({"a/b":{"kind":"spec"}}), "/a~1b/kind", "`spec`"),
            (json!({"a":{}}), "/a", "missing field `kind`"),
            (
                json!({"a":{"kind":"requirement","name":1}}),
                "/a",
                "unknown field `name`",
            ),
            (
                json!({"a":{"kind":"requirement","names":["x",2]}}),
                "/a/names/1",
                "integer `2`",
            ),
            (
                json!({"a":{"kind":"requirement","value":{"basis":"stated"}}}),
                "/a/value",
                "missing field `number`",
            ),
            (json!([]), "", "expected a map"),
        ] {
            let (at, message) = fault::<Entries>(&value).unwrap();
            assert_eq!(at, place, "{message}");
            assert!(message.contains(told), "{message}");
        }
    }

    #[test]
    fn a_file_of_another_form_is_refused_with_its_name_and_the_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("分類.json");
        fs::write(&path, r#"{"a":{"kind":"spec"}}"#).unwrap();
        let error = format!(
            "{:#}",
            read_as::<BTreeMap<String, Entry>>(&path).unwrap_err()
        );
        assert!(
            error.contains("分類.json: unknown variant `spec`"),
            "{error}"
        );
        assert!(error.ends_with(" at /a/kind"), "{error}");
    }
}
