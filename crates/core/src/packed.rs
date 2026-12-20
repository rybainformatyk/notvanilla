//! Archiwa 7z i RAR. Nie dają szybkiego dostępu do pojedynczych plików, więc listę
//! czytamy od razu, a całość rozpakowujemy do folderu tymczasowego przy pierwszym użyciu.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use sevenz_rust2::{ArchiveEntry, ArchiveReader, Password};
use tempfile::TempDir;

use crate::error::{Error, IoContext, Result};
use crate::package::{MAX_ENTRIES, MAX_UNPACKED};
use crate::relpath::RelPath;

/// Limit pamięci dekodera 7z: 1 GiB.
const MEMORY_KIB: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum Format {
    SevenZip,
    Rar,
}

impl Format {
    pub fn detect(magic: &[u8]) -> Option<Self> {
        if magic.starts_with(b"7z\xBC\xAF\x27\x1C") {
            Some(Self::SevenZip)
        } else if magic.starts_with(b"Rar!") {
            Some(Self::Rar)
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub struct Packed {
    path: PathBuf,
    format: Format,
    unpacked: Option<TempDir>,
}

impl Packed {
    /// Czyta listę plików z ich rozmiarami, bez rozpakowywania.
    pub fn open(path: &Path, format: Format) -> Result<(Self, Vec<(RelPath, u64)>)> {
        let files: Vec<(RelPath, u64)> = match format {
            Format::SevenZip => {
                let reader = open_7z(path)?;
                let entries = &reader.archive().files;
                let files = entries.iter().filter_map(file_7z);
                files.collect::<Result<_>>()?
            }
            Format::Rar => list_rar(&open_rar(path)?)?
                .into_iter()
                .map(|(_, name, size)| (name, size))
                .collect(),
        };
        let total = files.iter().fold(0u64, |sum, f| sum.saturating_add(f.1));
        if files.len() > MAX_ENTRIES || total > MAX_UNPACKED {
            return Err(Error::Package("archiwum jest za duże".into()));
        }
        let mut seen = BTreeSet::new();
        if let Some((name, _)) = files.iter().find(|(name, _)| !seen.insert(name.key())) {
            return Err(Error::Package(format!("{name} występuje dwa razy")));
        }
        let packed = Self {
            path: path.to_path_buf(),
            format,
            unpacked: None,
        };
        Ok((packed, files))
    }

    /// Ścieżka rozpakowanego pliku.
    pub fn file(&mut self, name: &RelPath) -> Result<PathBuf> {
        let dir = match &self.unpacked {
            Some(dir) => dir,
            None => {
                let dir =
                    tempfile::tempdir().context(|| "tworzenie folderu tymczasowego".into())?;
                match self.format {
                    Format::SevenZip => unpack_7z(&self.path, dir.path())?,
                    Format::Rar => unpack_rar(&self.path, dir.path())?,
                }
                self.unpacked.insert(dir)
            }
        };
        Ok(name.to_path(dir.path()))
    }
}

fn create(dir: &Path, name: &RelPath) -> Result<File> {
    let target = name.to_path(dir);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).context(|| format!("rozpakowywanie {name}"))?;
    }
    // create_new nie nadpisze pliku, nawet gdyby archiwum próbowało.
    File::create_new(target).context(|| format!("rozpakowywanie {name}"))
}

// ---- 7z ----

fn open_7z(path: &Path) -> Result<ArchiveReader<File>> {
    let file = File::open(path).context(|| format!("odczyt {}", path.display()))?;
    ArchiveReader::new_with_memory_limit(file, Password::empty(), MEMORY_KIB)
        .map_err(|e| Error::Package(format!("archiwum 7z: {e}")))
}

/// Nazwa i rozmiar pliku albo `None` dla folderu.
fn file_7z(entry: &ArchiveEntry) -> Option<Result<(RelPath, u64)>> {
    if entry.is_directory() {
        return None;
    }
    let name = entry.name();
    let unix_mode = entry.windows_attributes() >> 16;
    if entry.is_anti_item() || unix_mode & 0o170_000 == 0o120_000 {
        return Some(Err(Error::Package(format!("{name:?} nie jest plikiem"))));
    }
    Some(RelPath::parse(name).map(|name| (name, entry.size())))
}

fn unpack_7z(path: &Path, dir: &Path) -> Result<()> {
    let mut failure = None;
    let unpack = |entry: &ArchiveEntry, reader: &mut dyn Read| -> Result<()> {
        let Some(file) = file_7z(entry) else {
            return Ok(());
        };
        let (name, size) = file?;
        let mut target = create(dir, &name)?;
        let copied = io::copy(&mut reader.take(size.saturating_add(1)), &mut target)
            .context(|| format!("rozpakowywanie {name}"))?;
        if copied != size {
            return Err(Error::Package(format!("{name} ma inny rozmiar niż podano")));
        }
        Ok(())
    };
    open_7z(path)?
        .for_each_entries(|entry, reader| match unpack(entry, reader) {
            Ok(()) => Ok(true),
            Err(error) => {
                failure = Some(error);
                Ok(false)
            }
        })
        .map_err(|e| Error::Package(format!("archiwum 7z: {e}")))?;
    failure.map_or(Ok(()), Err)
}

// ---- RAR ----

fn open_rar(path: &Path) -> Result<rar_reader::Archive<BufReader<File>>> {
    rar_reader::Archive::open_path(path, rar_reader::Limits::default()).map_err(rar_error)
}

fn list_rar(archive: &rar_reader::Archive<BufReader<File>>) -> Result<Vec<(usize, RelPath, u64)>> {
    let mut files = Vec::new();
    for (index, entry) in archive.entries().iter().enumerate() {
        if entry.is_dir() {
            continue;
        }
        if !entry.is_file() {
            return Err(Error::Package(format!("{:?} jest dowiązaniem", entry.name)));
        }
        if entry.encrypted {
            return Err(Error::Package("archiwa z hasłem nie są obsługiwane".into()));
        }
        files.push((index, RelPath::parse(&entry.name)?, entry.size));
    }
    Ok(files)
}

fn unpack_rar(path: &Path, dir: &Path) -> Result<()> {
    let mut archive = open_rar(path)?;
    for (index, name, _) in list_rar(&archive)? {
        // Biblioteka sama pilnuje rozmiaru i sprawdza sumę kontrolną.
        let mut target = create(dir, &name)?;
        archive.extract(index, &mut target).map_err(rar_error)?;
        target
            .flush()
            .context(|| format!("rozpakowywanie {name}"))?;
    }
    Ok(())
}

fn rar_error(error: rar_reader::Error) -> Error {
    Error::Package(format!("archiwum RAR: {error}"))
}
