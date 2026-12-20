//! Rozpoznawanie 32- i 64-bitowych programów Windows po nagłówku pliku.

use std::fs::File;
use std::io::Read;
use std::path::Path;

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
