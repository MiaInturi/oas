use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use zip::ZipArchive;

use crate::DiagnosticReason as Reason;

type Visitor<'a> = &'a (dyn Fn(usize, &Path, &Value) + Sync);

const MAX_UNCOMPRESSED: u64 = 64 * 1024 * 1024;

pub struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    entries: HashMap<PathBuf, usize>,
    pub(super) visitor: Option<Visitor<'a>>,
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8], visitor: Option<Visitor<'a>>) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(data)).context(Reason::InvalidArchive)?;
        ensure!(zip.len() <= 10_000, Reason::TooManyEntries);
        let mut remaining = MAX_UNCOMPRESSED;
        let mut entries = HashMap::new();
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index)?;
            if entry.is_dir() {
                continue;
            }
            ensure!(
                entry.is_file(),
                Reason::UnsupportedEntry(entry.name().to_owned())
            );
            remaining = remaining
                .checked_sub(entry.size())
                .context(Reason::ArchiveTooLarge)?;
            let path = archive_path(Path::new(entry.name()))?;
            ensure!(
                entries.insert(path, index).is_none(),
                Reason::DuplicatePath(entry.name().to_owned())
            );
        }
        Ok(Self {
            zip,
            entries,
            visitor,
        })
    }

    pub fn documents_under(&self, root: &Path) -> impl Iterator<Item = &PathBuf> {
        let folder = root.parent().unwrap_or(Path::new(""));
        self.entries.keys().filter(move |path| {
            path.as_path() != root
                && path.starts_with(folder)
                && matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("yaml" | "yml" | "json")
                )
        })
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    pub fn read(&self, path: &Path) -> Result<(usize, Vec<u8>)> {
        let index = self
            .entries
            .get(path)
            .with_context(|| Reason::MissingFile(path.to_owned()))?;
        // Clones share the archive bytes and index, with a separate cursor for each reader.
        let mut zip = self.zip.clone();
        let entry = zip.by_index(*index)?;
        let size = entry.size();
        let mut data = Vec::with_capacity(size as usize);
        entry.take(size + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == size,
            Reason::InvalidEntrySize(path.to_owned())
        );
        Ok((*index, data))
    }
}

pub fn archive_path(path: &Path) -> Result<PathBuf> {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => result.push(name),
            Component::CurDir => (),
            Component::ParentDir if result.pop() => (),
            _ => bail!(Reason::InvalidPath(path.to_owned())),
        }
    }
    ensure!(!result.as_os_str().is_empty(), Reason::EmptyPath);
    Ok(result)
}
