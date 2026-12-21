use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{Location, Position, SCHEMAS, reference, schema_name};

// The legacy bundler exposes a model for each unambiguous documented role
// of a recursive schema in Swagger. Keep the canonical type for references and file-based clients.
pub(super) fn expose_roles(
    value: &mut Value,
    components: &HashMap<Location, String>,
    first_mapped: usize,
) {
    let Some(schemas) = value.as_object_mut() else {
        return;
    };
    let mut roles = HashMap::new();
    for pointer in components.values() {
        if let Some(name) = schema_name(pointer)
            && let Some(schema) = schemas.get(name)
            && schema.get("$id").is_none()
            && let Some(properties) = schema["properties"].as_object()
            && properties
                .values()
                .any(|field| reference(field).and_then(schema_name) == Some(name))
        {
            roles.insert(name, Role::Unused);
        }
    }
    if roles.is_empty() {
        return;
    }
    for (owner, schema) in schemas.iter() {
        collect(schema, owner, None, &mut roles);
    }
    let mut aliases = Vec::new();
    let mut claimed = HashSet::new();
    let mut ambiguous = HashSet::new();
    for (name, schema) in schemas.iter() {
        let Some(Role::Property(property, description)) = roles.get(name.as_str()) else {
            continue;
        };
        let alias = property
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(|s| s[..1].to_ascii_uppercase() + &s[1..])
            .collect::<String>();
        if alias.is_empty()
            || schemas.contains_key(&alias)
            || schema["description"].as_str() == Some(*description)
        {
            continue;
        }
        if !claimed.insert(alias.clone()) {
            ambiguous.insert(alias);
            continue;
        }
        let mut model = schema.clone();
        model["description"] = Value::String((*description).into());
        let Some(properties) = model["properties"].as_object_mut() else {
            continue;
        };
        for field in properties.values_mut() {
            if reference(field).and_then(schema_name) == Some(name) {
                field["$ref"] = Value::String(format!("#{SCHEMAS}{alias}"));
            }
        }
        aliases.push((alias, model));
    }
    if !aliases.is_empty() {
        let mut original = std::mem::take(schemas).into_iter();
        schemas.extend(original.by_ref().take(first_mapped));
        for (alias, model) in aliases {
            if !ambiguous.contains(&alias) {
                schemas.insert(alias, model);
            }
        }
        schemas.extend(original);
    }
}

enum Role<'a> {
    Unused,
    Property(&'a str, &'a str),
    Shared,
}

fn collect<'a>(
    node: &'a Value,
    owner: &str,
    property: Option<&'a str>,
    roles: &mut HashMap<&str, Role<'a>>,
) {
    if let Some(items) = node.as_array() {
        for item in items {
            collect(item, owner, None, roles);
        }
    }
    let Some(fields) = node.as_object() else {
        return;
    };
    if let Some(name) = reference(node).and_then(schema_name)
        && name != owner
        && let Some(role) = roles.get_mut(name)
    {
        *role = match (&*role, property, node["description"].as_str()) {
            (Role::Unused, Some(key), Some(text)) if !text.is_empty() => Role::Property(key, text),
            (Role::Property(old, desc), Some(key), Some(text)) if *old == key && *desc == text => {
                Role::Property(key, text)
            }
            _ => Role::Shared,
        };
        return;
    }
    for (key, value) in fields {
        if key == "properties" {
            if let Some(properties) = value.as_object() {
                for (name, field) in properties {
                    collect(field, owner, Some(name), roles);
                }
            }
        } else {
            match Position::Schema.child(key) {
                Some(Position::Schema) => collect(value, owner, None, roles),
                Some(Position::SchemaMap) => {
                    if let Some(entries) = value.as_object() {
                        for field in entries.values() {
                            collect(field, owner, None, roles);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
