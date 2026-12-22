use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

use crate::archive::{Archive, archive_path};
use crate::diagnostics::{Diagnostic, at_reference, invalid_reference};
use crate::sources::{Location, Sources};
use crate::validation;

mod direct;
mod inline_properties;
mod metadata;
mod recursive;

const SCHEMAS: &str = "/components/schemas/";

pub fn bundle(path: &str) -> Result<Value> {
    let root = Path::new(path)
        .canonicalize()
        .with_context(|| format!("Cannot open {path}"))?;
    assemble(root, &mut Sources::default())
}

pub fn bundle_archive(data: &[u8], root: &str) -> Result<Value> {
    let root = archive_path(Path::new(root))?;
    assemble(root, &mut Sources::from_archive(Archive::open(data, None)?))
}

/// Visit each parsed ZIP source before rewriting references. The visitor receives
/// the ZIP entry index, normalized path and original document. Parsing may include
/// unreferenced files and may skip unused entries. Calls can run in parallel.
pub fn bundle_archive_with_sources(
    data: &[u8],
    root: &str,
    visit: impl Fn(usize, &Path, &Value) + Sync,
) -> Result<Value> {
    let root = archive_path(Path::new(root))?;
    assemble(
        root,
        &mut Sources::from_archive(Archive::open(data, Some(&visit))?),
    )
}

pub struct BundleReport {
    pub result: Result<Value>,
    pub errors: Vec<Diagnostic>,
}

/// Collect mapping and authoring diagnostics or the first fatal error. The result
/// retains the same document or error as bundle_archive_with_sources.
pub fn bundle_archive_with_diagnostics(
    data: &[u8],
    root: &str,
    visit: impl Fn(usize, &Path, &Value) + Sync,
) -> BundleReport {
    let open = archive_path(Path::new(root))
        .and_then(|path| Archive::open(data, Some(&visit)).map(|archive| (path, archive)));
    let (root, archive) = match open {
        Ok(input) => input,
        Err(error) => {
            return BundleReport {
                errors: vec![Diagnostic::new("INVALID_ARCHIVE", error.to_string(), None)],
                result: Err(error),
            };
        }
    };
    let mut sources = Sources::from_archive(archive);
    let result = sources.read_root(&root).and_then(|document| {
        let refs = validation::path_refs(&document);
        let schema = assemble_document(root.clone(), &mut sources, document)?;
        validation::validate(&schema, &root, &refs, &mut sources);
        Ok(schema)
    });
    if let Err(error) = &result {
        sources.errors.push(Diagnostic::from_error(
            error,
            &root,
            sources.archive.as_ref().unwrap(),
        ));
    }
    BundleReport {
        result,
        errors: sources.errors,
    }
}

fn assemble(root: PathBuf, sources: &mut Sources<'_>) -> Result<Value> {
    let document = sources.read_root(&root)?;
    assemble_document(root, sources, document)
}

fn assemble_document(
    root: PathBuf,
    sources: &mut Sources<'_>,
    mut document: Value,
) -> Result<Value> {
    let fields = document
        .as_object_mut()
        .context("Expected an OpenAPI object")?;
    ensure!(
        fields
            .get("openapi")
            .and_then(Value::as_str)
            .is_some_and(|version| version.starts_with("3.")),
        "Expected an OpenAPI 3 document"
    );

    if direct::assemble(&root, fields, &mut sources.documents).is_some() {
        return Ok(document);
    }

    sources
        .documents
        .insert(root.clone(), Value::Object(fields.clone()));
    let schemas = fields
        .entry("components")
        .or_insert_with(object)
        .as_object_mut()
        .context("Expected a components object")?
        .entry("schemas")
        .or_insert_with(object)
        .as_object()
        .context("Expected a schemas object")?;
    let mut bundler = Bundler {
        root: root.clone(),
        sources,
        names: schemas.keys().cloned().collect(),
        components: HashMap::new(),
        pending: VecDeque::new(),
        mapped: VecDeque::new(),
        origin: Origin::Required,
        expanding: HashSet::new(),
    };

    bundler.rewrite(&mut document, &root, Position::Document)?;
    if bundler.components.is_empty() {
        return Ok(document);
    }
    metadata::attach(&mut document, &bundler.pending, bundler.sources)?;
    // Swagger lists components in insertion order. Finish direct references and
    // their dependencies before models found only through discriminator mappings.
    bundler.add_schemas(&mut document)?;
    let first_mapped = document["components"]["schemas"]
        .as_object()
        .context("Expected a schemas object")?
        .len();
    bundler.origin = Origin::Mapping;
    while !bundler.mapped.is_empty() {
        std::mem::swap(&mut bundler.pending, &mut bundler.mapped);
        bundler.add_schemas(&mut document)?;
    }
    inline_properties::normalize(&mut document, &bundler.components);
    recursive::expose_roles(
        &mut document["components"]["schemas"],
        &bundler.components,
        first_mapped,
    );
    Ok(document)
}

