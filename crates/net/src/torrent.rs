//! Pobieranie i udostępnianie plików przez BitTorrent.

use std::fs;
use std::io::Write;
use std::net::{Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use librqbit::api::TorrentIdOrHash;
use librqbit::dht::Id20;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, CreateTorrentOptions, DhtSessionConfig,
    ListenerOptions, Session, SessionOptions, create_torrent,
};
use modnet_catalog::{Error, RemoteFile, Result};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::runtime::{Builder, Runtime};

const STEP: Duration = Duration::from_millis(150);

/// Jak długo czekamy na innych.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patience {
    /// Na pierwszą osobę, która ma plik.
    pub find: Duration,
    /// Na kolejne dane.
    pub stalled: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            find: Duration::from_secs(90),
            stalled: Duration::from_secs(180),
        }
    }
}

pub const TRACKERS: [&str; 3] = [
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
];

/// Sposób łączenia się z innymi; testy ograniczają go do własnego komputera.
#[derive(Debug, Clone)]
pub struct PeerOptions {
    /// Szukanie osób przez DHT, trackery i w sieci lokalnej.
    pub discovery: bool,
    /// Prośba do routera o otwarcie portu.
    pub upnp: bool,
    pub listen: SocketAddr,
    pub known: Vec<SocketAddr>,
}

impl Default for PeerOptions {
    fn default() -> Self {
        Self {
            discovery: true,
            upnp: false,
            listen: (Ipv6Addr::UNSPECIFIED, 0).into(),
            known: Vec::new(),
        }
    }
}

/// Plik udostępniany innym.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    pub info_hash: String,
    pub file: String,
    pub size: u64,
    pub name: String,
    pub version: String,
    pub mod_id: String,
    pub games: Vec<String>,
    /// Wpis w katalogu, jeśli to własna publikacja.
    pub event_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SharedStatus {
    pub shared: Shared,
    pub uploaded: u64,
    pub peers: usize,
    /// `false`, gdy plik zniknął albo sieć jest wyłączona.
    pub active: bool,
}

struct Running {
    runtime: Runtime,
    session: Arc<Session>,
}

pub struct Torrents {
    dir: PathBuf,
    options: Mutex<PeerOptions>,
    running: Mutex<Option<Arc<Running>>>,
    /// Pilnuje, by dwa wątki nie zmieniały naraz listy udostępnianych plików.
    index: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Torrent(format!("BitTorrent: {error:#}"))
}

impl Torrents {
    /// Niczego nie uruchamia; sieć startuje dopiero, gdy jest potrzebna.
    pub fn new(dir: PathBuf, options: PeerOptions) -> Self {
        Self {
            dir,
            options: Mutex::new(options),
            running: Mutex::new(None),
            index: Mutex::new(()),
        }
    }

    /// Zmiana działa od następnego uruchomienia sieci.
    pub fn set_upnp(&self, upnp: bool) {
        lock(&self.options).upnp = upnp;
    }

    fn start(&self) -> Result<Arc<Running>> {
        let mut slot = lock(&self.running);
        if let Some(running) = slot.as_ref() {
            return Ok(running.clone());
        }
        let options = lock(&self.options).clone();
        fs::create_dir_all(&self.dir)?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("modnet-siec")
            .enable_all()
            .build()?;
        let session_options = SessionOptions {
            dht: options.discovery.then(|| DhtSessionConfig {
                persistence: None,
                ..DhtSessionConfig::default()
            }),
            disable_trackers: !options.discovery,
            listen: Some(ListenerOptions {
                listen_addr: options.listen,
                enable_upnp_port_forwarding: options.upnp,
                ..ListenerOptions::default()
            }),
            disable_local_service_discovery: !options.discovery,
            ..SessionOptions::default()
        };
        let session = runtime
            .block_on(Session::new_with_opts(self.dir.clone(), session_options))
            .map_err(failed)?;
        let running = Arc::new(Running { runtime, session });
        *slot = Some(running.clone());
        Ok(running)
    }

