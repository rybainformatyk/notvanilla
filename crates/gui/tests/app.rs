//! Testy klikające w prawdziwy interfejs, na sztucznym folderze Half-Life.
//!
//! `MODNET_SCREENSHOTS=folder` zapisuje przy okazji obrazy ekranów.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use modnet_catalog::nexus::FileLink;
use modnet_catalog::{
    Account, AddonRelease, AddonSource, Catalog, Details, Entry, Error, GameRef, NexusService,
    Page, RemoteFile, Requirement, Sort,
};
use modnet_core::Profiles;
use modnet_core::profile::Addon;
use modnet_gui::{App, Game, Services, Settings, links, theme};
use modnet_net::{Config, Network, PeerOptions};
use relay::Relay;
use tempfile::TempDir;

#[path = "../../net/tests/support/relay.rs"]
mod relay;

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(&self.0).map_err(|e| e.to_string())
    }
}

struct Ui {
    dir: TempDir,
    harness: Harness<'static, App>,
}

impl Ui {
    fn new() -> Self {
        Self::with_services(tempfile::tempdir().unwrap(), Services::default())
    }

    fn with_services(dir: TempDir, services: Services) -> Self {
        let root = dir.path().join("Half-Life");
        for file in [
            "hl_linux",
            "valve/liblist.gam",
            "valve/models/v_9mmhandgun.mdl",
        ] {
            write(&root.join(file), "oryginał");
        }
        let profiles = Profiles::builtin().unwrap();
        let game = Game {
            profile: profiles.get("half-life").unwrap().clone(),
            root,
            manual: false,
        };
        let settings = Settings::load_from(&dir.path().join("gui.json"));
        let app = App::with_games(profiles, settings, services, vec![game]);
        let mut ui = Self::start(dir, app);
        ui.open_mods();
        ui
    }

    fn start(dir: TempDir, app: App) -> Self {
        let mut builder = Harness::builder()
            .with_size([1180.0, 780.0])
            .with_context_setup(theme::apply);
        if std::env::var_os("MODNET_SCREENSHOTS").is_some() {
            builder = builder.wgpu();
        }
        let harness = builder.build_ui_state(|ui, app: &mut App| app.show(ui), app);
        let mut ui = Self { dir, harness };
        ui.settle();
        ui
    }

    /// Okno z jedną grą innego rodzaju niż Half-Life.
    fn with_game(id: &str, dir: TempDir, services: Services) -> Self {
        let profiles = Profiles::builtin().unwrap();
        let profile = profiles.get(id).unwrap().clone();
        let root = dir.path().join("gra");
        write(&root.join(profile.exe[0].as_str()), "exe");
        let game = Game {
            profile,
            root,
            manual: false,
        };
        let settings = Settings::load_from(&dir.path().join("gui.json"));
        let app = App::with_games(profiles, settings, services, vec![game]);
        let mut ui = Self::start(dir, app);
        ui.open_mods();
        ui
    }

    /// Przechodzi ze strony startowej do wyszukiwarki, a gdy jej nie ma, do listy modów.
    fn open_mods(&mut self) {
        let tab = if self.sees("Szukaj modów") {
            "Szukaj modów"
        } else {
            "Moje mody (0)"
        };
        self.click(tab);
    }

    /// Czeka na tekst, który pojawi się dopiero po działaniu spoza okna.
    #[track_caller]
    fn wait_for(&mut self, text: &str) {
        let start = Instant::now();
        while !self.sees(text) {
            self.settle();
            std::thread::sleep(Duration::from_millis(20));
            assert!(start.elapsed() < Duration::from_secs(10), "brak: {text}");
        }
    }

    /// Czeka, aż skończą się zadania w tle i interfejs się ustabilizuje.
    fn settle(&mut self) {
        let start = Instant::now();
        let mut quiet = 0;
        // Wysokie okna dialogowe przez kilka klatek dopasowują rozmiar i przesuwają przyciski.
        while quiet < 8 {
            self.harness.step();
            if self.harness.state().is_busy() {
                quiet = 0;
                std::thread::sleep(Duration::from_millis(2));
            } else {
                quiet += 1;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "zadanie się zawiesiło"
            );
        }
    }

    fn drop_mod(&mut self, path: PathBuf) {
        let file = Arc::new(Dropped(path));
        self.harness.input_mut().dropped_files.push(file);
        self.settle();
    }

    #[track_caller]
    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    /// Klika przycisk w oknie na wierzchu, gdy taki sam jest też pod spodem.
    #[track_caller]
    fn click_last(&mut self, label: &str) {
        self.harness.get_all_by_label(label).last().unwrap().click();
        self.settle();
    }

    fn sees(&self, text: &str) -> bool {
        self.harness
            .query_all_by_label_contains(text)
            .next()
            .is_some()
    }

    fn make_mod(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let source = self.dir.path().join(name);
        for (path, content) in files {
            write(&source.join(path), content);
        }
        source
    }

    fn pistol(&self) -> String {
        let model = "Half-Life/valve/models/v_9mmhandgun.mdl";
        fs::read_to_string(self.dir.path().join(model)).unwrap()
    }

    fn screenshot(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("MODNET_SCREENSHOTS") {
            // Kilka klatek na dokończenie animacji.
            self.harness.run_steps(20);
            let image = self.harness.render().unwrap();
            image
                .save(Path::new(&dir).join(format!("{name}.png")))
                .unwrap();
        }
    }
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn installs_toggles_and_removes_mod_by_clicking() {
    let mut ui = Ui::new();
    assert!(ui.sees("Nie masz jeszcze modów"));
    assert!(!ui.dir.path().join("Half-Life/.modnet").exists());
    ui.screenshot("1-pusta");

    let source = ui.make_mod(
        "Złoty pistolet",
        &[
            ("v_9mmhandgun.mdl", "mod"),
            ("mapa.bsp", "x"),
            ("instaluj.exe", "x"),
        ],
    );
    ui.drop_mod(source);
    assert!(ui.sees("Rozpoznano mod"));
    assert!(ui.sees("instaluj.exe (program lub skrypt systemowy)"));
    ui.screenshot("2-rozpoznany");
    ui.click("Dalej");
    assert!(ui.sees("Podmieni oryginalne pliki gry (z kopią): 1"));
    ui.screenshot("3-potwierdzenie");
    ui.click("Zainstaluj");
    assert!(ui.sees("Zainstalowano: Złoty pistolet"));
    assert_eq!(ui.pistol(), "mod");
    ui.screenshot("4-zainstalowany");

    ui.click("Wyłącz mody");
    assert!(ui.sees("Mody wyłączone"));
    assert_eq!(ui.pistol(), "oryginał");
    ui.screenshot("5-online");
    ui.click("Włącz mody");
    assert_eq!(ui.pistol(), "mod");

    ui.click("Usuń");
    ui.screenshot("6-usuwanie");
    ui.click("Anuluj");
    assert_eq!(ui.pistol(), "mod");
    ui.click("Usuń");
    ui.click("Usuń mod");
    assert!(ui.sees("Nie masz jeszcze modów"));
    assert_eq!(ui.pistol(), "oryginał");
}

#[test]
fn code_and_conflicts_need_explicit_consent() {
    let mut ui = Ui::new();
    let first = ui.make_mod("pierwszy", &[("v_9mmhandgun.mdl", "1")]);
    ui.drop_mod(first);
    ui.click("Dalej");
    ui.click("Zainstaluj");

    let second = ui.make_mod(
        "drugi",
        &[("v_9mmhandgun.mdl", "2"), ("valve/dlls/hl.so", "kod")],
    );
    ui.drop_mod(second);
    ui.click("Dalej");
    ui.screenshot("7-ostrzezenia");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "1", "przycisk powinien być zablokowany");
    ui.click("Ufam autorowi tego moda");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "1", "konflikt też wymaga zgody");
    ui.click("Przykryj pliki innych modów");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "2");
    ui.screenshot("8-dwa-mody");
}

