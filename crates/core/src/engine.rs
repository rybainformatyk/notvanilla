//! Instalowanie, usuwanie i wyłączanie modów w jednym folderze gry.
//!
//! Każda operacja najpierw wylicza nowy stan i odkłada wszystkie potrzebne treści
//! do magazynu, potem zapisuje `pending.json`, a dopiero na końcu zmienia pliki gry.
//! Po błędzie albo nagłym wyłączeniu komputera da się więc wrócić do stanu wyjściowego.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use semver::Version;

use crate::archive::{self, Edit, Img, Original};
use crate::bits;
use crate::error::{Conflict, Error, IoContext, Result};
use crate::history::now;
use crate::manifest::{External, Manifest};
use crate::package::{Package, PackageFile};
use crate::places::Places;
use crate::profile::{Addon, GameProfile};
use crate::relpath::RelPath;
use crate::state::{self, ArchiveRecord, FileRecord, InstalledMod, Layer, State};
use crate::store::{self, BlobId, Store};

/// Wtyczki są małe; większego pliku nie czytamy w całości do pamięci.
const MAX_PLUGIN: u64 = 128 * 1024 * 1024;

pub const META_DIR: &str = ".modnet";

const CODE_EXTENSIONS: [&str; 16] = [
    "asi", "dll", "exe", "cs", "vb", "lua", "js", "reds", "bat", "cmd", "ps1", "com", "scr", "msi",
    "so", "dylib",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct InstallOptions {
    /// Pozwala przykryć pliki innych modów (po odinstalowaniu wracają).
    pub allow_overwrite: bool,
}

/// Co zrobi instalacja; wyliczane bez zmieniania plików gry.
#[derive(Debug)]
pub struct Preview {
    pub updates_from: Option<Version>,
    pub files: Vec<RelPath>,
    /// Pliki z kodem, który będzie miał pełny dostęp do komputera.
    pub code: Vec<RelPath>,
    pub replaces_original: Vec<RelPath>,
    pub conflicts: Vec<Conflict>,
    pub missing_external: Vec<External>,
    /// Mod ma pliki ASI, a w grze nie ma niczego, co je wczyta.
    pub needs_loader: bool,
    /// Dodatki, których brakuje w grze; trzeba je zainstalować przed modem.
    pub addons: Vec<String>,
    /// Potrzebne dodatki, które już są zainstalowane jako mody.
    pub relies_on: Vec<String>,
    /// Biblioteki, które Wine/Proton wczyta dopiero po ustawieniu `WINEDLLOVERRIDES`.
    pub proxy_dlls: Vec<RelPath>,
}

impl Preview {
    /// Wskazówki dla użytkownika: czego brakuje i co ustawić, żeby mod zadziałał.
    pub fn notes(&self, profile: &GameProfile, root: &Path) -> Vec<String> {
        let mut notes: Vec<String> = self
            .missing_external
            .iter()
            .map(|e| format!("Brakuje składnika {}. Pobierz go z: {}", e.name, e.url))
            .collect();
        if self.needs_loader && profile.loader_addon.is_none() {
            let names: Vec<&str> = profile.loaders.iter().map(|l| l.as_str()).collect();
            notes.push(format!(
                "Brakuje loadera ASI, bez którego mod się nie wczyta (szukano: {}).",
                names.join(", ")
            ));
        }
        for addon in self.addons.iter().filter_map(|id| profile.addon(id)) {
            notes.extend(addon.rivals(root).map(|rival| {
                format!(
                    "{} nie działa razem z {rival}. Przed uruchomieniem gry usuń ten plik.",
                    addon.name
                )
            }));
        }
        if cfg!(target_os = "linux") && !self.proxy_dlls.is_empty() {
            let overrides: Vec<String> = self
                .proxy_dlls
                .iter()
                .map(|p| {
                    let name = p.file_name();
                    format!(
                        "{}=n,b",
                        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
                    )
                })
                .collect();
            notes.push(format!(
                "Proton: w opcjach uruchamiania gry w Steam wpisz: \
                 WINEDLLOVERRIDES=\"{}\" %command%",
                overrides.join(";")
            ));
        }
        if let Some(layout) = &profile.layout {
            let visibility = layout.visibility_notes(&self.files, root);
            notes.extend(visibility.into_iter().map(str::to_owned));
            let frameworks = layout.framework_notes(&self.files, root);
            notes.extend(frameworks.into_iter().map(str::to_owned));
            for dir in layout.standalone_dirs(&self.files) {
                notes.push(format!(
                    "To samodzielny mod. W opcjach uruchamiania gry w Steam wpisz: -game \"{dir}\". \
                     Po ponownym uruchomieniu Steam może też pojawić się w bibliotece."
                ));
            }
        }
        notes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drift {
    /// Plik zmieniony po instalacji.
    Modified,
    /// Plik usunięty z dysku.
    Missing,
    /// Wróciła wersja oryginalna, np. po weryfikacji plików w Steam.
    Reverted,
}

impl fmt::Display for Drift {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Modified => "zmieniony",
            Self::Missing => "brakuje",
            Self::Reverted => "cofnięty do oryginału",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftedFile {
    pub path: RelPath,
    pub drift: Drift,
}

#[derive(Debug)]
pub struct Engine {
    pub(crate) root: PathBuf,
    pub(crate) meta: PathBuf,
    pub(crate) profile: GameProfile,
    pub(crate) store: Store,
    pub(crate) state: State,
    pub(crate) places: Places,
    recovered: bool,
    /// Blokada zwalnia się przy zamknięciu pliku.
    _lock: File,
}

struct Plan {
    files: Vec<PackageFile>,
    preview: Preview,
}

impl Engine {
    /// Czy program zarządza już modami w tym folderze.
    pub fn is_managed(root: &Path) -> bool {
        root.join(META_DIR).join("state.json").is_file()
            || root.join(META_DIR).join("pending.json").is_file()
    }

    pub fn open(root: &Path, profile: &GameProfile) -> Result<Self> {
        let root = fs::canonicalize(root).context(|| format!("odczyt {}", root.display()))?;
        let meta = root.join(META_DIR);
        if is_symlink(&meta) {
            return Err(Error::Symlink(META_DIR.into()));
        }
        fs::create_dir_all(&meta).context(|| format!("tworzenie {}", meta.display()))?;
        let lock = File::create(meta.join("lock")).context(|| "tworzenie blokady".into())?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::Locked),
            Err(TryLockError::Error(e)) => return Err(e).context(|| "zakładanie blokady".into()),
        }
        let state =
            read_state(&meta.join("state.json"))?.unwrap_or_else(|| State::new(&profile.id));
        if state.game != profile.id {
            return Err(Error::State(format!(
                "folder należy do profilu {}, a nie {}",
                state.game, profile.id
            )));
        }
        let mut engine = Self {
            store: Store::open(&meta)?,
            places: Places::system(&root, profile.steam_app_id),
            root,
            meta,
            profile: profile.clone(),
            state,
            recovered: false,
            _lock: lock,
        };
        if let Some(pending) = read_state(&engine.pending_path())? {
            engine.roll_back(&pending)?;
            engine.recovered = true;
        }
        Ok(engine)
    }

    /// Inne foldery użytkownika niż systemowe.
    pub fn set_places(&mut self, places: Places) {
        self.places = places;
    }

    /// Wydanie gry na dysku; `None`, gdy jej program podmienił mod.
    pub fn game_build(&self) -> Option<String> {
        let exe = self.profile.exe.iter();
        let mut own = exe.filter(|exe| !self.state.files.contains_key(&exe.key()));
        own.find_map(|exe| store::fingerprint(&exe.find_in(&self.root)?))
    }

    /// Czy gra zaktualizowała się, odkąd mody z nią działały.
    pub fn game_changed(&self) -> bool {
        let (known, current) = (&self.state.game_build, self.game_build());
        !self.state.mods.is_empty() && known.is_some() && current.is_some() && *known != current
    }

    /// Uznaje bieżące wydanie gry za takie, z którym mody działają.
    pub fn accept_game(&mut self) -> Result<()> {
        let mut next = self.state.clone();
        next.game_build = self.game_build();
        self.write_state("state.json", &next)?;
        self.state = next;
        Ok(())
    }

    /// Włączone mody z własnym kodem; to one najczęściej psują się po aktualizacji gry.
    pub fn fragile_mods(&self) -> Vec<String> {
        let records = self.state.files.values();
        let ids: BTreeSet<&String> = records
            .filter(|record| matches!(extension(&record.path).as_str(), "asi" | "dll"))
            .filter_map(|record| {
                let index = self.state.active_layer(record)?;
                Some(&record.layers[index].mod_id)
            })
            .collect();
        let mods = ids.into_iter().filter_map(|id| self.state.mods.get(id));
        mods.map(|m| m.name.clone()).collect()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Czy przy otwarciu wycofano przerwaną wcześniej operację.
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    pub fn preview(&self, package: &Package) -> Result<Preview> {
        Ok(self.plan(package)?.preview)
    }

    /// Dopisuje do paczki dodatki, z których korzysta kod moda.
    pub fn inspect(&self, package: &mut Package) -> Result<()> {
        if self.profile.imports.is_empty() {
            return Ok(());
        }
        let mut wanted = package.wanted_addons().to_vec();
        for file in package.files_for(&self.profile.id)? {
            if extension(&file.to) == "asi" {
                let code = package.read(&file.from, MAX_PLUGIN)?;
                wanted.extend(self.profile.imports_of(&code).cloned());
            }
        }
        package.set_wanted_addons(wanted);
        Ok(())
    }

    /// Dodatki, bez których włączone mody nie działają.
    pub fn missing_for_installed(&self) -> Vec<String> {
        let (mut files, mut wanted) = (Vec::new(), Vec::new());
        for record in self.state.files.values() {
            let layer = record.layers.iter().rev().find(|layer| {
                let owner = self.state.mods.get(&layer.mod_id);
                owner.is_some_and(|owner| owner.enabled)
            });
            let Some(layer) = layer else {
                continue;
            };
            files.push(record.path.clone());
            if !self.profile.imports.is_empty() && extension(&record.path) == "asi" {
                // Uszkodzony plik zgłosi sprawdzanie plików, a nie ta lista.
                let code = self.store.read(&layer.current).unwrap_or_default();
                wanted.extend(self.profile.imports_of(&code).cloned());
            }
        }
        self.missing_addons(&self.profile.addons_for(&files, &wanted, &self.root), &[])
    }

    /// Dodatki z `needed`, których nie ma ani w grze, ani wśród włączonych modów.
    /// `incoming` to pliki, które zaraz się w niej znajdą.
    pub fn missing_addons(&self, needed: &[&Addon], incoming: &[RelPath]) -> Vec<String> {
        let bits = self.profile.bits(&self.root);
        // Loader dla innej architektury jest w grze, ale jej nie służy.
        let broken = |path: &RelPath| {
            let found = path.find_in(&self.root).and_then(|p| bits::of_file(&p));
            bits.is_some() && found.is_some() && found != bits
        };
        let present = |path: &RelPath| {
            let key = path.key();
            if incoming.iter().any(|f| f.key() == key) {
                return true;
            }
            if self.profile.is_loaded_by_game(path) && broken(path) {
                return false;
            }
            let installed = self.state.files.get(&key).is_some_and(|record| {
                let owners = record
                    .layers
                    .iter()
                    .filter_map(|l| self.state.mods.get(&l.mod_id));
                owners.into_iter().any(|owner| owner.enabled)
            });
            installed || path.find_in(&self.root).is_some()
        };
        let ready = |addon: &Addon| {
            // Dowolny loader ASI wystarczy, chyba że mody potrzebują właśnie tego programu.
            let loaders = &self.profile.loaders;
            let is_loader = self.profile.loader_addon.as_ref() == Some(&addon.id)
                && loaders
                    .iter()
                    .any(|loader| loader.key() == addon.file.key());
            present(&addon.file) || is_loader && loaders.iter().any(present)
        };
        let missing = needed.iter().filter(|addon| !ready(addon));
        missing.map(|addon| addon.id.clone()).collect()
    }

    /// Instaluje albo aktualizuje mod. Zwraca pliki użytkownika odłożone do `saved`.
    pub fn install(
        &mut self,
        package: &mut Package,
        options: InstallOptions,
    ) -> Result<Vec<PathBuf>> {
        let Plan { files, preview } = self.plan(package)?;
        if !preview.conflicts.is_empty() && !options.allow_overwrite {
            return Err(Error::Conflicts(preview.conflicts));
        }
        let manifest = package.manifest().clone();
        let id = manifest.id.as_str();
        let touched: BTreeSet<String> = files
            .iter()
            .map(|f| f.to.key())
            .chain(self.files_of(id))
            .collect();
        self.absorb_changes(&touched)?;

        let mut next = self.state.clone();
        let mut dropped: Vec<(RelPath, BlobId)> = Vec::new();
        let incoming: BTreeSet<String> = files.iter().map(|f| f.to.key()).collect();
        for key in self.files_of(id).filter(|key| !incoming.contains(key)) {
            remove_layer(&mut next, &key, id, &mut dropped);
        }
        let bits = self.profile.bits(&self.root);
        for file in &files {
            let shipped = self.store.put(|sink| package.copy_to(&file.from, sink))?;
            if let Some(game) = bits
                && self.profile.is_loaded_by_game(&file.to)
                && let Some(found) = bits::of_file(&self.store.checked_path(&shipped)?)
                && found != game
            {
                let file = file.to.clone();
                return Err(Error::Bits { file, found, game });
            }
            self.add_layer(&mut next, id, file, shipped, &mut dropped)?;
        }
        let mut entry = installed_entry(&manifest);
        entry.origin = package.origin().map(str::to_owned);
        // Aktualizacja wyłączonego moda nie powinna go po cichu włączyć.
        let known = self.state.mods.get(id);
        entry.enabled = known.is_none_or(|m| m.enabled);
        entry.installed_at = known.map_or_else(now, |m| m.installed_at);
        if !self.state.mods.contains_key(id)
            && let Some(name) = &next.active_set
            && let Some(mods) = next.sets.get_mut(name)
        {
            mods.insert(id.to_owned());
        }
        let verb = if known.is_some() {
            "Aktualizacja"
        } else {
            "Instalacja"
        };
        next.mods.insert(id.to_owned(), entry);
        let saved = self.save_files(id, &dropped)?;
        self.commit(next, &format!("{verb}: {}", manifest.name))?;
        Ok(saved)
    }

    /// Usuwa mod. Zwraca pliki zmienione przez użytkownika, odłożone do `saved`.
    pub fn uninstall(&mut self, id: &str) -> Result<Vec<PathBuf>> {
        let Some(entry) = self.state.mods.get(id) else {
            return Err(Error::NotInstalled(id.to_owned()));
        };
        let action = format!("Usunięcie: {}", entry.name);
        let dependents = self.state.broken_dependents(id, None);
        if !dependents.is_empty() {
            return Err(Error::RequiredBy {
                id: id.to_owned(),
                dependents,
            });
        }
        let keys: BTreeSet<String> = self.files_of(id).collect();
        self.absorb_changes(&keys)?;
        let mut next = self.state.clone();
        let mut dropped = Vec::new();
        for key in &keys {
            remove_layer(&mut next, key, id, &mut dropped);
        }
        next.mods.remove(id);
        let saved = self.save_files(id, &dropped)?;
        self.commit(next, &action)?;
        Ok(saved)
    }

    /// Włącza mody albo przywraca oryginalne pliki (tryb online).
    pub fn set_enabled(&mut self, enabled: bool) -> Result<()> {
        if self.state.enabled != enabled {
            self.absorb_changes(&self.state.files.keys().cloned().collect())?;
            let mut next = self.state.clone();
            next.enabled = enabled;
            self.commit(
                next,
                if enabled {
                    "Włączenie modów"
                } else {
                    "Wyłączenie modów"
                },
            )?;
        }
        Ok(())
    }

    /// Włącza lub wyłącza jeden mod; pozostałe działają dalej.
    pub fn set_mod_enabled(&mut self, id: &str, enabled: bool) -> Result<()> {
        let Some(entry) = self.state.mods.get(id) else {
            return Err(Error::NotInstalled(id.to_owned()));
        };
        if entry.enabled == enabled {
            return Ok(());
        }
        if enabled {
            let missing: Vec<String> = entry
                .requires
                .keys()
                .filter(|dep| !self.state.mods.get(*dep).is_some_and(|m| m.enabled))
                .cloned()
                .collect();
            if !missing.is_empty() {
                return Err(Error::MissingDependencies(missing));
            }
        } else {
            let mut dependents = self.state.broken_dependents(id, None);
            dependents.retain(|dep| self.state.mods[dep].enabled);
            if !dependents.is_empty() {
                return Err(Error::RequiredBy {
                    id: id.to_owned(),
                    dependents,
                });
            }
        }
        let verb = if enabled {
            "Włączenie"
        } else {
            "Wyłączenie"
        };
        let action = format!("{verb}: {}", entry.name);
        self.absorb_changes(&self.files_of(id).collect())?;
        let mut next = self.state.clone();
        if let Some(entry) = next.mods.get_mut(id) {
            entry.enabled = enabled;
        }
        self.commit(next, &action)
    }

    /// Zapamiętuje włączone teraz mody jako nowy zestaw i zaczyna go używać.
    pub fn create_set(&mut self, name: &str) -> Result<()> {
        let name = self.new_set_name(name)?;
        let mut next = self.state.clone();
        next.sets.insert(name.clone(), next.enabled_mods());
        next.active_set = Some(name);
        self.commit(next, "")
    }

    /// Zapamiętuje w używanym zestawie to, co jest teraz włączone.
    pub fn save_set(&mut self) -> Result<()> {
        let mut next = self.state.clone();
        if let Some(name) = &next.active_set {
            next.sets.insert(name.clone(), next.enabled_mods());
        }
        self.commit(next, "")
    }

    pub fn rename_set(&mut self, old: &str, new: &str) -> Result<()> {
        let mut next = self.state.clone();
        let Some(mods) = next.sets.remove(old) else {
            return Err(Error::NoSuchSet(old.to_owned()));
        };
        if old == new.trim() {
            return Ok(());
        }
        let name = self.new_set_name(new)?;
        if next.active_set.as_deref() == Some(old) {
            next.active_set = Some(name.clone());
        }
        next.sets.insert(name, mods);
        self.commit(next, "")
    }

    /// Zapomina zestaw. Mody zostają takie, jakie są.
    pub fn delete_set(&mut self, name: &str) -> Result<()> {
        let mut next = self.state.clone();
        if next.sets.remove(name).is_none() {
            return Err(Error::NoSuchSet(name.to_owned()));
        }
        next.active_set.take_if(|active| active == name);
        self.commit(next, "")
    }

    /// Włącza mody z zestawu, a pozostałe wyłącza. Wszystko albo nic.
    pub fn use_set(&mut self, name: &str) -> Result<()> {
        let Some(wanted) = self.state.mods_in_set(name) else {
            return Err(Error::NoSuchSet(name.to_owned()));
        };
        self.absorb_changes(&self.state.files.keys().cloned().collect())?;
        let mut next = self.state.clone();
        next.enabled = true;
        next.active_set = Some(name.to_owned());
        for (id, entry) in &mut next.mods {
            entry.enabled = wanted.contains(id);
        }
        self.commit(next, &format!("Zestaw: {name}"))
    }

    fn new_set_name(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::SetName("nie może być pusta"));
        }
        if name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err(Error::SetName("jest za długa lub ma niedozwolone znaki"));
        }
        let taken = |known: &String| known.to_lowercase() == name.to_lowercase();
        if self.state.sets.keys().any(taken) {
            return Err(Error::SetName("taki zestaw już istnieje"));
        }
        Ok(name.to_owned())
    }

    /// Daje modowi pierwszeństwo: jego pliki przykryją pliki innych modów.
    pub fn raise(&mut self, id: &str) -> Result<()> {
        let Some(entry) = self.state.mods.get(id) else {
            return Err(Error::NotInstalled(id.to_owned()));
        };
        let action = format!("Pierwszeństwo: {}", entry.name);
        let keys: BTreeSet<String> = self.files_of(id).collect();
        self.absorb_changes(&keys)?;
        let mut next = self.state.clone();
        for key in &keys {
            if let Some(record) = next.files.get_mut(key) {
                // Sortowanie stabilne: kolejność pozostałych modów się nie zmienia.
                record.layers.sort_by_key(|layer| layer.mod_id == id);
            }
        }
        self.commit(next, &action)
    }

    /// Pliki, których stan na dysku różni się od oczekiwanego.
    pub fn status(&self) -> Result<Vec<DriftedFile>> {
        let mut drifted = Vec::new();
        for record in self.state.files.values() {
            if let Some((drift, _)) = self.drift(record)? {
                drifted.push(DriftedFile {
                    path: record.path.clone(),
                    drift,
                });
            }
        }
        Ok(drifted)
    }

    /// Odtwarza brakujące i cofnięte pliki; zmiany użytkownika zostawia. Zwraca ich liczbę.
    pub fn repair(&mut self) -> Result<usize> {
        self.absorb_changes(&self.state.files.keys().cloned().collect())?;
        let mut repaired = 0;
        let mut archives = BTreeSet::new();
        for record in self.state.files.values() {
            if self.drift(record)?.is_some() {
                match &record.archive {
                    Some(archive) => {
                        archives.insert(archive.clone());
                    }
                    None => self.apply(&record.path, self.state.expected(record))?,
                }
                repaired += 1;
            }
        }
        if !archives.is_empty() {
            let mut next = self.state.clone();
            let work = self.plan_archives(&archives, &mut next, None)?;
            self.store_pending(&next)?;
            self.apply_archives(&work)?;
            self.write_state("state.json", &next)?;
            self.state = next;
            self.clear_pending()?;
            self.sweep();
        }
        self.sync_game_files(&self.state)?;
        Ok(repaired)
    }

    /// Kod modów leżący w grze, którego ten program nie zainstalował lub nie wyłączył.
    pub fn unmanaged_code(&self) -> Vec<RelPath> {
        let mut found: BTreeSet<RelPath> = self
            .profile
            .loaders
            .iter()
            .filter(|path| path.find_in(&self.root).is_some())
            .cloned()
            .collect();
        found.extend(
            list_files(&self.root, None)
                .into_iter()
                .filter(|p| extension(p) == "asi"),
        );
        for dir in &self.profile.code_dirs {
            if let Some(path) = dir.find_in(&self.root) {
                found.extend(list_files(&path, Some(dir)).into_iter().filter(is_code));
            }
        }
        found.retain(|p| {
            let record = self.state.files.get(&p.key());
            record.is_none_or(|r| self.state.active_layer(r).is_none())
        });
        found.into_iter().collect()
    }

    fn files_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = String> + 'a {
        self.state
            .files
            .iter()
            .filter(move |(_, r)| r.layers.iter().any(|l| l.mod_id == id))
            .map(|(key, _)| key.clone())
    }

    // ---- planowanie ----

    fn plan(&self, package: &Package) -> Result<Plan> {
        let manifest = package.manifest();
        if !manifest.games.contains(&self.profile.id) {
            return Err(Error::WrongGame {
                game: self.profile.id.clone(),
                supported: manifest.games.join(", "),
            });
        }
        self.check_relations(manifest)?;

        let mut files = package.files_for(&self.profile.id)?;
        let mut resolver = Resolver::new(&self.root, &self.state);
        for file in &mut files {
            file.to = resolver.resolve(&file.to)?;
            let archive = archive_of(&self.root, &file.to);
            if file.to.key().split('/').next() == Some(META_DIR)
                || self
                    .profile
                    .is_protected(archive.as_ref().unwrap_or(&file.to))
            {
                return Err(Error::Protected(file.to.clone()));
            }
        }
        self.check_nesting(&files)?;

        let mut conflicts = Vec::new();
        let mut replaces_original = Vec::new();
        let mut listed = HashMap::new();
        for file in &files {
            match self.state.files.get(&file.to.key()) {
                Some(record) => {
                    if record.original.is_some() {
                        replaces_original.push(file.to.clone());
                    }
                    // Przy aktualizacji liczą się tylko pliki, których mod jeszcze nie miał.
                    if record.layers.iter().all(|l| l.mod_id != manifest.id)
                        && let Some(top) = self.state.covering_layer(record)
                    {
                        conflicts.push(Conflict {
                            path: file.to.clone(),
                            mod_id: top.mod_id.clone(),
                        });
                    }
                }
                None if file.to.to_path(&self.root).exists() => {
                    replaces_original.push(file.to.clone());
                }
                None => {
                    if let Some(archive) = archive_of(&self.root, &file.to) {
                        let names = match listed.entry(archive.key()) {
                            Entry::Occupied(known) => known.into_mut(),
                            Entry::Vacant(new) => {
                                let img = Img::open(&archive.to_path(&self.root))?;
                                let names = img.names(&self.root)?;
                                new.insert(names.iter().map(|n| n.to_lowercase()).collect())
                            }
                        };
                        let names: &BTreeSet<String> = names;
                        if names.contains(&file.to.file_name().to_lowercase()) {
                            replaces_original.push(file.to.clone());
                        }
                    }
                }
            }
        }

        let targets: Vec<RelPath> = files.iter().map(|f| f.to.clone()).collect();
        let will_exist = |path: &RelPath| {
            let key = path.key();
            targets.iter().any(|t| t.key() == key)
                || self.state.files.contains_key(&key)
                || path.find_in(&self.root).is_some()
        };
        let loaders = &self.profile.loaders;
        let needed = self
            .profile
            .addons_for(&targets, package.wanted_addons(), &self.root);
        let addons = self.missing_addons(&needed, &targets);
        let relies_on = needed
            .iter()
            .filter(|a| a.id != manifest.id && self.state.mods.contains_key(&a.id))
            .map(|a| a.id.clone())
            .collect();
        let preview = Preview {
            addons,
            relies_on,
            updates_from: self.state.mods.get(&manifest.id).map(|m| m.version.clone()),
            code: targets.iter().filter(|p| is_code(p)).cloned().collect(),
            replaces_original,
            conflicts,
            missing_external: manifest
                .external
                .iter()
                .filter(|e| !will_exist(&e.file))
                .cloned()
                .collect(),
            needs_loader: !loaders.is_empty()
                && targets.iter().any(|p| extension(p) == "asi")
                && !loaders.iter().any(&will_exist),
            proxy_dlls: targets
                .iter()
                .filter(|t| loaders.iter().any(|l| l.key() == t.key()))
                .cloned()
                .collect(),
            files: targets,
        };
        Ok(Plan { files, preview })
    }

    fn check_relations(&self, manifest: &Manifest) -> Result<()> {
        let missing: Vec<String> = manifest
            .requires
            .iter()
            .filter(|dep| {
                !self
                    .state
                    .mods
                    .get(&dep.id)
                    .is_some_and(|m| m.enabled && dep.version.matches(&m.version))
            })
            .map(|dep| format!("{} ({})", dep.id, dep.version))
            .collect();
        if !missing.is_empty() {
            return Err(Error::MissingDependencies(missing));
        }
        for (other, installed) in &self.state.mods {
            if *other != manifest.id
                && (manifest.conflicts.contains(other)
                    || installed.conflicts.contains(&manifest.id))
            {
                return Err(Error::Incompatible(manifest.id.clone(), other.clone()));
            }
        }
        let dependents = self
            .state
            .broken_dependents(&manifest.id, Some(&manifest.version));
        // Przy pierwszej instalacji nikt jeszcze nie może zależeć od tego moda.
        if !dependents.is_empty() {
            return Err(Error::RequiredBy {
                id: manifest.id.clone(),
                dependents,
            });
        }
        Ok(())
    }

    /// Ta sama nazwa nie może być jednocześnie plikiem i folderem.
    fn check_nesting(&self, files: &[PackageFile]) -> Result<()> {
        let incoming = files.iter().map(|f| f.to.key());
        let all: BTreeSet<String> = self.state.files.keys().cloned().chain(incoming).collect();
        for key in &all {
            for (end, _) in key.match_indices('/') {
                if all.contains(&key[..end]) {
                    return Err(Error::PathClash(format!(
                        "{} jest jednocześnie plikiem i folderem",
                        &key[..end]
                    )));
                }
            }
        }
        Ok(())
    }

    // ---- zmiany stanu ----

    fn add_layer(
        &self,
        next: &mut State,
        id: &str,
        file: &PackageFile,
        shipped: BlobId,
        dropped: &mut Vec<(RelPath, BlobId)>,
    ) -> Result<()> {
        let key = file.to.key();
        if !next.files.contains_key(&key)
            && let Some(archive) = archive_of(&self.root, &file.to)
        {
            // Pierwotną treść pliku z archiwum przywraca cofnięcie całego archiwum.
            let record = FileRecord {
                path: file.to.clone(),
                original: None,
                archive: Some(archive),
                layers: Vec::new(),
            };
            next.files.insert(key.clone(), record);
        }
        if !next.files.contains_key(&key) {
            let on_disk = file.to.to_path(&self.root);
            let original = if on_disk.exists() {
                Some(self.store.put_file(&on_disk)?)
            } else {
                None
            };
            for dir in file.to.parents() {
                if !dir.to_path(&self.root).exists() {
                    next.created_dirs.insert(dir);
                }
            }
            next.files.insert(
                key.clone(),
                FileRecord {
                    path: file.to.clone(),
                    original,
                    archive: None,
                    layers: Vec::new(),
                },
            );
        }
        let Some(record) = next.files.get_mut(&key) else {
            unreachable!("wpis dodano powyżej");
        };
        match record.layers.iter_mut().find(|l| l.mod_id == id) {
            Some(layer) => {
                if !layer.is_edited() {
                    layer.current = shipped.clone();
                } else if !file.config {
                    let edited = std::mem::replace(&mut layer.current, shipped.clone());
                    dropped.push((record.path.clone(), edited));
                }
                layer.shipped = shipped;
                layer.config = file.config;
            }
            None => record.layers.push(Layer {
                mod_id: id.to_owned(),
                current: shipped.clone(),
                shipped,
                config: file.config,
            }),
        }
        Ok(())
    }

    /// Porównuje plik na dysku z oczekiwanym; zwraca też jego bieżący skrót.
    fn drift(&self, record: &FileRecord) -> Result<Option<(Drift, Option<BlobId>)>> {
        if let Some(archive) = &record.archive {
            return Ok(self.archive_drift(archive)?.map(|drift| (drift, None)));
        }
        let on_disk = store::hash_file(&record.path.to_path(&self.root))?;
        if on_disk.as_ref() == self.state.expected(record) {
            return Ok(None);
        }
        let drift = match &on_disk {
            None => Drift::Missing,
            Some(_) if self.state.active_layer(record).is_some() && on_disk == record.original => {
                Drift::Reverted
            }
            Some(_) => Drift::Modified,
        };
        Ok(Some((drift, on_disk)))
    }

    /// Zapamiętuje zmiany zrobione poza programem, żeby następna operacja ich nie zgubiła.
    ///
    /// Gdy mody są włączone, zmieniony plik to np. konfiguracja edytowana przez gracza.
    /// Gdy żaden mod tu nie działa, to aktualizacja gry i staje się nowym oryginałem.
    pub(crate) fn absorb_changes(&mut self, keys: &BTreeSet<String>) -> Result<()> {
        let mut updates = Vec::new();
        for key in keys {
            let Some(record) = self.state.files.get(key) else {
                continue;
            };
            // Zmian wewnątrz archiwów gry nie przejmujemy; pilnuje ich plan archiwum.
            if record.archive.is_some() {
                continue;
            }
            let Some((drift, _)) = self.drift(record)? else {
                continue;
            };
            let path = record.path.to_path(&self.root);
            match (self.state.active_layer(record).is_some(), drift) {
                (_, Drift::Modified) => {
                    updates.push((key.clone(), Some(self.store.put_file(&path)?)));
                }
                (false, Drift::Missing) => updates.push((key.clone(), None)),
                (true, _) | (false, Drift::Reverted) => {}
            }
        }
        if updates.is_empty() {
            return Ok(());
        }
        let mut next = self.state.clone();
        for (key, blob) in updates {
            let active = next.files.get(&key).and_then(|r| next.active_layer(r));
            let Some(record) = next.files.get_mut(&key) else {
                continue;
            };
            match (active, blob) {
                (None, blob) => record.original = blob,
                (Some(index), Some(blob)) => record.layers[index].current = blob,
                (Some(_), None) => {}
            }
        }
        self.write_state("state.json", &next)?;
        self.state = next;
        Ok(())
    }

    fn save_files(&self, label: &str, files: &[(RelPath, BlobId)]) -> Result<Vec<PathBuf>> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let dir = self.meta.join("saved").join(format!("{millis}-{label}"));
        files
            .iter()
            .map(|(path, blob)| {
                let target = path.to_path(&dir);
                self.store.deploy(blob, &target)?;
                Ok(target)
            })
            .collect()
    }

    // ---- wdrażanie ----

    /// Wprowadza nowy stan i zapamiętuje poprzedni pod nazwą `action`.
    /// Pusta nazwa oznacza zmianę, której nie trzeba umieć cofnąć.
    pub(crate) fn commit(&mut self, mut next: State, action: &str) -> Result<()> {
        next.sync_sets();
        if next.game_build.is_none() {
            next.game_build = self.game_build();
        }
        let archives = touched_archives(&changes(&self.state, &next));
        let work = self.plan_archives(&archives, &mut next, None)?;
        let point = (!action.is_empty())
            .then(|| self.remember(action))
            .transpose()?;
        self.store_pending(&next)?;
        if let Err(cause) = self.apply_all(&mut next, &work) {
            if let Some(id) = point {
                self.forget_point(id);
            }
            return Err(match self.roll_back(&next) {
                Ok(()) => cause,
                Err(rollback) => Error::RollbackFailed {
                    cause: Box::new(cause),
                    rollback: Box::new(rollback),
                },
            });
        }
        let before = std::mem::replace(&mut self.state, next);
        self.clear_pending()?;
        self.sweep();
        // Pliki modów już są na miejscu, a wtyczki spoza listy pokaże diagnoza.
        let _ = self.sync_game_files(&before);
        Ok(())
    }

    /// Usuwa z magazynu treści, których nie potrzebuje ani gra, ani cofanie zmian.
    pub(crate) fn sweep(&self) {
        let history = self.history();
        let mut used = self.state.blobs();
        used.extend(history.iter().flat_map(|point| point.state().blobs()));
        self.store.retain(&used);
    }

    fn apply_all(&self, next: &mut State, archives: &[ArchiveWork]) -> Result<()> {
        for change in changes(&self.state, next) {
            if change.archive.is_none() {
                self.apply(&change.path, change.after.as_ref())?;
            }
        }
        self.apply_archives(archives)?;
        self.prune_dirs(next);
        self.write_state("state.json", next)
    }

    /// Przywraca pliki do stanu z `self.state` po nieudanym przejściu do `failed`.
    fn roll_back(&mut self, failed: &State) -> Result<()> {
        let changes = changes(&self.state, failed);
        let archives = touched_archives(&changes);
        if !archives.is_empty() {
            let mut restored = self.state.clone();
            let work = self.plan_archives(&archives, &mut restored, Some(failed))?;
            self.apply_archives(&work)?;
            self.write_state("state.json", &restored)?;
            self.state = restored;
        }
        for change in changes.into_iter().filter(|c| c.archive.is_none()) {
            let (path, wanted, attempted) = (change.path, change.before, change.after);
            let on_disk = store::hash_file(&path.to_path(&self.root))?;
            if on_disk == wanted {
                continue;
            }
            // Coś innego niż my zmieniło plik w międzyczasie: zachowaj kopię.
            if let Some(foreign) = on_disk.filter(|blob| Some(blob) != attempted.as_ref()) {
                self.store.put_file(&path.to_path(&self.root))?;
                self.save_files("przerwana-operacja", &[(path.clone(), foreign)])?;
            }
            self.apply(&path, wanted.as_ref())?;
        }
        self.prune_dirs(&mut failed.clone());
        self.clear_pending()?;
        self.sweep();
        Ok(())
    }

    fn apply(&self, path: &RelPath, wanted: Option<&BlobId>) -> Result<()> {
        for dir in path.parents() {
            if is_symlink(&dir.to_path(&self.root)) {
                return Err(Error::Symlink(dir.to_string()));
            }
        }
        let target = path.to_path(&self.root);
        match wanted {
            Some(blob) => self.store.deploy(blob, &target),
            None => match fs::remove_file(&target) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    Err(e).context(|| format!("usuwanie {}", target.display()))
                }
                _ => Ok(()),
            },
        }
    }

    // ---- archiwa gry ----

    /// Wylicza zmiany archiwów prowadzące do stanu `next` i wpisuje do niego, jak je cofnąć.
    ///
    /// `interrupted` to stan, do którego nie udało się dojść: archiwum może być wtedy
    /// w połowie zapisu, więc nie sprawdzamy jego zawartości.
    fn plan_archives(
        &self,
        archives: &BTreeSet<RelPath>,
        next: &mut State,
        interrupted: Option<&State>,
    ) -> Result<Vec<ArchiveWork>> {
        let mut work = Vec::new();
        for path in archives {
            let key = path.key();
            let target = path.to_path(&self.root);
            if is_symlink(&target) {
                return Err(Error::Symlink(path.to_string()));
            }
            let record = match interrupted {
                // Dalej sięgający zapis pierwotnego początku cofa także przerwaną zmianę.
                Some(failed) => failed.archives.get(&key).or(self.state.archives.get(&key)),
                None => self.state.archives.get(&key),
            };
            let mut edits = Vec::new();
            for file in next.files.values() {
                if file.archive.as_ref() == Some(path)
                    && let Some(blob) = next.expected(file)
                {
                    edits.push(Edit {
                        name: file.path.file_name().to_owned(),
                        source: self.store.checked_path(blob)?,
                    });
                }
            }
            if edits.is_empty() && !target.exists() {
                next.archives.remove(&key);
                continue;
            }
            let img = Img::open(&target)?;
            let mut known = match record {
                Some(record) => Some(Original {
                    head: self.store.read(&record.head)?,
                    len: record.len,
                }),
                None => None,
            };
            if let Some(record) = record.filter(|_| interrupted.is_none())
                && self.archive_state(&img, record)? == ArchiveState::Foreign
            {
                if self.has_our_files(&img, path)? {
                    return Err(Error::ArchiveChanged(path.clone()));
                }
                // Aktualizacja gry podmieniła archiwum, więc to ono jest teraz pierwotne.
                known = None;
            }
            let restored = known.is_none() && edits.is_empty();
            if restored {
                next.archives.remove(&key);
                continue;
            }
            let plan = img.plan(known.as_ref(), &edits, &self.root)?;
            if edits.is_empty() {
                next.archives.remove(&key);
            } else {
                let record = ArchiveRecord {
                    path: path.clone(),
                    head: self.store.put_bytes(&plan.original.head)?,
                    len: plan.original.len,
                    changed_head: self.store.put_bytes(&plan.head)?,
                    changed_len: plan.len,
                };
                next.archives.insert(key, record);
            }
            work.push((img, plan));
        }
        Ok(work)
    }

    fn apply_archives(&self, work: &[ArchiveWork]) -> Result<()> {
        work.iter().try_for_each(|(img, plan)| img.apply(plan))
    }

    fn archive_state(&self, img: &Img, record: &ArchiveRecord) -> Result<ArchiveState> {
        let matches = |head: &BlobId, len: u64| -> Result<bool> {
            let head = self.store.read(head)?;
            Ok(img.current(head.len())? == Original { head, len })
        };
        Ok(if matches(&record.changed_head, record.changed_len)? {
            ArchiveState::Ours
        } else if matches(&record.head, record.len)? {
            ArchiveState::Original
        } else {
            ArchiveState::Foreign
        })
    }

    fn archive_drift(&self, archive: &RelPath) -> Result<Option<Drift>> {
        let Some(record) = self.state.archives.get(&archive.key()) else {
            return Ok(None);
        };
        let path = archive.to_path(&self.root);
        if !path.is_file() {
            return Ok(Some(Drift::Missing));
        }
        Ok(match self.archive_state(&Img::open(&path)?, record)? {
            ArchiveState::Ours => None,
            ArchiveState::Original => Some(Drift::Reverted),
            ArchiveState::Foreign => Some(Drift::Modified),
        })
    }

    /// Czy w archiwum zmienionym przez inny program są nadal pliki z naszych modów.
    fn has_our_files(&self, img: &Img, archive: &RelPath) -> Result<bool> {
        for file in self.state.files.values() {
            if file.archive.as_ref() != Some(archive) {
                continue;
            }
            let Some(expected) = self.state.expected(file) else {
                continue;
            };
            let ours = self.store.read(expected)?;
            let inside = img.read(file.path.file_name(), &self.root)?;
            if inside.is_some_and(|content| content.starts_with(&ours)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Usuwa puste foldery założone przez instalator.
    fn prune_dirs(&self, state: &mut State) {
        let needed: BTreeSet<RelPath> = state
            .files
            .values()
            .flat_map(|r| r.path.parents().collect::<Vec<_>>())
            .collect();
        let dirs = std::mem::take(&mut state.created_dirs);
        // Od końca, czyli najpierw foldery zagnieżdżone.
        for dir in dirs.into_iter().rev() {
            let path = dir.to_path(&self.root);
            // remove_dir usuwa tylko pusty folder, więc obce pliki są bezpieczne.
            let removed = !is_symlink(&path) && fs::remove_dir(&path).is_ok();
            if needed.contains(&dir) || (!removed && path.exists()) {
                state.created_dirs.insert(dir);
            }
        }
    }

    fn pending_path(&self) -> PathBuf {
        self.meta.join("pending.json")
    }

    fn store_pending(&self, next: &State) -> Result<()> {
        self.write_state("pending.json", next)
    }

    fn clear_pending(&self) -> Result<()> {
        match fs::remove_file(self.pending_path()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(e).context(|| "zamykanie operacji".into())
            }
            _ => Ok(()),
        }
    }

    fn write_state(&self, name: &str, state: &State) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(state).map_err(|e| Error::State(e.to_string()))?;
        store::write_atomic(&self.meta, &self.meta.join(name), &bytes)
    }
}

