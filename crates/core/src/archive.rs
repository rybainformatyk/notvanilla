//! Edycja archiwów IMG serii GTA bez przepisywania całego pliku.
//!
//! Nowe treści trafiają na koniec archiwum, a spis plików wskazuje ich nowe miejsca.
//! Z pierwotnych danych zmienia się więc tylko początek pliku (spis), którego kopię
//! zachowujemy. Cofnięcie to przywrócenie początku i obcięcie końca: archiwum wraca
//! wtedy do stanu pierwotnego co do bajtu.
//!
//! Wersja 1 (GTA III i Vice City) ma spis w osobnym pliku DIR, wersja 2 (San Andreas)
//! na początku archiwum, a wersja 3 (GTA IV) tak samo, lecz zwykle zaszyfrowany.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use aes::Aes256;
use aes::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};

use crate::error::{Error, IoContext, Result};

pub const EXTENSION: &str = "img";

const BLOCK: u64 = 2048;
const V2_MAGIC: &[u8; 4] = b"VER2";
const V3_MAGIC: u32 = 0xA94E_2A52;
const V3_HEADER: usize = 20;
const V3_ENTRY: usize = 16;
/// Tyle bajtów nagłówka wersji 3 jest szyfrowanych.
const V3_SEALED: usize = 16;
const CIPHER_PASSES: usize = 16;
const OLD_ENTRY: usize = 32;
const OLD_NAME: usize = 24;
const RESOURCE_MAGIC: u32 = 0x0543_5352;
const RESOURCE_FLAG: u16 = 0x2000;
/// Spis plików największych archiwów gier ma kilkaset kilobajtów.
const MAX_DIRECTORY: u64 = 32 * 1024 * 1024;

type Key = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    One,
    Two,
    /// Klucz szyfru spisu albo `None`, gdy spis jest jawny.
    Three(Option<Key>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    name: String,
    /// Położenie i zajęte miejsce w blokach po 2048 bajtów.
    offset: u32,
    blocks: u32,
    /// Pola wersji 3: rozmiar lub flagi zasobu, rodzaj zasobu, dopełnienie ze znacznikiem.
    size: u32,
    kind: u32,
    padding: u16,
}

#[derive(Debug, Clone)]
struct Directory {
    version: Version,
    entries: Vec<Entry>,
    /// Ostatnie 4 bajty nagłówka wersji 3, przepisywane bez zmian.
    trailer: [u8; 4],
}

/// Stan archiwum sprzed zmian, potrzebny do ich cofnięcia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Original {
    /// Pierwotny początek archiwum albo cały plik DIR (wersja 1).
    pub head: Vec<u8>,
    pub len: u64,
}

/// Treść do wstawienia.
#[derive(Debug, Clone)]
pub struct Edit {
    pub name: String,
    pub source: PathBuf,
}

/// Wyliczona zmiana archiwum.
#[derive(Debug)]
pub struct Plan {
    /// Z tym stanem zmianę można cofnąć, także przerwaną w połowie.
    pub original: Original,
    /// Nowy początek archiwum albo plik DIR.
    pub head: Vec<u8>,
    pub len: u64,
    tail: Vec<Tail>,
}

#[derive(Debug)]
struct Tail {
    offset: u64,
    data: TailData,
}

#[derive(Debug)]
enum TailData {
    File(PathBuf),
    /// Wpis przeniesiony, bo na jego miejsce rozrósł się spis plików.
    Moved(Vec<u8>),
}

/// Archiwum IMG na dysku.
#[derive(Debug, Clone)]
pub struct Img {
    path: PathBuf,
    /// Plik DIR; istnieje tylko w wersji 1.
    dir: Option<PathBuf>,
}

impl Img {
    pub fn open(path: &Path) -> Result<Self> {
        let mut magic = [0; 4];
        let mut file = File::open(path).context(|| describe(path))?;
        let read = read_up_to(&mut file, &mut magic).context(|| describe(path))?;
        let dir = path
            .with_extension("dir")
            .is_file()
            .then(|| path.with_extension("dir"));
        // Wersja 2 bywa dostarczana z niepotrzebnym plikiem DIR.
        let dir = dir.filter(|_| read < 4 || &magic != V2_MAGIC);
        Ok(Self {
            path: path.to_path_buf(),
            dir,
        })
    }

    /// Nazwy plików w archiwum. `exe_dir` to folder z programem gry.
    pub fn names(&self, exe_dir: &Path) -> Result<Vec<String>> {
        let directory = self.directory(None, exe_dir)?;
        Ok(directory.entries.into_iter().map(|e| e.name).collect())
    }