#[test]
fn chooses_variant_and_queues_several_mods() {
    let mut ui = Ui::new();
    let variants = ui.make_mod(
        "warianty",
        &[("A/v_9mmhandgun.mdl", "A"), ("B/v_9mmhandgun.mdl", "B")],
    );
    let map = ui.make_mod("mapa", &[("m.bsp", "mapa")]);
    for path in [variants, map] {
        let file = Arc::new(Dropped(path));
        ui.harness.input_mut().dropped_files.push(file);
    }
    ui.settle();
    ui.screenshot("9-warianty");
    ui.click("Pomiń: A");
    ui.click("Dalej");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "B");
    assert!(ui.sees("Rozpoznano mod"), "drugi mod czekał w kolejce");
    ui.click("Anuluj");
    assert!(!ui.sees("Rozpoznano mod"));
}

#[test]
fn reports_errors_and_repairs_files() {
    let mut ui = Ui::new();
    let junk = ui.make_mod("smieci", &[("readme.txt", "x")]);
    ui.drop_mod(junk);
    assert!(ui.sees("nie rozpoznano żadnych plików"));
    ui.screenshot("10-blad");

    let good = ui.make_mod("dobry", &[("v_9mmhandgun.mdl", "mod")]);
    ui.drop_mod(good);
    ui.click("Dalej");
    ui.click("Zainstaluj");
    write(
        &ui.dir
            .path()
            .join("Half-Life/valve/models/v_9mmhandgun.mdl"),
        "oryginał",
    );
    ui.click("Sprawdź pliki");
    assert!(ui.sees("cofnięty do oryginału"));
    ui.screenshot("11-naprawa");
    ui.click("Napraw");
    assert_eq!(ui.pistol(), "mod");
    ui.click("Sprawdź pliki");
    assert!(ui.sees("Wszystkie pliki modów są na miejscu."));
}

#[test]
fn works_without_games_and_remembers_manual_folder() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gui.json");
    let profiles = Profiles::builtin().unwrap();
    let app = App::with_games(
        profiles.clone(),
        Settings::load_from(&file),
        Services::default(),
        Vec::new(),
    );
    let mut ui = Ui::start(dir, app);
    assert!(ui.sees("Nie znaleziono żadnej gry"));
    assert!(ui.sees("Niezainstalowana: Grand Theft Auto IV"));
    ui.screenshot("12-brak-gier");

    let game = ui.dir.path().join("GTA IV");
    write(&game.join("GTAIV/GTAIV.exe"), "x");
    let mut settings = Settings::load_from(&file);
    settings.games = vec![game, ui.dir.path().join("nie ma takiego")];
    settings.save().unwrap();
    let app = App::with_games(
        profiles,
        Settings::load_from(&file),
        Services::default(),
        Vec::new(),
    );
    let Ui { dir, .. } = ui;
    let mut ui = Ui::start(dir, app);
    assert!(ui.sees("Grand Theft Auto IV"));
    ui.click("Moje mody (0)");
    assert!(ui.sees("Przeciągnij na to okno folder"));
    ui.click("Usuń z listy");
    assert!(ui.sees("Nie znaleziono żadnej gry"));
    assert!(
        !Settings::load_from(&file)
            .games
            .iter()
            .any(|g| g.ends_with("GTA IV"))
    );
}

/// Udawany serwis z modami: bez internetu i z przewidywalnymi odpowiedziami.
struct FakeCatalog;

const CATALOG: [(&str, &[&str]); 6] = [
    ("Złoty pistolet", &["v_9mmhandgun.mdl"]),
    ("Dwa pliki", &["a/v_9mmhandgun.mdl", "b/v_shotgun.mdl"]),
    ("Mod z kodem", &["valve/dlls/hl.so"]),
    ("Niesprawdzony", &["x.mdl"]),
    ("Duży plik", &["y.mdl"]),
    ("Z drugiej strony", &["z.bsp"]),
];

impl Catalog for FakeCatalog {
    fn browse(
        &self,
        game: &GameRef,
        query: &str,
        _: Sort,
        page: u32,
    ) -> modnet_catalog::Result<Page> {
        assert_eq!(game.gamebanana, Some(34));
        if query == "awaria" {
            return Err(Error::Network {
                host: "Serwis".into(),
                cause: "brak sieci".into(),
            });
        }
        let all = (0..CATALOG.len()).map(catalog_entry);
        let found: Vec<Entry> = all
            .filter(|e| e.name.to_lowercase().contains(&query.to_lowercase()))
            .collect();
        let total = found.len() as u64;
        let (first, second) = found.split_at(found.len().min(5));
        let mut entries = if page == 1 { first } else { second }.to_vec();
        if game.adult && page == 1 {
            entries[0].name = "Mod dla dorosłych".into();
        }
        Ok(Page {
            entries,
            total,
            is_last: page > 1 || second.is_empty(),
        })
    }

    fn details(&self, entry: &Entry) -> modnet_catalog::Result<Details> {
        Ok(Details {
            description: format!("Pełny opis: {}", entry.name),
            images: vec!["pierwszy".into(), "drugi".into()],
            downloads: Some(1234),
            license: String::new(),
        })
    }

    fn latest(
        &self,
        _: &GameRef,
        id: &str,
        _: Option<&str>,
    ) -> modnet_catalog::Result<Option<Entry>> {
        let number = id.strip_prefix("gamebanana.").and_then(|n| n.parse().ok());
        Ok(number.map(|number| Entry {
            version: Some("2.2".into()),
            ..catalog_entry(number)
        }))
    }

