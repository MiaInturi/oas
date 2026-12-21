use std::collections::HashMap;

use serde_json::{Map, Value};

use super::{Location, schema_name};

// Documentation clients use component references to order related types.
// Match inline scalar properties only when one external schema has the same shape.
pub(super) fn normalize(schemas: &mut Value, components: &HashMap<Location, String>) {
    let Some(schemas) = schemas.as_object_mut() else {
        return;
    };
    let mut candidates = HashMap::new();
    for pointer in components.values() {
        if let Some(name) = schema_name(pointer)
            && let Some(fields) = schemas.get(name).and_then(Value::as_object)
            && let Some(shape) = scalar_shape(fields)
        {
            candidates
                .entry(shape)
                .and_modify(|candidate| *candidate = None)
                .or_insert(Some(pointer));
        }
    }
    if candidates.is_empty() {
        return;
    }
    for schema in schemas.values_mut() {
        let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
            continue;
        };
        for fields in properties.values_mut().filter_map(Value::as_object_mut) {
            if let Some(shape) = scalar_shape(fields)
                && let Some(Some(pointer)) = candidates.get(&shape)
            {
                fields.retain(|key, _| matches!(key.as_str(), "description" | "summary"));
                fields.insert("$ref".into(), Value::String((*pointer).clone()));
            }
        }
    }
}

fn scalar_shape(fields: &Map<String, Value>) -> Option<Map<String, Value>> {
    if fields
        .keys()
        .any(|key| key.starts_with('$') || key.starts_with("x-"))
        || !matches!(
            fields.get("type")?.as_str()?,
            "string" | "integer" | "number" | "boolean"
        )
    {
        return None;
    }
    let shape: Map<_, _> = fields
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "description" | "summary"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    // A type alone is too broad to identify a reusable component.
    (shape.len() > 1).then_some(shape)
}