impl Drop for Engine {
    /// Jeśli nic nie zainstalowano (np. po samym podglądzie), nie zostawia śladu w grze.
    fn drop(&mut self) {
        if !Self::is_managed(&self.root) {
            // remove_dir usuwa tylko puste foldery, a błąd sprzątania niczego nie psuje.
            let _ = fs::remove_dir(self.meta.join("tmp"));
            self.store.retain(&BTreeSet::new());
            let _ = fs::remove_dir(self.meta.join("store"));
            let _ = fs::remove_file(self.meta.join("lock"));
            let _ = fs::remove_dir(&self.meta);
        }
    }
}

type ArchiveWork = (Img, archive::Plan);

#[derive(Debug, PartialEq, Eq)]
enum ArchiveState {
    Ours,
    Original,
    Foreign,
}

/// Archiwum gry, w którym leży plik o tej ścieżce, np. `models/gta3.img/auto.dff`.
fn archive_of(root: &Path, path: &RelPath) -> Option<RelPath> {
    let parent = path.parents().last()?;
    (extension(&parent) == archive::EXTENSION && parent.to_path(root).is_file()).then_some(parent)
}

struct Change {
    path: RelPath,
    archive: Option<RelPath>,
    before: Option<BlobId>,
    after: Option<BlobId>,
}