    fn files(&self, entry: &Entry) -> modnet_catalog::Result<Vec<RemoteFile>> {
        let index: usize = entry.key.parse().unwrap();
        let files = CATALOG[index].1.iter();
        Ok(files
            .map(|file| RemoteFile {
                name: format!("{}.zip", file.replace('/', "-")),
                size: 2048,
                description: "Opis pliku".into(),
                url: (*file).into(),
                checksum: None,
                is_main: false,
                scanned: Some(entry.name != "Niesprawdzony"),
            })
            .collect())
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> modnet_catalog::Result<PathBuf> {
        if file.url == "y.mdl" {
            while progress(1024) {
                std::thread::sleep(Duration::from_millis(1));
            }
            return Err(Error::Cancelled);
        }
        let path = dir.join(&file.name);
        zip_file(&path, &[(&file.url, "z katalogu")]);
        Ok(path)
    }

    fn image(&self, _: &str) -> modnet_catalog::Result<Vec<u8>> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(220, 120, |x, y| image::Rgb([x as u8, y as u8, 90]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        Ok(bytes.into_inner())
    }
}

fn catalog_entry(index: usize) -> Entry {
    Entry {
        key: index.to_string(),
        id: format!("gamebanana.{index}"),
        publisher: None,
        name: CATALOG[index].0.into(),
        author: "Autor".into(),
        category: "Skins".into(),
        version: Some("2.1".into()),
        likes: 5,
        page_url: "https://gamebanana.com/mods/1".into(),
        thumbnail: Some(format!("obraz {index}")),
        updated: 1_700_000_000,
    }
}

fn zip_file(path: &Path, files: &[(&str, &str)]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, content) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn online() -> Ui {
    let dir = tempfile::tempdir().unwrap();
    let services = Services {
        catalog: Some(Arc::new(FakeCatalog)),
        cache: Some(dir.path().join("cache")),
        // Zrzuty ekranu mogą użyć grafik z prawdziwego Steama.
        steam_dirs: std::env::var_os("MODNET_STEAM")
            .map(PathBuf::from)
            .into_iter()
            .collect(),
        ..Services::default()
    };
    Ui::with_services(dir, services)
}

impl Ui {
    fn search(&mut self, text: &str) {
        let field = self.harness.get_by_label("Wyszukiwarka");
        field.focus();
        self.harness.step();
        let field = self.harness.get_by_label("Wyszukiwarka");
        field.type_text(text);
        self.harness.step();
        self.settle();
    }
}

#[test]
fn finds_and_installs_mods_from_catalog() {
    let mut ui = online();
    assert!(ui.sees("Złoty pistolet"), "wyszukiwarka otwiera się sama");
    assert!(
        ui.sees("Z drugiej strony"),
        "dalsze wyniki wczytują się same"
    );
    std::thread::sleep(Duration::from_millis(100));
    ui.screenshot("13-szukaj");

    ui.search("pistolet");
    assert!(!ui.sees("Dwa pliki"));
    ui.click("Zainstaluj");
    assert!(ui.sees("Zainstalowano: Złoty pistolet"));
    assert!(ui.sees("Zainstalowany"));
    assert_eq!(ui.pistol(), "z katalogu");
    ui.screenshot("14-z-katalogu");

    ui.click("Moje mody (1)");
    assert!(ui.dir.path().join("cache/miniatury/gamebanana.0").is_file());
    std::thread::sleep(Duration::from_millis(100));
    ui.screenshot("19-moje-mody");
    assert!(ui.sees("Wersja 2.1.0, pliki: 1"));
    ui.click("Usuń");
    ui.click("Usuń mod");
    assert_eq!(ui.pistol(), "oryginał");
}

#[test]
fn catalog_mods_ask_only_when_needed() {
    let mut ui = online();
    ui.search("dwa");
    ui.click("Zainstaluj");
    assert!(ui.sees("Ten mod ma kilka plików"));
    ui.screenshot("15-wybor-pliku");
    ui.click("Pobierz: a-v_9mmhandgun.mdl.zip");
    assert!(ui.sees("Zainstalowano: Dwa pliki"));
    assert_eq!(ui.pistol(), "z katalogu");

    let mut ui = online();
    ui.search("kodem");
    ui.click("Zainstaluj");
    assert!(ui.sees("Ufam autorowi tego moda"));
    assert!(!ui.dir.path().join("Half-Life/valve/dlls/hl.so").exists());
    ui.click("Anuluj");

    let mut ui = online();
    ui.search("niespr");
    ui.click("Zainstaluj");
    assert!(ui.sees("serwis nie ma sprawdzonego pliku"));
}

#[test]
fn download_can_be_cancelled_and_errors_retried() {
    let mut ui = online();
    ui.search("duży");
    ui.harness.get_by_label("Zainstaluj").click();
    let start = Instant::now();
    while !ui.sees("Przerwij") {
        ui.harness.step();
        assert!(start.elapsed() < Duration::from_secs(10));
    }
    ui.harness.step();
    ui.screenshot("16-pobieranie");
    ui.click("Przerwij");
    assert!(ui.sees("przerwano pobieranie"));
    assert!(!ui.dir.path().join("Half-Life/.modnet").exists());

    let mut ui = online();
    ui.search("awaria");
    assert!(ui.sees("brak sieci"));
    ui.screenshot("17-brak-sieci");
    ui.click("Szukaj ponownie");
    assert!(ui.sees("brak sieci"));
}

#[test]
fn finds_downloaded_mods_and_games_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("Pobrane");
    fs::create_dir(&downloads).unwrap();
    zip_file(
        &downloads.join("pistolet.zip"),
        &[("v_9mmhandgun.mdl", "pobrany")],
    );
    zip_file(&downloads.join("faktury.zip"), &[("faktura.pdf", "x")]);
    write(&dir.path().join("dysk/Gry/GTA IV/GTAIV.exe"), "x");
    let services = Services {
        catalog: None,
        downloads: Some(downloads),
        game_dirs: vec![dir.path().join("dysk")],
        ..Services::default()
    };
    let mut ui = Ui::with_services(dir, services);
    ui.click("Start");
    assert!(ui.sees("Grand Theft Auto IV"));
    ui.screenshot("42-start-dwie-gry");
    ui.click("Moje mody (0)");
    assert!(ui.sees("pistolet.zip"));
    assert!(!ui.sees("faktury.zip"));
    ui.screenshot("18-znalezione");
    ui.click("Dodaj");
    ui.click("Dalej");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "pobrany");
}

#[test]
fn single_mod_can_be_switched_off_and_given_priority() {
    let mut ui = Ui::new();
    for (name, content) in [("pierwszy", "1"), ("drugi", "2")] {
        let source = ui.make_mod(name, &[("v_9mmhandgun.mdl", content)]);
        ui.drop_mod(source);
        ui.click("Dalej");
        if name == "drugi" {
            ui.click("Przykryj pliki innych modów");
        }
        ui.click("Zainstaluj");
    }
    assert_eq!(ui.pistol(), "2");
    assert!(ui.sees("część plików przykrywa: drugi"));
    ui.screenshot("20-pierwszenstwo");
    ui.click("Daj pierwszeństwo: pierwszy");
    assert_eq!(ui.pistol(), "1");
    ui.click("Wyłącz mod: pierwszy");
    assert_eq!(ui.pistol(), "2");
    assert!(ui.sees("wyłączony"));
    ui.click("Wyłącz mod: drugi");
    assert_eq!(ui.pistol(), "oryginał");
    ui.click("Włącz mod: pierwszy");
    assert_eq!(ui.pistol(), "1");
}

#[test]
fn shows_details_and_updates_mod() {
    let mut ui = online();
    ui.click("Szczegóły: Złoty pistolet");
    assert!(ui.sees("Pełny opis: Złoty pistolet"));
    assert!(ui.sees("pobrania: 1234"));
    assert!(ui.sees("1 / 2"));
    ui.click("Następny obraz");
    assert!(ui.sees("2 / 2"));
    std::thread::sleep(Duration::from_millis(100));
    ui.screenshot("21-szczegoly");
    ui.click("Zainstaluj: Złoty pistolet");
    assert_eq!(ui.pistol(), "z katalogu");

    ui.click("Moje mody (1)");
    ui.click("Aktualizacje");
    assert!(ui.sees("dostępna 2.2.0"));
    ui.screenshot("22-aktualizacja");
    ui.click("Zaktualizuj");
    assert!(ui.sees("Wersja 2.2.0"));
    assert!(!ui.sees("dostępna"));
    ui.click("Aktualizacje");
    assert!(ui.sees("Nie znaleziono nowszych wersji."));
}

/// Okno osoby, która korzysta tylko z sieci zamkniętej w tym komputerze.
fn person(relay: &Relay, friend: Option<&Network>) -> (Ui, Arc<Network>) {
    person_with(relay, friend, None)
}

fn person_with(
    relay: &Relay,
    friend: Option<&Network>,
    addons: Option<Arc<dyn AddonSource>>,
) -> (Ui, Arc<Network>) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::load_from(&dir.path().join("gui.json"));
    settings.network.relays = vec![relay.url.clone()];
    settings.save().unwrap();
    let local = std::net::Ipv4Addr::LOCALHOST;
    let network = Arc::new(Network::new(
        dir.path().join("siec"),
        dir.path().join("nostr.key"),
        Config::default(),
        PeerOptions {
            discovery: false,
            upnp: false,
            listen: (local, 0).into(),
            known: friend
                .and_then(|f| f.torrents().address())
                .into_iter()
                .collect(),
        },
    ));
    let services = Services {
        network: Some(network.clone()),
        addons,
        ..Services::default()
    };
    (Ui::with_services(dir, services), network)
}

