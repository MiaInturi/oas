use std::{
    fmt,
    path::{Path, PathBuf},
};

use anyhow::Error;
use ayaml::{ColumnEncoding, LineIndex, SpannedNode, SpannedTree};
use serde::Serialize;

use crate::archive::Archive;

/// Paths are relative to the ZIP root. Lines and columns start at one.
#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// JSON Pointer into the assembled document, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

// Typed contexts keep the original Display message for existing callers.
#[derive(Debug)]
pub(crate) struct ParseFile(pub PathBuf, pub &'static str);

impl fmt::Display for ParseFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid {} in {}", self.1, self.0.display())
    }
}

#[derive(Debug)]
pub(crate) struct MissingFile(pub PathBuf);

impl fmt::Display for MissingFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "File not found in ZIP: {}", self.0.display())
    }
}

#[derive(Debug)]
struct Reference {
    file: PathBuf,
    value: Option<String>,
    message: String,
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

pub(crate) fn at_reference(error: Error, source: &Path, value: &str) -> Error {
    reference_error(error, source, Some(value))
}

pub(crate) fn invalid_reference(source: &Path) -> Error {
    reference_error(anyhow::anyhow!("Expected a string $ref"), source, None)
}

fn reference_error(error: Error, source: &Path, value: Option<&str>) -> Error {
    if error.is::<Reference>() || error.is::<ParseFile>() {
        return error;
    }
    let site = Reference {
        file: source.to_owned(),
        value: value.map(str::to_owned),
        message: error.to_string(),
    };
    error.context(site)
}

impl Diagnostic {
    pub(crate) fn new(code: &'static str, message: String, file: Option<&Path>) -> Self {
        Self {
            code,
            message,
            file: file.map(Path::to_owned),
            reference: None,
            pointer: None,
            line: None,
            column: None,
        }
    }

    pub(crate) fn from_error(error: &Error, root: &Path, archive: &Archive<'_>) -> Self {
        if let Some(ParseFile(file, _)) = error.downcast_ref::<ParseFile>() {
            let mut issue = Self::new("INVALID_YAML", format!("{error:#}"), Some(file));
            if let Some(json) = error.downcast_ref::<serde_json::Error>() {
                issue.code = "INVALID_JSON";
                issue.line = Some(json.line()).filter(|&n| n > 0);
                issue.column = Some(json.column()).filter(|&n| n > 0);
            } else if let Some(position) = error
                .downcast_ref::<ayaml::Error>()
                .and_then(ayaml::Error::location)
            {
                issue.line = Some(position.line());
                issue.column = Some(position.column());
            }
            return issue;
        }

        let missing = error.is::<MissingFile>();
        if let Some(site) = error.downcast_ref::<Reference>() {
            let code = if missing {
                "REF_NOT_FOUND"
            } else {
                "INVALID_REF"
            };
            let mut issue = Self::new(code, error.to_string(), Some(&site.file));
            issue.reference = site.value.clone();
            if let Some(position) = reference_position(archive, site) {
                issue.line = Some(position.line + 1);
                issue.column = Some(position.column + 1);
            }
            return issue;
        }
        let code = if missing {
            "FILE_NOT_FOUND"
        } else {
            "BUNDLE_ERROR"
        };
        Self::new(code, error.to_string(), Some(root))
    }
}

// Reparse only the failing source. A matching comment or example string is
// insufficient evidence for a line number, as are multiple identical refs.
fn reference_position(archive: &Archive<'_>, site: &Reference) -> Option<ayaml::Position> {
    let reference = site.value.as_deref()?;
    let (_, bytes) = archive.read(&site.file).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let tree = SpannedTree::parse(text).ok()?;
    let mut offsets = Vec::new();
    find_refs(tree.document(0)?, reference, &mut offsets);
    let [offset] = offsets.as_slice() else {
        return None;
    };
    LineIndex::new(text)
        .to_position(*offset, ColumnEncoding::Scalar)
        .ok()
}

fn find_refs(node: &SpannedNode<'_>, reference: &str, offsets: &mut Vec<usize>) {
    if let Some(fields) = node.as_mapping() {
        for (key, value) in fields {
            if key.scalar_value() == Some("$ref") && value.scalar_value() == Some(reference) {
                offsets.push(value.span().start());
            }
            find_refs(value, reference, offsets);
        }
    } else if let Some(items) = node.as_sequence() {
        for item in items {
            find_refs(item, reference, offsets);
        }
    }
}
