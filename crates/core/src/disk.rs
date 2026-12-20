//! Ile miejsca zajmują mody i rzeczy, które program odkłada na później.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::engine::Engine;
use crate::error::{IoContext, Result};
use crate::store::BlobId;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskUsage {
    /// Rozmiar plików każdego moda.
    pub mods: BTreeMap<String, u64>,
    /// Kopie oryginalnych plików gry.
    pub originals: u64,
    /// Pliki potrzebne już tylko do cofania zmian.
    pub history: u64,
    /// Zmienione przez użytkownika pliki odłożone przy usuwaniu modów.
    pub saved: u64,
}

impl Engine {
    pub fn disk_usage(&self) -> DiskUsage {
        let mut usage = DiskUsage::default();
        let size = |id: &BlobId| self.store.size(id);
        let mut originals = BTreeSet::new();
        for record in self.state.files.values() {
            originals.extend(&record.original);
            for layer in &record.layers {
                let blobs = BTreeSet::from([&layer.current, &layer.shipped]);
                let total: u64 = blobs.into_iter().map(size).sum();
                *usage.mods.entry(layer.mod_id.clone()).or_default() += total;
            }
        }
        usage.originals = originals.into_iter().map(size).sum();
        let history = self.history();
        let current = self.state.blobs();
        let old: BTreeSet<&BlobId> = history.iter().flat_map(|p| p.state().blobs()).collect();
        usage.history = old.difference(&current).map(|id| size(id)).sum();
        usage.saved = dir_size(&self.meta.join("saved"));
        usage
    }

    /// Usuwa kopie plików odłożone przy usuwaniu modów.
    pub fn clear_saved(&self) -> Result<()> {
        let dir = self.meta.join("saved");
        if dir.exists() {
            fs::remove_dir_all(&dir).context(|| format!("usuwanie {}", dir.display()))?;
        }
        Ok(())
    }
}

/// Rozmiar wszystkich plików w folderze; dowiązań nie liczy.
pub fn dir_size(dir: &Path) -> u64 {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some(if meta.is_dir() {
                dir_size(&entry.path())
            } else if meta.is_file() {
                meta.len()
            } else {
                0
            })
        })
        .sum()
}