#[test]
fn publishes_mod_and_installs_it_on_another_computer() {
    let relay = Relay::start(true);
    let (mut author, network) = person(&relay, None);
    author.click("Udostępnianie");
    assert!(author.sees("Sieć NotVanilla jest wyłączona"));
    assert!(!author.dir.path().join("nostr.key").exists());
    author.screenshot("23-zgoda");
    author.click("Włącz sieć NotVanilla");
    assert!(author.sees("Niczego nie udostępniasz"));
    let source = author.make_mod("Złoty pistolet", &[("v_9mmhandgun.mdl", "z sieci")]);
    author.drop_mod(source);
    author.click("Dalej");
    author.screenshot("24-publikacja");
    author.click("Opublikuj");
    assert!(relay.events.lock().unwrap().is_empty(), "bez zgody");
    author.click("To mój mod albo mam zgodę autora na udostępnianie");
    author.click("Opublikuj");
    author.screenshot("25-udostepnianie");
    assert!(author.sees("Opublikowano: Złoty pistolet"));
    assert_eq!(author.pistol(), "oryginał", "publikacja nie rusza gry");
    author.click("Ustawienia");
    assert!(author.sees("npub1"));
    author.screenshot("26-ustawienia");
    author.click("Anuluj");
    assert!(!author.sees("Przekaźniki Nostr"), "ustawienia zamknięte");

    let (mut reader, _) = person(&relay, Some(&network));
    reader.click("Włącz sieć NotVanilla");
    assert!(reader.sees("Szczegóły: Złoty pistolet"));
    reader.screenshot("27-siec");
    reader.click("Szczegóły: Złoty pistolet");
    assert!(reader.sees("Autor nie dodał opisu."));
    reader.screenshot("28-szczegoly-siec");
    reader.click("Zainstaluj: Złoty pistolet");
    assert!(reader.sees("Tego pliku nikt nie sprawdzał"));
    assert_eq!(reader.pistol(), "oryginał", "najpierw pytanie");
    reader.screenshot("29-potwierdzenie-siec");
    reader.click_last("Zainstaluj");
    assert_eq!(reader.pistol(), "z sieci");
    reader.click("Moje mody (1)");
    assert!(reader.sees("od npub1"));

    reader.click("Szukaj modów");
    reader.click("Szczegóły: Złoty pistolet");
    reader.screenshot("43-szczegoly-oceny");
    reader.click("Ukryj wydawcę");
    reader.screenshot("44-ukryty");
    assert!(!reader.sees("Szczegóły: Złoty pistolet"));

    author.click("Wycofaj publikację");
    author.click("Wycofaj");
    assert!(author.sees("Niczego nie udostępniasz"));
    assert_eq!(relay.events.lock().unwrap().len(), 2, "wpis i prośba");
}

/// Wydania z prawdziwymi sumami kontrolnymi; plikiem jest sama nazwa dodatku.
struct SignedReleases;

