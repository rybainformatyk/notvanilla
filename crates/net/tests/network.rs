//! Cała droga moda przez sieć, zamknięta w jednym komputerze:
//! publikacja na własnym przekaźniku, znalezienie, pobranie przez BitTorrent i wycofanie.

use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use modnet_catalog::{
    AddonRelease, AddonSource, Catalog, Checksum, Error, GameRef, RemoteFile, Sort, sums::Sums,
};
use modnet_core::Package;
use modnet_core::profile::Addon;
use modnet_net::{
    Config, DEFAULT_RELAYS, Event, FILE_KIND, Identity, ModList, ModRef, Network, PeerFirst,
    PeerOptions, Votes, popular_addons,
};
use relay::Relay;

#[path = "support/relay.rs"]
mod relay;

struct Person {
    _dir: tempfile::TempDir,
    root: PathBuf,
    config: Config,
    net: Arc<Network>,
}

impl Person {
    fn new(relays: &[&str], friend: Option<&Person>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let config = Config {
            relays: relays.iter().map(|r| (*r).to_owned()).collect(),
            ..Config::default()
        };
        let known = friend.and_then(|f| f.net.torrents().address());
        let net = Network::new(
            root.join("siec"),
            root.join("klucz"),
            config.clone(),
            PeerOptions {
                discovery: false,
                upnp: false,
                listen: (Ipv4Addr::LOCALHOST, 0).into(),
                known: known.into_iter().collect(),
            },
        );
        Self {
            _dir: dir,
            root,
            config,
            net: Arc::new(net),
        }
    }

    /// Włącza pobieranie plików z innych serwisów od użytkowników sieci.
    fn mirrors(mut self, sharing: bool) -> Self {
        self.config.mirrors = true;
        self.config.sharing = sharing;
        self.net.set_config(self.config.clone());
        self
    }

    fn package(&self, version: &str, content: &[u8]) -> PathBuf {
        let path = self.root.join(format!("{version}.zip"));
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let manifest = format!(
            "schema = 1\nid = \"autor.mod\"\nname = \"Złoty mod\"\nversion = \"{version}\"\n\
             authors = [\"Autor\"]\ngames = [\"gta4\"]\n[[files]]\nfrom = \"pliki\"\n"
        );
        zip.start_file("mod.toml", options).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.start_file("pliki/a.txt", options).unwrap();
        zip.write_all(content).unwrap();
        zip.finish().unwrap();
        path
    }

    fn search(&self, game: &str, query: &str) -> Vec<modnet_catalog::Entry> {
        let page = self.net.browse(&game_ref(game), query, Sort::Newest, 1);
        page.unwrap().entries
    }
}

fn game_ref(id: &str) -> GameRef {
    GameRef {
        id: id.into(),
        gamebanana: None,
        nexus: None,
        adult: false,
    }
}

