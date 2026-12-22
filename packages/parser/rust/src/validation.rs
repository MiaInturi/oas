use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use serde_json::Value;

use crate::{Diagnostic, sources::Sources};

/// Keep only the original path references. Both assembly paths replace these
/// with inline operations, so the resulting JSON alone cannot identify the file.
pub(crate) fn path_refs(document: &Value) -> HashMap<String, String> {
    let Some(paths) = document["paths"].as_object() else {
        return HashMap::new();
    };
    paths
        .iter()
        .filter_map(|(path, item)| Some((path.clone(), item["$ref"].as_str()?.to_owned())))
        .collect()
}

// Focused authoring checks, not a full OpenAPI meta-schema validator.
pub(crate) fn validate(
    document: &Value,
    root: &Path,
    refs: &HashMap<String, String>,
    sources: &mut Sources<'_>,
) {
    for key in ["title", "version"] {
        if !document["info"][key].is_string() {
            sources.errors.push(Diagnostic::new(
                "INVALID_INFO",
                format!("Expected a string at info.{key}"),
                Some(root),
            ));
        }
    }

    let v30 = document["openapi"]
        .as_str()
        .is_some_and(|version| version.starts_with("3.0."));
    let Some(paths) = document["paths"].as_object() else {
        if v30 {
            sources.errors.push(Diagnostic::new(
                "INVALID_PATHS",
                "Expected a paths object".into(),
                Some(root),
            ));
        }
        return;
    };
    let mut ids = HashSet::new();
    for (path, item) in paths {
        if !path.starts_with('/') {
            continue;
        }
        let Some(fields) = item.as_object() else {
            continue;
        };
        for (method, operation) in fields {
            if !matches!(
                method.as_str(),
                "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
            ) {
                continue;
            }
            let mut issue = |code, reason: &str| {
                let target = refs
                    .get(path)
                    .and_then(|reference| sources.location(root, reference).ok());
                let file = target
                    .as_ref()
                    .map_or(root, |location| location.file.as_path());
                let mut error =
                    Diagnostic::new(code, format!("{method} {path}: {reason}"), Some(file));
                let escaped = path.replace('~', "~0").replace('/', "~1");
                error.pointer = Some(format!("/paths/{escaped}/{method}"));
                sources.errors.push(error);
            };
            if !operation.is_object() {
                issue("INVALID_OPERATION", "Expected an operation object");
                continue;
            }
            if let Some(id) = operation.get("operationId") {
                match id.as_str() {
                    None => issue("INVALID_OPERATION_ID", "Expected a string operationId"),
                    Some(id) if !ids.insert(id) => issue(
                        "DUPLICATE_OPERATION_ID",
                        &format!("Duplicate operationId {id}"),
                    ),
                    _ => {}
                }
            }
            if (v30 || operation.get("responses").is_some()) && !operation["responses"].is_object()
            {
                issue("INVALID_RESPONSES", "Expected a responses object");
            }
        }
    }
}