impl AddonSource for SignedReleases {
    fn latest(&self, addon: &Addon) -> modnet_catalog::Result<AddonRelease> {
        let content = format!("{} {}", addon.name, addon.asset);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("x");
        fs::write(&path, &content)?;
        let sha256 = modnet_catalog::sums::Sums::of(&path)?.sha256;
        Ok(AddonRelease {
            version: "1.0.0".parse().unwrap(),
            file: RemoteFile {
                name: format!("{}.zip", addon.name),
                size: content.len() as u64,
                description: String::new(),
                url: content,
                checksum: Some(modnet_catalog::Checksum::Sha256(sha256)),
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
        let path = dir.join("plik");
        fs::write(&path, &file.url)?;
        Ok(path)
    }
}

#[test]
fn one_switch_shares_popular_loaders() {
    let relay = Relay::start(true);
    let (mut ui, network) = person_with(&relay, None, Some(Arc::new(SignedReleases)));
    ui.click("Włącz sieć NotVanilla");
    ui.click("Udostępnianie");
    assert!(network.torrents().shared().is_empty(), "nic bez zgody");
    ui.screenshot("85-popularne-wylaczone");
    let toggle = |ui: &mut Ui| {
        let (role, label) = (
            egui::accesskit::Role::CheckBox,
            "Wysyłaj innym popularne loadery",
        );
        ui.harness.get_by_role_and_label(role, label).click();
        ui.settle();
    };
    toggle(&mut ui);
    ui.wait_for("CLEO 5.zip");
    assert!(!ui.sees("Nie udało się"));
    ui.screenshot("86-popularne");
    let count = network.torrents().shared().len();
    assert!(count >= 10, "{count}");
    assert_eq!(relay.events.lock().unwrap().len(), count);
    toggle(&mut ui);
    assert!(ui.sees("Nie wysyłasz już popularnych loaderów."));
    assert!(network.torrents().shared().is_empty());
}

/// Udawane wydania dodatków: archiwa z samymi potrzebnymi plikami.
struct FakeReleases {
    broken: bool,
}

impl AddonSource for FakeReleases {
    fn latest(&self, addon: &Addon) -> modnet_catalog::Result<AddonRelease> {
        assert!(addon.github.is_some());
        if self.broken {
            return Err(Error::Network {
                host: "GitHub".into(),
                cause: "brak sieci".into(),
            });
        }
        Ok(AddonRelease {
            version: "2.5.0".parse().unwrap(),
            file: RemoteFile {
                name: format!("{}.zip", addon.name),
                size: 100,
                description: String::new(),
                url: addon.id.clone(),
                checksum: None,
                scanned: None,
                is_main: true,
            },
        })
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> modnet_catalog::Result<PathBuf> {
        assert!(progress(50));
        let profiles = Profiles::builtin().unwrap();
        let addon = profiles.iter().find_map(|p| p.addon(&file.url)).unwrap();
        let path = dir.join("dodatek.zip");
        addon_archive(&path, addon);
        Ok(path)
    }
}

fn addon_archive(path: &Path, addon: &Addon) {
    let marker = addon.marker.as_str().to_owned();
    let mut files = vec![marker.clone()];
    for rule in &addon.files {
        if !marker.starts_with(rule.from.as_str()) {
            files.push(format!("{}/{}.dat", rule.from, addon.id));
        }
    }
    let files: Vec<(&str, &str)> = files.iter().map(|f| (f.as_str(), "program")).collect();
    zip_file(path, &files);
}

/// Udawany Nexus Mods: bez klucza pozwala pobierać tylko na stronie.
#[derive(Default)]
struct FakeNexus(std::sync::Mutex<Option<String>>);

const NEXUS_FILE: &str = "Nowe auta-77-1-0.zip";

impl FakeNexus {
    fn save(path: &Path) {
        zip_file(
            path,
            &[
                ("archive/pc/mod/auta.xl", "x"),
                ("archive/pc/mod/auta.archive", "x"),
            ],
        );
    }
}

impl Catalog for FakeNexus {
    fn browse(&self, game: &GameRef, _: &str, _: Sort, _: u32) -> modnet_catalog::Result<Page> {
        assert_eq!(game.nexus.as_ref().unwrap().id, 3333);
        Ok(Page {
            entries: vec![Entry {
                key: "nexus:cyberpunk2077:3333:77".into(),
                id: "nexus.77".into(),
                name: "Nowe auta".into(),
                author: "Autor".into(),
                category: "Vehicles".into(),
                version: Some("1.0".into()),
                page_url: "https://www.nexusmods.com/cyberpunk2077/mods/77".into(),
                ..Entry::default()
            }],
            total: 1,
            is_last: true,
        })
    }

    fn details(&self, _: &Entry) -> modnet_catalog::Result<Details> {
        Ok(Details::default())
    }

    fn latest(
        &self,
        _: &GameRef,
        _: &str,
        _: Option<&str>,
    ) -> modnet_catalog::Result<Option<Entry>> {
        Ok(None)
    }

    fn files(&self, _: &Entry) -> modnet_catalog::Result<Vec<RemoteFile>> {
        let file = |name: &str, is_main| RemoteFile {
            name: name.into(),
            size: 300,
            description: String::new(),
            url: "https://www.nexusmods.com/cyberpunk2077/mods/77?tab=files&file_id=5".into(),
            checksum: None,
            scanned: Some(true),
            is_main,
        };
        // Drugi plik ma nazwę w nowym zapisie, bez rozszerzenia.
        Ok(vec![
            file(NEXUS_FILE, true),
            file("inny kolor 77 1.0", false),
        ])
    }

    fn requirements(&self, _: &Entry) -> modnet_catalog::Result<Vec<Requirement>> {
        Ok(vec![
            Requirement {
                number: 107,
                name: "Cyber Engine Tweaks".into(),
            },
            Requirement {
                number: 9999,
                name: "Sklep z autami".into(),
            },
        ])
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        _: &dyn Fn(u64) -> bool,
    ) -> modnet_catalog::Result<PathBuf> {
        if self.0.lock().unwrap().as_deref() != Some("premium") {
            return Err(Error::NeedsBrowser(file.url.clone()));
        }
        let path = dir.join("mod.zip");
        Self::save(&path);
        Ok(path)
    }

    fn image(&self, _: &str) -> modnet_catalog::Result<Vec<u8>> {
        Err(Error::Cancelled)
    }
}

impl NexusService for FakeNexus {
    fn set_key(&self, key: Option<String>) {
        *self.0.lock().unwrap() = key;
    }

    fn account(&self, key: &str) -> modnet_catalog::Result<Account> {
        Ok(Account {
            name: "gracz".into(),
            premium: key == "premium",
        })
    }

    fn linked(
        &self,
        game: &GameRef,
        link: &FileLink,
    ) -> modnet_catalog::Result<(Entry, RemoteFile)> {
        assert_eq!(game.nexus.as_ref().unwrap().domain, link.domain);
        // Przepustka z linku działa także bez konta Premium.
        *self.0.lock().unwrap() = Some("premium".into());
        let entry = self.browse(game, "", Sort::Newest, 1)?.entries.remove(0);
        let mut file = self.files(&entry)?.remove(0);
        file.name = "Nowe auta 77 1.0".into();
        Ok((entry, file))
    }
}

fn cyberpunk(broken: bool) -> Ui {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("Pobrane");
    fs::create_dir(&downloads).unwrap();
    let services = Services {
        nexus: Some(Arc::new(FakeNexus::default())),
        addons: Some(Arc::new(FakeReleases { broken })),
        downloads: Some(downloads),
        ..Services::default()
    };
    Ui::with_game("cyberpunk2077", dir, services)
}

#[test]
fn nexus_mod_installs_itself_with_addons_after_browser_download() {
    let mut ui = cyberpunk(false);
    assert!(ui.sees("Nowe auta"));
    ui.screenshot("30-nexus");
    ui.click("Zainstaluj");
    assert!(ui.sees("Pobierz: Nowe auta"));
    assert!(ui.sees("Czekam na plik"));
    ui.screenshot("31-czekanie");
    assert!(!ui.dir.path().join("gra/.modnet").exists());

    FakeNexus::save(&ui.dir.path().join("Pobrane").join(NEXUS_FILE));
    ui.wait_for("Zainstalowano: Nowe auta");
    assert!(ui.sees("Doinstalowane dodatki: RED4ext, redscript, ArchiveXL, Cyber Engine Tweaks."));
    assert!(ui.sees("wymaga też innych modów: Sklep z autami"));
    ui.screenshot("32-dodatki");
    for file in [
        "archive/pc/mod/auta.xl",
        "red4ext/RED4ext.dll",
        "engine/tools/scc.exe",
        "red4ext/plugins/ArchiveXL/ArchiveXL.dll",
    ] {
        assert!(ui.dir.path().join("gra").join(file).is_file(), "{file}");
    }
    ui.click("Moje mody (5)");
    ui.click("Aktualizacje");
    assert!(ui.sees("Nie znaleziono nowszych wersji."));
    ui.screenshot("33-moje-z-dodatkami");
}

const NXM: &str = "nxm://cyberpunk2077/mods/77/files/5?key=abc&expires=1790000000&user_id=1";

#[test]
fn button_on_the_nexus_page_installs_the_mod_after_consent() {
    let mut ui = cyberpunk(false);
    // Bez klucza API serwis nie pozwala pobrać pliku, więc program prosi o klucz.
    assert!(ui.harness.state_mut().open_link(NXM));
    ui.settle();
    assert!(ui.sees("wpisz niżej klucz API"));
    ui.screenshot("35-link-bez-klucza");
    let label = "Osobisty klucz API (opcjonalnie)";
    ui.harness.get_by_label_contains(label).focus();
    ui.harness.step();
    ui.harness.get_by_label_contains(label).type_text("darmowy");
    ui.harness.step();
    ui.click("Zapisz");

    assert!(ui.harness.state_mut().open_link(NXM));
    ui.settle();
    assert!(ui.sees("Nowe auta"));
    let installed = ui.dir.path().join("gra/archive/pc/mod/auta.xl");
    assert!(
        !installed.exists(),
        "obca strona nie może sama niczego instalować"
    );
    ui.screenshot("36-link-zgoda");
    ui.click_last("Zainstaluj");
    assert!(ui.sees("Zainstalowano: Nowe auta"));
    assert!(installed.is_file());

    let other = NXM.replace("cyberpunk2077", "witcher3");
    assert!(ui.harness.state_mut().open_link(&other));
    ui.settle();
    assert!(ui.sees("której nie ma na liście: The Witcher 3"));
    assert!(
        !ui.harness
            .state_mut()
            .open_link("nxm://cyberpunk2077/mods/77")
    );
}

#[test]
fn open_window_takes_links_from_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("dane");
    let services = Services {
        links: Some(inbox.clone()),
        ..Services::default()
    };
    let mut ui = Ui::with_services(dir, services);
    let link = [NXM.replace("cyberpunk2077", "stardewvalley")];
    let start = Instant::now();
    while !links::forward(&inbox, &link) {
        std::thread::sleep(Duration::from_millis(20));
        assert!(start.elapsed() < Duration::from_secs(10));
    }
    ui.wait_for("której nie ma na liście: Stardew Valley");
    assert!(links::forward(&inbox, &["nxm://zepsuty".to_owned()]));
    ui.wait_for("Ten link jest uszkodzony");
}

#[test]
fn premium_key_downloads_without_browser() {
    let mut ui = cyberpunk(false);
    ui.click("Ustawienia");
    ui.screenshot("34-klucz");
    let label = "Osobisty klucz API (opcjonalnie)";
    ui.harness.get_by_label_contains(label).focus();
    ui.harness.step();
    ui.harness.get_by_label_contains(label).type_text("premium");
    ui.harness.step();
    ui.click("Zapisz");
    assert!(ui.sees("konto gracz: mody z Nexus Mods pobiorą się same"));
    let saved = Settings::load_from(&ui.dir.path().join("gui.json"));
    assert_eq!(saved.nexus_key.as_deref(), Some("premium"));
    ui.click("Zainstaluj");
    assert!(ui.sees("Zainstalowano: Nowe auta"));
}

#[test]
fn failed_addon_can_be_provided_or_skipped() {
    let mut ui = cyberpunk(true);
    FakeNexus::save(&ui.dir.path().join("Pobrane").join(NEXUS_FILE));
    ui.click("Zainstaluj");
    assert!(ui.sees("Potrzebny dodatek: RED4ext"));
    assert!(ui.sees("brak sieci"));
    ui.screenshot("35-dodatek-recznie");
    let archive = ui.dir.path().join("red4ext-9.1.0.zip");
    let profiles = Profiles::builtin().unwrap();
    let game = profiles.get("cyberpunk2077").unwrap();
    addon_archive(&archive, game.addon("dodatek.red4ext").unwrap());
    ui.drop_mod(archive);
    assert!(ui.sees("Potrzebny dodatek: redscript"));
    assert!(ui.dir.path().join("gra/red4ext/RED4ext.dll").is_file());
    for name in ["redscript", "ArchiveXL", "Cyber Engine Tweaks"] {
        assert!(ui.sees(&format!("Potrzebny dodatek: {name}")));
        ui.click("Zainstaluj bez dodatku");
    }
    assert!(ui.sees("Zainstalowano: Nowe auta"));
    assert!(ui.sees("Doinstalowane dodatki: RED4ext."));
    assert!(ui.sees("nie zadziała, dopóki w grze nie będzie redscript"));
}

#[test]
fn manual_addon_is_taken_from_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("Pobrane");
    fs::create_dir(&downloads).unwrap();
    let services = Services {
        addons: Some(Arc::new(FakeReleases { broken: false })),
        downloads: Some(downloads.clone()),
        ..Services::default()
    };
    let mut ui = Ui::with_game("gta5-legacy", dir, services);
    let source = ui.make_mod("Trener", &[("Trener.asi", "kod")]);
    ui.drop_mod(source);
    ui.click("Dalej");
    assert!(ui.sees("Doinstaluje brakujące dodatki: 2"));
    ui.screenshot("36-potwierdzenie-dodatki");
    ui.click("Ufam autorowi tego moda");
    ui.click("Zainstaluj");
    assert!(ui.sees("Potrzebny dodatek: Script Hook V"));
    let profiles = Profiles::builtin().unwrap();
    let game = profiles.get("gta5-legacy").unwrap();
    let addon = game.addon("dodatek.scripthookv").unwrap();
    addon_archive(&downloads.join("ScriptHookV_1.0.3258.0.zip"), addon);
    ui.wait_for("Zainstalowano: Trener");
    assert!(
        ui.dir
            .path()
            .join("gra")
            .join(addon.file.as_str())
            .is_file()
    );
}

#[test]
fn missing_addons_of_installed_mods_are_one_click_away() {
    let dir = tempfile::tempdir().unwrap();
    let services = Services {
        addons: Some(Arc::new(FakeReleases { broken: false })),
        ..Services::default()
    };
    let mut ui = Ui::with_game("gta5-legacy", dir, services);
    let source = ui.make_mod("Trener", &[("Trener.asi", "kod")]);
    ui.drop_mod(source);
    ui.click("Dalej");
    ui.click("Ufam autorowi tego moda");
    ui.click("Zainstaluj");
    ui.click("Zainstaluj bez dodatku");
    assert!(ui.sees("Brakuje dodatków: Script Hook V"));
    ui.screenshot("40-brakuje-dodatku");
    ui.click("Pobierz brakujące");
    assert!(ui.sees("Potrzebny dodatek: Script Hook V"));
    let profiles = Profiles::builtin().unwrap();
    let game = profiles.get("gta5-legacy").unwrap();
    let file = ui.dir.path().join("hook.zip");
    addon_archive(&file, game.addon("dodatek.scripthookv").unwrap());
    ui.drop_mod(file);
    assert!(ui.sees("Doinstalowane dodatki: Script Hook V"));
    assert!(ui.sees("Modom niczego nie brakuje"));
    assert!(ui.sees("Dodatki potrzebne modom"));
    ui.screenshot("41-gotowe");
}

#[test]
fn sets_switch_with_one_click() {
    let mut ui = Ui::new();
    for (name, file) in [("pistolet", "v_9mmhandgun.mdl"), ("mapa", "m.bsp")] {
        let source = ui.make_mod(name, &[(file, name)]);
        ui.drop_mod(source);
        ui.click("Dalej");
        ui.click("Zainstaluj");
    }
    let name_set = |ui: &mut Ui, name: &str| {
        ui.harness.get_by_label_contains("Nazwa zestawu").focus();
        ui.harness.step();
        ui.harness
            .get_by_label_contains("Nazwa zestawu")
            .type_text(name);
        ui.harness.step();
        ui.click("Zapisz");
    };
    ui.click("Nowy zestaw");
    ui.screenshot("37-nowy-zestaw");
    name_set(&mut ui, "Wszystko");
    ui.click("Wyłącz mod: pistolet");
    ui.screenshot("39-zmieniony-zestaw");
    ui.click("Nowy zestaw");
    name_set(&mut ui, "Online");
    assert!(!ui.sees("Zapisz zmiany"));
    assert_eq!(ui.pistol(), "oryginał");
    ui.click("Użyj zestawu: Wszystko");
    assert!(ui.sees("Działa zestaw: Wszystko"));
    assert_eq!(ui.pistol(), "pistolet");
    ui.screenshot("38-zestawy");
    ui.click("Użyj zestawu: Online");
    assert_eq!(ui.pistol(), "oryginał");
    assert!(ui.dir.path().join("Half-Life/valve/maps/m.bsp").is_file());
    ui.click("Wyłącz mod: mapa");
    ui.click("Zapisz zmiany");
    assert!(ui.sees("Zapisano zmiany w zestawie."));
    ui.click("Usuń zestaw");
    ui.click("Usuń z listy");
    assert!(!ui.sees("Użyj zestawu: Online"));
    assert_eq!(ui.pistol(), "oryginał");
}

impl Ui {
    /// Wpisuje tekst w pole o tej nazwie.
    fn fill(&mut self, label: &str, text: &str) {
        self.harness.get_by_label(label).focus();
        self.harness.step();
        self.harness.get_by_label(label).type_text(text);
        self.harness.step();
        self.settle();
    }

    fn install(&mut self, name: &str, files: &[(&str, &str)]) {
        let source = self.make_mod(name, files);
        self.drop_mod(source);
        self.click("Dalej");
        self.click("Zainstaluj");
    }
}

#[test]
fn every_change_can_be_undone() {
    let mut ui = Ui::new();
    ui.install("Złoty pistolet", &[("v_9mmhandgun.mdl", "mod")]);
    ui.screenshot("50-cofnij");
    ui.click("Cofnij");
    assert_eq!(ui.pistol(), "oryginał");
    assert!(ui.sees("Nie masz jeszcze modów"));

    ui.click("Narzędzia");
    ui.click("Cofnij zmiany");
    assert!(ui.sees("Cofnięcie: Instalacja: Złoty pistolet"));
    ui.screenshot("51-historia");
    ui.click("Cofnij: Cofnięcie: Instalacja: Złoty pistolet");
    assert_eq!(ui.pistol(), "mod");
    ui.click("Start");
    ui.screenshot("52-start-z-modem");
    assert!(ui.sees("Cofnij: Ponowienie: Instalacja: Złoty pistolet"));
    assert!(ui.sees("Modom niczego nie brakuje"));
}

#[test]
fn finds_the_mod_that_breaks_the_game() {
    let mut ui = Ui::new();
    for name in ["mapa1", "mapa2", "mapa3"] {
        let file = format!("{name}.bsp");
        ui.install(name, &[(&file, name)]);
    }
    ui.click("Narzędzia");
    ui.click("Znajdź winny mod");
    ui.click("Zacznij szukanie");
    ui.screenshot("53-szukanie-winnego");
    let bad = ui.dir.path().join("Half-Life/valve/maps/mapa2.bsp");
    let mut rounds = 0;
    while ui.sees("Nadal się psuje") {
        let answer = if bad.exists() {
            "Nadal się psuje"
        } else {
            "Gra działa"
        };
        ui.click(answer);
        rounds += 1;
        assert!(rounds < 6, "szukanie się nie kończy");
    }
    assert!(ui.sees("Najpewniej winny jest: mapa2"));
    ui.screenshot("54-winny");
    assert!(!bad.exists());
    for good in ["mapa1.bsp", "mapa3.bsp"] {
        let path = ui.dir.path().join("Half-Life/valve/maps").join(good);
        assert!(path.exists(), "{good}");
    }
}

#[test]
fn diagnosis_repairs_files_and_edits_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::with_game("gta5-legacy", dir, Services::default());
    let settings = "[Klawisze]\n; otwiera menu\nMenu = F4\nDzwiek = True\n[Inne]\nLimit = 5\n";
    let files = [
        ("Trener.asi", "kod"),
        ("Trener.ini", settings),
        ("Auta.ini", "[Auta]\nLimit aut = 9\n"),
    ];
    let source = ui.make_mod("Trener", &files);
    ui.drop_mod(source);
    ui.click("Dalej");
    ui.click("Ufam autorowi tego moda");
    ui.click("Zainstaluj");
    while ui.sees("Zainstaluj bez dodatku") {
        ui.click("Zainstaluj bez dodatku");
    }
    let file = ui.dir.path().join("gra/Trener.ini");
    assert_eq!(fs::read_to_string(&file).unwrap(), settings);

    ui.click("Narzędzia");
    assert!(ui.sees("Brakuje programów, których wymagają mody"));
    ui.screenshot("55-diagnoza");
    ui.click("Ustawienia modów");
    ui.screenshot("56-wybor-moda");
    ui.click("Edytuj: Trener");
    assert!(ui.sees("Limit aut"), "pierwszy plik otwiera się sam");
    ui.click("Trener.ini");
    assert!(ui.sees("otwiera menu"));
    assert!(!ui.sees("Limit"), "widać tylko jedną grupę");
    ui.click("Inne");
    assert!(ui.sees("Limit") && !ui.sees("otwiera menu"));
    ui.click("Klawisze");
    ui.harness
        .get_by_role_and_label(egui::accesskit::Role::CheckBox, "Dzwiek")
        .click();
    ui.settle();
    assert!(ui.sees("Niezapisane zmiany: 1"));
    ui.screenshot("56-ustawienia-moda");
    ui.click("Przywróć wartość: Dzwiek");
    assert!(!ui.sees("Niezapisane zmiany"));
    ui.harness
        .get_by_role_and_label(egui::accesskit::Role::CheckBox, "Dzwiek")
        .click();
    ui.settle();
    ui.click("Zapisz ustawienia");
    assert!(!ui.sees("Niezapisane zmiany"));
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text, settings.replace("True", "False"));
    ui.click("Cofnij");
    assert_eq!(fs::read_to_string(&file).unwrap(), settings);
    let sound = ui
        .harness
        .get_by_role_and_label(egui::accesskit::Role::CheckBox, "Dzwiek");
    let on = sound.accesskit_node().toggled();
    assert_eq!(
        on,
        Some(egui::accesskit::Toggled::True),
        "edytor pokazuje cofniętą wartość"
    );