    /// Bieżący początek pliku długości `len` (albo cały plik DIR) i długość archiwum.
    pub fn current(&self, len: usize) -> Result<Original> {
        let head = match &self.dir {
            Some(dir) => fs::read(dir).context(|| describe(dir))?,
            None => self.read_range(0, len as u64)?,
        };
        Ok(Original {
            head,
            len: self.len()?,
        })
    }

    /// Treść wpisu razem z dopełnieniem do pełnego bloku.
    pub fn read(&self, name: &str, exe_dir: &Path) -> Result<Option<Vec<u8>>> {
        let directory = self.directory(None, exe_dir)?;
        let entry = directory
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name));
        entry
            .map(|e| self.read_range(u64::from(e.offset) * BLOCK, u64::from(e.blocks) * BLOCK))
            .transpose()
    }

    /// Wylicza zmianę prowadzącą od stanu pierwotnego do zestawu `edits`.
    /// `known` to zapamiętany stan pierwotny, jeśli archiwum było już zmieniane.
    pub fn plan(&self, known: Option<&Original>, edits: &[Edit], exe_dir: &Path) -> Result<Plan> {
        let len = match known {
            Some(original) => original.len,
            None => self.len()?,
        };
        let mut directory = self.directory(known, exe_dir)?;
        if edits.is_empty() {
            let original = match known {
                Some(original) => original.clone(),
                None => self.current(0)?,
            };
            return Ok(Plan {
                head: original.head.clone(),
                len,
                original,
                tail: Vec::new(),
            });
        }
        let mut sized = Vec::new();
        for edit in edits {
            sized.push((edit, self.measure(&edit.source, &edit.name)?));
            directory.reserve(&edit.name)?;
        }

        // Spis może urosnąć i wejść na dane pierwszych plików, więc te przenosimy.
        let mut tail = Vec::new();
        let taken = match self.dir {
            Some(_) => 0,
            None => (directory.byte_len() as u64).div_ceil(BLOCK),
        };
        let mut end = len.div_ceil(BLOCK).max(taken);
        let reader = OriginalReader { img: self, known };
        if self.dir.is_none() {
            for entry in &mut directory.entries {
                let edited = edits
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&entry.name));
                if edited || entry.blocks == 0 || u64::from(entry.offset) >= taken {
                    continue;
                }
                let start = u64::from(entry.offset) * BLOCK;
                let data = reader.read(start, u64::from(entry.blocks) * BLOCK)?;
                tail.push(Tail {
                    offset: end * BLOCK,
                    data: TailData::Moved(data),
                });
                entry.offset = block_number(end)?;
                end += u64::from(entry.blocks);
            }
        }
        for (edit, content) in sized {
            let blocks = content.len.div_ceil(BLOCK);
            let offset = block_number(end)?;
            directory.put(&edit.name, offset, blocks, &content)?;
            tail.push(Tail {
                offset: end * BLOCK,
                data: TailData::File(edit.source.clone()),
            });
            end += blocks;
        }

        let original = match &self.dir {
            Some(dir) => Original {
                head: match known {
                    Some(known) => known.head.clone(),
                    None => fs::read(dir).context(|| describe(dir))?,
                },
                len,
            },
            None => Original {
                // Poprzednia zmiana mogła sięgnąć dalej, a to też trzeba umieć cofnąć.
                head: reader.read(
                    0,
                    known.map_or(0, |o| o.head.len() as u64).max(taken * BLOCK),
                )?,
                len,
            },
        };
        let mut head = directory.to_bytes()?;
        if self.dir.is_none()
            && let Some(rest) = original.head.get(head.len()..)
        {
            // Reszta zachowanego początku wraca do pierwotnej postaci.
            head.extend_from_slice(rest);
        }
        Ok(Plan {
            original,
            head,
            len: end * BLOCK,
            tail,
        })
    }

    /// Zapisuje zmianę. Przerwaną w dowolnej chwili można cofnąć planem bez edycji.
    pub fn apply(&self, plan: &Plan) -> Result<()> {
        let context = || format!("zapis {}", self.path.display());
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .context(context)?;
        // Resztki poprzednich zmian nie mogą zostać w dopełnieniu nowych plików.
        file.set_len(plan.original.len).context(context)?;
        for part in &plan.tail {
            file.seek(SeekFrom::Start(part.offset)).context(context)?;
            match &part.data {
                TailData::Moved(bytes) => file.write_all(bytes).context(context)?,
                TailData::File(source) => {
                    let mut source = File::open(source).context(|| describe(source))?;
                    io::copy(&mut source, &mut file).context(context)?;
                }
            }
        }
        // Wydłużenie uzupełnia ostatni blok zerami.
        file.set_len(plan.len).context(context)?;
        // Najpierw dane, a dopiero potem spis, który na nie wskazuje.
        file.sync_all().context(context)?;
        match &self.dir {
            Some(dir) => {
                let parent = dir.parent().unwrap_or(Path::new("."));
                crate::store::write_atomic(parent, dir, &plan.head)?;
            }
            None => {
                file.seek(SeekFrom::Start(0)).context(context)?;
                file.write_all(&plan.head).context(context)?;
                file.sync_all().context(context)?;
            }
        }
        Ok(())
    }

    fn len(&self) -> Result<u64> {
        Ok(fs::metadata(&self.path)
            .context(|| describe(&self.path))?
            .len())
    }

    fn read_range(&self, start: u64, len: u64) -> Result<Vec<u8>> {
        let mut file = File::open(&self.path).context(|| describe(&self.path))?;
        let total = file.metadata().context(|| describe(&self.path))?.len();
        // Uszkodzony spis nie może wymusić zajęcia ogromnej pamięci.
        let len = len.min(total.saturating_sub(start));
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(start))
            .and_then(|_| file.take(len).read_to_end(&mut bytes))
            .context(|| describe(&self.path))?;
        Ok(bytes)
    }

    fn directory(&self, known: Option<&Original>, exe_dir: &Path) -> Result<Directory> {
        if let Some(dir) = &self.dir {
            let bytes = match known {
                Some(original) => original.head.clone(),
                None => fs::read(dir).context(|| describe(dir))?,
            };
            return Ok(Directory {
                version: Version::One,
                entries: parse_old(&bytes)?,
                trailer: [0; 4],
            });
        }
        let reader = OriginalReader { img: self, known };
        let mut header = reader.read(0, V3_HEADER as u64)?;
        if header.len() < V3_HEADER {
            return Err(damaged("jest za krótkie"));
        }
        if header.starts_with(V2_MAGIC) {
            let size = u64::from(u32_at(&header, 4)) * OLD_ENTRY as u64;
            let bytes = reader.read(8, checked_size(size)?)?;
            if (bytes.len() as u64) < size {
                return Err(damaged("ma niepełny spis plików"));
            }
            return Ok(Directory {
                version: Version::Two,
                entries: parse_old(&bytes)?,
                trailer: [0; 4],
            });
        }
        let key = if is_v3(&header) {
            None
        } else {
            let sealed: [u8; V3_SEALED] = header[..V3_SEALED].try_into().unwrap_or_default();
            let key = find_key(exe_dir, sealed)?;
            decrypt(&key, &mut header[..V3_SEALED]);
            Some(key)
        };
        let count = u32_at(&header, 8) as usize;
        let size = checked_size(u64::from(u32_at(&header, 12)))?;
        let mut table = reader.read(V3_HEADER as u64, size)?;
        if (table.len() as u64) < size {
            return Err(damaged("ma niepełny spis plików"));
        }
        if let Some(key) = &key {
            decrypt(key, &mut table);
        }
        Ok(Directory {
            version: Version::Three(key),
            entries: parse_v3(&table, count)?,
            trailer: header[16..20].try_into().unwrap_or_default(),
        })
    }

    fn measure(&self, source: &Path, name: &str) -> Result<Content> {
        let mut file = File::open(source).context(|| describe(source))?;
        let len = file.metadata().context(|| describe(source))?.len();
        let mut start = [0; 12];
        let read = read_up_to(&mut file, &mut start).context(|| describe(source))?;
        if len == 0 {
            return Err(Error::Package(format!("plik {name} jest pusty")));
        }
        let resource = (read == 12 && u32_at(&start, 0) == RESOURCE_MAGIC)
            .then(|| (u32_at(&start, 4), u32_at(&start, 8)));
        Ok(Content { len, resource })
    }
}

