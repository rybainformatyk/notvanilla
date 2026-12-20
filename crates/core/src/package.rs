//! Odczyt moda: folder albo archiwum ZIP, 7z lub RAR.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};

use semver::VersionReq;
use zip::ZipArchive;

use crate::error::{Error, IoContext, Result};
use crate::manifest::{self, Dependency, Manifest};
use crate::packed::{Format, Packed};
use crate::relpath::RelPath;

const MAX_MANIFEST: u64 = 1024 * 1024;
pub(crate) const MAX_ENTRIES: usize = 200_000;
/// Ochrona przed „bombą ZIP”: limit łącznego rozmiaru po rozpakowaniu.
pub(crate) const MAX_UNPACKED: u64 = 50 * 1024 * 1024 * 1024;

/// Zawartość folderu albo archiwum, z manifestem lub bez.
#[derive(Debug)]
pub struct Contents {
    source: Source,
    entries: BTreeMap<RelPath, Entry>,
}

#[derive(Debug)]
pub struct Package {
    manifest: Manifest,
    contents: Contents,
    origin: Option<String>,
    wanted_addons: Vec<String>,
}

#[derive(Debug)]
enum Source {
    Dir,
    Zip(Box<ZipArchive<BufReader<File>>>),
    Packed(Packed),
}

#[derive(Debug, Clone)]
enum Entry {
    File(PathBuf),
    Zip {
        index: usize,
        size: u64,
    },
    /// Nazwa w archiwum 7z lub RAR.
    Packed {
        name: RelPath,
        size: u64,
    },
}

/// Pojedynczy plik do zainstalowania.
#[derive(Debug, Clone)]
pub struct PackageFile {
    pub from: RelPath,
    pub to: RelPath,
    pub config: bool,
}

impl Contents {
    pub fn open(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path).context(|| format!("odczyt {}", path.display()))?;
        if meta.is_dir() {
            let mut entries = BTreeMap::new();
            scan_dir(path, None, &mut entries)?;
            return Ok(Self {
                source: Source::Dir,
                entries,
            });
        }
        let mut file = File::open(path).context(|| format!("odczyt {}", path.display()))?;
        let mut magic = Vec::new();
        (&mut file)
            .take(6)
            .read_to_end(&mut magic)
            .and_then(|_| file.rewind())
            .context(|| format!("odczyt {}", path.display()))?;
        if let Some(format) = Format::detect(&magic) {
            let (packed, files) = Packed::open(path, format)?;
            let mut entries = BTreeMap::new();
            for (name, size) in files {
                entries.insert(name.clone(), Entry::Packed { name, size });
            }
            return Ok(Self {
                source: Source::Packed(packed),
                entries,
            });
        }
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(zip_error)?;
        let entries = scan_zip(&mut archive)?;
        Ok(Self {
            source: Source::Zip(Box::new(archive)),
            entries,
        })
    }

    pub fn paths(&self) -> impl Iterator<Item = &RelPath> {
        self.entries.keys()
    }

    /// Zostawia tylko wybrany podfolder, np. jeden z wariantów moda.
    pub fn into_subdir(self, dir: &RelPath) -> Result<Self> {
        let entries: BTreeMap<_, _> = self
            .entries
            .into_iter()
            .filter_map(|(path, entry)| Some((path.strip_dir(dir)?, entry)))
            .collect();
        if entries.is_empty() {
            return Err(Error::Package(format!("nie ma w niej folderu {dir}")));
        }
        Ok(Self {
            source: self.source,
            entries,
        })
    }

    /// Zostawia tylko wymienione pliki, pod nowymi nazwami.
    pub(crate) fn remap(mut self, files: Vec<(RelPath, RelPath)>) -> Result<Self> {
        let mut entries = BTreeMap::new();
        for (from, to) in files {
            let entry = self
                .entries
                .remove(&from)
                .ok_or_else(|| Error::Package(format!("brak pliku {from}")))?;
            entries.insert(to, entry);
        }
        Ok(Self {
            source: self.source,
            entries,
        })
    }

    /// Pomija wybrany folder, np. niechciany wariant moda.
    pub fn exclude_dir(&mut self, dir: &RelPath) -> Result<()> {
        let before = self.entries.len();
        self.entries.retain(|path, _| path.strip_dir(dir).is_none());
        if self.entries.len() == before {
            return Err(Error::Package(format!("nie ma w niej folderu {dir}")));
        }
        Ok(())
    }

    pub(crate) fn size(&self, path: &RelPath) -> Result<u64> {
        match self.entries.get(path) {
            Some(Entry::Zip { size, .. } | Entry::Packed { size, .. }) => Ok(*size),
            Some(Entry::File(file)) => Ok(fs::metadata(file)
                .context(|| format!("odczyt {path}"))?
                .len()),
            None => Err(Error::Package(format!("brak pliku {path}"))),
        }
    }

    pub(crate) fn read(&mut self, path: &RelPath, limit: u64) -> Result<Vec<u8>> {
        if self.size(path)? > limit {
            return Err(Error::Package(format!("plik {path} jest za duży")));
        }
        let mut bytes = Vec::new();
        self.copy_to(path, &mut bytes)?;
        Ok(bytes)
    }

    /// Początek pliku, bez rozpakowywania reszty.
    pub(crate) fn head(&mut self, path: &RelPath, len: usize) -> Result<Vec<u8>> {
        let mut head = Head {
            bytes: Vec::new(),
            len,
        };
        match self.copy_to(path, &mut head) {
            // Pełny bufor celowo przerywa kopiowanie.
            Err(_) if head.bytes.len() == len => Ok(head.bytes),
            result => result.map(|()| head.bytes),
        }
    }

    pub(crate) fn copy_to(&mut self, path: &RelPath, sink: &mut dyn Write) -> Result<()> {
        copy_entry(&mut self.source, &self.entries, path, sink)
    }
}