fn noise() -> Vec<u8> {
    let mut state = 1u32;
    (0..3_000_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

#[test]
fn mod_travels_between_two_people() {
    let relay = Relay::start(true);
    let dead = "ws://127.0.0.1:9";
    let author = Person::new(&[&relay.url, dead], None);
    let content = noise();
    let package = author.package("1.0.0", &content);
    let published = author.net.publish(&package, "Opis moda\nz kodem").unwrap();
    assert_eq!(published.accepted, [relay.url.as_str()]);
    assert_eq!(published.refused.len(), 1, "jeden przekaźnik nie działa");

    let mut reader = Person::new(&[&relay.url], Some(&author));
    reader.config.sharing = true;
    reader.net.set_config(reader.config.clone());
    assert!(reader.search("gta3", "").is_empty());
    assert!(reader.search("gta4", "srebrny").is_empty());
    let found = reader.search("gta4", "złoty autor");
    let [entry] = found.as_slice() else {
        panic!("{found:?}");
    };
    let key = author.net.identity().unwrap().public_key();
    assert_eq!(entry.publisher.as_ref(), Some(&key));
    let details = reader.net.details(entry).unwrap();
    assert_eq!(details.description, "Opis moda\nz kodem");

    let file = reader.net.files(entry).unwrap().remove(0);
    let target = reader.root.join("pobrane");
    fs::create_dir(&target).unwrap();
    let path = reader.net.download(&file, &target, &|_| true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), fs::read(&package).unwrap());
    assert_eq!(Package::open(&path).unwrap().manifest().id, "autor.mod");

    // Pobrany plik jest teraz udostępniany dalej, a po restarcie nadal.
    assert!(reader.net.torrents().status()[0].active);
    reader.net.torrents().stop();
    assert!(!reader.net.torrents().status()[0].active);
    reader.net.torrents().resume();
    assert!(reader.net.torrents().status()[0].active);

    // Trzecia osoba pobiera już tylko od czytelnika, bo autor się rozłączył.
    author.net.torrents().stop();
    let third = Person::new(&[&relay.url], Some(&reader));
    let entry = third.search("gta4", "").remove(0);
    let file = third.net.files(&entry).unwrap().remove(0);
    let path = third.net.download(&file, &third.root, &|_| true).unwrap();
    assert_eq!(fs::metadata(path).unwrap().len(), file.size);
    assert!(
        third.net.torrents().shared().is_empty(),
        "bez zgody nic nie jest wysyłane dalej"
    );

    author.net.unpublish(&published.shared).unwrap();
    assert!(author.net.torrents().shared().is_empty());
    reader.net.refresh();
    assert!(reader.search("gta4", "").is_empty(), "wpis został wycofany");
}

#[test]
fn packs_and_votes_reach_other_people() {
    let relay = Relay::start(true);
    let author = Person::new(&[&relay.url], None);
    let reader = Person::new(&[&relay.url], None);
    let list = ModList {
        game: "gta4".into(),
        name: "Na start".into(),
        mods: vec![ModRef {
            id: "gamebanana.12".into(),
            name: "Auta".into(),
            version: None,
            origin: None,
        }],
    };
    author.net.publish_pack(&list, "Najlepsze auta").unwrap();
    let packs = reader.net.packs("gta4").unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].list, list);
    assert_eq!(packs[0].description, "Najlepsze auta");
    assert!(reader.net.packs("gta3").unwrap().is_empty());
    let empty = ModList {
        mods: Vec::new(),
        ..list
    };
    assert!(author.net.publish_pack(&empty, "").is_err());
    // Cudzego zestawu nie da się wycofać.
    reader.net.remove_pack(&packs[0]).unwrap();
    assert_eq!(reader.net.packs("gta4").unwrap().len(), 1);
    author.net.remove_pack(&packs[0]).unwrap();
    assert!(reader.net.packs("gta4").unwrap().is_empty());

    author.net.vote("gta4", "x.y", Some("1"), false).unwrap();
    author.net.vote("gta4", "x.y", Some("1"), true).unwrap();
    reader.net.vote("gta4", "x.y", Some("2"), false).unwrap();
    let votes = reader.net.votes("gta4", "x.y", Some("1")).unwrap();
    let expected = Votes {
        works: 1,
        broken: 1,
        works_here: 1,
        broken_here: 0,
        mine: Some(false),
    };
    assert_eq!(votes, expected);
    let other = reader.net.votes("gta4", "x.z", None).unwrap();
    assert_eq!(other, Votes::default());
    // Podrobiony wpis nie jest liczony.
    let mut events = relay.events.lock().unwrap();
    let mut forged = events.last().unwrap().clone();
    forged.pubkey = Identity::generate().public_key();
    events.push(forged);
    drop(events);
    let votes = reader.net.votes("gta4", "x.y", Some("1")).unwrap();
    assert_eq!(votes, expected);
}

#[test]
fn only_the_same_publisher_can_update() {
    let relay = Relay::start(true);
    let author = Person::new(&[&relay.url], None);
    let stranger = Person::new(&[&relay.url], None);
    author
        .net
        .publish(&author.package("1.0.0", b"1"), "")
        .unwrap();
    author
        .net
        .publish(&author.package("1.1.0", b"2"), "")
        .unwrap();
    stranger
        .net
        .publish(&stranger.package("9.0.0", b"falszywka"), "")
        .unwrap();

    let reader = Person::new(&[&relay.url], None);
    assert_eq!(reader.search("gta4", "").len(), 2, "po jednym na wydawcę");
    let key = author.net.identity().unwrap().public_key();
    let latest = |origin| {
        let latest = reader.net.latest(&game_ref("gta4"), "autor.mod", origin);
        latest.unwrap().and_then(|entry| entry.version)
    };
    assert_eq!(latest(Some(&key)).as_deref(), Some("1.1.0"));
    assert_eq!(latest(None), None);

    let mut config = reader.config.clone();
    config.blocked = vec![stranger.net.identity().unwrap().public_key()];
    reader.net.set_config(config);
    assert_eq!(reader.search("gta4", "").len(), 1);

    // Cudza prośba o usunięcie nic nie zmienia.
    let mut foreign = author.net.torrents().shared()[0].clone();
    foreign.event_id = Some(reader.search("gta4", "")[0].key.clone());
    stranger.net.unpublish(&foreign).unwrap();
    reader.net.refresh();
    assert_eq!(reader.search("gta4", "").len(), 1);
}

