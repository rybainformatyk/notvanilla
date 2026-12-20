//! Kopie zapisów gry w archiwach ZIP.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use tempfile::NamedTempFile;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::error::{Error, IoContext, Result};
use crate::history::now;
use crate::package::zip_error;
use crate::places::Places;
use crate::profile::GameProfile;
use crate::relpath::RelPath;

/// Tyle najnowszych kopii zostaje; starsze znikają same.
const LIMIT: usize = 15;
/// Więcej niż tyle to raczej nie same zapisy, tylko coś, co trafiło do nich przez pomyłkę.
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub file: PathBuf,
    pub at: u64,
    pub size: u64,
}

/// Zapisy jednej gry i miejsce na ich kopie.
#[derive(Debug, Clone)]
pub struct Saves {
    /// Foldery z zapisami; numer folderu jest początkiem ścieżki w archiwum.
    folders: Vec<PathBuf>,
    dir: PathBuf,
}

impl Saves {
    /// `None`, gdy nie wiemy, gdzie ta gra trzyma zapisy.
    pub fn new(profile: &GameProfile, root: &Path, places: &Places, dir: PathBuf) -> Option<Self> {
        let folders = profile.saves.iter();
        let folders: Vec<PathBuf> = folders.filter_map(|p| places.resolve(p, root)).collect();
        (!folders.is_empty()).then_some(Self { folders, dir })
    }

    /// Istniejące foldery z zapisami.
    pub fn folders(&self) -> Vec<PathBuf> {
        let found = self.folders.iter().filter(|dir| dir.is_dir());
        found.cloned().collect()
    }

    /// Kopie od najnowszej.
    pub fn list(&self) -> Vec<Backup> {
        let entries = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let mut found: Vec<Backup> = entries
            .filter_map(|entry| {
                let file = entry.path();
                let at = file.file_stem()?.to_str()?.parse().ok()?;
                let size = entry.metadata().ok().filter(|m| m.is_file())?.len();
                let zip = file.extension().is_some_and(|ext| ext == "zip");
                zip.then_some(Backup { file, at, size })
            })
            .collect();
        found.sort_by_key(|backup| std::cmp::Reverse(backup.at));
        found
    }

    /// Robi kopię, jeśli od ostatniej coś się zmieniło.
    pub fn backup(&self) -> Result<Option<Backup>> {
        let mut files = Vec::new();
        for (index, folder) in self.folders.iter().enumerate() {
            collect(folder, &RelPath::parse(&index.to_string())?, &mut files);
        }
        let last = self.list().first().map_or(0, |backup| backup.at);
        let known = UNIX_EPOCH + Duration::from_secs(last);
        let changed = files.iter().any(|(_, path)| {
            let modified = fs::metadata(path).and_then(|m| m.modified());
            modified.map_or(true, |time| time >= known)
        });
        if !changed {
            return Ok(None);
        }
        let sizes = files
            .iter()
            .map(|(_, path)| fs::metadata(path).map_or(0, |m| m.len()));
        if sizes.sum::<u64>() > MAX_TOTAL {
            let text = "zapisy gry są za duże, by je kopiować";
            return Err(Error::State(text.into()));
        }
        // Kolejna kopia w tej samej sekundzie nie może zastąpić poprzedniej.
        let at = now().max(last + 1);
        let file = self.dir.join(format!("{at}.zip"));
        let describe = || format!("zapis {}", file.display());
        fs::create_dir_all(&self.dir).context(describe)?;
        let mut temp = NamedTempFile::new_in(&self.dir).context(describe)?;
        let mut zip = ZipWriter::new(temp.as_file_mut());
        for (name, path) in &files {
            let mut source = File::open(path).context(|| format!("odczyt {}", path.display()))?;
            zip.start_file(name.as_str(), SimpleFileOptions::default())
                .map_err(zip_error)?;
            io::copy(&mut source, &mut zip).context(describe)?;
        }
        zip.finish().map_err(zip_error)?;
        temp.persist(&file).map_err(|e| e.error).context(describe)?;
        let copies = self.list();
        for old in copies.iter().skip(LIMIT) {
            // Zbędna kopia kosztuje tylko miejsce na dysku.
            let _ = fs::remove_file(&old.file);
        }
        Ok(copies.into_iter().next())
    }

