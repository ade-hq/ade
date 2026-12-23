//! The JSON Schema of a message family, built from its Rust types and compared with the
//! committed file. Compiled for tests only: the shipped core holds neither this nor schemars.

use std::{env, fs, path::Path};

use schemars::{
    JsonSchema, Schema, SchemaGenerator, generate::SchemaSettings, json_schema,
    transform::RecursiveTransform,
};
use serde_json::{Value, json};
use serde_yaml_ng::{Mapping, Value as Ordered};

use crate::wire::JsonObject;

/// `Timestamp` is an alias of `String`, so a field names its definition with `schema_with`.
pub(super) fn timestamp(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "$ref": "common.schema.json#/$defs/Timestamp" })
}

/// What schemars writes and the contract does not: descriptions, integer formats, the type
/// beside an enum, and null for a field that is left out instead.
fn contract_style(schema: &mut Schema) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    object.remove("description");
    object.remove("format");
    if object.contains_key("enum") {
        object.remove("type");
    }
    let required = object.get("required").cloned().unwrap_or_default();
    let required = required.as_array().map_or(&[][..], Vec::as_slice);
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        for (_, property) in properties
            .iter_mut()
            .filter(|(name, _)| !required.contains(&json!(name)))
        {
            if let Some([kind, Value::String(null)]) =
                property["type"].as_array().map(Vec::as_slice)
                && null == "null"
            {
                property["type"] = kind.clone();
            }
        }
    }
}

pub(super) struct Family {
    name: &'static str,
    title: &'static str,
    generator: SchemaGenerator,
    messages: JsonObject,
}

impl Family {
    pub(super) fn new(name: &'static str, title: &'static str) -> Self {
        Self {
            name,
            title,
            generator: SchemaSettings::draft2020_12()
                .for_serialize()
                .with_transform(RecursiveTransform(contract_style))
                .into_generator(),
            messages: JsonObject::new(),
        }
    }

    /// The request and the response of an operation that takes no `op_id`.
    pub(super) fn call<A: JsonSchema, R: JsonSchema>(mut self, name: &str, op: &str) -> Self {
        let args = self.generator.subschema_for::<A>();
        let result = self.generator.subschema_for::<R>();
        self.messages.insert(
            format!("{name}_request"),
            json!({
                "$ref": "envelope.schema.json#/$defs/request_base",
                "properties": { "op": { "const": op }, "args": args, "op_id": false },
                "unevaluatedProperties": false,
            }),
        );
        self.messages.insert(
            format!("{name}_response"),
            json!({
                "$ref": "envelope.schema.json#/$defs/response_ok",
                "properties": { "result": result },
            }),
        );
        self
    }

    /// Fails with every difference from the committed file, or rewrites the file when
    /// `ADE_WRITE_SCHEMAS` is set.
    pub(super) fn check(mut self) {
        let mut definitions = self.generator.take_definitions(true);
        definitions.extend(self.messages);
        let file = format!("{}.schema.json", self.name);
        let generated = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("https://ade.invalid/core-ipc/v1/{file}"),
            "title": self.title,
            "$defs": definitions,
        });
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-ipc")
            .join(&file);
        let committed = fs::read_to_string(&path).unwrap();
        if env::var_os("ADE_WRITE_SCHEMAS").is_some() {
            let committed = serde_yaml_ng::from_str(&committed).unwrap();
            let ordered = in_order_of(&committed, &generated);
            fs::write(&path, serde_json::to_string_pretty(&ordered).unwrap()).unwrap();
            return;
        }
        let committed = serde_json::from_str(&committed).unwrap();
        let mut found = Vec::new();
        differences("", Some(&committed), Some(&generated), &mut found);
        assert!(
            found.is_empty(),
            "{file} differs from the Rust types:\n{}\nRenew it: ADE_WRITE_SCHEMAS=1 cargo test \
             -p ade-core --lib wire:: && npx prettier --write contracts/core-ipc/{file}",
            found.join("\n")
        );
    }
}

/// `serde_json` sorts keys, and `wire.generated.ts` follows the order of the schema. Keep the
/// order of the committed file; new keys come last.
fn in_order_of(committed: &Ordered, generated: &Value) -> Ordered {
    let at = |old: Option<&Ordered>, new| in_order_of(old.unwrap_or(&Ordered::Null), new);
    match generated {
        Value::Object(new) => {
            let old = committed.as_mapping().into_iter().flat_map(Mapping::keys);
            let kept = old
                .filter_map(Ordered::as_str)
                .filter(|key| new.contains_key(*key));
            let added = new.keys().map(String::as_str);
            kept.chain(added.filter(|key| committed.get(key).is_none()))
                .map(|key| (key.into(), at(committed.get(key), &new[key])))
                .collect::<Mapping>()
                .into()
        }
        Value::Array(new) => new
            .iter()
            .enumerate()
            .map(|(index, item)| at(committed.get(index), item))
            .collect::<Vec<_>>()
            .into(),
        scalar => serde_yaml_ng::to_value(scalar).unwrap(),
    }
}

fn differences(at: &str, old: Option<&Value>, new: Option<&Value>, found: &mut Vec<String>) {
    if let (Some(Value::Object(old)), Some(Value::Object(new))) = (old, new) {
        let added = new.keys().filter(|key| !old.contains_key(*key));
        for key in old.keys().chain(added) {
            differences(&format!("{at}/{key}"), old.get(key), new.get(key), found);
        }
    } else if old != new {
        let text = |value: Option<&Value>| value.map_or("absent".into(), Value::to_string);
        found.push(format!(
            "{at}\n  file:  {}\n  types: {}",
            text(old),
            text(new)
        ));
    }
}
