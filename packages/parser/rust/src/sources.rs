use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use percent_encoding::percent_decode_str;
use rayon::prelude::*;
use serde_json::Value;

use crate::archive::{Archive, archive_path};
use crate::diagnostics::{Diagnostic, ParseFile, at_reference};

// Dispatching small groups cost more than reading them in the caller.
const MIN_BATCH: usize = 32;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Location {
    pub file: PathBuf,
    pub pointer: String,
}

impl Location {
    pub fn name(&self) -> String {
        let name = self
            .pointer
            .rsplit('/')
            .next()
            .filter(|part| !part.is_empty())
            .or_else(|| self.file.file_stem()?.to_str())
            .unwrap_or("Schema");
        component_name(name)
    }
}

/// Normalize a file stem or pointer token using the OpenAPI component key rules.
/// Distinct sources with this base name receive numeric suffixes during bundling.
pub fn component_name(name: &str) -> String {
    name.replace(
        |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.'),
        "-",
    )
}

#[derive(Default)]
pub struct Sources<'a> {
    pub documents: HashMap<PathBuf, Value>,
    pub archive: Option<Archive<'a>>,
    pub errors: Vec<Diagnostic>,
}

impl<'a> Sources<'a> {
    pub fn from_archive(archive: Archive<'a>) -> Self {
        Self {
            documents: HashMap::new(),
            archive: Some(archive),
            errors: Vec::new(),
        }
    }

    pub fn read_root(&mut self, root: &Path) -> Result<Value> {
        let Some(archive) = &self.archive else {
            return read_document(root, None);
        };
        let files: Vec<_> = archive.documents_under(root).collect();
        if files.len() < MIN_BATCH || rayon::current_num_threads() == 1 {
            return read_document(root, Some(archive));
        }

        // A ZIP may contain unrelated documents. Only report errors for referenced files.
        let (document, parsed) = rayon::join(
            || read_document(root, Some(archive)),
            || {
                files
                    .into_par_iter()
                    .filter_map(|path| {
                        let value = read_document(path, Some(archive)).ok()?;
                        Some((path.clone(), value))
                    })
                    .collect()
            },
        );
        self.documents = parsed;
        document
    }

    pub(crate) fn location(&self, source: &Path, reference: &str) -> Result<Location> {
        let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        let file = if file.is_empty() {
            source.to_owned()
        } else {
            let path = reference_path(source, file)?;
            if self.archive.is_some() {
                archive_path(&path)?
            } else if self.documents.contains_key(&path) {
                path
            } else {
                path.canonicalize().with_context(|| {
                    format!("Cannot resolve {reference} from {}", source.display())
                })?
            }
        };
        let pointer = percent_decode_str(pointer).decode_utf8()?.into_owned();
        ensure!(
            pointer.is_empty() || pointer.starts_with('/'),
            "Unsupported fragment in {reference}"
        );
        Ok(Location { file, pointer })
    }

    pub fn is_mapping_file(reference: &str) -> bool {
        let file = reference.split('#').next().unwrap_or_default();
        !file.starts_with('/')
            && !file.contains(':')
            && (file.ends_with(".yaml") || file.ends_with(".yml") || file.ends_with(".json"))
    }