#[test]
fn failures_leave_nothing_behind() {
    let refusing = Relay::start(false);
    let author = Person::new(&[&refusing.url], None);
    let package = author.package("1.0.0", b"1");
    let error = author.net.publish(&package, "").unwrap_err();
    assert!(error.to_string().contains("blocked: odmowa"), "{error}");
    assert!(refusing.events.lock().unwrap().is_empty());
    assert!(author.net.torrents().shared().is_empty());
    assert!(author.net.publish(Path::new("nie ma"), "").is_err());

    let offline = Person::new(&["ws://127.0.0.1:9"], None);
    assert!(
        offline
            .net
            .browse(&game_ref("gta4"), "", Sort::Newest, 1)
            .is_err()
    );

    // Nikt nie ma pliku, a użytkownik rezygnuje.
    let relay = Relay::start(true);
    let author = Person::new(&[&relay.url], None);
    author.net.publish(&package, "").unwrap();
    let reader = Person::new(&[&relay.url], Some(&author));
    author.net.torrents().stop();
    let entry = reader.search("gta4", "").remove(0);
    let file = reader.net.files(&entry).unwrap().remove(0);
    let result = reader.net.download(&file, &reader.root, &|_| false);
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert_eq!(fs::read_dir(reader.root.join("siec")).unwrap().count(), 0);
}

/// Strona z plikiem, która liczy pobrania.
struct Website {
    content: Vec<u8>,
    visits: AtomicUsize,
}

impl AddonSource for Website {
    fn latest(&self, _: &Addon) -> modnet_catalog::Result<AddonRelease> {
        unreachable!()
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        _: &dyn Fn(u64) -> bool,
    ) -> modnet_catalog::Result<PathBuf> {
        self.visits.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(&file.name);
        fs::write(&path, &self.content)?;
        Ok(path)
    }
}

#[test]
fn loader_downloaded_once_comes_from_other_players() {
    let relay = Relay::start(true);
    let site = Arc::new(Website {
        content: noise(),
        visits: AtomicUsize::new(0),
    });
    let folder = tempfile::tempdir().unwrap();
    let original = folder.path().join("a");
    fs::write(&original, &site.content).unwrap();
    let sums = Sums::of(&original).unwrap();
    // GameBanana podaje MD5, a GitHub SHA-256; to nadal ten sam plik.
    let file = |checksum| RemoteFile {
        name: "Loader.zip".into(),
        size: site.content.len() as u64,
        description: String::new(),
        url: String::new(),
        checksum: Some(checksum),
        scanned: None,
        is_main: true,
    };
    let (md5, sha256) = (
        file(Checksum::Md5(sums.md5.clone())),
        file(Checksum::Sha256(sums.sha256.clone())),
    );
    let get = |person: &Person, file: &RemoteFile| {
        let dir = tempfile::tempdir().unwrap();
        let source = PeerFirst::new(person.net.clone(), site.clone());
        let path = source.download(file, dir.path(), &|_| true).unwrap();
        assert!(fs::read(path).unwrap() == site.content);
        site.visits.load(Ordering::Relaxed)
    };
    let events = || relay.events.lock().unwrap().len();
    let wait_for = |ready: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // Fałszywy wpis kieruje do torrenta, którego nikt nie ma, i nie zgadza się z sumą.
    let forged = |sha256: &str| {
        let tag = |name: &str, value: &str| vec![name.to_owned(), value.to_owned()];
        let tags = vec![
            tag("i", &"ab".repeat(20)),
            tag("x", sha256),
            tag("size", &site.content.len().to_string()),
            tag("t", &format!("modnet-sha256-{}", sums.sha256)),
        ];
        Event::sign(&Identity::generate(), 1, FILE_KIND, tags, String::new())
    };
    relay.events.lock().unwrap().push(forged(&"cd".repeat(32)));

    // Bez zgody na udostępnianie plik nie trafia do sieci.
    let private = Person::new(&[&relay.url], None).mirrors(false);
    assert_eq!(get(&private, &sha256), 1);
    assert!(private.net.torrents().shared().is_empty());

    let first = Person::new(&[&relay.url], None).mirrors(true);
    assert_eq!(get(&first, &sha256), 2, "nikt jeszcze nie ma pliku");
    wait_for(&|| events() == 2);
    let key = first.net.identity().unwrap().public_key();
    let event = relay.events.lock().unwrap()[1].clone();
    assert_ne!(event.pubkey, key, "wpis nie zdradza, kto pobrał plik");

    let second = Person::new(&[&relay.url], Some(&first)).mirrors(true);
    assert_eq!(get(&second, &md5), 2, "plik przyszedł od pierwszej osoby");
    wait_for(&|| !second.net.torrents().shared().is_empty());
    let hash = |person: &Person| person.net.torrents().shared()[0].info_hash.clone();
    assert_eq!(
        hash(&first),
        hash(&second),
        "ta sama treść to ten sam torrent"
    );

    // Pierwsza osoba wychodzi, a plik nadal krąży bez udziału strony.
    first.net.torrents().stop();
    let third = Person::new(&[&relay.url], Some(&second)).mirrors(false);
    assert_eq!(get(&third, &sha256), 2);
    assert_eq!(events(), 2, "ogłoszenie wystarczy jedno");

    // Wyłączona sieć nie bierze udziału w pobieraniu.
    let off = Person::new(&[&relay.url], Some(&second));
    assert_eq!(get(&off, &sha256), 3);
}

