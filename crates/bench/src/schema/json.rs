//! JSON syntax-level parsing that rejects duplicate object fields.
//!
//! [`JsonNode`] preserves object entries (order and multiplicity) so that
//! duplicate keys can be detected before serde silently overwrites them. This
//! is a separable concern from the report-schema logic in the parent module.

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// A JSON syntax node that preserves object entries so duplicate fields can be
/// rejected before they are silently overwritten.
#[derive(Debug)]
pub(crate) enum JsonNode {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<JsonNode>),
    Object(Vec<(String, JsonNode)>),
}

impl<'de> Deserialize<'de> for JsonNode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NodeVisitor;

        impl<'de> Visitor<'de> for NodeVisitor {
            type Value = JsonNode;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                write!(formatter, "any valid JSON value")
            }

            fn visit_bool<E>(self, value: bool) -> Result<JsonNode, E> {
                Ok(JsonNode::Bool(value))
            }

            fn visit_i64<E>(self, value: i64) -> Result<JsonNode, E> {
                Ok(JsonNode::Number(value.into()))
            }

            fn visit_u64<E>(self, value: u64) -> Result<JsonNode, E> {
                Ok(JsonNode::Number(value.into()))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<JsonNode, E> {
                serde_json::Number::from_f64(value)
                    .map(JsonNode::Number)
                    .ok_or_else(|| de::Error::custom("non-finite float"))
            }

            fn visit_str<E>(self, value: &str) -> Result<JsonNode, E> {
                Ok(JsonNode::String(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<JsonNode, E> {
                Ok(JsonNode::String(value))
            }

            fn visit_none<E>(self) -> Result<JsonNode, E> {
                Ok(JsonNode::Null)
            }

            fn visit_unit<E>(self) -> Result<JsonNode, E> {
                Ok(JsonNode::Null)
            }

            fn visit_some<D2: serde::Deserializer<'de>>(
                self,
                deserializer: D2,
            ) -> Result<JsonNode, D2::Error> {
                JsonNode::deserialize(deserializer)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<JsonNode, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(JsonNode::Array(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<JsonNode, A::Error> {
                let mut entries = Vec::new();
                let mut seen = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("duplicate JSON field `{key}`")));
                    }
                    let value = map.next_value::<JsonNode>()?;
                    entries.push((key, value));
                }
                Ok(JsonNode::Object(entries))
            }
        }

        deserializer.deserialize_any(NodeVisitor)
    }
}

pub(crate) fn node_to_value(node: JsonNode) -> Value {
    match node {
        JsonNode::Null => Value::Null,
        JsonNode::Bool(value) => Value::Bool(value),
        JsonNode::Number(value) => Value::Number(value),
        JsonNode::String(value) => Value::String(value),
        JsonNode::Array(items) => Value::Array(items.into_iter().map(node_to_value).collect()),
        JsonNode::Object(entries) => {
            let mut map = serde_json::Map::new();
            for (key, value) in entries {
                map.insert(key, node_to_value(value));
            }
            Value::Object(map)
        }
    }
}