    ui.click("Wszystkie mody");
    ui.click("Moje mody (1)");
    ui.click("Edytuj: Trener");
    assert!(ui.sees("Limit aut"));
}

/// Dwie gry: przełączanie nie może przesuwać strony ani na chwilę.
#[test]
fn switching_games_keeps_the_start_page_still() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("dysk/Gry/GTA IV/GTAIV.exe"), "x");
    let mut cover = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(60, 90, image::Rgb([200, 60, 20]))
        .write_to(&mut cover, image::ImageFormat::Jpeg)
        .unwrap();
    let services = Services {
        game_dirs: vec![dir.path().join("dysk")],
        covers: Some(Arc::new(move |id| {
            (id != 489_830).then(|| cover.get_ref().clone())
        })),
        cache: Some(dir.path().join("pamiec")),
        ..Services::default()
    };
    let mut ui = Ui::with_services(dir, services);
    ui.install("mapa", &[("m.bsp", "x")]);
    ui.click("Start");
    let cards = ["Half-Life", "Grand Theft Auto IV", "Wskaż folder gry"];
    let place = |ui: &Ui, label: &str| {
        let nodes = ui.harness.get_all_by_label(label);
        nodes.last().unwrap().rect()
    };
    let before = cards.map(|label| place(&ui, label));
    for game in ["Grand Theft Auto IV", "Half-Life"] {
        ui.harness.get_all_by_label(game).last().unwrap().click();
        for _ in 0..12 {
            ui.harness.step();
            assert_eq!(cards.map(|label| place(&ui, label)), before);
        }
        ui.settle();
        assert_eq!(cards.map(|label| place(&ui, label)), before);
    }

    assert!(!ui.sees("Niezainstalowana: Grand Theft Auto IV"));
    let cached = ui.dir.path().join("pamiec/okladki");
    assert!(cached.join("377160.jpg").is_file());
    assert!(!cached.join("489830.jpg").exists());
    ui.screenshot("83-start-szare-gry");
    ui.click("Niezainstalowana: Fallout 4");
    assert!(ui.sees("Zainstaluj przez Steam"));
    assert!(ui.sees("Mam ją, wskaż folder"));
    ui.screenshot("84-niezainstalowana");
}

