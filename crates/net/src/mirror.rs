//! Kopie plików z innych serwisów, krążące między użytkownikami.
//!
//! Sumę kontrolną zawsze podaje pierwotne źródło pliku (GitHub, GameBanana albo profil gry),
//! więc wpis z sieci wskazuje tylko, skąd pobrać bajty. Podmieniony plik nie przejdzie
//! sprawdzenia i zostanie pobrany ze źródła.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use modnet_catalog::sums::Sums;
use modnet_catalog::text::{clean, safe_name};
use modnet_catalog::{
    AddonRelease, AddonSource, Catalog, Checksum, Details, Entry, Error, GameRef, Page, RemoteFile,
    Requirement, Result, Sort,
};
use modnet_core::profile::Addon;
use serde_json::json;

use crate::event::{Event, FILE_KIND, from_hex};
use crate::identity::Identity;
use crate::network::{Network, now};
use crate::release::magnet;
use crate::torrent::{Patience, Shared, TRACKERS};

/// Źródło i tak ma ten plik, więc na innych użytkowników czekamy krótko.
const PATIENCE: Patience = Patience {
    find: Duration::from_secs(12),
    stalled: Duration::from_secs(15),
};
/// Tyle różnych torrentów próbujemy; podrobione wpisy nie mogą wstrzymywać pobierania.
const ATTEMPTS: usize = 2;
const LIMIT: u32 = 50;

/// Torrent z kopią pliku.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Copy {
    info_hash: String,
    sha256: String,
}

impl Copy {
    /// Nazwa zależy tylko od treści, więc każdy, kto ma plik, tworzy identyczny torrent.
    pub(crate) fn file(sha256: &str) -> String {
        format!("{sha256}.bin")
    }

    fn from_event(event: &Event, file: &RemoteFile) -> Option<Self> {
        let first = |name: &str| event.tag(name)?.first().cloned();
        let copy = Self {
            info_hash: first("i")?,
            sha256: first("x")?,
        };
        let is_hash = |text: &str, len| from_hex(text).is_some_and(|bytes| bytes.len() == len);
        let valid = event.kind == FILE_KIND
            && is_hash(&copy.info_hash, 20)
            && is_hash(&copy.sha256, 32)
            && first("size")?.parse() == Ok(file.size)
            && !matches!(&file.checksum, Some(Checksum::Sha256(sum))
                if !sum.eq_ignore_ascii_case(&copy.sha256));
        (valid && event.is_authentic()).then_some(copy)
    }
}

/// Znacznik, po którym przekaźnik znajduje plik o danej sumie.
fn sum_tag(checksum: &Checksum) -> String {
    match checksum {
        Checksum::Md5(sum) => format!("modnet-md5-{}", sum.to_lowercase()),
        Checksum::Sha256(sum) => format!("modnet-sha256-{}", sum.to_lowercase()),
    }
}

impl Network {
    /// Kopie pliku ogłoszone w sieci, od najczęściej ogłaszanej.
    fn copies(&self, file: &RemoteFile, checksum: &Checksum) -> Vec<Copy> {
        let filter = json!({"kinds": [FILE_KIND], "#t": [sum_tag(checksum)], "limit": LIMIT});
        // Bez przekaźników zostaje zwykłe źródło.
        let events = self.ask(&[filter]).unwrap_or_default();
        let mut counts: HashMap<Copy, usize> = HashMap::new();
        for copy in events.iter().filter_map(|e| Copy::from_event(e, file)) {
            *counts.entry(copy).or_default() += 1;
        }
        let mut copies: Vec<_> = counts.into_iter().collect();
        copies.sort_by(|(a, x), (b, y)| y.cmp(x).then_with(|| a.info_hash.cmp(&b.info_hash)));
        copies.into_iter().map(|(copy, _)| copy).collect()
    }

