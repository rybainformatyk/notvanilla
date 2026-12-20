//! Zapis tego, co jest zainstalowane i kto jest właścicielem którego pliku.

use std::collections::{BTreeMap, BTreeSet};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::hunt::Hunt;
use crate::relpath::RelPath;
use crate::store::BlobId;

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub schema: u32,
    pub game: String,
    /// `false` = tryb online: w folderze gry leżą oryginalne pliki.
    pub enabled: bool,
    pub mods: BTreeMap<String, InstalledMod>,
    /// Klucz to ścieżka małymi literami.
    pub files: BTreeMap<String, FileRecord>,
    /// Foldery założone przez instalator, usuwane, gdy zostaną puste.
    pub created_dirs: BTreeSet<RelPath>,
    /// Nazwane zestawy włączonych modów.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sets: BTreeMap<String, BTreeSet<String>>,
    /// Używany zestaw; trafiają do niego też nowo instalowane mody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_set: Option<String>,
    /// Archiwa gry, w których mody podmieniły lub dodały pliki.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archives: BTreeMap<String, ArchiveRecord>,
    /// Wydanie gry, z którym mody ostatnio działały.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_build: Option<String>,
    /// Trwające szukanie moda, który psuje grę.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunt: Option<Hunt>,
}

/// Zmienione archiwum gry i dane potrzebne do przywrócenia go co do bajtu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveRecord {
    pub path: RelPath,
    /// Pierwotny początek (spis plików) i pierwotna długość.
    pub head: BlobId,
    pub len: u64,
    /// Początek i długość po zmianie; po nich poznajemy ingerencję innego programu.
    pub changed_head: BlobId,
    pub changed_len: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstalledMod {
    pub name: String,
    pub version: Version,
    pub requires: BTreeMap<String, VersionReq>,
    pub conflicts: Vec<String>,
    /// Pojedynczy mod można wyłączyć, zostawiając resztę.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Wydawca z sieci NotVanilla; tylko on może dostarczyć aktualizację.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Czas pierwszej instalacji w sekundach uniksowych; 0, gdy nieznany.
    #[serde(default)]
    pub installed_at: u64,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: RelPath,
    /// Treść sprzed instalacji modów; `None`, gdy pliku nie było.
    pub original: Option<BlobId>,
    /// Archiwum gry, w którym leży ten plik; `None` dla zwykłego pliku na dysku.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<RelPath>,
    /// Wersje z kolejnych modów; w grze działa ostatnia.
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub mod_id: String,
    /// Bieżąca treść, razem ze zmianami użytkownika.
    pub current: BlobId,
    /// Treść dostarczona przez autora moda.
    pub shipped: BlobId,
    pub config: bool,
}

impl Layer {
    pub fn is_edited(&self) -> bool {
        self.current != self.shipped
    }
}

impl State {
    pub fn new(game: &str) -> Self {
        Self {
            schema: SCHEMA,
            game: game.to_owned(),
            enabled: true,
            mods: BTreeMap::new(),
            files: BTreeMap::new(),
            created_dirs: BTreeSet::new(),
            sets: BTreeMap::new(),
            active_set: None,
            archives: BTreeMap::new(),
            game_build: None,
            hunt: None,
        }
    }

    pub fn is_active(&self, mod_id: &str) -> bool {
        self.enabled && self.mods.get(mod_id).is_none_or(|m| m.enabled)
    }

    /// Numer warstwy, która działa teraz w grze; `None`, gdy leży tam oryginał.
    pub fn active_layer(&self, record: &FileRecord) -> Option<usize> {
        record
            .layers
            .iter()
            .rposition(|layer| self.is_active(&layer.mod_id))
    }

    /// Warstwa innego moda, którą przykryłaby nowa instalacja. Wyłączone mody się nie liczą.
    pub fn covering_layer<'a>(&self, record: &'a FileRecord) -> Option<&'a Layer> {
        record
            .layers
            .iter()
            .rfind(|layer| self.mods.get(&layer.mod_id).is_none_or(|m| m.enabled))
    }

    /// Treść, która powinna teraz leżeć w folderze gry.
    pub fn expected<'a>(&self, record: &'a FileRecord) -> Option<&'a BlobId> {
        match self.active_layer(record) {
            Some(index) => Some(&record.layers[index].current),
            None => record.original.as_ref(),
        }
    }

    pub fn blobs(&self) -> BTreeSet<&BlobId> {
        self.files
            .values()
            .flat_map(|r| {
                r.original
                    .iter()
                    .chain(r.layers.iter().flat_map(|l| [&l.current, &l.shipped]))
            })
            .chain(
                self.archives
                    .values()
                    .flat_map(|a| [&a.head, &a.changed_head]),
            )
            .collect()
    }

    pub(crate) fn enabled_mods(&self) -> BTreeSet<String> {
        let enabled = self.mods.iter().filter(|(_, m)| m.enabled);
        enabled.map(|(id, _)| id.clone()).collect()
    }

    /// Usuwa z zestawów mody, których już nie ma.
    pub(crate) fn sync_sets(&mut self) {
        for mods in self.sets.values_mut() {
            mods.retain(|id| self.mods.contains_key(id));
        }
    }

    /// Mody z zestawu razem z tymi, których one wymagają.
    /// Aktualizacja mogła dodać modowi wymagania, których zestaw jeszcze nie zna.
    pub fn mods_in_set(&self, name: &str) -> Option<BTreeSet<String>> {
        let mut wanted = self.sets.get(name)?.clone();
        let mut queue: Vec<String> = wanted.iter().cloned().collect();
        while let Some(id) = queue.pop() {
            let entry = self.mods.get(&id);
            for dep in entry.iter().flat_map(|m| m.requires.keys()) {
                if self.mods.contains_key(dep) && wanted.insert(dep.clone()) {
                    queue.push(dep.clone());
                }
            }
        }
        Some(wanted)
    }

    /// Czy włączone są inne mody, niż zapamiętał używany zestaw.
    pub fn active_set_changed(&self) -> bool {
        let saved = self.active_set.as_ref().and_then(|n| self.mods_in_set(n));
        saved.is_some_and(|mods| mods != self.enabled_mods())
    }

    /// Mody, które wymagają `id`, choć wersja `available` ich nie zadowala.
    pub fn broken_dependents(&self, id: &str, available: Option<&Version>) -> Vec<String> {
        self.mods
            .iter()
            .filter(|(_, m)| {
                m.requires
                    .get(id)
                    .is_some_and(|req| !available.is_some_and(|v| req.matches(v)))
            })
            .map(|(dependent, _)| dependent.clone())
            .collect()
    }
}