struct Content {
    len: u64,
    /// Rodzaj i flagi z nagłówka zasobu GTA IV.
    resource: Option<(u32, u32)>,
}

/// Czyta archiwum tak, jakby nie było zmieniane.
struct OriginalReader<'a> {
    img: &'a Img,
    known: Option<&'a Original>,
}

impl OriginalReader<'_> {
    fn read(&self, start: u64, len: u64) -> Result<Vec<u8>> {
        let Some(original) = self.known else {
            return self.img.read_range(start, len);
        };
        let end = start.saturating_add(len).min(original.len);
        let saved = original.head.len() as u64;
        let mut bytes = Vec::new();
        if start < saved {
            bytes.extend_from_slice(&original.head[start as usize..end.min(saved) as usize]);
        }
        let rest = start.max(saved);
        if rest < end {
            bytes.extend(self.img.read_range(rest, end - rest)?);
        }
        Ok(bytes)
    }
}

impl Directory {
    fn byte_len(&self) -> usize {
        match self.version {
            Version::One => self.entries.len() * OLD_ENTRY,
            Version::Two => 8 + self.entries.len() * OLD_ENTRY,
            Version::Three(_) => {
                let names: usize = self.entries.iter().map(|e| e.name.len() + 1).sum();
                V3_HEADER + self.entries.len() * V3_ENTRY + names
            }
        }
    }