/// Przyjmuje tylko pierwsze `len` bajtów.
struct Head {
    bytes: Vec<u8>,
    len: usize,
}

impl Write for Head {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let taken = buf.len().min(self.len - self.bytes.len());
        self.bytes.extend_from_slice(&buf[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let Contents { source, entries } = Contents::open(path)?;
        let mut contents = Contents {
            source,
            entries: strip_wrapper_dir(entries)?,
        };
        let manifest = read_manifest(&mut contents)?;
        Ok(Self {
            manifest,
            contents,
            origin: None,
            wanted_addons: Vec::new(),
        })
    }

    pub(crate) fn new(manifest: Manifest, contents: Contents) -> Self {
        Self {
            manifest,
            contents,
            origin: None,
            wanted_addons: Vec::new(),
        }
    }

    /// Czy zawartość jest już gotową paczką z manifestem.
    pub fn is_package(contents: &Contents) -> bool {
        strip_wrapper_dir(contents.entries.clone()).is_ok()
    }

    /// Zapamiętuje, od jakiego wydawcy z sieci pochodzi paczka.
    pub fn set_origin(&mut self, origin: Option<String>) {
        self.origin = origin;
    }

    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    /// Dodatki, których według opisu wymaga mod, choć nie widać tego po plikach.
    pub fn set_wanted_addons(&mut self, ids: Vec<String>) {
        self.wanted_addons = ids;
    }

    pub fn wanted_addons(&self) -> &[String] {
        &self.wanted_addons
    }

    pub(crate) fn read(&mut self, path: &RelPath, limit: u64) -> Result<Vec<u8>> {
        self.contents.read(path, limit)
    }

    /// Dopisuje wymaganie, żeby nie dało się usunąć dodatku potrzebnego modowi.
    pub fn require(&mut self, id: &str) {
        if self.manifest.requires.iter().all(|dep| dep.id != id) {
            self.manifest.requires.push(Dependency {
                id: id.to_owned(),
                version: VersionReq::STAR,
            });
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Rozwija reguły manifestu do listy plików dla danej gry.
    pub fn files_for(&self, game: &str) -> Result<Vec<PackageFile>> {
        let mut files = Vec::new();
        let rules = self
            .manifest
            .files
            .iter()
            .filter(|r| r.games.is_empty() || r.games.iter().any(|g| g == game));
        for rule in rules {
            if self.contents.entries.contains_key(&rule.from) {
                let to = match &rule.to {
                    Some(to) => to.clone(),
                    None => RelPath::parse(rule.from.file_name())?,
                };
                files.push(PackageFile {
                    from: rule.from.clone(),
                    to,
                    config: rule.config,
                });
                continue;
            }
            let before = files.len();
            for from in self.contents.entries.keys() {
                if let Some(tail) = from.strip_dir(&rule.from) {
                    files.push(PackageFile {
                        from: from.clone(),
                        to: rule.to.as_ref().map_or(tail.clone(), |to| to.join(&tail)),
                        config: rule.config,
                    });
                }
            }
            if files.len() == before {
                return Err(Error::Package(format!(
                    "manifest wskazuje {}, ale paczka tego nie zawiera",
                    rule.from
                )));
            }
        }
        if files.is_empty() {
            return Err(Error::Package(format!("brak plików dla gry {game}")));
        }
        let mut seen = BTreeSet::new();
        for file in &files {
            if !seen.insert(file.to.key()) {
                return Err(Error::PathClash(format!(
                    "mod zapisuje {} więcej niż raz",
                    file.to
                )));
            }
        }
        Ok(files)
    }

    pub(crate) fn copy_to(&mut self, path: &RelPath, sink: &mut dyn Write) -> Result<()> {
        self.contents.copy_to(path, sink)
    }
}

fn copy_entry(
    source: &mut Source,
    entries: &BTreeMap<RelPath, Entry>,
    path: &RelPath,
    sink: &mut dyn Write,
) -> Result<()> {
    let entry = entries
        .get(path)
        .ok_or_else(|| Error::Package(format!("brak pliku {path}")))?;
    match (entry, source) {
        (Entry::File(file), _) => {
            let mut reader = File::open(file).context(|| format!("odczyt {path}"))?;
            io::copy(&mut reader, sink).context(|| format!("kopiowanie {path}"))?;
        }
        (Entry::Zip { index, size }, Source::Zip(archive)) => {
            let reader = archive.by_index(*index).map_err(zip_error)?;
            // Nagłówek może kłamać co do rozmiaru, więc liczymy faktyczne bajty.
            let copied = io::copy(&mut reader.take(size.saturating_add(1)), sink)
                .context(|| format!("rozpakowywanie {path}"))?;
            if copied != *size {
                return Err(Error::Package(format!("{path} ma inny rozmiar niż podano")));
            }
        }
        (Entry::Packed { name, .. }, Source::Packed(packed)) => {
            let file = packed.file(name)?;
            let mut reader = File::open(file).context(|| format!("odczyt {path}"))?;
            io::copy(&mut reader, sink).context(|| format!("kopiowanie {path}"))?;
        }
        _ => unreachable!("wpis pochodzi z innego rodzaju archiwum"),
    }
    Ok(())
}

fn scan_dir(
    dir: &Path,
    prefix: Option<&RelPath>,
    entries: &mut BTreeMap<RelPath, Entry>,
) -> Result<()> {
    for entry in fs::read_dir(dir).context(|| format!("odczyt {}", dir.display()))? {
        let entry = entry.context(|| format!("odczyt {}", dir.display()))?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| Error::Package(format!("nazwa {name:?} nie jest w UTF-8")))?;
        let rel = RelPath::parse(name)?;
        let rel = prefix.map_or(rel.clone(), |p| p.join(&rel));
        let kind = entry
            .file_type()
            .context(|| format!("odczyt {}", entry.path().display()))?;
        if kind.is_symlink() {
            return Err(Error::Package(format!("{rel} jest dowiązaniem")));
        } else if kind.is_dir() {
            scan_dir(&entry.path(), Some(&rel), entries)?;
        } else if kind.is_file() {
            entries.insert(rel, Entry::File(entry.path()));
        }
        if entries.len() > MAX_ENTRIES {
            return Err(Error::Package("za dużo plików".into()));
        }
    }
    Ok(())
}

fn scan_zip(archive: &mut ZipArchive<BufReader<File>>) -> Result<BTreeMap<RelPath, Entry>> {
    if archive.len() > MAX_ENTRIES {
        return Err(Error::Package("za dużo plików".into()));
    }
    let mut entries = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).map_err(zip_error)?;
        let path = RelPath::parse(&file.name().map_err(zip_error)?)?;
        if file.is_dir() {
            continue;
        }
        if file.is_symlink() {
            return Err(Error::Package(format!("{path} jest dowiązaniem")));
        }
        if file.encrypted() {
            return Err(Error::Package("archiwa z hasłem nie są obsługiwane".into()));
        }
        let size = file.size();
        total = total.saturating_add(size);
        if total > MAX_UNPACKED {
            return Err(Error::Package("za duży rozmiar po rozpakowaniu".into()));
        }
        if entries
            .insert(path.clone(), Entry::Zip { index, size })
            .is_some()
        {
            return Err(Error::Package(format!("{path} występuje dwa razy")));
        }
    }
    Ok(entries)
}