    // Node loads mapping-only schemas after bundling. Missing or unparseable
    // external schema files leave the original reference in the document.
    pub fn available_schema(&mut self, source: &Path, reference: &str) -> Result<bool> {
        if !Self::is_mapping_file(reference) {
            return Ok(true);
        }
        let path = match self.location(source, reference) {
            Ok(target) => target.file,
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if self
            .archive
            .as_ref()
            .is_some_and(|archive| !archive.contains(&path))
        {
            let mut issue = Diagnostic::new(
                "REF_NOT_FOUND",
                format!("File not found in ZIP: {}", path.display()),
                Some(source),
            );
            issue.reference = Some(reference.to_owned());
            self.errors.push(issue);
            return Ok(false);
        }
        match self.document(&path) {
            Ok(value) if value.is_object() || value.is_boolean() => Ok(true),
            Ok(_) => {
                self.errors.push(Diagnostic::new(
                    "INVALID_SCHEMA",
                    format!("Invalid schema at {reference}"),
                    Some(&path),
                ));
                Ok(false)
            }
            Err(error) if error.is::<ayaml::Error>() || error.is::<serde_json::Error>() => {
                if let Some(archive) = &self.archive {
                    self.errors
                        .push(Diagnostic::from_error(&error, &path, archive));
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub fn document(&mut self, file: &Path) -> Result<&Value> {
        let entry = match self.documents.entry(file.to_owned()) {
            Entry::Occupied(entry) => return Ok(entry.into_mut()),
            Entry::Vacant(entry) => entry,
        };
        Ok(entry.insert(read_document(file, self.archive.as_ref())?))
    }

    pub fn preload<'r>(&mut self, source: &Path, references: impl Iterator<Item = &'r str>) {
        if references.size_hint().1.is_some_and(|n| n < MIN_BATCH)
            || rayon::current_num_threads() == 1
        {
            return;
        }
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for reference in references {
            if reference.starts_with('#') {
                continue;
            }
            // Speculative reads must not decide whether a reference is required.
            let Ok(Location { file, .. }) = self.location(source, reference) else {
                continue;
            };
            if !self.documents.contains_key(&file) && seen.insert(file.clone()) {
                files.push(file);
            }
        }
        if files.len() < MIN_BATCH {
            return;
        }

        let documents: Vec<_> = files
            .into_par_iter()
            .filter_map(|file| {
                let value = read_document(&file, self.archive.as_ref()).ok()?;
                Some((file, value))
            })
            .collect();
        self.documents.extend(documents);
    }

    pub fn check_pointer(&self, file: &Path, pointer: &str) -> Result<()> {
        let decoded = percent_decode_str(pointer).decode_utf8()?;
        ensure!(
            self.documents[file].pointer(&decoded).is_some(),
            "Missing pointer #{pointer}"
        );
        Ok(())
    }

    pub fn get(&mut self, location: &Location) -> Result<&Value> {
        self.document(&location.file)?
            .pointer(&location.pointer)
            .with_context(|| {
                format!(
                    "Missing pointer {}#{}",
                    location.file.display(),
                    location.pointer
                )
            })
    }

    // A pointer can cross a file boundary before its last token, e.g. schema/properties/owner.
    pub fn resolve(&mut self, source: &Path, reference: &str) -> Result<Location> {
        self.resolve_target(source, reference)
            .map_err(|error| at_reference(error, source, reference))
    }

    fn resolve_target(&mut self, source: &Path, reference: &str) -> Result<Location> {
        let mut target = self.location(source, reference)?;
        let mut redirect: Option<(PathBuf, String)> = None;
        let mut visited = HashSet::new();
        loop {
            let document = self
                .document(&target.file)
                .map_err(|error| match &redirect {
                    Some((source, value)) => at_reference(error, source, value),
                    None => error,
                })?;
            if document.pointer(&target.pointer).is_some() {
                return Ok(target);
            }
            let (prefix, next) = target
                .pointer
                .match_indices('/')
                .rev()
                .find_map(|(i, _)| {
                    let node = document.pointer(&target.pointer[..i])?;
                    Some((i, node.get("$ref")?.as_str()?.to_owned()))
                })
                .with_context(|| {
                    format!(
                        "Missing pointer {}#{}",
                        target.file.display(),
                        target.pointer
                    )
                })?;
            ensure!(
                visited.insert((target.file.clone(), target.pointer[..prefix].to_owned())),
                "Circular pointer: {reference}"
            );
            let mut redirected = self.location(&target.file, &next)?;
            redirected.pointer.push_str(&target.pointer[prefix..]);
            redirect = Some((target.file, next));
            target = redirected;
        }
    }
}

fn reference_path(source: &Path, file: &str) -> Result<PathBuf> {
    ensure!(
        !file.contains(':'),
        "Only local references are supported: {file}"
    );
    Ok(source.with_file_name(percent_decode_str(file).decode_utf8()?.as_ref()))
}

fn read_document(file: &Path, archive: Option<&Archive<'_>>) -> Result<Value> {
    if let Some(archive) = archive {
        let (index, data) = archive.read(file)?;
        let document = parse_document(file, data)?;
        if let Some(visit) = archive.visitor {
            visit(index, file, &document);
        }
        return Ok(document);
    }
    let data = fs::read(file).with_context(|| format!("Cannot read {}", file.display()))?;
    parse_document(file, data)
}

fn parse_document(file: &Path, data: Vec<u8>) -> Result<Value> {
    match file.extension().and_then(|ext| ext.to_str()) {
        Some("json") => serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data))
            .with_context(|| ParseFile(file.to_owned(), "JSON")),
        Some("yaml" | "yml") => {
            // js-yaml supplies the final line break for block scalars at EOF.
            let mut data = data;
            if !data.ends_with(b"\n") && !data.ends_with(b"\r") {
                data.push(b'\n');
            }
            ayaml::from_slice(&data).with_context(|| ParseFile(file.to_owned(), "YAML"))
        }
        _ => bail!("Expected YAML or JSON, got {}", file.display()),
    }
}