fn touched_archives(changes: &[Change]) -> BTreeSet<RelPath> {
    changes.iter().filter_map(|c| c.archive.clone()).collect()
}

/// Pliki różniące się między stanami.
fn changes(before: &State, after: &State) -> Vec<Change> {
    let keys: BTreeSet<&String> = before.files.keys().chain(after.files.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let (old, new) = (before.files.get(key), after.files.get(key));
            let record = new.or(old)?;
            // Brak wpisu w jednym ze stanów oznacza, że leżał tam oryginał.
            let content = |state: &State, own: Option<&FileRecord>| match own {
                Some(own) => state.expected(own).cloned(),
                None => record.original.clone(),
            };
            let (from, to) = (content(before, old), content(after, new));
            (from != to).then(|| Change {
                path: record.path.clone(),
                archive: record.archive.clone(),
                before: from,
                after: to,
            })
        })
        .collect()
}

fn remove_layer(state: &mut State, key: &str, id: &str, dropped: &mut Vec<(RelPath, BlobId)>) {
    let Some(record) = state.files.get_mut(key) else {
        return;
    };
    if let Some(index) = record.layers.iter().position(|l| l.mod_id == id) {
        let layer = record.layers.remove(index);
        if layer.is_edited() {
            dropped.push((record.path.clone(), layer.current));
        }
    }
    if record.layers.is_empty() {
        state.files.remove(key);
    }
}