/// Wydania, których treść zależy od nazwy dodatku i wersji.
struct Releases {
    version: AtomicUsize,
    downloads: AtomicUsize,
}

impl AddonSource for Releases {
    fn latest(&self, addon: &Addon) -> modnet_catalog::Result<AddonRelease> {
        let content = format!("{} {}", addon.name, self.version.load(Ordering::Relaxed));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("x");
        fs::write(&path, &content)?;
        Ok(AddonRelease {
            version: "1.0.0".parse().unwrap(),
            file: RemoteFile {
                name: "Loader.zip".into(),
                size: content.len() as u64,
                description: String::new(),
                url: content,
                checksum: Some(Checksum::Sha256(Sums::of(&path)?.sha256)),
                scanned: None,
                is_main: true,
            },
        })
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        _: &dyn Fn(u64) -> bool,
    ) -> modnet_catalog::Result<PathBuf> {
        self.downloads.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(&file.name);
        fs::write(&path, &file.url)?;
        Ok(path)
    }
}

#[test]
fn popular_loaders_are_shared_without_installing_them() {
    let addons = popular_addons(&modnet_core::Profiles::builtin().unwrap());
    let names: Vec<&str> = addons.iter().map(|a| a.name.as_str()).collect();
    assert!(names.contains(&"CLEO 5") && names.contains(&"ScriptHookVDotNet"));
    for closed in [
        "Script Hook V",
        "Script Hook RDR2",
        "SKSE64",
        "F4SE",
        "CLEO",
    ] {
        assert!(!names.contains(&closed), "{closed} nie ma wolnej licencji");
    }

    let relay = Relay::start(true);
    let site = Arc::new(Releases {
        version: AtomicUsize::new(1),
        downloads: AtomicUsize::new(0),
    });
    let downloads = || site.downloads.load(Ordering::Relaxed);
    let addon = &addons[0];
    let private = Person::new(&[&relay.url], None).mirrors(false);
    assert!(private.net.share_addon(&*site, addon).is_err());
    assert!(private.net.torrents().shared().is_empty(), "bez zgody");

    let giver = Person::new(&[&relay.url], None).mirrors(true);
    let before = downloads();
    for _ in 0..2 {
        giver.net.share_addon(&*site, addon).unwrap();
    }
    assert_eq!(downloads(), before + 1, "drugi raz bez pobierania");
    assert_eq!(relay.events.lock().unwrap().len(), 1);

    // Ktoś inny dostaje plik od tej osoby, a nie ze strony autora.
    let taker = Person::new(&[&relay.url], Some(&giver)).mirrors(false);
    let source = PeerFirst::new(taker.net.clone(), site.clone());
    let file = source.latest(addon).unwrap().file;
    let dir = tempfile::tempdir().unwrap();
    let path = source.download(&file, dir.path(), &|_| true).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), file.url);
    assert_eq!(downloads(), before + 1);

    // Nowe wydanie zastępuje stare.
    site.version.store(2, Ordering::Relaxed);
    giver.net.share_addon(&*site, addon).unwrap();
    assert_eq!(giver.net.torrents().shared().len(), 1);
    assert_ne!(giver.net.torrents().shared()[0].size, 0);
    giver.net.stop_sharing_addons().unwrap();
    assert!(giver.net.torrents().shared().is_empty());
}

