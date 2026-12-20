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
            Goal::Mod { file, .. } => Target::File(file.clone(), SystemTime::now()),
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
    /// Plik moda i chwila, od której czekamy.
    File(RemoteFile, SystemTime),
    Addon(Box<Addon>, Option<u8>),
}

/// Sprawdzone już archiwa, żeby nie otwierać ich co chwilę od nowa.
type Known = HashMap<(PathBuf, u64), bool>;

impl Target {
    fn find(&self, folder: &Path, known: &mut Known) -> Option<PathBuf> {
        match self {
            Self::File(file, since) => find_file(folder, file, Some(*since)),
            Self::Addon(addon, bits) => find_addon(folder, addon, *bits, known),
        }
    }
}

/// Same litery i cyfry, bo przeglądarka i serwis różnie zapisują odstępy.
fn squash(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Czy nazwa zawiera numer moda jako osobną część, np. `Mod-13144-2` albo `Mod 13144 2`.
fn has_number(name: &str, file: &RemoteFile) -> bool {
    let number = file.url.split("/mods/").nth(1);
    let number = number.and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next());
    number.is_some_and(|number| {
        !number.is_empty()
            && name
                .split(|c: char| !c.is_alphanumeric())
                .any(|p| p == number)
    })
}

/// Szuka pliku moda po nazwie i rozmiarze.
///
/// Gdy użytkownik wybrał na stronie inną wersję, niż proponował program, rozpoznajemy ją
/// po numerze moda, ale tylko wśród plików pobranych od chwili `since`.
pub fn find_file(folder: &Path, file: &RemoteFile, since: Option<SystemTime>) -> Option<PathBuf> {
    let parts = |path: &Path| {
        let part = |text: Option<&std::ffi::OsStr>| {
            text.map_or(String::new(), |t| t.to_string_lossy().to_lowercase())
        };
        (part(path.file_stem()), part(path.extension()))
    };
    let (stem, extension) = parts(Path::new(&file.name));
    // Nowsze wpisy w serwisie nie podają nazwy z rozszerzeniem, tylko tytuł, numer i wersję.
    let titled = !["zip", "7z", "rar"].contains(&extension.as_str());
    recent_archives(folder)
        .into_iter()
        .find(|(modified, path)| {
            let (found, kind) = parts(path);
            // Przeglądarka dopisuje do powtórzonej nazwy np. „ (1)”.
            let copy = found.strip_prefix(&stem).map(str::trim_start);
            let named = copy.is_some_and(|rest| rest.is_empty() || rest.starts_with('('));
            let size = fs::metadata(path).map_or(0, |m| m.len());
            let sized = size.abs_diff(file.size) <= SIZE_MARGIN;
            let expected = if titled {
                sized
                    && (squash(&found).starts_with(&squash(&file.name)) || has_number(&found, file))
            } else {
                sized && named && kind == extension
            };
            let other = since.is_some_and(|since| *modified >= since) && has_number(&found, file);
            size > 0 && (expected || other)
        })
        .map(|(_, path)| path)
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
        assert_eq!(find_file(dir.path(), &file(9000), None), None);
        write("dealer-4454-3-0 (1).zip", 9000);
        let found = find_file(dir.path(), &file(9500), None).unwrap();
        assert!(found.ends_with("dealer-4454-3-0 (1).zip"));
        assert_eq!(find_file(dir.path(), &file(90_000), None), None);
    }

    #[test]
    fn recognizes_new_names_and_other_versions() {
        let dir = tempfile::tempdir().unwrap();
        let file = RemoteFile {
            name: "Multi Companion Mod Remastered 13144 3".into(),
            size: 9000,
            description: String::new(),
            url: "https://www.nexusmods.com/witcher3/mods/13144?tab=files&file_id=75050".into(),
            checksum: None,
            scanned: None,
            is_main: true,
        };
        let start = SystemTime::now() - Duration::from_secs(60);
        let write = |name: &str, size: usize| {
            let path = dir.path().join(name);
            fs::write(&path, vec![1; size]).unwrap();
            path
        };
        write("Inny 131445 1 2026-09-30T21-37Z KA0dHIpdY.zip", 9000);
        assert_eq!(find_file(dir.path(), &file, Some(start)), None);
        // Starsza wersja tego samego moda, pobrana w trakcie czekania.
        let old = write(
            "MCME Remastered 13144 2 2026-09-30T21-37Z KA0dHIpdY.zip",
            70_000,
        );
        assert_eq!(find_file(dir.path(), &file, None), None);
        assert_eq!(find_file(dir.path(), &file, Some(start)), Some(old.clone()));
        fs::remove_file(old).unwrap();
        let new = write(
            "Multi Companion Mod Remastered 13144 3 2026-10-01T22-11Z Ab.7z",
            9000,
        );
        assert_eq!(find_file(dir.path(), &file, None), Some(new));
    }
}
