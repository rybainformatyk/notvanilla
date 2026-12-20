//! Punkty przywracania: stan modów sprzed każdej zmiany.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::error::{Error, IoContext, Result};
use crate::state::State;
use crate::store;

/// Tyle ostatnich zmian da się cofnąć. Każda może trzymać na dysku usunięte pliki.
const LIMIT: usize = 12;
const DIR: &str = "history";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestorePoint {
    /// Niepowtarzalny numer; rośnie z czasem.
    pub id: u64,
    /// Czas zmiany w sekundach uniksowych.
    pub at: u64,
    /// Zmiana, przed którą zapisano ten stan.
    pub action: String,
    state: State,
}

impl RestorePoint {
    /// Nazwy modów, które były wtedy włączone.
    pub fn enabled(&self) -> Vec<&str> {
        let mods = self.state.mods.values().filter(|m| m.enabled);
        mods.map(|m| m.name.as_str()).collect()
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Nazwa cofnięcia. Cofanie w tę i z powrotem nie wydłuża jej w nieskończoność.
fn undone(action: &str) -> String {
    const UNDO: &str = "Cofnięcie: ";
    const REDO: &str = "Ponowienie: ";
    if let Some(original) = action.strip_prefix(UNDO) {
        format!("{REDO}{original}")
    } else {
        format!("{UNDO}{}", action.strip_prefix(REDO).unwrap_or(action))
    }
}

impl Engine {
    /// Stany, do których można wrócić, od najnowszego.
    pub fn history(&self) -> Vec<RestorePoint> {
        let entries = fs::read_dir(self.meta.join(DIR)).into_iter().flatten();
        let mut points: Vec<RestorePoint> = entries
            .flatten()
            // Uszkodzony wpis nie może blokować pozostałych.
            .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path()).ok()?).ok())
            .collect();
        points.sort_by_key(|point| std::cmp::Reverse(point.id));
        points
    }

    /// Zapisuje obecny stan, zanim zmieni go `action`. Zwraca numer wpisu.
    pub(crate) fn remember(&self, action: &str) -> Result<u64> {
        let dir = self.meta.join(DIR);
        fs::create_dir_all(&dir).context(|| format!("tworzenie {}", dir.display()))?;
        let points = self.history();
        let id = points.first().map_or(1, |last| last.id + 1);
        let point = RestorePoint {
            id,
            at: now(),
            action: action.to_owned(),
            state: self.state.clone(),
        };
        let bytes = serde_json::to_vec(&point).map_err(|e| Error::State(e.to_string()))?;
        store::write_atomic(&dir, &dir.join(format!("{id}.json")), &bytes)?;
        for old in points.iter().skip(LIMIT - 1) {
            self.forget_point(old.id);
        }
        Ok(id)
    }

    pub(crate) fn forget_point(&self, id: u64) {
        // Zbędny wpis kosztuje tylko miejsce na dysku.
        let _ = fs::remove_file(self.meta.join(DIR).join(format!("{id}.json")));
    }

    /// Wraca do stanu z punktu przywracania. To też jest zmiana, którą da się cofnąć.
    pub fn restore(&mut self, id: u64) -> Result<()> {
        let point = self.history().into_iter().find(|point| point.id == id);
        let Some(point) = point else {
            return Err(Error::State("nie ma już tego punktu przywracania".into()));
        };
        self.absorb_changes(&self.state.files.keys().cloned().collect())?;
        let mut next = point.state;
        next.game_build.clone_from(&self.state.game_build);
        next.hunt = None;
        next.archives.clone_from(&self.state.archives);
        let dirs = self.state.created_dirs.iter().cloned();
        next.created_dirs.extend(dirs);
        for (key, record) in &mut next.files {
            if record.archive.is_some() {
                continue;
            }
            // Gra mogła się od tego czasu zaktualizować, więc oryginały bierzemy dzisiejsze.
            record.original = match self.state.files.get(key) {
                Some(current) => current.original.clone(),
                None => {
                    for dir in record.path.parents() {
                        if !dir.to_path(&self.root).exists() {
                            next.created_dirs.insert(dir);
                        }
                    }
                    let on_disk = record.path.to_path(&self.root);
                    let exists = on_disk.is_file();
                    exists.then(|| self.store.put_file(&on_disk)).transpose()?
                }
            };
        }
        self.commit(next, &undone(&point.action))
    }

    /// Zapomina wszystkie punkty przywracania i zwalnia zajęte przez nie miejsce.
    pub fn clear_history(&mut self) {
        for point in self.history() {
            self.forget_point(point.id);
        }
        self.sweep();
    }
}