fn installed_entry(manifest: &Manifest) -> InstalledMod {
    InstalledMod {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        requires: manifest
            .requires
            .iter()
            .map(|d| (d.id.clone(), d.version.clone()))
            .collect::<BTreeMap<_, _>>(),
        conflicts: manifest.conflicts.clone(),
        enabled: true,
        origin: None,
        installed_at: 0,
    }
}

fn read_state(path: &Path) -> Result<Option<State>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context(|| format!("odczyt {}", path.display())),
    };
    let state: State = serde_json::from_slice(&bytes)
        .map_err(|e| Error::State(format!("{}: {e}", path.display())))?;
    if state.schema != state::SCHEMA {
        return Err(Error::State(format!(
            "nieobsługiwana wersja zapisu {}; zaktualizuj program",
            state.schema
        )));
    }
    Ok(Some(state))
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

pub(crate) fn extension(path: &RelPath) -> String {
    let name = path.file_name();
    name.rsplit_once('.')
        .map_or(String::new(), |(_, ext)| ext.to_lowercase())
}

fn is_code(path: &RelPath) -> bool {
    CODE_EXTENSIONS.contains(&extension(path).as_str()) || path.key().contains(".so.")
}

fn list_files(dir: &Path, prefix: Option<&RelPath>) -> Vec<RelPath> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| RelPath::parse(e.file_name().to_str()?).ok())
        .map(|name| prefix.map_or(name.clone(), |p| p.join(&name)))
        .collect()
}

