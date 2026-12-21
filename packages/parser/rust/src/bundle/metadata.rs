use std::collections::{HashMap, VecDeque};

use anyhow::Result;
use serde_json::{Map, Value};

use super::{Location, Position, Sources, schema_name};

// The JS bundler expands one reference per external schema. Its summary and
// description survive at that site even after the schema is moved to components.
pub(super) fn attach(
    document: &mut Value,
    pending: &VecDeque<(Location, String)>,
    sources: &mut Sources<'_>,
) -> Result<()> {
    let mut sites = HashMap::new();
    collect(document, Position::Document, 0, 0, &mut sites);
    for (location, name) in pending {
        let Some((_, fields)) = sites.remove(name) else {
            continue;
        };
        let schema = sources.get(location)?;
        for key in ["summary", "description"] {
            if let Some(text) = schema.get(key).filter(|v| v.is_string()) {
                fields.entry(key).or_insert_with(|| text.clone());
            }
        }
    }
    Ok(())
}

type Rank = (bool, usize, usize);
type Sites<'a> = HashMap<String, (Rank, &'a mut Map<String, Value>)>;

fn collect<'a>(
    node: &'a mut Value,
    kind: Position,
    depth: usize,
    length: usize,
    sites: &mut Sites<'a>,
) {
    if let Value::Array(values) = node {
        for (i, value) in values.iter_mut().enumerate() {
            collect(
                value,
                kind,
                depth + 1,
                length + i.checked_ilog10().unwrap_or(0) as usize + 1,
                sites,
            );
        }
        return;
    }
    let Some(fields) = node.as_object_mut() else {
        return;
    };
    if kind == Position::Schema
        && let Some(name) = fields
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(schema_name)
    {
        // Prefer unmodified references, then the shallowest, shortest JSON pointer.
        let rank = (fields.len() > 1, depth, length);
        if sites.get(name).is_none_or(|(current, _)| rank < *current) {
            sites.insert(name.to_owned(), (rank, fields));
        }
        return;
    }
    // Equal-ranked references keep the first site visited by the JS parser.
    // Sort only this traversal, leaving the document and its display order intact.
    let mut children: Vec<_> = fields
        .iter_mut()
        .filter(|(_, value)| value.is_object() || value.is_array())
        .collect();
    children.sort_by_key(|(key, _)| match key.as_str() {
        "definitions" | "$defs" => 0,
        _ => key.encode_utf16().count() + 1,
    });
    for (key, value) in children {
        let position = match kind {
            Position::SchemaMap => Position::Schema,
            Position::Document if key == "schemas" => continue,
            _ => match kind.child(key) {
                Some(position) => position,
                None => continue,
            },
        };
        let width = key.encode_utf16().count() + key.matches(['~', '/']).count();
        collect(value, position, depth + 1, length + width, sites);
    }
}