    /// Rezerwuje wpis, żeby rozmiar spisu był znany przed rozmieszczeniem danych.
    fn reserve(&mut self, name: &str) -> Result<()> {
        let longest = match self.version {
            // Nazwa musi zmieścić się razem z kończącym ją zerem.
            Version::One | Version::Two => OLD_NAME - 1,
            Version::Three(_) => 255,
        };
        if !name.is_ascii() || name.len() > longest {
            return Err(Error::Package(format!(
                "nazwa {name} jest za długa dla archiwum gry"
            )));
        }
        if self.position(name).is_none() {
            self.entries.push(Entry {
                name: name.to_owned(),
                offset: 0,
                blocks: 0,
                size: 0,
                kind: 0,
                padding: 0,
            });
        }
        Ok(())
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(name))
    }

    fn put(&mut self, name: &str, offset: u32, blocks: u64, content: &Content) -> Result<()> {
        let too_big = || Error::Package(format!("plik {name} jest za duży dla archiwum gry"));
        let blocks: u16 = blocks.try_into().map_err(|_| too_big())?;
        let index = self.position(name).ok_or_else(too_big)?;
        let entry = &mut self.entries[index];
        let padding = (u64::from(blocks) * BLOCK - content.len) as u16;
        entry.offset = offset;
        entry.blocks = blocks.into();
        match content.resource {
            Some((kind, flags)) => {
                entry.kind = kind;
                entry.size = flags;
                entry.padding = padding | RESOURCE_FLAG;
            }
            None => {
                entry.size = content.len.try_into().map_err(|_| too_big())?;
                entry.padding = padding;
            }
        }
        Ok(())
    }

    fn to_bytes(&self) -> Result<Vec<u8>> {
        let count: u32 = self
            .entries
            .len()
            .try_into()
            .map_err(|_| damaged("ma za dużo plików"))?;
        let mut bytes = Vec::with_capacity(self.byte_len());
        let Version::Three(key) = self.version else {
            if self.version == Version::Two {
                bytes.extend_from_slice(V2_MAGIC);
                bytes.extend_from_slice(&count.to_le_bytes());
            }
            for entry in &self.entries {
                bytes.extend_from_slice(&entry.offset.to_le_bytes());
                bytes.extend_from_slice(&entry.blocks.to_le_bytes());
                let mut name = [0; OLD_NAME];
                name[..entry.name.len()].copy_from_slice(entry.name.as_bytes());
                bytes.extend_from_slice(&name);
            }
            return Ok(bytes);
        };
        let mut table = Vec::new();
        for entry in &self.entries {
            table.extend_from_slice(&entry.size.to_le_bytes());
            table.extend_from_slice(&entry.kind.to_le_bytes());
            table.extend_from_slice(&entry.offset.to_le_bytes());
            table.extend_from_slice(&(entry.blocks as u16).to_le_bytes());
            table.extend_from_slice(&entry.padding.to_le_bytes());
        }
        for entry in &self.entries {
            table.extend_from_slice(entry.name.as_bytes());
            table.push(0);
        }
        for value in [V3_MAGIC, 3, count, table.len() as u32] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        if let Some(key) = &key {
            encrypt(key, &mut bytes);
            encrypt(key, &mut table);
        }
        bytes.extend_from_slice(&self.trailer);
        bytes.extend(table);
        Ok(bytes)
    }
}

fn parse_old(bytes: &[u8]) -> Result<Vec<Entry>> {
    if !bytes.len().is_multiple_of(OLD_ENTRY) {
        return Err(damaged("ma niepełny spis plików"));
    }
    bytes
        .as_chunks::<OLD_ENTRY>()
        .0
        .iter()
        .map(|raw| {
            Ok(Entry {
                offset: u32_at(raw, 0),
                // W San Andreas druga połówka pola jest zawsze zerem.
                blocks: u32_at(raw, 4),
                name: name_at(&raw[8..])?,
                size: 0,
                kind: 0,
                padding: 0,
            })
        })
        .collect()
}