/// Dopasowuje ścieżki z paczki do wielkości liter już używanej w grze.
///
/// Bez tego na Linuksie `Scripts/a` i `scripts/b` trafiłyby do dwóch folderów,
/// a gra uruchomiona przez Proton widziałaby tylko jeden.
struct Resolver<'a> {
    root: &'a Path,
    known: HashMap<String, RelPath>,
    listings: HashMap<PathBuf, Vec<String>>,
}

impl<'a> Resolver<'a> {
    fn new(root: &'a Path, state: &State) -> Self {
        let known = state
            .files
            .values()
            .flat_map(|r| r.path.parents().chain([r.path.clone()]).collect::<Vec<_>>())
            .map(|path| (path.key(), path))
            .collect();
        Self {
            root,
            known,
            listings: HashMap::new(),
        }
    }

    fn resolve(&mut self, wanted: &RelPath) -> Result<RelPath> {
        let mut current: Option<RelPath> = None;
        let depth = wanted.as_str().split('/').count();
        for (index, part) in wanted.as_str().split('/').enumerate() {
            let name = RelPath::parse(part)?;
            let candidate = current.as_ref().map_or(name.clone(), |c| c.join(&name));
            let key = candidate.key();
            let actual = match self.known.get(&key) {
                Some(path) => path.clone(),
                None => {
                    let dir = current
                        .as_ref()
                        .map_or(self.root.to_path_buf(), |c| c.to_path(self.root));
                    match self.existing_name(dir, part) {
                        Some(existing) => {
                            let name = RelPath::parse(&existing)?;
                            current.as_ref().map_or(name.clone(), |c| c.join(&name))
                        }
                        None => candidate,
                    }
                }
            };
            if let Ok(meta) = fs::symlink_metadata(actual.to_path(self.root)) {
                let is_last = index + 1 == depth;
                if meta.file_type().is_symlink() {
                    return Err(Error::Symlink(actual.to_string()));
                } else if is_last && !meta.is_file() {
                    return Err(Error::PathClash(format!("{actual} jest folderem gry")));
                } else if index + 2 == depth
                    && extension(&actual) == archive::EXTENSION
                    && meta.is_file()
                {
                    // Plik wewnątrz archiwum gry.
                    return Ok(actual.join(&RelPath::parse(wanted.file_name())?));
                } else if !is_last && !meta.is_dir() {
                    return Err(Error::PathClash(format!("{actual} jest plikiem gry")));
                }
            }
            self.known.insert(key, actual.clone());
            current = Some(actual);
        }
        Ok(current.unwrap_or_else(|| wanted.clone()))
    }

