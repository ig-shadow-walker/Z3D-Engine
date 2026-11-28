//! An ordered JSON-like value for recipes. A recipe's order matters (its steps become the graph's
//! nodes in the order they're written, and a recipe printed back should read in the same order),
//! but serde_json's maps sort their keys here; so recipes are read into, and written from, this.

use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Number, Value};

/// A value whose maps keep their keys in the order they were written.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Null,
    Bool(bool),
    Num(Number),
    Str(String),
    List(Vec<Data>),
    Map(Vec<(String, Data)>),
}

impl Data {
    pub fn map() -> Data {
        Data::Map(Vec::new())
    }

    pub fn str(text: impl Into<String>) -> Data {
        Data::Str(text.into())
    }

    pub fn is_map(&self) -> bool {
        matches!(self, Data::Map(_))
    }

    pub fn entries(&self) -> &[(String, Data)] {
        match self {
            Data::Map(entries) => entries,
            _ => &[],
        }
    }

    pub fn get(&self, key: &str) -> Option<&Data> {
        self.entries().iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Data::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Sets a key: in its place when it's there (as JavaScript does), at the end when it's new.
    pub fn set(&mut self, key: &str, value: Data) {
        if let Data::Map(entries) = self {
            match entries.iter_mut().find(|(k, _)| k == key) {
                Some(entry) => entry.1 = value,
                None => entries.push((key.to_string(), value)),
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Data> {
        if let Data::Map(entries) = self {
            let at = entries.iter().position(|(k, _)| k == key)?;
            return Some(entries.remove(at).1);
        }
        None
    }

    /// The same value as serde_json's (its maps sorted).
    pub fn to_value(&self) -> Value {
        match self {
            Data::Null => Value::Null,
            Data::Bool(b) => Value::Bool(*b),
            Data::Num(n) => Value::Number(n.clone()),
            Data::Str(s) => Value::String(s.clone()),
            Data::List(items) => Value::Array(items.iter().map(Data::to_value).collect()),
            Data::Map(entries) => Value::Object(entries.iter().map(|(k, v)| (k.clone(), v.to_value())).collect()),
        }
    }

    pub fn from_value(value: &Value) -> Data {
        match value {
            Value::Null => Data::Null,
            Value::Bool(b) => Data::Bool(*b),
            Value::Number(n) => Data::Num(n.clone()),
            Value::String(s) => Data::Str(s.clone()),
            Value::Array(items) => Data::List(items.iter().map(Data::from_value).collect()),
            Value::Object(map) => Data::Map(map.iter().map(|(k, v)| (k.clone(), Data::from_value(v))).collect()),
        }
    }

    /// Compact JSON, in order.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// YAML, in order (as `zetta pipeline get` prints a recipe).
    pub fn to_yaml(&self) -> String {
        serde_norway::to_string(self).unwrap_or_default()
    }

    /// Reads YAML (JSON is YAML too).
    pub fn from_yaml(text: &str) -> Result<Data, String> {
        if text.trim().is_empty() {
            return Ok(Data::Null);
        }
        serde_norway::from_str(text).map_err(|e| e.to_string())
    }

    pub fn from_json(text: &str) -> Result<Data, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

impl From<Value> for Data {
    fn from(value: Value) -> Data {
        Data::from_value(&value)
    }
}

impl Serialize for Data {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Data::Null => serializer.serialize_unit(),
            Data::Bool(b) => serializer.serialize_bool(*b),
            Data::Num(n) => {
                if let Some(i) = n.as_i64() {
                    serializer.serialize_i64(i)
                } else if let Some(u) = n.as_u64() {
                    serializer.serialize_u64(u)
                } else {
                    serializer.serialize_f64(n.as_f64().unwrap_or(0.0))
                }
            }
            Data::Str(s) => serializer.serialize_str(s),
            Data::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Data::Map(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

struct DataVisitor;

impl<'de> Visitor<'de> for DataVisitor {
    type Value = Data;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Data, E> {
        Ok(Data::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Data, E> {
        Ok(Data::Num(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Data, E> {
        Ok(Data::Num(v.into()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Data, E> {
        // NaN and infinities aren't JSON; they read as null, as JSON.stringify writes them.
        Ok(Number::from_f64(v).map_or(Data::Null, Data::Num))
    }

    fn visit_str<E>(self, v: &str) -> Result<Data, E> {
        Ok(Data::Str(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Data, E> {
        Ok(Data::Str(v))
    }

    fn visit_unit<E>(self) -> Result<Data, E> {
        Ok(Data::Null)
    }

    fn visit_none<E>(self) -> Result<Data, E> {
        Ok(Data::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Data, D::Error> {
        Data::deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Data, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Data::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Data, A::Error> {
        let mut map = Data::map();
        while let Some(key) = access.next_key::<Data>()? {
            // Keys that aren't strings (`1: x`) are read as their text, as JavaScript does.
            let key = match key {
                Data::Str(s) => s,
                Data::Null => "null".to_string(),
                Data::Bool(b) => b.to_string(),
                Data::Num(n) => super::js::number_string(n.as_f64().unwrap_or(0.0)),
                Data::List(_) | Data::Map(_) => return Err(de::Error::custom("a map key must be text")),
            };
            let value: Data = access.next_value()?;
            map.set(&key, value);
        }
        Ok(map)
    }
}

impl<'de> Deserialize<'de> for Data {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Data, D::Error> {
        d.deserialize_any(DataVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order_it_was_written_in() {
        let d = Data::from_yaml("steps:\n  photo: { kind: seed_picture }\n  clean: { kind: remove_background, from: photo }\n  b: 1\n").unwrap();
        let keys: Vec<&str> = d.get("steps").unwrap().entries().iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["photo", "clean", "b"]);
        assert_eq!(d.to_json(), r#"{"steps":{"photo":{"kind":"seed_picture"},"clean":{"kind":"remove_background","from":"photo"},"b":1}}"#);
        assert_eq!(Data::from_yaml(&d.to_yaml()).unwrap(), d);
        assert_eq!(Data::from_json(r#"{"z":1,"a":[true,null,"x"]}"#).unwrap().to_json(), r#"{"z":1,"a":[true,null,"x"]}"#);
    }
}