fn object() -> Value {
    Value::Object(Map::new())
}

struct Bundler<'a, 'zip> {
    root: PathBuf,
    sources: &'a mut Sources<'zip>,
    names: HashSet<String>,
    components: HashMap<Location, String>,
    pending: VecDeque<(Location, String)>,
    mapped: VecDeque<(Location, String)>,
    origin: Origin,
    expanding: HashSet<Location>,
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Required,
    Mapping,
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Document,
    Schema,
    SchemaMap,
}

impl Position {
    fn child(self, key: &str) -> Option<Self> {
        Some(match key {
            "example" | "examples" | "enum" | "const" => return None,
            "default" if self != Position::Document => return None,
            key if key.starts_with("x-") => return None,
            "schema" => Position::Schema,
            "schemas" | "properties" | "patternProperties" | "dependentSchemas" | "$defs"
            | "definitions" => Position::SchemaMap,
            "items"
            | "allOf"
            | "anyOf"
            | "oneOf"
            | "not"
            | "additionalProperties"
            | "contains"
            | "prefixItems"
            | "if"
            | "then"
            | "else"
            | "propertyNames"
            | "unevaluatedItems"
            | "unevaluatedProperties" => Position::Schema,
            _ => Position::Document,
        })
    }
}

impl Bundler<'_, '_> {
    fn add_schemas(&mut self, document: &mut Value) -> Result<()> {
        while let Some((location, name)) = self.pending.pop_front() {
            let mut schema = self.sources.get(&location)?.clone();
            self.rewrite(&mut schema, &location.file, Position::Schema)?;
            document["components"]["schemas"][name] = schema;
        }
        Ok(())
    }

    // Reserve the name before walking the schema so recursive references reuse it.
    fn component(&mut self, location: Location, origin: Origin) -> Result<String> {
        if let Some(pointer) = self.components.get(&location) {
            // A real $ref takes precedence even if a mapping reserved this name first.
            if origin == Origin::Required
                && let Some(index) = self
                    .mapped
                    .iter()
                    .position(|(target, _)| target == &location)
                && let Some(entry) = self.mapped.remove(index)
            {
                self.pending.push_back(entry);
            }
            return Ok(pointer.clone());
        }
        let base = location.name();
        let mut name = base.clone();
        let mut suffix = 2;
        while !self.names.insert(name.clone()) {
            // add_schemas fills an existing import in place. Only a different
            // source or a declaration with its own fields needs a separate slot.
            if self.imports(&name, &location)? {
                break;
            }
            name = format!("{base}_{suffix}");
            suffix += 1;
        }
        let pointer = format!("#{SCHEMAS}{name}");
        self.components.insert(location.clone(), pointer.clone());
        self.pending.push_back((location, name));
        Ok(pointer)
    }

    fn imports(&mut self, name: &str, location: &Location) -> Result<bool> {
        let declaration = &self.sources.documents[&self.root]["components"]["schemas"][name];
        let Some(link) = reference(declaration) else {
            return Ok(false);
        };
        if declaration
            .as_object()
            .is_none_or(|fields| fields.len() != 1)
        {
            return Ok(false);
        }
        let link = link.to_owned();
        Ok(self.sources.resolve(&self.root, &link)? == *location)
    }

    fn schema_ref(&mut self, file: &Path, reference: &str, origin: Origin) -> Result<String> {
        if origin == Origin::Mapping && !self.sources.available_schema(file, reference)? {
            return Ok(reference.to_owned());
        }
        let mut target = self.sources.resolve(file, reference)?;
        let mut aliases = HashSet::new();
        loop {
            if target.file == self.root && target.pointer.starts_with(SCHEMAS) {
                return Ok(format!("#{}", target.pointer));
            }

            let schema = self.sources.get(&target)?;
            ensure!(
                schema.is_object() || schema.is_boolean(),
                "Invalid schema at {reference}"
            );
            if let Some(next) = schema.get("$ref").and_then(Value::as_str)
                && schema.as_object().is_some_and(|fields| {
                    fields
                        .keys()
                        .all(|key| matches!(key.as_str(), "$ref" | "description" | "summary"))
                })
            {
                let next = next.to_owned();
                ensure!(
                    aliases.insert(target.clone()),
                    "Circular schema alias: {reference}"
                );
                if target.pointer.is_empty() {
                    self.component(target.clone(), origin)?;
                }
                if origin == Origin::Mapping
                    && !self.sources.available_schema(&target.file, &next)?
                {
                    return self.component(target, origin);
                }
                target = self.sources.resolve(&target.file, &next)?;
                continue;
            }

            return self.component(target, origin);
        }
    }