/// Torrent o właściwym opisie, ale podmienionej treści, nie może trafić do gry.
#[test]
fn swapped_file_is_rejected() {
    let relay = Relay::start(true);
    let attacker = Person::new(&[&relay.url], None).mirrors(true);
    let site = |content: &[u8]| {
        Arc::new(Website {
            content: content.to_vec(),
            visits: AtomicUsize::new(0),
        })
    };
    let dir = tempfile::tempdir().unwrap();
    let remote = |content: &[u8]| {
        let path = dir.path().join("x");
        fs::write(&path, content).unwrap();
        RemoteFile {
            name: "Loader.zip".into(),
            size: content.len() as u64,
            description: String::new(),
            url: String::new(),
            checksum: Some(Checksum::Md5(Sums::of(&path).unwrap().md5)),
            scanned: None,
            is_main: true,
        }
    };
    let (good, bad) = (b"dobry plik", b"wirus 1234");
    let file = remote(bad);
    let source = PeerFirst::new(attacker.net.clone(), site(bad));
    let target = tempfile::tempdir().unwrap();
    source.download(&file, target.path(), &|_| true).unwrap();
    let start = Instant::now();
    while relay.events.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(50));
    }
    // Napastnik ogłasza swój plik pod sumą prawdziwego.
    let file = remote(good);
    let Some(Checksum::Md5(sum)) = &file.checksum else {
        unreachable!()
    };
    let mut tags = relay.events.lock().unwrap()[0].tags.clone();
    tags.push(vec!["t".into(), format!("modnet-md5-{sum}")]);
    let event = Event::sign(&Identity::generate(), 1, FILE_KIND, tags, String::new());
    relay.events.lock().unwrap().push(event);

    let victim = Person::new(&[&relay.url], Some(&attacker)).mirrors(false);
    let honest = site(good);
    let source = PeerFirst::new(victim.net.clone(), honest.clone());
    let target = tempfile::tempdir().unwrap();
    let path = source.download(&file, target.path(), &|_| true).unwrap();
    assert_eq!(fs::read(path).unwrap(), good);
    assert_eq!(honest.visits.load(Ordering::Relaxed), 1);
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 1);
}

/// Prawdziwe wydania od autorów, ale ogłoszone tylko na przekaźniku w tym komputerze.
#[test]
#[ignore = "pobiera około 120 MB z GitHuba"]
fn every_popular_loader_can_be_shared() {
    let relay = Relay::start(true);
    let giver = Person::new(&[&relay.url], None).mirrors(true);
    let source = modnet_catalog::GitHub::new();
    let addons = popular_addons(&modnet_core::Profiles::builtin().unwrap());
    for addon in &addons {
        let result = giver.net.share_addon(&source, addon);
        result.unwrap_or_else(|e| panic!("{}: {e}", addon.name));
    }
    let shared = giver.net.torrents().shared();
    let size: u64 = shared.iter().map(|s| s.size).sum();
    println!("{} plików, {} MB", shared.len(), size / 1_000_000);
    assert_eq!(shared.len(), addons.len());
}

/// Tylko pyta publiczne przekaźniki, niczego na nich nie zapisuje.
#[test]
#[ignore = "wymaga internetu"]
fn default_relays_answer() {
    for relay in DEFAULT_RELAYS {
        let person = Person::new(&[relay], None);
        let page = person.net.browse(&game_ref("gta4"), "", Sort::Newest, 1);
        println!(
            "{relay}: {:?}",
            page.map(|p| p.total).map_err(|e| e.to_string())
        );
    }
}