/// Archiwa często mają jeden folder nadrzędny; pomijamy go.
fn strip_wrapper_dir(entries: BTreeMap<RelPath, Entry>) -> Result<BTreeMap<RelPath, Entry>> {
    let manifest = RelPath::parse(manifest::FILE_NAME)?;
    if entries.contains_key(&manifest) {
        return Ok(entries);
    }
    let wrapper = entries.keys().next().and_then(|p| p.parents().next());
    if let Some(dir) = wrapper
        && entries.contains_key(&dir.join(&manifest))
        && entries.keys().all(|p| p.strip_dir(&dir).is_some())
    {
        return Ok(entries
            .into_iter()
            .filter_map(|(path, entry)| Some((path.strip_dir(&dir)?, entry)))
            .collect());
    }
    Err(Error::Package(format!(
        "brak pliku {}; dla zwykłego moda z internetu użyj: nv create",
        manifest::FILE_NAME
    )))
}

fn read_manifest(contents: &mut Contents) -> Result<Manifest> {
    let path = RelPath::parse(manifest::FILE_NAME)?;
    let bytes = contents.read(&path, MAX_MANIFEST)?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| Error::Manifest("plik nie jest w UTF-8".into()))?;
    Manifest::parse(text)
}

pub(crate) fn zip_error(error: zip::result::ZipError) -> Error {
    Error::Package(format!("archiwum ZIP: {error}"))
}