    fn rewrite(&mut self, node: &mut Value, file: &Path, kind: Position) -> Result<()> {
        if let Value::Array(values) = node {
            self.sources
                .preload(file, values.iter().filter_map(reference));
            for value in values {
                self.rewrite(value, file, kind)?;
            }
        }
        let Some(fields) = node.as_object_mut() else {
            return Ok(());
        };
        if kind == Position::SchemaMap {
            self.sources
                .preload(file, fields.values().filter_map(reference));
            for schema in fields.values_mut() {
                self.rewrite(schema, file, Position::Schema)?;
            }
            return Ok(());
        }

        if fields.contains_key("$ref") {
            return self.rewrite_reference(fields, file, kind);
        }
        self.rewrite_children(fields, file, kind)
    }

    fn rewrite_reference(
        &mut self,
        fields: &mut Map<String, Value>,
        file: &Path,
        kind: Position,
    ) -> Result<()> {
        let reference = fields["$ref"]
            .as_str()
            .ok_or_else(|| invalid_reference(file))?;
        if file == self.root
            && reference.starts_with('#')
            && (kind == Position::Document || reference.starts_with("#/components/schemas/"))
        {
            self.sources
                .check_pointer(file, &reference[1..])
                .map_err(|error| at_reference(error, file, reference))?;
        } else if kind == Position::Document {
            let target = self.sources.resolve(file, reference)?;
            if target.file != self.root {
                let reference = fields.remove("$ref").unwrap();
                self.rewrite_children(fields, file, kind)?;
                return self
                    .inline(fields, target)
                    .map_err(|error| at_reference(error, file, reference.as_str().unwrap()));
            }
            fields.insert("$ref".into(), Value::String(format!("#{}", target.pointer)));
        } else {
            let pointer = self
                .schema_ref(file, reference, self.origin)
                .map_err(|error| at_reference(error, file, reference))?;
            fields.insert("$ref".into(), Value::String(pointer));
        }
        self.rewrite_children(fields, file, kind)
    }

    fn rewrite_children(
        &mut self,
        fields: &mut Map<String, Value>,
        file: &Path,
        kind: Position,
    ) -> Result<()> {
        for (key, child) in fields {
            match key.as_str() {
                "discriminator" => {
                    self.rewrite_mapping(child, file)?;
                }
                "paths" => {
                    let paths = child.as_object_mut().context("Expected a paths object")?;
                    // File discovery order decides which schema keeps an unsuffixed name.
                    self.sources
                        .preload(file, paths.values().filter_map(reference));
                    for path in paths.values_mut() {
                        self.rewrite(path, file, Position::Document)?;
                    }
                }
                _ => {
                    if let Some(position) = kind.child(key) {
                        self.rewrite(child, file, position)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn inline(&mut self, fields: &mut Map<String, Value>, target: Location) -> Result<()> {
        ensure!(
            self.expanding.len() < 64,
            "Too many nested non-schema references"
        );
        ensure!(
            self.expanding.insert(target.clone()),
            "Circular non-schema reference to {}",
            target.file.display()
        );
        let mut value = self.sources.get(&target)?.clone();
        // Older documents sometimes link a schema outside a schema slot, e.g.
        // directly on a parameter. Keep its file visible to documentation clients.
        if target.pointer.is_empty()
            && value.get("in").is_none()
            && matches!(
                value.get("type").and_then(Value::as_str),
                Some("string" | "number" | "integer" | "boolean" | "object" | "array")
            )
        {
            self.component(target.clone(), self.origin)?;
        }
        self.rewrite(&mut value, &target.file, Position::Document)?;
        self.expanding.remove(&target);
        let object = value
            .as_object_mut()
            .context("Expected an object at external reference")?;
        object.append(fields);
        std::mem::swap(fields, object);
        Ok(())
    }

    fn rewrite_mapping(&mut self, discriminator: &mut Value, file: &Path) -> Result<()> {
        let Some(mapping) = discriminator
            .get_mut("mapping")
            .and_then(Value::as_object_mut)
        else {
            return Ok(());
        };
        // A mapping can name a subtype whose file is absent. Keep its original string.
        let mut targets = Vec::new();
        for value in mapping.values_mut() {
            let Value::String(reference) = value else {
                bail!("Expected a string discriminator mapping");
            };
            if Sources::is_mapping_file(reference) {
                targets.push(reference);
            }
        }

        self.sources
            .preload(file, targets.iter().map(|s| s.as_str()));
        let start = self.pending.len();
        for reference in targets {
            *reference = self.schema_ref(file, reference, Origin::Mapping)?;
        }
        self.mapped.extend(self.pending.drain(start..));
        Ok(())
    }
}

fn schema_name(pointer: &str) -> Option<&str> {
    pointer.strip_prefix('#')?.strip_prefix(SCHEMAS)
}

fn reference(value: &Value) -> Option<&str> {
    value.get("$ref")?.as_str()
}
