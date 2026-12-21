use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use rayon::prelude::*;
use serde_json::{Map, Value};

use super::{Position, reference};

// Only move complete path items when every reference is a direct link to a root schema.
// Until all checks pass the original documents must stay intact for the general resolver.
pub(super) fn assemble(
    root: &Path,
    document: &mut Map<String, Value>,
    parts: &mut HashMap<PathBuf, Value>,
) -> Option<()> {
    let schemas: HashSet<_> = document
        .get("components")?
        .get("schemas")?
        .as_object()?
        .keys()
        .cloned()
        .collect();
    let mut slots = HashMap::new();
    let mut local = Vec::new();
    for (key, value) in document {
        if key == "paths" {
            for item in value.as_object_mut()?.values_mut() {
                if let Some(file) = reference(item) {
                    if item.as_object()?.len() != 1
                        || file.contains(['#', '%', ':', '\\'])
                        || Path::new(file).is_absolute()
                    {
                        return None;
                    }
                    if slots.insert(root.with_file_name(file), item).is_some() {
                        return None;
                    }
                } else {
                    collect(item, Position::Document, &mut local)?;
                }
            }
        } else if let Some(kind) = Position::Document.child(key) {
            if matches!(key.as_str(), "$ref" | "discriminator") {
                return None;
            }
            collect(value, kind, &mut local)?;
        }
    }
    for link in local {
        validate(link, &schemas)?;
    }
    if slots.is_empty() {
        return Some(());
    }

    let root_name = root.file_name()?.to_str()?;
    if root_name.contains(['#', '%', ':']) {
        return None;
    }
    let mut jobs = Vec::with_capacity(slots.len());
    for (file, value) in parts {
        if let Some(slot) = slots.remove(file) {
            let depth = file
                .parent()?
                .strip_prefix(root.parent()?)
                .ok()?
                .components()
                .count();
            jobs.push((slot, value, depth));
        }
    }
    if !slots.is_empty() {
        return None;
    }

    let links = jobs
        .par_iter_mut()
        .map(|(_, item, depth)| {
            if !item.is_object() || item.get("$ref").is_some() {
                return None;
            }
            let mut links = Vec::new();
            collect(item, Position::Document, &mut links)?;
            for link in &links {
                let mut relative = link.as_str();
                for _ in 0..*depth {
                    relative = relative.strip_prefix("../")?;
                }
                validate(relative.strip_prefix(root_name)?, &schemas)?;
            }
            Some((links, *depth * "../".len() + root_name.len()))
        })
        .collect::<Option<Vec<_>>>()?;
    for (group, prefix_len) in links {
        for link in group {
            link.drain(..prefix_len);
        }
    }
    for (slot, item, _) in jobs {
        *slot = item.take();
    }
    Some(())
}

fn validate(link: &str, schemas: &HashSet<String>) -> Option<()> {
    let name = link.strip_prefix("#/components/schemas/")?;
    (!name.contains(['~', '%', '/']) && schemas.contains(name)).then_some(())
}

fn collect<'a>(node: &'a mut Value, kind: Position, links: &mut Vec<&'a mut String>) -> Option<()> {
    match node {
        Value::Array(values) => {
            for value in values {
                collect(value, kind, links)?;
            }
        }
        Value::Object(fields) => {
            for (key, child) in fields {
                if kind == Position::SchemaMap {
                    collect(child, Position::Schema, links)?;
                } else if key == "$ref" {
                    let Value::String(link) = child else {
                        return None;
                    };
                    links.push(link);
                } else if matches!(key.as_str(), "discriminator" | "paths") {
                    return None;
                } else if let Some(position) = kind.child(key) {
                    collect(child, position, links)?;
                }
            }
        }
        _ => {}
    }
    Some(())
}