    /// Przywraca pliki z kopii i zwraca ich liczbę. Obecne zapisy najpierw trafiają do nowej
    /// kopii, a zapisów, których w kopii nie było, nie usuwa.
    pub fn restore(&self, backup: &Backup) -> Result<usize> {
        let describe = || format!("odczyt {}", backup.file.display());
        let file = File::open(&backup.file).context(describe)?;
        let mut zip = ZipArchive::new(file).map_err(zip_error)?;
        self.backup()?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).map_err(zip_error)?;
            // RelPath odrzuca ścieżki wychodzące poza folder.
            let path = RelPath::parse(&entry.name().map_err(zip_error)?)?;
            let (number, tail) = path.as_str().split_once('/').unwrap_or_default();
            let number: Option<usize> = number.parse().ok();
            let Some(folder) = number.and_then(|n| self.folders.get(n)) else {
                return Err(Error::State("ta kopia zapisów jest uszkodzona".into()));
            };
            let target = RelPath::parse(tail)?.to_path(folder);
            let describe = || format!("zapis {}", target.display());
            let parent = target.parent().unwrap_or(folder);
            fs::create_dir_all(parent).context(describe)?;
            let mut temp = NamedTempFile::new_in(parent).context(describe)?;
            io::copy(&mut entry, &mut temp).context(describe)?;
            temp.persist(&target)
                .map_err(|e| e.error)
                .context(describe)?;
        }
        Ok(zip.len())
    }
}

/// Zbiera pliki z folderu pod nazwami, które dostaną w archiwum. Dowiązania pomija.
fn collect(dir: &Path, name: &RelPath, files: &mut Vec<(RelPath, PathBuf)>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let part = entry.file_name();
        let part = part.to_str().and_then(|n| RelPath::parse(n).ok());
        let (Some(part), Ok(kind)) = (part, entry.file_type()) else {
            continue;
        };
        let name = name.join(&part);
        if kind.is_dir() {
            collect(&entry.path(), &name, files);
        } else if kind.is_file() {
            files.push((name, entry.path()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saves(dir: &Path) -> (PathBuf, Saves) {
        let folder = dir.join("zapisy");
        fs::create_dir_all(folder.join("gracz")).unwrap();
        let saves = Saves {
            folders: vec![dir.join("brak"), folder.clone()],
            dir: dir.join("kopie"),
        };
        (folder, saves)
    }

    #[test]
    fn copies_changed_saves_and_brings_them_back() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, saves) = saves(dir.path());
        let save = folder.join("gracz/SGTA400");
        fs::write(&save, "misja 10").unwrap();
        let first = saves.backup().unwrap().unwrap();
        fs::write(&save, "zepsuty").unwrap();
        fs::write(folder.join("nowy"), "nowy").unwrap();
        let later = UNIX_EPOCH + Duration::from_secs(first.at + 5);
        let file = File::options().write(true).open(&save).unwrap();
        file.set_modified(later).unwrap();
        drop(file);

        assert_eq!(saves.restore(&first).unwrap(), 1);
        assert_eq!(fs::read_to_string(&save).unwrap(), "misja 10");
        assert!(folder.join("nowy").exists());
        let copies = saves.list();
        assert_eq!(copies.len(), 2, "przed powrotem powstała kopia obecnych");
        assert_eq!(copies[1], first);
        saves.restore(&copies[0]).unwrap();
        assert_eq!(fs::read_to_string(&save).unwrap(), "zepsuty");
    }

    #[test]
    fn unchanged_saves_are_not_copied_again() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, saves) = saves(dir.path());
        assert_eq!(saves.backup().unwrap(), None, "nie ma czego kopiować");
        let save = folder.join("a");
        fs::write(&save, "1").unwrap();
        let old = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let file = File::options().write(true).open(&save).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        assert!(saves.backup().unwrap().is_some());
        assert_eq!(saves.backup().unwrap(), None);
    }
}
