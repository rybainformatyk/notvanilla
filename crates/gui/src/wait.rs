//! Czekanie na plik, który użytkownik musi sam pobrać w przeglądarce.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use modnet_catalog::{Entry, RemoteFile};
use modnet_core::addon;
use modnet_core::profile::Addon;

use crate::jobs::{Pending, recent_archives};
use crate::task::Task;

/// Co tyle zaglądamy do folderu pobranych.
const PAUSE: Duration = Duration::from_millis(700);
/// Starszy dodatek mógłby nie pasować do obecnej wersji gry.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
/// Serwis podaje rozmiar części plików tylko w przybliżeniu.
const SIZE_MARGIN: u64 = 2048;

pub struct Wait {
    pub title: String,
    pub text: String,
    pub url: String,
    /// Folder, w którym spodziewamy się pliku.
    pub folder: Option<PathBuf>,
    pub goal: Goal,
    watcher: Option<Watcher>,
}

pub enum Goal {
    /// Mod z serwisu, który pozwala pobierać tylko na swojej stronie.
    Mod { entry: Entry, file: RemoteFile },
    /// Dodatek potrzebny modowi, który czeka na instalację.
    Addon {
        addon: Addon,
        /// Liczba bitów gry, do której musi pasować dodatek.
        bits: Option<u8>,
        step: Pending,
    },
}

impl Wait {
    pub fn for_mod(entry: Entry, file: RemoteFile, url: String, folder: Option<PathBuf>) -> Self {
        Self {
            title: format!("Pobierz: {}", entry.name),
            text:
                "Nexus Mods pozwala pobierać prosto z programu tylko kontom Premium. Na otwartej \
                   stronie kliknij „Slow download”. Gdy plik się pobierze, program sam go \
                   zainstaluje."
                    .into(),
            url,
            folder,
            goal: Goal::Mod { entry, file },
            watcher: None,
        }
    }

    /// `problem` mówi, dlaczego nie udało się pobrać dodatku automatycznie.
    pub fn for_addon(
        addon: Addon,
        bits: Option<u8>,
        step: Pending,
        folder: Option<PathBuf>,
        problem: Option<String>,
    ) -> Self {
        let reason = match problem {
            Some(problem) => format!("Nie udało się go pobrać automatycznie: {problem}."),
            None => "Jego autor pozwala pobierać go tylko ze swojej strony.".into(),
        };
        let who = match &step {
            Pending::Mod(step) => step.package.manifest().name.clone(),
            Pending::Components(_) => "część Twoich modów".into(),
        };
        let which = match (addon.asset.as_str(), bits) {
            ("", _) => String::new(),
            (asset, Some(bits)) => format!(" (plik {asset}, gra jest {bits}-bitowa)"),
            (asset, None) => format!(" (plik {asset})"),
        };
        Self {
            title: format!("Potrzebny dodatek: {}", addon.name),
            text: format!(
                "Bez niego {} nie zadziała. {reason} Pobierz go na otwartej stronie{which}, \
                 a program sam zrobi resztę.",
                who
            ),
            url: addon.page.clone(),
            folder,
            goal: Goal::Addon { addon, bits, step },
            watcher: None,
        }
    }

    /// Zaczyna pilnować folderu pobranych.
    pub fn start(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let target = match &self.goal {
            Goal::Mod { file, .. } => Target::File(file.clone()),
            Goal::Addon { addon, bits, .. } => Target::Addon(Box::new(addon.clone()), *bits),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let task = Task::spawn(ctx, move || {
            let mut known = HashMap::new();
            while !stopped.load(Ordering::Relaxed) {
                if let Some(path) = target.find(&folder, &mut known) {
                    return Some(path);
                }
                thread::sleep(PAUSE);
            }
            None
        });
        self.watcher = Some(Watcher { task, stop });
    }

    /// Pobrany plik, jeśli już jest.
    pub fn poll(&self) -> Option<PathBuf> {
        self.watcher.as_ref()?.task.poll()??
    }
}

struct Watcher {
    task: Task<Option<PathBuf>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Target {
    File(RemoteFile),
    Addon(Box<Addon>, Option<u8>),
}

/// Sprawdzone już archiwa, żeby nie otwierać ich co chwilę od nowa.
type Known = HashMap<(PathBuf, u64), bool>;

impl Target {
    fn find(&self, folder: &Path, known: &mut Known) -> Option<PathBuf> {
        match self {
            Self::File(file) => find_file(folder, file),
            Self::Addon(addon, bits) => find_addon(folder, addon, *bits, known),
        }
    }
}

/// Szuka pliku moda po nazwie i rozmiarze.
pub fn find_file(folder: &Path, file: &RemoteFile) -> Option<PathBuf> {
    let parts = |path: &Path| {
        let part = |text: Option<&std::ffi::OsStr>| {
            text.map_or(String::new(), |t| t.to_string_lossy().to_lowercase())
        };
        (part(path.file_stem()), part(path.extension()))
    };
    let (stem, extension) = parts(Path::new(&file.name));
    recent_archives(folder)
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| {
            let (found, kind) = parts(path);
            // Przeglądarka dopisuje do powtórzonej nazwy np. „ (1)”.
            let copy = found.strip_prefix(&stem).map(str::trim_start);
            let named = copy.is_some_and(|rest| rest.is_empty() || rest.starts_with('('));
            let size = fs::metadata(path).map_or(0, |m| m.len());
            kind == extension && named && size.abs_diff(file.size) <= SIZE_MARGIN && size > 0
        })
}

pub fn find_fresh_addon(folder: &Path, addon: &Addon, bits: Option<u8>) -> Option<PathBuf> {
    find_addon(folder, addon, bits, &mut HashMap::new())
}

fn find_addon(
    folder: &Path,
    addon: &Addon,
    bits: Option<u8>,
    known: &mut Known,
) -> Option<PathBuf> {
    let oldest = SystemTime::now() - FRESH;
    recent_archives(folder)
        .into_iter()
        .filter(|(modified, _)| *modified >= oldest)
        .map(|(_, path)| path)
        .find(|path| {
            let size = fs::metadata(path).map_or(0, |m| m.len());
            // Niedokończony plik ma inny rozmiar niż gotowy, więc sprawdzimy go ponownie.
            *known
                .entry((path.clone(), size))
                .or_insert_with(|| addon::is_inside(path, addon, bits))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_downloaded_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = |size| RemoteFile {
            name: "Dealer-4454-3-0.zip".into(),
            size,
            description: String::new(),
            url: String::new(),
            checksum: None,
            scanned: None,
            is_main: true,
        };
        let write = |name: &str, size: usize| {
            fs::write(dir.path().join(name), vec![1; size]).unwrap();
        };
        write("Dealer-4454-3-0.zip.crdownload", 9000);
        write("Dealer-4454-3-0.zip", 0);
        write("Dealer-4454-3-0-2.zip", 9000);
        write("inny.zip", 9000);
        assert_eq!(find_file(dir.path(), &file(9000)), None);
        write("dealer-4454-3-0 (1).zip", 9000);
        let found = find_file(dir.path(), &file(9500)).unwrap();
        assert!(found.ends_with("dealer-4454-3-0 (1).zip"));
        assert_eq!(find_file(dir.path(), &file(90_000)), None);
    }
}
