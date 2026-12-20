//! Katalog modów rozproszony między przekaźnikami Nostr.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use modnet_catalog::{Catalog, Details, Entry, Error, GameRef, Page, RemoteFile, Result, Sort};
use modnet_core::Package;
use serde_json::{Value, json};

use crate::event::{DELETE_KIND, Event, TORRENT_KIND};
use crate::identity::Identity;
use crate::relay;
use crate::release::{Release, game_tag};
use crate::torrent::{Patience, PeerOptions, Shared, TRACKERS, Torrents};

pub const DEFAULT_RELAYS: [&str; 4] = [
    "wss://relay.damus.io",
    "wss://nos.lol",
    "wss://relay.primal.net",
    "wss://nostr.mom",
];
/// Tak długo nie pytamy przekaźników ponownie o tę samą grę.
const FRESH: Duration = Duration::from_secs(120);
const LIMIT: u32 = 500;
const PER_PAGE: usize = 30;

#[derive(Debug, Clone)]
pub struct Config {
    pub relays: Vec<String>,
    /// Wysyłanie innym także modów pobranych od kogoś.
    pub sharing: bool,
    /// Pliki z innych serwisów najpierw od użytkowników sieci.
    pub mirrors: bool,
    pub upnp: bool,
    /// Wydawcy ukryci przez użytkownika.
    pub blocked: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            relays: DEFAULT_RELAYS.map(str::to_owned).into(),
            sharing: false,
            mirrors: false,
            upnp: false,
            blocked: Vec::new(),
        }
    }
}

/// Wynik publikacji: kto przyjął wpis, a kto odmówił i dlaczego.
#[derive(Debug, Clone)]
pub struct Publication {
    pub shared: Shared,
    pub accepted: Vec<String>,
    pub refused: Vec<(String, String)>,
}

type Cache = HashMap<String, (Instant, Vec<Release>)>;

pub struct Network {
    config: RwLock<Config>,
    key_file: PathBuf,
    torrents: Torrents,
    cache: Mutex<Cache>,
}

/// Sprawdza adres przekaźnika wpisany przez użytkownika.
pub fn check_relay(url: &str) -> std::result::Result<(), String> {
    relay::check_url(url).map(drop)
}