    /// Pobiera plik od innych użytkowników. `None` oznacza, że trzeba go wziąć ze źródła.
    pub fn fetch_copy(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<Option<PathBuf>> {
        let Some(checksum) = file.checksum.as_ref().filter(|_| self.config().mirrors) else {
            return Ok(None);
        };
        for copy in self.copies(file, checksum).into_iter().take(ATTEMPTS) {
            let remote = RemoteFile {
                name: Copy::file(&copy.sha256),
                url: magnet(&copy.info_hash, &TRACKERS),
                ..file.clone()
            };
            let hash = &copy.info_hash;
            let torrents = self.torrents();
            let path = match torrents.download(&remote, hash, dir, None, PATIENCE, progress) {
                Ok(path) => path,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(_) => continue,
            };
            if Sums::of(&path)?.matches(checksum) {
                let target = dir.join(safe_name(&file.name));
                fs::rename(&path, &target)?;
                return Ok(Some(target));
            }
            fs::remove_file(&path)?;
        }
        Ok(None)
    }

    /// Zaczyna w tle wysyłać innym plik pobrany ze źródła, jeśli użytkownik na to pozwala.
    /// Ogłasza go tylko wtedy, gdy nikt jeszcze tego nie zrobił.
    pub fn offer_copy(self: &Arc<Self>, file: &RemoteFile, path: &Path) -> Option<JoinHandle<()>> {
        let config = self.config();
        let checksum = file
            .checksum
            .clone()
            .filter(|_| config.mirrors && config.sharing)?;
        // Plik źródłowy zniknie zaraz po instalacji.
        let (staging, copy) = self.torrents().stage(path).ok()?;
        let (network, file) = (self.clone(), file.clone());
        Some(thread::spawn(move || {
            // Instalacja już się udała, a brak kopii w sieci nikomu nie szkodzi.
            let _ = network.share_copy(&file, &checksum, &copy, None);
            drop(staging);
        }))
    }

    /// `owner` wskazuje, dlaczego plik jest udostępniany; domyślnie to zwykła kopia pobranego.
    pub(crate) fn share_copy(
        &self,
        file: &RemoteFile,
        checksum: &Checksum,
        path: &Path,
        owner: Option<&str>,
    ) -> Result<()> {
        let sums = Sums::of(path)?;
        if !sums.matches(checksum) {
            return Err(Error::Checksum(file.name.clone()));
        }
        let name = Copy::file(&sums.sha256);
        let known = self
            .torrents()
            .shared()
            .into_iter()
            .find(|s| s.file == name);
        let shared = match known {
            Some(mut shared) => {
                if let Some(owner) = owner.filter(|owner| *owner != shared.mod_id) {
                    owner.clone_into(&mut shared.mod_id);
                    self.torrents().remember(shared.clone())?;
                }
                shared
            }
            None => self
                .torrents()
                .share(path, &name, |info_hash, size| Shared {
                    info_hash,
                    file: name.clone(),
                    size,
                    name: clean(&file.name),
                    version: String::new(),
                    mod_id: owner.unwrap_or(&name).to_owned(),
                    games: Vec::new(),
                    event_id: None,
                })?,
        };
        let announced = self.copies(file, checksum);
        if announced.iter().any(|c| c.info_hash == shared.info_hash) {
            return Ok(());
        }
        let tag = |name: &str, value: String| vec![name.to_owned(), value];
        let address = magnet(&shared.info_hash, &TRACKERS);
        let tags = vec![
            tag("url", address.clone()),
            tag("magnet", address),
            tag("m", "application/octet-stream".into()),
            tag("x", sums.sha256.clone()),
            tag("i", shared.info_hash),
            tag("size", shared.size.to_string()),
            tag("t", sum_tag(&Checksum::Md5(sums.md5))),
            tag("t", sum_tag(&Checksum::Sha256(sums.sha256))),
        ];
        // Jednorazowy klucz: wpis nie łączy pobranych plików z kluczem wydawcy.
        let identity = Identity::generate();
        let event = Event::sign(&identity, now(), FILE_KIND, tags, String::new());
        let (accepted, refused) = self.announce(&event);
        if accepted.is_empty() {
            return Err(Error::Publish(format!("{refused:?}")));
        }
        Ok(())
    }
}

/// Źródło plików, które najpierw pyta innych użytkowników sieci NotVanilla.
pub struct PeerFirst<S: ?Sized> {
    network: Arc<Network>,
    source: Arc<S>,
    /// Adresy plików, których autor nie pozwala rozdawać.
    direct: Mutex<HashSet<String>>,
}

impl<S: ?Sized> PeerFirst<S> {
    pub fn new(network: Arc<Network>, source: Arc<S>) -> Self {
        Self {
            network,
            source,
            direct: Mutex::default(),
        }
    }

    fn fetch(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
        original: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<PathBuf> {
        let direct = self.direct.lock().unwrap_or_else(PoisonError::into_inner);
        let only_author = direct.contains(&file.url);
        drop(direct);
        if only_author {
            return original();
        }
        let path = match self.network.fetch_copy(file, dir, progress)? {
            Some(path) => path,
            None => original()?,
        };
        self.network.offer_copy(file, &path);
        Ok(path)
    }
}

impl<S: AddonSource + ?Sized> AddonSource for PeerFirst<S> {
    fn latest(&self, addon: &Addon) -> Result<AddonRelease> {
        let release = self.source.latest(addon)?;
        if addon.no_copies {
            let mut direct = self.direct.lock().unwrap_or_else(PoisonError::into_inner);
            direct.insert(release.file.url.clone());
        }
        Ok(release)
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        self.fetch(file, dir, progress, || {
            self.source.download(file, dir, progress)
        })
    }
}

impl<S: Catalog + ?Sized> Catalog for PeerFirst<S> {
    fn browse(&self, game: &GameRef, query: &str, sort: Sort, page: u32) -> Result<Page> {
        self.source.browse(game, query, sort, page)
    }

    fn details(&self, entry: &Entry) -> Result<Details> {
        self.source.details(entry)
    }

    fn latest(&self, game: &GameRef, id: &str, origin: Option<&str>) -> Result<Option<Entry>> {
        self.source.latest(game, id, origin)
    }

    fn files(&self, entry: &Entry) -> Result<Vec<RemoteFile>> {
        self.source.files(entry)
    }

    fn requirements(&self, entry: &Entry) -> Result<Vec<Requirement>> {
        self.source.requirements(entry)
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        self.fetch(file, dir, progress, || {
            self.source.download(file, dir, progress)
        })
    }

    fn image(&self, url: &str) -> Result<Vec<u8>> {
        self.source.image(url)
    }
}