#[test]
fn saves_are_backed_up_before_mods_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let save = dir.path().join("Half-Life/valve/SAVE/gra.sav");
    write(&save, "poziom 5");
    let services = Services {
        data: Some(dir.path().join("dane")),
        ..Services::default()
    };
    let mut ui = Ui::with_services(dir, services);
    ui.install("mapa", &[("m.bsp", "x")]);
    write(&save, "zepsuty");
    ui.click("Narzędzia");
    ui.click("Zapisy gry");
    ui.screenshot("57-zapisy");
    ui.click("Przywróć");
    assert!(ui.sees("Przywrócić zapisy gry?"));
    ui.screenshot("58-przywracanie");
    ui.click("Przywróć zapisy");
    assert_eq!(fs::read_to_string(&save).unwrap(), "poziom 5");

    ui.click("Moje mody (1)");
    ui.click("Usuń");
    ui.click("Usuń mod");
    ui.install("druga", &[("d.bsp", "inna mapa")]);
    ui.click("Narzędzia");
    ui.click("Miejsce na dysku");
    assert!(ui.sees("Największe mody"));
    ui.screenshot("59-dysk");
    ui.click("Wyczyść: Kopie do cofania zmian");
    assert!(ui.sees("Zwolniono miejsce."));
    ui.click("Cofnij zmiany");
    assert!(ui.sees("Nie ma jeszcze czego cofać"));
}

#[test]
fn conflicting_mod_can_be_switched_off_instead() {
    let mut ui = Ui::new();
    ui.install("pierwszy", &[("v_9mmhandgun.mdl", "1"), ("m.bsp", "x")]);
    let second = ui.make_mod("drugi", &[("v_9mmhandgun.mdl", "2")]);
    ui.drop_mod(second);
    ui.click("Dalej");
    ui.screenshot("60-konflikt");
    ui.click("Wyłącz na razie: pierwszy");
    ui.click("Zainstaluj");
    assert_eq!(ui.pistol(), "2");
    assert!(!ui.dir.path().join("Half-Life/valve/maps/m.bsp").exists());
    assert!(ui.sees("Włącz mod: pierwszy"));
}

#[test]
fn installs_selected_mods_together_and_saves_for_later() {
    let mut ui = online();
    ui.click("Zapisz na później: Dwa pliki");
    ui.click("Zaznacz: Złoty pistolet");
    ui.click("Zaznacz: Z drugiej strony");
    assert!(ui.sees("Zaznaczono: 2"));
    ui.screenshot("61-zaznaczone");
    ui.click("Zainstaluj zaznaczone");
    assert!(ui.sees("Moje mody (2)"));
    assert!(!ui.sees("Zaznaczono:"));
    ui.click("Zapisane");
    assert!(ui.sees("Szczegóły: Dwa pliki"));
    assert!(!ui.sees("Szczegóły: Złoty pistolet"));
    ui.screenshot("62-zapisane");
    let saved = Settings::load_from(&ui.dir.path().join("gui.json")).saved;
    assert_eq!(saved["half-life"][0].name, "Dwa pliki");

    ui.click("Moje mody (2)");
    ui.click("Pokaż kafelki");
    std::thread::sleep(Duration::from_millis(100));
    ui.screenshot("63-kafelki");
    ui.click("Ostatnio dodane");
    ui.click("Wyłącz mod: Złoty pistolet");
    assert_eq!(ui.pistol(), "oryginał");
}

#[test]
fn pack_link_installs_the_same_mods() {
    let link = modnet_net::ModList {
        game: "half-life".into(),
        name: "Moje ulubione".into(),
        mods: [("gamebanana.0", "Złoty pistolet"), ("inne.1", "Zaginiony")]
            .map(|(id, name)| modnet_net::ModRef {
                id: id.into(),
                name: name.into(),
                version: None,
                origin: None,
            })
            .into(),
    }
    .to_link();
    let mut ui = online();
    ui.click("Narzędzia");
    ui.click("Zestaw linkiem");
    ui.fill("Link do zestawu", "notvanilla://zestaw/zepsuty");
    ui.click_last("Otwórz zestaw");
    assert!(ui.sees("To nie jest link do zestawu modów"));

    assert!(ui.harness.state_mut().open_link(&link));
    ui.settle();
    assert!(ui.sees("Do zainstalowania: 1"));
    assert!(ui.sees("Nie ma ich w internecie: 1"));
    ui.screenshot("64-zestaw-z-linku");
    ui.click("Zainstaluj wszystkie");
    assert!(ui.sees("Zainstalowano: Złoty pistolet"));
    assert_eq!(ui.pistol(), "z katalogu");
    ui.screenshot("65-zestaw-linkiem");
    assert!(ui.sees("Mody w zestawie: 1"));

    // Zestaw do gry, której ta osoba nie ma.
    let other = modnet_net::ModList {
        game: "gta4".into(),
        ..modnet_net::ModList::from_link(&link).unwrap()
    };
    ui.harness.state_mut().open_link(&other.to_link());
    ui.settle();
    assert!(ui.sees("której nie ma na liście: Grand Theft Auto IV"));
}

