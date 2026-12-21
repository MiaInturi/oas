use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use zip::ZipArchive;

type Visitor<'a> = &'a (dyn Fn(usize, &Path, &Value) + Sync);

const MAX_UNCOMPRESSED: u64 = 64 * 1024 * 1024;

pub struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    entries: HashMap<PathBuf, usize>,
    pub(super) visitor: Option<Visitor<'a>>,
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8], visitor: Option<Visitor<'a>>) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(data)).context("Invalid ZIP archive")?;
        ensure!(zip.len() <= 10_000, "Too many ZIP entries");
        let mut remaining = MAX_UNCOMPRESSED;
        let mut entries = HashMap::new();
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index)?;
            if entry.is_dir() {
                continue;
            }
            ensure!(entry.is_file(), "Unsupported ZIP entry: {}", entry.name());
            remaining = remaining
                .checked_sub(entry.size())
                .context("ZIP exceeds 64 MiB uncompressed")?;
            let path = archive_path(Path::new(entry.name()))?;
            ensure!(
                entries.insert(path, index).is_none(),
                "Duplicate ZIP path: {}",
                entry.name()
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
            .with_context(|| format!("File not found in ZIP: {}", path.display()))?;
        // Clones share the archive bytes and index, with a separate cursor for each reader.
        let mut zip = self.zip.clone();
        let entry = zip.by_index(*index)?;
        let size = entry.size();
        let mut data = Vec::with_capacity(size as usize);
        entry.take(size + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == size,
            "Invalid ZIP size for {}",
            path.display()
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
            _ => bail!("Invalid path inside ZIP: {}", path.display()),
        }
    }
    ensure!(!result.as_os_str().is_empty(), "Empty ZIP path");
    Ok(result)
}