fn parse_v3(table: &[u8], count: usize) -> Result<Vec<Entry>> {
    let names_start = count
        .checked_mul(V3_ENTRY)
        .filter(|start| *start <= table.len())
        .ok_or_else(|| damaged("ma błędny spis plików"))?;
    let (raw, names) = table.split_at(names_start);
    let mut names = names.split(|b| *b == 0);
    raw.as_chunks::<V3_ENTRY>()
        .0
        .iter()
        .map(|raw| {
            let name = names.next().unwrap_or_default();
            Ok(Entry {
                size: u32_at(raw, 0),
                kind: u32_at(raw, 4),
                offset: u32_at(raw, 8),
                blocks: u16::from_le_bytes([raw[12], raw[13]]).into(),
                padding: u16::from_le_bytes([raw[14], raw[15]]),
                name: name_at(name)?,
            })
        })
        .collect()
}

/// Nazwy w archiwach gier są w ASCII; inna oznacza, że źle odczytaliśmy spis.
fn name_at(bytes: &[u8]) -> Result<String> {
    let name = bytes.split(|b| *b == 0).next().unwrap_or_default();
    if name.is_empty() || !name.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return Err(damaged("ma nieczytelny spis plików"));
    }
    Ok(String::from_utf8_lossy(name).into_owned())
}

fn is_v3(header: &[u8]) -> bool {
    u32_at(header, 0) == V3_MAGIC && u32_at(header, 4) == 3
}

// ---- szyfr spisu GTA IV ----

/// Szuka klucza w programie gry użytkownika. Nie rozpowszechniamy go z NotVanilla.
///
/// Dobry klucz poznajemy po tym, że odszyfrowany nim nagłówek ma właściwe znaczniki.
fn find_key(exe_dir: &Path, sealed: [u8; V3_SEALED]) -> Result<Key> {
    static FOUND: Mutex<Option<HashMap<PathBuf, Key>>> = Mutex::new(None);
    let mut cache = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = cache.get_or_insert_default();
    let opens = |key: &Key| {
        let mut header = sealed;
        decrypt(key, &mut header);
        is_v3(&header)
    };
    if let Some(key) = cache.get(exe_dir).filter(|key| opens(key)) {
        return Ok(*key);
    }
    let exe = exe_dir.join("GTAIV.exe");
    let bytes =
        fs::read(&exe).map_err(|_| damaged("jest zaszyfrowane, a nie ma obok programu gry"))?;
    for offset in (0..bytes.len().saturating_sub(31)).step_by(4) {
        let Some(Ok(key)) = bytes.get(offset..offset + 32).map(Key::try_from) else {
            continue;
        };
        // Klucz to dane losowe; pomijamy zera, tekst i powtórzenia bez szyfrowania.
        let mut seen = [false; 256];
        for byte in key {
            seen[usize::from(byte)] = true;
        }
        if seen.iter().filter(|s| **s).count() >= 20 && opens(&key) {
            cache.insert(exe_dir.to_path_buf(), key);
            return Ok(key);
        }
    }
    Err(damaged(
        "jest zaszyfrowane, a program gry nie zawiera pasującego klucza",
    ))
}

fn decrypt(key: &Key, data: &mut [u8]) {
    let cipher = Aes256::new(key.into());
    let (blocks, _) = Block::<Aes256>::slice_as_chunks_mut(data);
    for _ in 0..CIPHER_PASSES {
        cipher.decrypt_blocks(blocks);
    }
}

/// Końcówka krótsza niż blok szyfru zostaje jawna, tak jak w oryginalnych archiwach.
fn encrypt(key: &Key, data: &mut [u8]) {
    let cipher = Aes256::new(key.into());
    let (blocks, _) = Block::<Aes256>::slice_as_chunks_mut(data);
    for _ in 0..CIPHER_PASSES {
        cipher.encrypt_blocks(blocks);
    }
}

// ---- drobiazgi ----

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn block_number(block: u64) -> Result<u32> {
    block.try_into().map_err(|_| damaged("jest za duże"))
}

fn checked_size(size: u64) -> Result<u64> {
    if size > MAX_DIRECTORY {
        return Err(damaged("ma błędny spis plików"));
    }
    Ok(size)
}

fn read_up_to(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match file.read(&mut buffer[read..])? {
            0 => break,
            count => read += count,
        }
    }
    Ok(read)
}

fn damaged(reason: &str) -> Error {
    Error::Archive(reason.to_owned())
}

fn describe(path: &Path) -> String {
    format!("odczyt {}", path.display())
}