#[test]
fn players_share_packs_and_votes() {
    let relay = Relay::start(true);
    let (mut author, network) = person(&relay, None);
    author.click("Włącz sieć NotVanilla");
    author.click("Udostępnianie");
    let source = author.make_mod("Złoty pistolet", &[("v_9mmhandgun.mdl", "z sieci")]);
    author.drop_mod(source);
    author.click("Dalej");
    author.click("To mój mod albo mam zgodę autora na udostępnianie");
    author.click("Opublikuj");

    let (mut reader, _) = person(&relay, Some(&network));
    reader.click("Włącz sieć NotVanilla");
    reader.click("Zainstaluj");
    reader.click_last("Zainstaluj");
    assert_eq!(reader.pistol(), "z sieci");
    reader.click("Szczegóły: Złoty pistolet");
    assert!(reader.sees("Działa: 0"));
    reader.click("Działa: 0");
    assert!(reader.sees("Działa: 1"));
    reader.screenshot("66-ocena");
    reader.harness.key_press(egui::Key::Escape);
    reader.settle();
    assert!(!reader.sees("Oceny graczy"), "okno moda zamknięte");

    reader.click("Narzędzia");
    reader.click("Zestaw linkiem");
    reader.click("Opublikuj zestaw");
    assert!(reader.sees("Opublikowano zestaw: Half-Life"));

    author.click("Szukaj modów");
    author.click("Zestawy graczy");
    assert!(author.sees("Otwórz zestaw: Half-Life"));
    assert!(!author.sees("Wycofaj"), "to nie jego zestaw");
    author.screenshot("67-zestawy-graczy");
    author.click("Otwórz zestaw: Half-Life");
    assert!(author.sees("Do zainstalowania: 1"));
    author.click("Anuluj");

    reader.click("Szukaj modów");
    reader.click("Zestawy graczy");
    reader.click("Wycofaj");
    assert!(reader.sees("Nie ma jeszcze zestawów do tej gry"));
}

#[test]
fn adult_mods_are_shown_only_on_request() {
    let mut ui = online();
    ui.click("Szukaj modów");
    assert!(!ui.sees("Szczegóły: Mod dla dorosłych"));
    for shown in [true, false] {
        ui.click("Ustawienia");
        // Przełącznik i jego podpis mają tę samą nazwę.
        let title = "Pokazuj mody dla dorosłych (18+)";
        ui.harness.get_all_by_label(title).next().unwrap().click();
        ui.settle();
        if shown {
            ui.screenshot("74-adult-setting");
        }
        ui.click("Zapisz");
        assert_eq!(ui.sees("Szczegóły: Mod dla dorosłych"), shown);
    }
}

#[test]
fn speaks_english_and_has_a_light_theme() {
    let mut ui = online();
    ui.click("Ustawienia");
    ui.click("Jasny");
    ui.click("English");
    ui.click("Zapisz");
    assert!(ui.sees("Find mods"));
    ui.screenshot("70-light-search");
    ui.click("Details: Złoty pistolet");
    ui.click("Install: Złoty pistolet");
    ui.click("My mods (1)");
    ui.screenshot("71-light-mods");
    ui.click("New set");
    ui.click("Cancel");
    ui.click("Check files");
    ui.click("Updates");
    ui.click("Remove");
    ui.click("Cancel");
    ui.click("Start");
    ui.screenshot("72-light-start");
    ui.click("Settings");
    ui.screenshot("73-light-settings");
    ui.click("Cancel");
    ui.click("Tools");
    for tool in [
        "Find the faulty mod",
        "Undo changes",
        "Saves",
        "Mod settings",
        "Pack link",
        "Desktop shortcuts",
        "Disk space",
        "Game not working",
    ] {
        ui.click(tool);
        ui.screenshot(&format!("74-{}", tool.replace(' ', "-")));
    }
    ui.click("Find mods");
    ui.click("Details: Dwa pliki");
    ui.click("Close");
    let source = ui.make_mod("Pack", &[("a.bsp", "x"), ("x.exe", "x")]);
    ui.drop_mod(source);
    ui.click("Next");
    ui.click_last("Install");

    // Bez tłumaczenia mogą zostać tylko nazwy, wersje, ścieżki i liczby.
    let names = CATALOG.map(|(name, _)| name);
    let others = ["GameBanana", "English", "Polski", "Opis pliku", "just now"];
    let untranslated: Vec<String> = modnet_gui::lang::missing()
        .into_iter()
        .filter(|text| {
            let has_word = text
                .split_whitespace()
                .any(|word| word.chars().count() > 3 && word.chars().all(char::is_alphabetic));
            let known = names.contains(&text.as_str()) || others.contains(&text.as_str());
            let composed = text.contains("  ·  ") || text.starts_with("Version ");
            has_word && !known && !composed
        })
        .collect();
    assert!(untranslated.is_empty(), "{untranslated:#?}");
    let saved = Settings::load_from(&ui.dir.path().join("gui.json"));
    assert!(saved.light);
    modnet_gui::lang::set(Default::default());
}

/// Okno z włączoną siecią, czyli z najdłuższym menu, i z podanym najnowszym wydaniem.
fn with_release(version: &str, check: bool) -> Ui {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::load_from(&dir.path().join("gui.json"));
    settings.check_updates = check;
    settings.save().unwrap();
    let version = semver::Version::parse(version).unwrap();
    let network = Network::new(
        dir.path().join("siec"),
        dir.path().join("nostr.key"),
        Config::default(),
        PeerOptions::default(),
    );
    let services = Services {
        catalog: Some(Arc::new(FakeCatalog)),
        network: Some(Arc::new(network)),
        release: Some(Arc::new(move || Some(version.clone()))),
        ..Services::default()
    };
    Ui::with_services(dir, services)
}

#[test]
fn tells_about_new_release_of_the_program() {
    let mut ui = with_release("99.1.0", true);
    assert!(ui.sees("Nowa wersja 99.1.0"));
    ui.screenshot("83-nowa-wersja");
    for (width, name) in [
        (1010.0, "84-nowa-wersja-1010"),
        (820.0, "85-nowa-wersja-820"),
    ] {
        ui.harness.set_size(egui::vec2(width, 560.0));
        ui.settle();
        ui.screenshot(name);
        let end = ui.harness.get_by_label("Narzędzia").rect().right();
        let game = ui.harness.get_by_label("Gra: Half-Life").rect();
        assert!(end < game.left(), "menu nachodzi na wybór gry: {width}");
        let button = ui.harness.get_by_label("Nowa wersja 99.1.0").rect();
        assert!(game.right() < button.left());
    }

    assert!(!with_release(env!("CARGO_PKG_VERSION"), true).sees("Nowa wersja"));
    assert!(!with_release("0.0.1", true).sees("Nowa wersja"));
    assert!(!with_release("99.1.0", false).sees("Nowa wersja"));
}

#[test]
fn explains_lost_settings_after_loading_the_game() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("gui.json"), "{ucięty plik");
    let mut ui = Ui::with_services(dir, Services::default());
    assert!(ui.sees("Plik ustawień był uszkodzony"));
    assert!(ui.sees("Nie masz jeszcze modów"), "gra też się wczytała");
    ui.screenshot("86-uszkodzone-ustawienia");
    assert!(ui.dir.path().join("gui.uszkodzony.json").exists());
}

#[test]
fn smallest_window_still_fits_the_menu() {
    let relay = Relay::start(true);
    let (mut ui, _) = person(&relay, None);
    ui.harness.set_size(egui::vec2(820.0, 560.0));
    ui.settle();
    ui.screenshot("80-male-okno");
    let end = ui.harness.get_by_label("Narzędzia").rect().right();
    let game = ui.harness.get_by_label("Gra: Half-Life").rect();
    assert!(end < game.left(), "menu nachodzi na wybór gry");
    assert!(ui.harness.get_by_label("Ustawienia").rect().right() <= 820.0);
    ui.click("Gra: Half-Life");
    assert!(ui.sees("Wskaż folder gry"));
    ui.harness.key_press(egui::Key::Escape);
    ui.settle();
    ui.click("Start");
    ui.screenshot("81-male-start");
    ui.click("Narzędzia");
    ui.screenshot("82-male-narzedzia");
}