    fn existing_name(&mut self, dir: PathBuf, name: &str) -> Option<String> {
        let names = self.listings.entry(dir).or_insert_with_key(|dir| {
            fs::read_dir(dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect()
                })
                .unwrap_or_default()
        });
        let lower = name.to_lowercase();
        names
            .iter()
            .find(|n| *n == name)
            .or_else(|| names.iter().find(|n| n.to_lowercase() == lower))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profiles;

    /// Symuluje zanik zasilania: plan zapisany, część plików podmieniona, brak zakończenia.
    #[test]
    fn interrupted_install_is_rolled_back_on_next_open() {
        let dir = tempfile::tempdir().unwrap();
        let (game, pack) = (dir.path().join("gra"), dir.path().join("mod"));
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(pack.join("f/nowy")).unwrap();
        fs::write(game.join("GTAIV.exe"), "exe").unwrap();
        fs::write(game.join("dane.dat"), "oryginał").unwrap();
        fs::write(pack.join("f/dane.dat"), "mod").unwrap();
        fs::write(pack.join("f/nowy/a.asi"), "kod").unwrap();
        fs::write(
            pack.join("mod.toml"),
            "schema = 1\nid = \"m\"\nname = \"M\"\nversion = \"1.0.0\"\n\
             games = [\"gta4\"]\n[[files]]\nfrom = \"f\"\n",
        )
        .unwrap();
        let profile = Profiles::builtin().unwrap().get("gta4").unwrap().clone();

        let engine = Engine::open(&game, &profile).unwrap();
        let mut package = Package::open(&pack).unwrap();
        let files = engine.plan(&package).unwrap().files;
        let mut next = engine.state.clone();
        for file in &files {
            let blob = engine
                .store
                .put(|sink| package.copy_to(&file.from, sink))
                .unwrap();
            engine
                .add_layer(&mut next, "m", file, blob, &mut Vec::new())
                .unwrap();
        }
        next.mods
            .insert("m".into(), installed_entry(package.manifest()));
        engine.write_state("pending.json", &next).unwrap();
        for change in changes(&engine.state, &next) {
            engine.apply(&change.path, change.after.as_ref()).unwrap();
        }
        assert_eq!(fs::read_to_string(game.join("dane.dat")).unwrap(), "mod");
        drop(engine);

        let engine = Engine::open(&game, &profile).unwrap();
        assert!(engine.recovered());
        assert!(engine.state().mods.is_empty());
        assert_eq!(
            fs::read_to_string(game.join("dane.dat")).unwrap(),
            "oryginał"
        );
        assert!(!game.join("nowy").exists());
        drop(engine);
        assert!(!Engine::open(&game, &profile).unwrap().recovered());
    }
}