impl Network {
    /// `dir` to folder na udostępniane pliki, `key_file` na klucz użytkownika.
    pub fn new(dir: PathBuf, key_file: PathBuf, config: Config, peers: PeerOptions) -> Self {
        let peers = PeerOptions {
            upnp: config.upnp,
            ..peers
        };
        Self {
            torrents: Torrents::new(dir, peers),
            config: RwLock::new(config),
            key_file,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn set_config(&self, config: Config) {
        self.torrents.set_upnp(config.upnp);
        let mut current = self.config.write().unwrap_or_else(PoisonError::into_inner);
        if current.relays != config.relays {
            self.refresh();
        }
        *current = config;
    }

    /// Następne szukanie zapyta przekaźniki od nowa.
    pub fn refresh(&self) {
        self.cache().clear();
    }

    pub(crate) fn config(&self) -> Config {
        let config = self.config.read().unwrap_or_else(PoisonError::into_inner);
        config.clone()
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn torrents(&self) -> &Torrents {
        &self.torrents
    }

    pub fn identity(&self) -> Result<Identity> {
        Ok(Identity::load_or_create(&self.key_file)?)
    }

    /// Pyta wszystkie przekaźniki naraz. Błąd zwraca dopiero, gdy żaden nie odpowiedział.
    pub(crate) fn ask(&self, filters: &[Value]) -> Result<Vec<Event>> {
        let relays = self.config().relays;
        if relays.is_empty() {
            return Err(network("lista przekaźników jest pusta".into()));
        }
        let answers = each(&relays, |url| relay::query(url, filters));
        let mut events: BTreeMap<String, Event> = BTreeMap::new();
        let mut errors = Vec::new();
        for (url, answer) in answers {
            match answer {
                Ok(found) => {
                    for event in found {
                        // Fałszywka z jednego przekaźnika nie może zasłonić prawdziwego wpisu.
                        let known = events.get(&event.id).is_some_and(Event::is_authentic);
                        if !known {
                            events.insert(event.id.clone(), event);
                        }
                    }
                }
                Err(error) => errors.push(format!("{url}: {error}")),
            }
        }
        if errors.len() == relays.len() {
            return Err(network(errors.join("; ")));
        }
        Ok(events.into_values().collect())
    }

    /// Najnowsze wersje modów do gry, od ostatnio dodanych.
    fn releases(&self, game: &str) -> Result<Vec<Release>> {
        if let Some((at, releases)) = self.cache().get(game)
            && at.elapsed() < FRESH
        {
            return Ok(releases.clone());
        }
        let tag = game_tag(game);
        let filter = json!({"kinds": [TORRENT_KIND], "#t": [tag], "limit": LIMIT});
        let events = self.ask(&[filter])?;
        let mut releases: Vec<Release> = events
            .iter()
            .filter_map(Release::from_event)
            // Przekaźnik może odesłać coś innego, niż prosiliśmy.
            .filter(|release| release.games.iter().any(|g| g == game))
            .collect();
        let ids: Vec<&str> = releases.iter().map(|r| r.event_id.as_str()).collect();
        let deleted = self.deleted(&ids);
        releases.retain(|r| !deleted.contains(&(r.publisher.clone(), r.event_id.clone())));
        let releases = newest(releases);
        let stored = (Instant::now(), releases.clone());
        self.cache().insert(game.to_owned(), stored);
        Ok(releases)
    }

    /// Wpisy wycofane przez ich wydawców: pary (wydawca, wpis).
    pub(crate) fn deleted(&self, ids: &[&str]) -> HashSet<(String, String)> {
        if ids.is_empty() {
            return HashSet::new();
        }
        let filters: Vec<Value> = ids
            .chunks(100)
            .map(|ids| json!({"kinds": [DELETE_KIND], "#e": ids}))
            .collect();
        // Bez tej odpowiedzi co najwyżej zobaczymy wpis, który miał zniknąć.
        let events = self.ask(&filters).unwrap_or_default();
        events
            .iter()
            .filter(|e| e.kind == DELETE_KIND && e.is_authentic())
            .flat_map(|e| {
                let ids = e.tags_named("e").filter_map(|tag| tag.first());
                ids.map(|id| (e.pubkey.clone(), id.clone()))
            })
            .collect()
    }

    fn find(&self, wanted: impl Fn(&Release) -> bool) -> Result<Release> {
        let cache = self.cache();
        let mut all = cache.values().flat_map(|(_, releases)| releases);
        all.find(|r| wanted(r))
            .cloned()
            .ok_or_else(|| Error::Response("wpisu nie ma już w katalogu; odśwież listę".into()))
    }

    /// Udostępnia gotową paczkę i ogłasza ją w katalogu.
    pub fn publish(&self, package: &Path, description: &str) -> Result<Publication> {
        let is_zip = package
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if !is_zip || !package.is_file() {
            return Err(Error::Publish("paczka musi być plikiem ZIP".into()));
        }
        let manifest = Package::open(package)
            .map_err(|e| Error::Publish(e.to_string()))?
            .manifest()
            .clone();
        let identity = self.identity()?;
        let file = format!("{}-{}.zip", manifest.id, manifest.version);
        let mut shared = self
            .torrents
            .share(package, &file, |info_hash, size| Shared {
                info_hash,
                file: file.clone(),
                size,
                name: manifest.name.clone(),
                version: manifest.version.to_string(),
                mod_id: manifest.id.clone(),
                games: manifest.games.clone(),
                event_id: None,
            })?;
        let release = Release {
            event_id: String::new(),
            publisher: identity.public_key(),
            created_at: now(),
            id: manifest.id,
            name: manifest.name,
            version: manifest.version,
            author: manifest.authors.join(", "),
            description: description.to_owned(),
            license: manifest.license.unwrap_or_default(),
            games: manifest.games,
            info_hash: shared.info_hash.clone(),
            file,
            size: shared.size,
            trackers: TRACKERS.map(str::to_owned).into(),
        };
        let event = Event::sign(
            &identity,
            release.created_at,
            TORRENT_KIND,
            release.tags(),
            release.description.clone(),
        );
        // Te same reguły, które zastosują odbiorcy.
        if Release::from_event(&event).is_none() {
            self.torrents.forget(&shared.info_hash)?;
            return Err(Error::Publish(
                "dane paczki nie nadają się do publikacji; sprawdź nazwę i wersję".into(),
            ));
        }
        let (accepted, refused) = self.announce(&event);
        if accepted.is_empty() {
            self.torrents.forget(&shared.info_hash)?;
            return Err(Error::Publish(format!(
                "żaden przekaźnik nie przyjął wpisu ({})",
                describe(&refused)
            )));
        }
        shared.event_id = Some(event.id);
        self.torrents.remember(shared.clone())?;
        self.refresh();
        Ok(Publication {
            shared,
            accepted,
            refused,
        })
    }

    /// Wycofuje publikację i kończy wysyłanie pliku.
    ///
    /// Przekaźniki mogą zignorować prośbę, a osoby, które mają plik, nadal mogą go wysyłać.
    pub fn unpublish(&self, shared: &Shared) -> Result<()> {
        if let Some(id) = &shared.event_id {
            let tags = vec![
                vec!["e".to_owned(), id.clone()],
                vec!["k".to_owned(), TORRENT_KIND.to_string()],
            ];
            let event = Event::sign(&self.identity()?, now(), DELETE_KIND, tags, String::new());
            let (accepted, refused) = self.announce(&event);
            if accepted.is_empty() {
                return Err(Error::Publish(format!(
                    "żaden przekaźnik nie przyjął prośby o usunięcie ({})",
                    describe(&refused)
                )));
            }
            self.refresh();
        }
        self.torrents.forget(&shared.info_hash)
    }

    pub(crate) fn announce(&self, event: &Event) -> (Vec<String>, Vec<(String, String)>) {
        let relays = self.config().relays;
        let (mut accepted, mut refused) = (Vec::new(), Vec::new());
        for (url, answer) in each(&relays, |url| relay::publish(url, event)) {
            match answer {
                Ok(()) => accepted.push(url),
                Err(error) => refused.push((url, error)),
            }
        }
        (accepted, refused)
    }
}

impl Catalog for Network {
    fn browse(&self, game: &GameRef, query: &str, _: Sort, page: u32) -> Result<Page> {
        let blocked = self.config().blocked;
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let found: Vec<Release> = self
            .releases(&game.id)?
            .into_iter()
            .filter(|r| !blocked.contains(&r.publisher))
            .filter(|r| {
                let text = format!("{} {} {}", r.name, r.author, r.description).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect();
        let start = (page.max(1) as usize - 1) * PER_PAGE;
        Ok(Page {
            total: found.len() as u64,
            is_last: start + PER_PAGE >= found.len(),
            entries: found.iter().skip(start).take(PER_PAGE).map(entry).collect(),
        })
    }

    fn details(&self, entry: &Entry) -> Result<Details> {
        let release = self.find(|r| r.event_id == entry.key)?;
        Ok(Details {
            description: release.description,
            license: release.license,
            ..Details::default()
        })
    }

    /// Aktualizację może dostarczyć tylko ten sam wydawca.
    fn latest(&self, game: &GameRef, id: &str, origin: Option<&str>) -> Result<Option<Entry>> {
        let Some(origin) = origin else {
            return Ok(None);
        };
        let releases = self.releases(&game.id)?;
        let mut own = releases.iter().filter(|r| r.publisher == origin);
        Ok(own.find(|r| r.id == id).map(entry))
    }

    fn files(&self, entry: &Entry) -> Result<Vec<RemoteFile>> {
        let release = self.find(|r| r.event_id == entry.key)?;
        Ok(vec![RemoteFile {
            url: release.magnet(),
            name: release.file,
            size: release.size,
            description: String::new(),
            checksum: None,
            is_main: false,
            scanned: None,
        }])
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        let release = self.find(|r| r.magnet() == file.url)?;
        let keep = self.config().sharing.then(|| Shared {
            info_hash: release.info_hash.clone(),
            file: release.file,
            size: release.size,
            name: release.name,
            version: release.version.to_string(),
            mod_id: release.id,
            games: release.games,
            event_id: None,
        });
        self.torrents.download(
            file,
            &release.info_hash,
            dir,
            keep,
            Patience::default(),
            progress,
        )
    }

    /// Wpisy nie mają obrazów: pobranie ich z obcych serwerów zdradzałoby adres IP.
    fn image(&self, url: &str) -> Result<Vec<u8>> {
        Err(Error::Url(url.to_owned()))
    }
}

/// Wykonuje zapytanie do każdego przekaźnika w osobnym wątku.
fn each<T: Send>(
    relays: &[String],
    ask: impl Fn(&str) -> std::result::Result<T, String> + Sync,
) -> Vec<(String, std::result::Result<T, String>)> {
    let ask = &ask;
    thread::scope(|scope| {
        let threads: Vec<_> = relays
            .iter()
            .map(|url| (url.clone(), scope.spawn(move || ask(url))))
            .collect();
        threads
            .into_iter()
            .map(|(url, thread)| {
                let answer = thread.join();
                (
                    url,
                    answer.unwrap_or_else(|_| Err("wewnętrzny błąd".into())),
                )
            })
            .collect()
    })
}

/// Zostawia po jednym, najnowszym wydaniu każdego moda danego wydawcy.
fn newest(releases: Vec<Release>) -> Vec<Release> {
    let mut best: BTreeMap<(String, String), Release> = BTreeMap::new();
    for release in releases {
        let key = (release.publisher.clone(), release.id.clone());
        let newer = best.get(&key).is_none_or(|old| {
            (&release.version, release.created_at) > (&old.version, old.created_at)
        });
        if newer {
            best.insert(key, release);
        }
    }
    let mut list: Vec<Release> = best.into_values().collect();
    list.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    list
}

fn entry(release: &Release) -> Entry {
    Entry {
        key: release.event_id.clone(),
        id: release.id.clone(),
        publisher: Some(release.publisher.clone()),
        name: release.name.clone(),
        author: release.author.clone(),
        version: Some(release.version.to_string()),
        updated: release.created_at,
        ..Entry::default()
    }
}

pub(crate) fn describe(refused: &[(String, String)]) -> String {
    let lines: Vec<String> = refused
        .iter()
        .map(|(url, error)| format!("{url}: {error}"))
        .collect();
    lines.join("; ")
}

fn network(cause: String) -> Error {
    Error::Network {
        host: "siecią NotVanilla".into(),
        cause,
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::tests::sample;
    use semver::Version;

    #[test]
    fn keeps_newest_release_of_each_publisher() {
        let release = |publisher: &str, version: u64, created_at| Release {
            publisher: publisher.into(),
            version: Version::new(version, 0, 0),
            created_at,
            ..sample()
        };
        let list = newest(vec![
            release("a", 2, 1),
            release("a", 1, 9),
            release("b", 1, 5),
        ]);
        let short: Vec<_> = list
            .iter()
            .map(|r| (r.publisher.as_str(), r.version.major))
            .collect();
        assert_eq!(short, [("b", 1), ("a", 2)]);
    }
}
