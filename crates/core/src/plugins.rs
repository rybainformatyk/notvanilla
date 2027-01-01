//! Pliki gry poza modami, od których zależy ich działanie: lista wtyczek (`plugins.txt`),
//! ustawienia INI i kopie plików potrzebne loaderom.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::engine::{Engine, extension};
use crate::error::{IoContext, Result};
use crate::profile::Setting;
use crate::relpath::RelPath;
use crate::state::State;
use crate::store;

/// Plik tekstowy gry. Starsze gry nie używają UTF-8, a obcych znaków nie wolno zepsuć.
pub(crate) struct TextFile {
    pub(crate) lines: Vec<String>,
    /// Bajty niebędące UTF-8, czytane jeden do jednego.
    raw: bool,
}

impl TextFile {
    /// Brak pliku to pusta lista, a `None` to plik, którego nie umiemy bezpiecznie zmienić.
    pub(crate) fn read(path: &Path) -> Option<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(_) => return None,
        };
        // Bajty zerowe oznaczają UTF-16 albo plik binarny.
        if bytes.contains(&0) {
            return None;
        }
        let (text, raw) = match String::from_utf8(bytes) {
            Ok(text) => (text, false),
            Err(error) => (
                error.as_bytes().iter().copied().map(char::from).collect(),
                true,
            ),
        };
        Some(Self {
            lines: text.lines().map(str::to_owned).collect(),
            raw,
        })
    }

    pub(crate) fn write(&self, path: &Path, fallback: &Path) -> Result<()> {
        let text: String = self.lines.iter().map(|l| format!("{l}\r\n")).collect();
        let bytes = if self.raw {
            text.chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect()
        } else {
            text.into_bytes()
        };
        let dir = path.parent().unwrap_or(fallback);
        fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
        store::write_atomic(dir, path, &bytes)
    }

    /// Ustawia wartość klucza; `false`, gdy już taka jest.
    fn set(&mut self, setting: &Setting) -> bool {
        let wanted = setting.entry();
        let header = setting.section.as_ref().map(|name| format!("[{name}]"));
        let start = match &header {
            None => 0,
            Some(header) => {
                let found = self
                    .lines
                    .iter()
                    .position(|line| line.trim().eq_ignore_ascii_case(header));
                match found {
                    Some(index) => index + 1,
                    None => {
                        self.lines.extend([header.clone(), wanted]);
                        return true;
                    }
                }
            }
        };
        let end = self.lines[start..]
            .iter()
            .position(|line| line.trim_start().starts_with('['))
            .map_or(self.lines.len(), |len| start + len);
        let found = (start..end).find(|index| {
            let key = self.lines[*index].split_once('=').map(|(key, _)| key);
            key.is_some_and(|key| key.trim().eq_ignore_ascii_case(&setting.key))
        });
        match found {
            Some(index) => {
                let value = self.lines[index].split_once('=').map(|(_, value)| value);
                if value.is_some_and(|value| value.trim() == setting.value) {
                    return false;
                }
                self.lines[index] = wanted;
            }
            None => self.lines.insert(start, wanted),
        }
        true
    }
}

impl Engine {
    /// Dopasowuje do działających modów listę wtyczek, ustawienia i kopie plików.
    pub(crate) fn sync_game_files(&self, before: &State) -> Result<()> {
        // Błąd jednego pliku nie może zatrzymać pozostałych.
        let results = [
            self.sync_plugins(before),
            self.sync_settings(),
            self.sync_copies(),
            self.sync_bindings(),
            self.remove_leftovers(),
            self.sync_frosty(),
            self.sync_scripts(),
            self.sync_dlclist(),
        ];
        results.into_iter().collect()
    }

    /// Poprawia pliki, które psuje sama gra: przy zapisie ustawień i po aktualizacji.
    pub fn refresh(&self) -> Result<()> {
        let results = [
            self.sync_bindings(),
            self.sync_scripts(),
            self.sync_dlclist(),
        ];
        results.into_iter().collect()
    }

    /// Pliki z listą wtyczek. Te z folderu gry pomijamy, gdy dana wersja gry ich nie ma.
    fn plugin_files(&self) -> Vec<PathBuf> {
        let lists = self.profile.plugins.iter().flat_map(|list| list.files());
        lists
            .filter_map(|file| Some((file, self.places.resolve(file, &self.root)?)))
            .filter(|(file, path)| !file.starts_with("{game}") || path.is_file())
            .map(|(_, path)| path)
            .collect()
    }

