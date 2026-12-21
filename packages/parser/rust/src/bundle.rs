use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};

use crate::archive::{Archive, archive_path};
use crate::sources::{Location, Sources};

mod direct;

const SCHEMAS: &str = "/components/schemas/";

pub fn bundle(path: &str) -> Result<Value> {
    let root = Path::new(path)
        .canonicalize()
        .with_context(|| format!("Cannot open {path}"))?;
    assemble(root, Sources::default())
}

pub fn bundle_archive(data: &[u8], root: &str) -> Result<Value> {
    let root = archive_path(Path::new(root))?;
    assemble(root, Sources::from_archive(Archive::open(data)?))
}

fn assemble(root: PathBuf, mut sources: Sources<'_>) -> Result<Value> {
    let mut document = sources.read_root(&root)?;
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
        expanding: HashSet::new(),
    };

    bundler.rewrite(&mut document, &root, Position::Document)?;
    while let Some((location, name)) = bundler.pending.pop_front() {
        let mut schema = bundler.sources.get(&location)?.clone();
        bundler.rewrite(&mut schema, &location.file, Position::Schema)?;
        document["components"]["schemas"][name] = schema;
    }
    Ok(document)
}

fn object() -> Value {
    Value::Object(Map::new())
}

struct Bundler<'a> {
    root: PathBuf,
    sources: Sources<'a>,
    names: HashSet<String>,
    components: HashMap<Location, String>,
    pending: VecDeque<(Location, String)>,
    expanding: HashSet<Location>,
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Document,
    Schema,
    SchemaMap,
    Usage,
}

impl Position {
    fn child(self, key: &str) -> Option<Self> {
        Some(match key {
            "example" | "examples" | "enum" | "const" => return None,
            "default" if self != Position::Document => return None,
            key if key.starts_with("x-") => return None,
            "schema" => Position::Usage,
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

impl Bundler<'_> {
    // Reserve the name before walking the schema so recursive references reuse it.
    fn component(&mut self, location: Location) -> String {
        if let Some(pointer) = self.components.get(&location) {
            return pointer.clone();
        }
        let base = location.name();
        let mut name = base.clone();
        let mut suffix = 2;
        while !self.names.insert(name.clone()) {
            name = format!("{base}_{suffix}");
            suffix += 1;
        }
        let pointer = format!("#{SCHEMAS}{name}");
        self.components.insert(location.clone(), pointer.clone());
        self.pending.push_back((location, name));
        pointer
    }

    fn schema_ref(
        &mut self,
        file: &Path,
        reference: &str,
        usage: Option<&mut Map<String, Value>>,
    ) -> Result<String> {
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
                    self.component(target.clone());
                }
                target = self.sources.resolve(&target.file, &next)?;
                continue;
            }

            if let Some(usage) = usage
                && !self.components.contains_key(&target)
            {
                for key in ["summary", "description"] {
                    if let Some(text) = schema.get(key) {
                        usage.entry(key).or_insert_with(|| text.clone());
                    }
                }
            }
            return Ok(self.component(target));
        }
    }

    fn rewrite(&mut self, node: &mut Value, file: &Path, kind: Position) -> Result<()> {
        if let Value::Array(values) = node {
            self.sources
                .preload(file, values.iter().filter_map(reference))?;
            for value in values {
                self.rewrite(value, file, kind)?;
            }
        }
        let Some(fields) = node.as_object_mut() else {
            return Ok(());
        };
        if kind == Position::SchemaMap {
            self.sources
                .preload(file, fields.values().filter_map(reference))?;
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
        let reference = fields["$ref"].as_str().context("Expected a string $ref")?;
        if file == self.root
            && reference.starts_with('#')
            && (kind == Position::Document || reference.starts_with("#/components/schemas/"))
        {
            self.sources.check_pointer(file, &reference[1..])?;
        } else if kind == Position::Document {
            let target = self.sources.resolve(file, reference)?;
            if target.file != self.root {
                fields.remove("$ref");
                self.rewrite_children(fields, file, kind)?;
                return self.inline(fields, target);
            }
            fields.insert("$ref".into(), Value::String(format!("#{}", target.pointer)));
        } else {
            let reference = reference.to_owned();
            let usage = (kind == Position::Usage).then_some(&mut *fields);
            let pointer = self.schema_ref(file, &reference, usage)?;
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
                    // The original bundler attaches the schema description at the shortest use site.
                    let paths = child.as_object_mut().context("Expected a paths object")?;
                    let mut paths: Vec<_> = paths.iter_mut().collect();
                    paths.sort_by_key(|(name, _)| name.len());
                    self.sources
                        .preload(file, paths.iter().filter_map(|(_, path)| reference(path)))?;
                    for (_, path) in paths {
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
        self.sources.preload(
            file,
            mapping
                .values()
                .filter_map(Value::as_str)
                .filter(|s| is_mapping_file(s)),
        )?;
        for value in mapping.values_mut() {
            let reference = value
                .as_str()
                .context("Expected a string discriminator mapping")?;
            if is_mapping_file(reference) {
                *value = Value::String(self.schema_ref(file, reference, None)?);
            }
        }
        Ok(())
    }
}

fn reference(value: &Value) -> Option<&str> {
    value.get("$ref")?.as_str()
}

fn is_mapping_file(reference: &str) -> bool {
    let path = reference.split('#').next().unwrap_or_default();
    path.ends_with(".yaml") || path.ends_with(".yml") || path.ends_with(".json")
}
