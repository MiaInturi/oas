use std::{
    fmt,
    path::{Path, PathBuf},
};

use anyhow::Error;
use ayaml::{ColumnEncoding, LineIndex, SpannedNode, SpannedTree};
use serde::Serialize;

use crate::{DiagnosticReason as Reason, archive::Archive};

/// Paths are relative to the ZIP root. Lines and columns start at one.
#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    /// Language-independent cause for formatting the message in another locale.
    #[serde(skip)]
    pub reason: Reason,
    pub message: String,
    #[serde(rename = "filePath", skip_serializing_if = "Option::is_none")]
    pub file_path: Option<PathBuf>,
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
    reference_error(Reason::ExpectedRefString.into(), source, None)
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
    pub(crate) fn new(code: &'static str, reason: Reason, file_path: Option<&Path>) -> Self {
        let message = reason.to_string();
        Self::with_message(code, reason, message, file_path)
    }

    fn with_message(
        code: &'static str,
        reason: Reason,
        message: String,
        file_path: Option<&Path>,
    ) -> Self {
        Self {
            code,
            message,
            reason,
            file_path: file_path.map(Path::to_owned),
            reference: None,
            pointer: None,
            line: None,
            column: None,
        }
    }

    pub(crate) fn archive_error(error: &Error) -> Self {
        let reason = error
            .downcast_ref::<Reason>()
            .cloned()
            .unwrap_or(Reason::InvalidArchive);
        Self::with_message("INVALID_ARCHIVE", reason, error.to_string(), None)
    }

    pub(crate) fn from_error(error: &Error, root: &Path, archive: &Archive<'_>) -> Self {
        if let Some(ParseFile(file, _)) = error.downcast_ref::<ParseFile>() {
            let message = format!("{error:#}");
            if let Some(json) = error.downcast_ref::<serde_json::Error>() {
                let reason = Reason::Json {
                    unexpected_eof: json.is_eof(),
                };
                let mut issue = Self::with_message("INVALID_JSON", reason, message, Some(file));
                issue.line = Some(json.line()).filter(|&n| n > 0);
                issue.column = Some(json.column()).filter(|&n| n > 0);
                return issue;
            }
            if let Some(yaml) = error.downcast_ref::<ayaml::Error>() {
                let mut issue = Self::with_message(
                    "INVALID_YAML",
                    Reason::Yaml(yaml.code()),
                    message,
                    Some(file),
                );
                if let Some(position) = yaml.location() {
                    issue.line = Some(position.line());
                    issue.column = Some(position.column());
                }
                return issue;
            }
        }

        let reason = error
            .downcast_ref::<Reason>()
            .cloned()
            .unwrap_or(Reason::Other);
        let site = error.downcast_ref::<Reference>();
        let code = match (site.is_some(), &reason) {
            (true, Reason::MissingFile(_)) => "REF_NOT_FOUND",
            (true, _) => "INVALID_REF",
            (false, Reason::MissingFile(_)) => "FILE_NOT_FOUND",
            (false, _) => "BUNDLE_ERROR",
        };
        let file = site.map_or(root, |site| site.file.as_path());
        let mut issue = Self::with_message(code, reason, error.to_string(), Some(file));
        if let Some(site) = site {
            issue.reference = site.value.clone();
            if let Some(position) = reference_position(archive, site) {
                issue.line = Some(position.line + 1);
                issue.column = Some(position.column + 1);
            }
        }
        issue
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
