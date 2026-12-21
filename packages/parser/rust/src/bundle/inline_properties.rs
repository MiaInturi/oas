use std::collections::HashMap;

use serde_json::{Map, Value};

use super::{Location, Position, schema_name};

type Fields = Map<String, Value>;

// A reference is useful to documentation clients only when the shape identifies
// exactly one external component. Never infer identity from a property name.
pub(super) fn normalize(document: &mut Value, components: &HashMap<Location, String>) {
    let schemas = &document["components"]["schemas"];
    let mut candidates = HashMap::new();
    let mut types = HashMap::new();
    for pointer in components.values() {
        let Some(fields) = schema_name(pointer)
            .and_then(|name| schemas.get(name))
            .and_then(Value::as_object)
        else {
            continue;
        };
        if fields.contains_key("$ref") {
            continue;
        }
        if let Some(kind) = fields.get("type").and_then(Value::as_str) {
            types.insert(pointer.as_str(), kind.to_owned());
        }
        if let Some(shape) = shape(fields) {
            candidates
                .entry(shape)
                .and_modify(|candidate| *candidate = None)
                .or_insert(Some(pointer.as_str()));
        }
    }
    let index = Index { candidates, types };
    index.visit(document, Position::Document, false);
}

struct Index<'a> {
    candidates: HashMap<Fields, Option<&'a str>>,
    types: HashMap<&'a str, String>,
}

impl Index<'_> {
    fn visit(&self, value: &mut Value, position: Position, property: bool) {
        if let Some(items) = value.as_array_mut() {
            for item in items {
                self.visit(item, position, property);
            }
            return;
        }
        let Some(fields) = value.as_object_mut() else {
            return;
        };
        if position == Position::SchemaMap {
            for item in fields.values_mut() {
                self.visit(item, Position::Schema, property);
            }
            return;
        }
        if position == Position::Schema {
            if let Some(pointer) = fields.get("$ref").and_then(Value::as_str) {
                // A repeated type next to a reference is rendered as a second type.
                if property
                    && let Some(kind) = self.types.get(pointer)
                    && fields.get("type").and_then(Value::as_str) == Some(kind)
                {
                    fields.shift_remove("type");
                }
                return;
            }
            if let Some(key) = shape(fields)
                && let Some(Some(pointer)) = self.candidates.get(&key)
            {
                fields.retain(|key, _| matches!(key.as_str(), "description" | "summary"));
                fields.insert("$ref".into(), Value::String((*pointer).into()));
                return;
            }
        }
        self.children(fields, position);
    }

    fn children(&self, fields: &mut Fields, position: Position) {
        for (key, child) in fields {
            if !child.is_object() && !child.is_array() {
                continue;
            }
            if key == "schemas" && position == Position::Document {
                if let Some(schemas) = child.as_object_mut() {
                    // Preserve authored definitions and index only their children.
                    for schema in schemas.values_mut().filter_map(Value::as_object_mut) {
                        self.children(schema, Position::Schema);
                    }
                }
                continue;
            }
            if let Some(kind) = position.child(key) {
                self.visit(child, kind, key == "properties");
            }
        }
    }
}

// An inline object is its own definition even if a component has identical
// fields. Replacing it with a reference hides the operation's field table.
fn shape(fields: &Fields) -> Option<Fields> {
    if !matches!(
        fields.get("type")?.as_str()?,
        "string" | "integer" | "number" | "boolean"
    ) || fields
        .keys()
        .any(|key| key.starts_with('$') || key.starts_with("x-"))
    {
        return None;
    }
    let shape: Fields = fields
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "description" | "summary"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    (shape.len() > 1).then_some(shape)
}
