//! Ustawienia zainstalowanych modów, które można zmieniać w programie.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use crate::engine::{Engine, extension};
use crate::error::{Error, IoContext, Result};
use crate::ini::Document;
use crate::relpath::RelPath;
use crate::store;

const EXTENSIONS: [&str; 3] = ["ini", "cfg", "conf"];
/// Pliki z kodem, obok których mody trzymają ustawienia o tej samej nazwie.
const CODE: [&str; 5] = ["asi", "dll", "cs", "vb", "lua"];
const MAX_SIZE: u64 = 1024 * 1024;

/// Plik ustawień leżący teraz w grze.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: RelPath,
    pub mod_id: String,
}

impl Engine {
    /// Pliki ustawień działających modów, także te, które mod założył sam obok wtyczki.
    pub fn config_files(&self) -> Vec<ConfigFile> {
        let mut found = BTreeMap::new();
        for record in self.state.files.values().filter(|r| r.archive.is_none()) {
            let Some(index) = self.state.active_layer(record) else {
                continue;
            };
            let path = match extension(&record.path).as_str() {
                ext if CODE.contains(&ext) => {
                    let name = record.path.as_str();
                    let stem = &name[..name.len() - ext.len() - 1];
                    RelPath::parse(&format!("{stem}.ini")).ok()
                }
                ext if EXTENSIONS.contains(&ext) => Some(record.path.clone()),
                _ => None,
            };
            if let Some(path) = path
                && path.to_path(&self.root).is_file()
            {
                let key = path.key();
                let mod_id = record.layers[index].mod_id.clone();
                found.entry(key).or_insert(ConfigFile { path, mod_id });
            }
        }
        found.into_values().collect()
    }

    fn check_config(&self, path: &RelPath) -> Result<()> {
        if self.config_files().iter().any(|f| f.path == *path) {
            Ok(())
        } else {
            let text = format!("{path} nie jest ustawieniami żadnego włączonego moda");
            Err(Error::State(text))
        }
    }

    pub fn read_config(&self, path: &RelPath) -> Result<Document> {
        self.check_config(path)?;
        let file = path.to_path(&self.root);
        if fs::metadata(&file).map_or(0, |m| m.len()) > MAX_SIZE {
            return Err(Error::State(format!("{path} jest za duży do edycji")));
        }
        let bytes = fs::read(&file).context(|| format!("odczyt {path}"))?;
        Ok(Document::parse(&bytes))
    }

    /// Zapisuje ustawienia. Poprzednie da się przywrócić z historii.
    pub fn save_config(&mut self, path: &RelPath, document: &Document) -> Result<()> {
        self.check_config(path)?;
        let Some(bytes) = document.to_bytes() else {
            return Err(Error::State(
                "ten plik nie obsługuje użytych znaków; wpisz tekst bez polskich liter".into(),
            ));
        };
        let keys = BTreeSet::from([path.key()]);
        self.absorb_changes(&keys)?;
        if self.state.files.contains_key(&path.key()) {
            self.remember(&format!("Zmiana ustawień: {}", path.file_name()))?;
        }
        let target = path.to_path(&self.root);
        let dir = target.parent().unwrap_or(&self.root);
        store::write_atomic(dir, &target, &bytes)?;
        self.absorb_changes(&keys)
    }
}
