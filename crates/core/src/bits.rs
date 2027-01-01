//! Rozpoznawanie programów Windows: 32 czy 64 bity i numer wersji.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use semver::Version;

/// Nagłówek, którego szukamy, leży zaraz na początku pliku.
pub(crate) const HEAD: usize = 4096;

/// Liczba bitów programu. Biblioteki .NET bez wskazanej architektury pasują do obu,
/// więc dla nich, tak jak dla innych plików, wynikiem jest `None`.
pub(crate) fn of_head(head: &[u8]) -> Option<u8> {
    let short = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    if !head.starts_with(b"MZ") {
        return None;
    }
    let start = usize::try_from(long(0x3c)?).ok().filter(|at| *at < HEAD)?;
    if head.get(start..start + 4)? != b"PE\0\0" {
        return None;
    }
    let optional = start + 24;
    // Piętnasty katalog nagłówka opcjonalnego opisuje kod .NET.
    let (bits, directories) = match short(start + 4)? {
        0x014c => (32, optional + 96),
        0x8664 => (64, optional + 112),
        _ => return None,
    };
    let managed = long(directories + 14 * 8).is_some_and(|address| address != 0);
    (bits == 64 || !managed).then_some(bits)
}

pub(crate) fn of_file(path: &Path) -> Option<u8> {
    let mut head = Vec::new();
    let file = File::open(path).ok()?;
    file.take(HEAD as u64).read_to_end(&mut head).ok()?;
    of_head(&head)
}

/// Największy fragment programu, w którym szukamy numeru wersji.
const MAX_RESOURCES: u64 = 32 * 1024 * 1024;

/// Wersja programu Windows zapisana w jego zasobach (sekcja `.rsrc`).
pub(crate) fn version_of(path: &Path) -> Option<Version> {
    let mut file = File::open(path).ok()?;
    let mut head = Vec::new();
    file.by_ref()
        .take(HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    of_head(&head)?;
    let short = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    let start = usize::try_from(long(0x3c)?).ok()?;
    let sections = start + 24 + usize::from(short(start + 20)?);
    let section = (0..usize::from(short(start + 6)?))
        .map(|number| sections + number * 40)
        .find(|at| head.get(*at..at + 8) == Some(b".rsrc\0\0\0"))?;
    let (size, offset) = (long(section + 16)?, long(section + 20)?);
    file.seek(SeekFrom::Start(offset.into())).ok()?;
    let mut data = Vec::new();
    file.take(u64::from(size).min(MAX_RESOURCES))
        .read_to_end(&mut data)
        .ok()?;
    // Stały początek struktury VS_FIXEDFILEINFO: znacznik i wersja formatu 1.0.
    let mark = [0xbd, 0x04, 0xef, 0xfe, 0, 0, 1, 0];
    let info = data.windows(16).find(|part| part.starts_with(&mark))?;
    let number = |at: usize| u64::from(u16::from_le_bytes([info[at], info[at + 1]]));
    Some(Version::new(number(10), number(8), number(14)))
}