    /// Zatrzymuje wszystkie połączenia.
    pub fn stop(&self) {
        let Some(running) = lock(&self.running).take() else {
            return;
        };
        // Wolny tracker nie może wstrzymywać zamykania programu.
        running.runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(3), running.session.stop()).await;
        });
        if let Ok(Running { runtime, session }) = Arc::try_unwrap(running) {
            drop(session);
            runtime.shutdown_background();
        }
    }

    /// Adres, pod którym czekamy na połączenia.
    pub fn address(&self) -> Option<SocketAddr> {
        lock(&self.running).as_ref()?.session.listen_addr()
    }

    /// Wznawia udostępnianie plików z poprzednich uruchomień.
    pub fn resume(&self) {
        for shared in self.shared() {
            // Brakujący plik nie może zablokować pozostałych; `status` pokaże go jako nieaktywny.
            let _ = self.seed(&shared.info_hash);
        }
    }

    fn seed(&self, info_hash: &str) -> Result<()> {
        let folder = self.dir.join(info_hash);
        let torrent = fs::read(self.torrent_file(info_hash))?;
        if !folder.is_dir() {
            return Err(failed("brak udostępnianego pliku"));
        }
        let running = self.start()?;
        let options = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(path_text(&folder)?),
            initial_peers: self.known_peers(),
            ..AddTorrentOptions::default()
        };
        running
            .runtime
            .block_on(
                running
                    .session
                    .add_torrent(AddTorrent::from_bytes(torrent), Some(options)),
            )
            .map_err(failed)?;
        Ok(())
    }

    fn known_peers(&self) -> Option<Vec<SocketAddr>> {
        let known = lock(&self.options).known.clone();
        (!known.is_empty()).then_some(known)
    }

    fn torrent_file(&self, info_hash: &str) -> PathBuf {
        self.dir.join(format!("{info_hash}.torrent"))
    }

    /// Miejsce udostępnianego pliku na dysku.
    pub(crate) fn file(&self, shared: &Shared) -> PathBuf {
        self.dir.join(&shared.info_hash).join(&shared.file)
    }

    /// Odkłada kopię pliku, która przetrwa zniknięcie oryginału.
    pub(crate) fn stage(&self, source: &Path) -> Result<(TempDir, PathBuf)> {
        fs::create_dir_all(&self.dir)?;
        let staging = tempfile::Builder::new()
            .prefix(".nowy-")
            .tempdir_in(&self.dir)?;
        let target = staging.path().join("plik");
        copy(source, &target)?;
        Ok((staging, target))
    }

    /// Kopiuje plik do folderu udostępnianych i zaczyna go wysyłać chętnym.
    pub fn share(
        &self,
        source: &Path,
        file: &str,
        describe: impl FnOnce(String, u64) -> Shared,
    ) -> Result<Shared> {
        let running = self.start()?;
        let staging = tempfile::Builder::new()
            .prefix(".nowy-")
            .tempdir_in(&self.dir)?;
        let copy = staging.path().join(file);
        let size = fs::copy(source, &copy)?;
        let torrent = running
            .runtime
            .block_on(async {
                let options = CreateTorrentOptions {
                    name: Some(file),
                    trackers: TRACKERS.iter().map(|t| (*t).to_owned()).collect(),
                    piece_length: None,
                };
                create_torrent(&copy, options, &BlockingSpawner::new(1)).await
            })
            .map_err(failed)?;
        let info_hash = torrent.info_hash().as_string();
        let folder = self.dir.join(&info_hash);
        if !folder.exists() {
            fs::rename(staging.keep(), &folder)?;
        }
        let bytes = torrent.as_bytes().map_err(failed)?;
        fs::write(self.torrent_file(&info_hash), &bytes)?;
        let shared = describe(info_hash, size);
        self.seed(&shared.info_hash)?;
        self.remember(shared.clone())?;
        Ok(shared)
    }

    /// Pobiera plik do `dir`. Gdy `keep` ma opis, plik zostaje też udostępniony innym.
    pub(crate) fn download(
        &self,
        file: &RemoteFile,
        info_hash: &str,
        dir: &Path,
        keep: Option<Shared>,
        patience: Patience,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        let target = dir.join(&file.name);
        let folder = self.dir.join(info_hash);
        if self.shared().iter().any(|s| s.info_hash == info_hash) {
            // Plik już tu jest, np. po odinstalowaniu moda.
            let own = folder.join(&file.name);
            if fs::metadata(&own).is_ok_and(|m| m.len() == file.size) {
                copy(&own, &target)?;
                progress(file.size);
                return Ok(target);
            }
        }
        let running = self.start()?;
        let id = TorrentIdOrHash::Hash(hash(info_hash)?);
        let result = running.runtime.block_on(self.fetch(
            &running.session,
            file,
            info_hash,
            &folder,
            patience,
            progress,
        ));
        let finished = result.and_then(|torrent| {
            copy(&folder.join(&file.name), &target)?;
            if keep.is_some() {
                fs::write(self.torrent_file(info_hash), torrent)?;
            }
            Ok(())
        });
        match (finished, keep) {
            (Ok(()), Some(shared)) => self.remember(shared)?,
            (finished, _) => {
                // Torrenta nie ma w sesji, jeśli nikogo z plikiem nie znaleziono.
                let _ = running.runtime.block_on(running.session.delete(id, false));
                // Folder należy wyłącznie do tego torrenta.
                let _ = fs::remove_dir_all(&folder);
                finished?;
            }
        }
        Ok(target)
    }

    async fn fetch(
        &self,
        session: &Arc<Session>,
        file: &RemoteFile,
        info_hash: &str,
        folder: &Path,
        patience: Patience,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<Vec<u8>> {
        // Gdy nikt ze znanych osób nie odpowiada, biblioteka od razu zgłasza błąd.
        // Ktoś może się jednak zaraz pojawić, więc o rezygnacji decyduje limit czasu niżej.
        let listing = async {
            loop {
                let options = AddTorrentOptions {
                    list_only: true,
                    initial_peers: self.known_peers(),
                    ..AddTorrentOptions::default()
                };
                let torrent = AddTorrent::from_url(file.url.as_str());
                if let Ok(listing) = session.add_torrent(torrent, Some(options)).await {
                    break listing;
                }
                tokio::time::sleep(STEP).await;
            }
        };
        let start = Instant::now();
        tokio::pin!(listing);
        let listing = loop {
            tokio::select! {
                listing = &mut listing => break listing,
                () = tokio::time::sleep(STEP) => {
                    if !progress(0) {
                        return Err(Error::Cancelled);
                    }
                    if start.elapsed() > patience.find {
                        return Err(Error::Torrent(
                            "nikt nie udostępnia teraz tego pliku; spróbuj później".into(),
                        ));
                    }
                }
            }
        };
        let AddTorrentResponse::ListOnly(listing) = listing else {
            return Err(failed("plik jest już pobierany"));
        };
        // Torrent musi zawierać dokładnie to, co obiecał podpisany wpis.
        let files: Vec<(PathBuf, u64)> = listing
            .info
            .iter_file_details()
            .map(|f| (f.filename.to_pathbuf(), f.len))
            .collect();
        if files != [(PathBuf::from(&file.name), file.size)]
            || listing.info_hash.as_string() != info_hash
        {
            return Err(Error::Response(
                "torrent zawiera coś innego, niż podaje wpis w katalogu".into(),
            ));
        }
        let mut peers = listing.seen_peers;
        peers.extend(self.known_peers().unwrap_or_default());
        let options = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(path_text(folder)?),
            initial_peers: Some(peers),
            ..AddTorrentOptions::default()
        };
        let torrent = listing.torrent_bytes.to_vec();
        let handle = session
            .add_torrent(AddTorrent::from_bytes(listing.torrent_bytes), Some(options))
            .await
            .map_err(failed)?
            .into_handle()
            .ok_or_else(|| failed("nie udało się rozpocząć pobierania"))?;
        let (mut best, mut changed) = (0, Instant::now());
        loop {
            let stats = handle.stats();
            if let Some(error) = stats.error {
                return Err(failed(error));
            }
            if stats.finished {
                progress(file.size);
                return Ok(torrent);
            }
            // Pełny pasek oznaczałby instalowanie, a trwa jeszcze sprawdzanie danych.
            if !progress(stats.progress_bytes.min(file.size.saturating_sub(1))) {
                return Err(Error::Cancelled);
            }
            if stats.progress_bytes > best {
                (best, changed) = (stats.progress_bytes, Instant::now());
            } else if changed.elapsed() > patience.stalled {
                return Err(Error::Torrent(
                    "pobieranie stanęło, bo nikt nie wysyła już tego pliku".into(),
                ));
            }
            tokio::time::sleep(STEP).await;
        }
    }

    // ---- lista udostępnianych ----

    fn index_file(&self) -> PathBuf {
        self.dir.join("udostepniane.json")
    }

    pub fn shared(&self) -> Vec<Shared> {
        let list: Vec<Shared> = fs::read(self.index_file())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Skrót jest częścią ścieżki, więc ręcznie zmieniony plik nie może nim manipulować.
        list.into_iter()
            .filter(|s| hash(&s.info_hash).is_ok())
            .collect()
    }

    fn save_index(&self, list: &[Shared]) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(list).map_err(std::io::Error::from)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        temp.write_all(&bytes)?;
        temp.persist(self.index_file()).map_err(|e| e.error)?;
        Ok(())
    }

    pub(crate) fn remember(&self, shared: Shared) -> Result<()> {
        let _guard = lock(&self.index);
        let mut list = self.shared();
        list.retain(|s| s.info_hash != shared.info_hash);
        list.push(shared);
        self.save_index(&list)
    }

    /// Kończy udostępnianie i usuwa kopię pliku. Zainstalowany mod zostaje.
    pub fn forget(&self, info_hash: &str) -> Result<()> {
        let id = TorrentIdOrHash::Hash(hash(info_hash)?);
        let running = lock(&self.running).clone();
        if let Some(running) = running {
            // Torrenta może nie być w sesji, jeśli wcześniej brakowało pliku.
            let _ = running.runtime.block_on(running.session.delete(id, false));
        }
        let _guard = lock(&self.index);
        let mut list = self.shared();
        list.retain(|s| s.info_hash != info_hash);
        self.save_index(&list)?;
        for result in [
            fs::remove_dir_all(self.dir.join(info_hash)),
            fs::remove_file(self.torrent_file(info_hash)),
        ] {
            match result {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn status(&self) -> Vec<SharedStatus> {
        let running = lock(&self.running).clone();
        self.shared()
            .into_iter()
            .map(|shared| {
                let handle = running.as_ref().and_then(|running| {
                    let id = TorrentIdOrHash::Hash(hash(&shared.info_hash).ok()?);
                    running.session.get(id)
                });
                let stats = handle.map(|handle| handle.stats());
                let live = stats.as_ref().and_then(|s| s.live.as_ref());
                SharedStatus {
                    uploaded: stats.as_ref().map_or(0, |s| s.uploaded_bytes),
                    peers: live.map_or(0, |l| l.snapshot.peer_stats.live as usize),
                    active: stats.as_ref().is_some_and(|s| s.error.is_none()),
                    shared,
                }
            })
            .collect()
    }
}

impl Drop for Torrents {
    fn drop(&mut self) {
        self.stop();
    }
}

fn hash(text: &str) -> Result<Id20> {
    if crate::event::from_hex(text).is_none_or(|bytes| bytes.len() != 20) {
        return Err(failed("zły skrót pliku"));
    }
    text.parse().map_err(failed)
}

fn path_text(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| failed("ścieżka ma niedozwolone znaki"))
}

/// Dowiązanie twarde oszczędza miejsce, a gdy się nie da, robimy zwykłą kopię.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to).or_else(|_| fs::copy(from, to).map(drop))
}