    /// Wtyczki z modów: nazwa i to, czy ma teraz działać.
    fn plugins(&self, state: &State) -> BTreeMap<String, bool> {
        let Some(list) = &self.profile.plugins else {
            return BTreeMap::new();
        };
        let records = state.files.values().filter(|record| {
            let parent = record.path.parents().last();
            parent.is_some_and(|dir| dir.key() == list.dir.key())
                && list.extensions.contains(&extension(&record.path))
        });
        records
            .map(|record| {
                let active = state.active_layer(record).is_some();
                (record.path.file_name().to_owned(), active)
            })
            .collect()
    }

    /// Wpisuje na listę wtyczki działających modów, a usuwa wtyczki tych, których już nie ma.
    /// Pozostałych linii, także wyłączonych w grze, nie rusza.
    fn sync_plugins(&self, before: &State) -> Result<()> {
        let Some(list) = &self.profile.plugins else {
            return Ok(());
        };
        let (old, new) = (self.plugins(before), self.plugins(&self.state));
        let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        if names.is_empty() {
            return Ok(());
        }
        for path in self.plugin_files() {
            let Some(mut file) = TextFile::read(&path) else {
                continue;
            };
            let unchanged = file.lines.clone();
            for name in &names {
                let (entry, bare) = (list.entry(name).to_lowercase(), name.to_lowercase());
                let same = |line: &String| {
                    let line = line.trim().to_lowercase();
                    line == entry || line.trim_start_matches('*') == bare
                };
                if !new.get(*name).copied().unwrap_or(false) {
                    file.lines.retain(|line| !same(line));
                } else if !file.lines.iter().any(same) {
                    file.lines.push(list.entry(name));
                }
            }
            if file.lines != unchanged {
                file.write(&path, &self.root)?;
            }
        }
        Ok(())
    }

    /// Wtyczki włączonych modów, których nie ma na liście gry albo są na niej wyłączone.
    pub fn inactive_plugins(&self) -> Vec<String> {
        let Some(list) = &self.profile.plugins else {
            return Vec::new();
        };
        let files = self.plugin_files();
        let listed: Vec<BTreeSet<String>> = files
            .iter()
            .filter_map(|path| TextFile::read(path))
            .map(|file| {
                let lines = file.lines.iter();
                lines.map(|line| line.trim().to_lowercase()).collect()
            })
            .collect();
        let active = self.plugins(&self.state).into_iter().filter(|(_, on)| *on);
        active
            .map(|(name, _)| name)
            .filter(|name| {
                let entry = list.entry(name).to_lowercase();
                listed.iter().any(|lines| !lines.contains(&entry))
            })
            .collect()
    }

    /// Czy działa mod z plikiem w tym folderze albo o tej ścieżce.
    fn has_active(&self, path: &RelPath) -> bool {
        self.state.files.values().any(|record| {
            (record.path.key() == path.key() || record.path.strip_dir(path).is_some())
                && self.state.active_layer(record).is_some()
        })
    }

    /// Po wyłączeniu modów ustawienia zostają: bez plików modów niczego nie zmieniają.
    fn sync_settings(&self) -> Result<()> {
        for setting in &self.profile.settings {
            let Some(path) = self.places.resolve(&setting.file, &self.root) else {
                continue;
            };
            if setting.existing && !path.is_file() {
                continue;
            }
            let Some(mut file) = TextFile::read(&path) else {
                continue;
            };
            if self.has_active(&setting.dir) {
                if file.set(setting) {
                    file.write(&path, &self.root)?;
                }
            } else if setting.file.starts_with("{game}") && file.lines == [setting.entry()] {
                // Plik z samym naszym wpisem to nasz plik, a gra ma wrócić do stanu sprzed modów.
                fs::remove_file(&path).context(|| format!("usuwanie {}", path.display()))?;
            }
        }
        Ok(())
    }

    fn remove_leftovers(&self) -> Result<()> {
        for rule in &self.profile.leftovers {
            let ours = self.state.files.contains_key(&rule.file.key());
            if let Some(path) = rule.file.find_in(&self.root)
                && !ours
                && !self.has_active(&rule.when)
            {
                fs::remove_file(&path).context(|| format!("usuwanie {}", path.display()))?;
            }
        }
        Ok(())
    }

    fn sync_copies(&self) -> Result<()> {
        for rule in &self.profile.copies {
            let to = rule.to.to_path(&self.root);
            let from = rule.from.find_in(&self.root);
            let context = || format!("kopiowanie {}", rule.from);
            match from.filter(|_| self.has_active(&rule.when)) {
                Some(from) => {
                    let bytes = fs::read(from).context(context)?;
                    if fs::read(&to).ok().as_ref() != Some(&bytes) {
                        store::write_atomic(&self.root, &to, &bytes)?;
                    }
                }
                None if to.is_file() && rule.when.find_in(&self.root).is_none() => {
                    fs::remove_file(&to).context(context)?;
                }
                None => {}
            }
        }
        Ok(())
    }
}
