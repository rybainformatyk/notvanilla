//! Magazyn treści plików, adresowany skrótem BLAKE3.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::error::{Error, IoContext, Result};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct BlobId(String);

impl From<BlobId> for String {
    fn from(id: BlobId) -> Self {
        id.0
    }
}

impl TryFrom<String> for BlobId {
    type Error = String;

    fn try_from(raw: String) -> std::result::Result<Self, String> {
        let valid = raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if valid {
            Ok(Self(raw))
        } else {
            Err(format!("zły skrót pliku {raw:?}"))
        }
    }
}

impl BlobId {
    fn from_hasher(hasher: &blake3::Hasher) -> Self {
        Self(hasher.finalize().to_hex().to_string())
    }
}

/// Zapisuje dane i po drodze liczy ich skrót.
struct HashingWriter<W> {
    inner: W,
    hasher: blake3::Hasher,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[derive(Debug)]
pub struct Store {
    blobs: PathBuf,
    tmp: PathBuf,
}

impl Store {
    pub fn open(meta_dir: &Path) -> Result<Self> {
        let store = Self {
            blobs: meta_dir.join("store"),
            tmp: meta_dir.join("tmp"),
        };
        // Pliki tymczasowe mogły zostać po przerwanej operacji.
        if store.tmp.exists() {
            fs::remove_dir_all(&store.tmp).context(|| "czyszczenie plików tymczasowych".into())?;
        }
        for dir in [&store.blobs, &store.tmp] {
            fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
        }
        Ok(store)
    }

    pub fn put(&self, fill: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<BlobId> {
        let temp = self.temp_file()?;
        let mut writer = HashingWriter {
            inner: temp,
            hasher: blake3::Hasher::new(),
        };
        fill(&mut writer)?;
        let id = BlobId::from_hasher(&writer.hasher);
        let target = self.path(&id);
        // Istniejący plik też zastępujemy: to naprawia ewentualne uszkodzenie.
        finish(writer.inner, &target)?;
        Ok(id)
    }

    pub fn put_bytes(&self, bytes: &[u8]) -> Result<BlobId> {
        self.put(|sink| sink.write_all(bytes).context(|| "zapis w magazynie".into()))
    }

    pub fn put_file(&self, path: &Path) -> Result<BlobId> {
        self.put(|sink| {
            let mut file = File::open(path).context(|| format!("odczyt {}", path.display()))?;
            io::copy(&mut file, sink).context(|| format!("kopiowanie {}", path.display()))?;
            Ok(())
        })
    }

    /// Atomowo umieszcza treść w `target`, sprawdzając jej skrót.
    pub fn deploy(&self, id: &BlobId, target: &Path) -> Result<()> {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).context(|| format!("tworzenie {}", parent.display()))?;
        }
        let mut blob = File::open(self.path(id)).map_err(|_| Error::CorruptBlob(id.0.clone()))?;
        let mut writer = HashingWriter {
            inner: self.temp_file()?,
            hasher: blake3::Hasher::new(),
        };
        io::copy(&mut blob, &mut writer).context(|| format!("zapis {}", target.display()))?;
        if BlobId::from_hasher(&writer.hasher) != *id {
            return Err(Error::CorruptBlob(id.0.clone()));
        }
        finish(writer.inner, target)
    }

    pub fn size(&self, id: &BlobId) -> u64 {
        fs::metadata(self.path(id)).map_or(0, |meta| meta.len())
    }

    /// Plik z treścią, sprawdzony pod kątem uszkodzeń.
    pub fn checked_path(&self, id: &BlobId) -> Result<PathBuf> {
        let path = self.path(id);
        if hash_file(&path)?.as_ref() != Some(id) {
            return Err(Error::CorruptBlob(id.0.clone()));
        }
        Ok(path)
    }

    pub fn read(&self, id: &BlobId) -> Result<Vec<u8>> {
        let path = self.checked_path(id)?;
        fs::read(&path).context(|| format!("odczyt {}", path.display()))
    }

    /// Usuwa treści, do których nic się już nie odwołuje.
    pub fn retain(&self, used: &BTreeSet<&BlobId>) {
        let Ok(entries) = fs::read_dir(&self.blobs) else {
            return;
        };
        for entry in entries.flatten() {
            let id = entry
                .file_name()
                .into_string()
                .ok()
                .and_then(|name| BlobId::try_from(name).ok());
            if id.is_some_and(|id| !used.contains(&id)) {
                // Nieudane sprzątanie kosztuje tylko miejsce na dysku.
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn path(&self, id: &BlobId) -> PathBuf {
        self.blobs.join(&id.0)
    }

    fn temp_file(&self) -> Result<NamedTempFile> {
        NamedTempFile::new_in(&self.tmp).context(|| "tworzenie pliku tymczasowego".into())
    }
}

/// Skrót początku pliku i jego długość; wystarcza, by zauważyć aktualizację programu.
pub fn fingerprint(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    let file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.take(4096).read_to_end(&mut head).ok()?;
    Some(format!("{}-{length}", blake3::hash(&head).to_hex()))
}

/// Skrót pliku albo `None`, gdy plik nie istnieje.
pub fn hash_file(path: &Path) -> Result<Option<BlobId>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context(|| format!("odczyt {}", path.display())),
    };
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .context(|| format!("odczyt {}", path.display()))?;
        if read == 0 {
            return Ok(Some(BlobId::from_hasher(&hasher)));
        }
        hasher.update(&buffer[..read]);
    }
}

pub fn write_atomic(dir: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = NamedTempFile::new_in(dir).context(|| "tworzenie pliku tymczasowego".into())?;
    temp.write_all(bytes)
        .context(|| format!("zapis {}", target.display()))?;
    finish(temp, target)
}

/// Utrwala plik na dysku i przenosi go pod docelową nazwę.
fn finish(temp: NamedTempFile, target: &Path) -> Result<()> {
    let describe = || format!("zapis {}", target.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Podmieniany plik zachowuje swoje prawa, nowy dostaje zwykłe
        // (pliki tymczasowe mają 0600, czego gra mogłaby nie odczytać).
        let mode = fs::metadata(target).map_or(0o644, |m| m.permissions().mode() & 0o777);
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))
            .context(describe)?;
    }
    temp.as_file().sync_all().context(describe)?;
    temp.persist(target)
        .map_err(|e| e.error)
        .context(describe)?;
    #[cfg(unix)]
    if let Some(parent) = target.parent() {
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .context(describe)?;
    }
    Ok(())
}
