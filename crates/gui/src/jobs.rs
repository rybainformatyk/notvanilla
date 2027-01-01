//! Operacje na plikach, wykonywane poza wątkiem okna.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use modnet_catalog::nexus::{FileLink, ID_PREFIX, is_titled, separate_extra};
use modnet_catalog::{
    AddonSource, Catalog, Entry, GameRef, NexusService, RemoteFile, install_addon,
};
use modnet_net::Publication;

use modnet_core::addon::is_addon;
use modnet_core::config::ConfigFile;
use modnet_core::creator::{self, Details, Draft};
use modnet_core::engine::DriftedFile;
use modnet_core::profile::Addon;
use modnet_core::scripts::ScriptMerges;
use modnet_core::state::{InstalledMod, State};
use modnet_core::{
    Contents, Engine, Error, GameProfile, InstallOptions, Package, Preview, RelPath, Result,
};
use tempfile::TempDir;

use crate::task::Task;
use crate::toolbox;
use crate::wait::{self, Wait};

/// Tyle najnowszych archiwów z folderu pobranych sprawdzamy.
const LOCAL_LIMIT: usize = 40;

#[derive(Debug, Clone)]
pub struct Game {
    pub profile: GameProfile,
    pub root: PathBuf,
    /// Dodana ręcznie, a nie wykryta w Steam.
    pub manual: bool,
}

impl Game {
    pub fn catalog_ref(&self, adult: bool) -> GameRef {
        GameRef {
            id: self.profile.id.clone(),
            gamebanana: self.profile.gamebanana_id,
            nexus: self.profile.nexus.clone(),
            adult,
        }
    }

    /// Adres uruchamiający grę przez Steam, jeśli to wydanie ze Steama.
    fn steam_url(&self) -> Option<String> {
        let in_steam = self
            .root
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("steamapps"));
        let id = self.profile.steam_app_id.filter(|_| in_steam)?;
        Some(format!("steam://rungameid/{id}"))
    }

    /// Polecenie uruchamiające grę; `None`, gdy nie umiemy tego zrobić.
    fn launcher(&self) -> Option<Command> {
        // Frosty dokłada mody do gry w chwili uruchomienia; bez modów wystarczy zwykły start.
        if let Some(rule) = &self.profile.frosty
            && let Some(program) = rule.exe.find_in(&self.root)
            && cfg!(windows)
            && !rule.mods(&self.root).is_empty()
        {
            let mut command = Command::new(&program);
            // Frosty szuka swoich plików w bieżącym folderze.
            command.current_dir(program.parent().unwrap_or(&self.root));
            command.args(["-launch", &rule.pack]);
            return Some(command);
        }
        // Skyrim i Fallout wczytują rozszerzenia tylko przez osobny program.
        let mut loaders = self.profile.launchers.iter();
        if let Some(loader) = loaders.find_map(|exe| exe.find_in(&self.root))
            && cfg!(windows)
        {
            let mut command = Command::new(loader);
            command.current_dir(&self.root);
            return Some(command);
        }
        if let Some(url) = self.steam_url() {
            return Some(system_open(url.as_ref()));
        }
        let program = self
            .profile
            .exe
            .iter()
            .map(|exe| self.root.join(exe.as_str()))
            .find(|path| {
                let windows = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
                path.is_file() && windows == cfg!(windows)
            })?;
        let mut command = Command::new(program);
        command.current_dir(&self.root);
        Some(command)
    }

    pub fn can_launch(&self) -> bool {
        self.launcher().is_some()
    }

    pub fn launch(&self) -> std::result::Result<(), String> {
        let mut command = self.launcher().ok_or("nie znaleziono pliku gry")?;
        command.spawn().map(drop).map_err(text)
    }

    pub fn open_folder(&self) -> std::result::Result<(), String> {
        let mut command = system_open(self.root.as_os_str());
        command.spawn().map(drop).map_err(text)
    }

    /// Otwiera plik ustawień moda w domyślnym edytorze.
    pub fn open_file(&self, path: &RelPath) -> std::result::Result<(), String> {
        let path = path.to_path(&self.root);
        let mut command = system_open(path.as_os_str());
        command.spawn().map(drop).map_err(text)
    }
}

/// Otwiera w Steamie okno instalacji gry, a gdy gracz jej nie ma, stronę w sklepie.
pub fn install_from_steam(app_id: u32) -> std::result::Result<(), String> {
    let mut command = system_open(format!("steam://install/{app_id}").as_ref());
    command.spawn().map(drop).map_err(text)
}

/// Otwiera folder lub adres programem domyślnym w systemie.
fn system_open(target: &std::ffi::OsStr) -> Command {
    let program = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command.arg(target);
    command
}

/// Skąd brać dodatki potrzebne modom.
#[derive(Clone, Default)]
pub struct Tools {
    pub addons: Option<Arc<dyn AddonSource>>,
    /// Folder z plikami pobranymi w przeglądarce.
    pub downloads: Option<PathBuf>,
    /// Folder na kopie zapisów gier.
    pub saves: Option<PathBuf>,
    /// Kopia zapisów przed każdą instalacją moda.
    pub backup_saves: bool,
    /// Wolno czytać dziennik awarii systemu.
    pub system: bool,
}

/// Zmiana, którą da się cofnąć.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: u64,
    pub at: u64,
    pub action: String,
}

/// Stan modów w wybranej grze.
#[derive(Debug)]
pub struct View {
    /// Od najnowszej.
    pub history: Vec<Change>,
    pub configs: Vec<ConfigFile>,
    /// Nazwy modów, które po aktualizacji gry mogły przestać działać; `None`, gdy jej nie było.
    pub outdated: Option<Vec<String>>,
    pub game_build: Option<String>,
    pub state: State,
    pub unmanaged: Vec<RelPath>,
    pub recovered: bool,
    /// Dodatki, bez których włączone mody nie działają.
    pub missing: Vec<String>,
}

/// Mod do dodania: plik użytkownika albo świeżo pobrany z katalogu.
#[derive(Debug, Clone)]
pub struct ModSource {
    pub path: PathBuf,
    pub origin: Option<Entry>,
    /// Mod ma trafić do sieci, a nie do gry.
    pub publish: bool,
    /// Dodatki i inne mody, których wymaga opis w katalogu.
    wanted_addons: Vec<String>,
    notes: Vec<String>,
    /// Folder z pobranym plikiem; znika razem z ostatnią kopią.
    _temp: Option<Arc<TempDir>>,
}

impl From<PathBuf> for ModSource {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            origin: None,
            publish: false,
            wanted_addons: Vec::new(),
            notes: Vec::new(),
            _temp: None,
        }
    }
}

impl ModSource {
    pub fn to_publish(path: PathBuf) -> Self {
        Self {
            publish: true,
            ..path.into()
        }
    }
}

/// Kolejny ekran dodawania moda.
pub enum Step {
    Files(Files),
    Variants(Variants),
    Describe(Box<Describe>),
    Confirm(Box<Confirm>),
    Publish(Box<Publish>),
    /// Coś trzeba pobrać w przeglądarce.
    Wait(Box<Wait>),
}

/// Gotowa paczka czekająca na zgodę na publikację.
pub struct Publish {
    pub source: ModSource,
    pub name: String,
    pub version: String,
    pub author: String,
    pub games: Vec<String>,
    pub files: usize,
    pub size: u64,
    pub description: String,
    pub rights: bool,
}

/// Nowsza wersja zainstalowanego moda.
#[derive(Debug, Clone)]
pub struct Update {
    pub id: String,
    pub version: String,
    pub entry: Entry,
}

pub struct Files {
    pub entry: Entry,
    pub files: Vec<RemoteFile>,
}

pub struct Variants {
    pub source: ModSource,
    pub excluded: Vec<RelPath>,
    pub options: Vec<RelPath>,
    pub file: String,
}

pub struct Describe {
    pub source: ModSource,
    pub contents: Contents,
    pub draft: Draft,
    pub name: String,
    pub author: String,
    pub version: String,
}

pub struct Confirm {
    /// Klucz wydawcy moda z sieci NotVanilla.
    pub publisher: Option<String>,
    /// Trzyma pobrany plik, dopóki paczka z niego korzysta.
    _source: ModSource,
    pub package: Package,
    pub preview: Preview,
    pub notes: Vec<String>,
    /// Nazwy dodatków, które trzeba doinstalować.
    pub addons: Vec<String>,
    pub trust: bool,
    pub overwrite: bool,
    /// Zamiast przykrywać pliki, wyłącz mody, które je mają: identyfikatory i nazwy.
    pub rivals: Vec<(String, String)>,
    pub disable_rivals: bool,
    pub extras: Extras,
}

/// Przebieg doinstalowywania dodatków.
#[derive(Default)]
pub struct Extras {
    /// Dodatek pobrany ręcznie przez użytkownika: identyfikator i plik.
    pub provided: Option<(String, PathBuf)>,
    /// Dodatki, z których użytkownik zrezygnował.
    pub skipped: Vec<String>,
    /// Nazwy już doinstalowanych dodatków.
    added: Vec<String>,
    notes: Vec<String>,
}

impl Extras {
    /// Uwagi dla użytkownika po skończonej instalacji.
    fn details(&mut self, game: &Game) -> Vec<String> {
        let skipped = self.skipped.iter().filter_map(|id| game.profile.addon(id));
        let mut details: Vec<String> = skipped
            .map(|addon| {
                format!(
                    "Mod nie zadziała, dopóki w grze nie będzie {}. Pobierzesz go z: {}",
                    addon.name, addon.page
                )
            })
            .collect();
        details.append(&mut self.notes);
        details
    }
}

/// Co robimy dalej, gdy jest już dodatek, na który czekaliśmy.
pub enum Pending {
    Mod(Box<Confirm>),
    /// Uzupełnianie dodatków do modów, które już są w grze.
    Components(Extras),
}

impl Pending {
    pub fn extras(&mut self) -> &mut Extras {
        match self {
            Self::Mod(step) => &mut step.extras,
            Self::Components(extras) => extras,
        }
    }
}

/// Znalezione aktualizacje i mody, których nie udało się sprawdzić.
pub struct Updates {
    pub found: Vec<Update>,
    pub errors: Vec<String>,
}

pub enum Outcome {
    Loaded(View),
    Step(Step),
    Changed {
        view: View,
        message: String,
        details: Vec<String>,
    },
    /// Część zmian już jest w grze, ale instalacja na coś czeka albo się nie udała.
    Partial {
        view: View,
        next: Box<std::result::Result<Step, String>>,
    },
    Checked(Vec<DriftedFile>),
    PickedMod(Option<PathBuf>),
    PickedGame(Option<PathBuf>),
    PickedShare(Option<PathBuf>),
    Updates(Updates),
    Published(Publication),
    /// Skończone działanie, które nie zmienia modów w grze.
    Done(String),
    /// Skończone działanie w narzędziach; ich dane trzeba odświeżyć.
    Finished(String),
    Tool(toolbox::Data),
    Plan(toolbox::Plan),
}

/// Postęp pobierania, wspólny dla okna i wątku roboczego.
#[derive(Debug, Default)]
pub struct Progress {
    /// Klucz moda w katalogu.
    pub key: String,
    /// Co się teraz pobiera albo instaluje.
    name: Mutex<String>,
    /// Plik przychodzi od innych osób, więc najpierw trzeba kogoś znaleźć.
    pub from_peers: bool,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancelled: AtomicBool,
}

impl Progress {
    /// Najpierw trzeba coś pobrać.
    pub fn downloading(entry: &Entry) -> Self {
        Self {
            key: entry.key.clone(),
            name: Mutex::new(entry.name.clone()),
            from_peers: entry.publisher.is_some(),
            ..Self::default()
        }
    }

    /// Plik moda już jest na dysku.
    pub fn installing(name: &str) -> Self {
        let progress = Self::default();
        progress.show(name, 1, 1);
        progress
    }

    pub fn name(&self) -> String {
        let name = self.name.lock().unwrap_or_else(PoisonError::into_inner);
        name.clone()
    }

    fn show(&self, name: &str, done: u64, total: u64) {
        let mut current = self.name.lock().unwrap_or_else(PoisonError::into_inner);
        if *current != name {
            name.clone_into(&mut current);
        }
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn is_downloading(&self) -> bool {
        let total = self.total.load(Ordering::Relaxed);
        total == 0 || self.done.load(Ordering::Relaxed) < total
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

pub struct Job {
    pub label: &'static str,
    pub started: Instant,
    /// Zmienia pliki gry, więc okno nie powinno się teraz zamknąć.
    pub writes: bool,
    pub progress: Option<Arc<Progress>>,
    task: Task<std::result::Result<Outcome, String>>,
}

impl Job {
    pub fn spawn<E: Display + 'static>(
        ctx: &egui::Context,
        label: &'static str,
        writes: bool,
        work: impl FnOnce() -> std::result::Result<Outcome, E> + Send + 'static,
    ) -> Self {
        Self {
            label,
            started: Instant::now(),
            writes,
            progress: None,
            task: Task::spawn(ctx, move || work().map_err(text)),
        }
    }

    /// Wynik, jeśli zadanie już się skończyło.
    pub fn poll(&self) -> Option<std::result::Result<Outcome, String>> {
        let result = self.task.poll()?;
        Some(
            result.unwrap_or_else(|| {
                Err("wewnętrzny błąd programu; szczegóły są w terminalu".into())
            }),
        )
    }
}

fn text(error: impl Display) -> String {
    error.to_string()
}

/// Pliki, które umiemy zainstalować i których serwis nie uznał za groźne.
pub fn usable(mut files: Vec<RemoteFile>) -> Vec<RemoteFile> {
    // Nexus Mods nie podaje już rozszerzeń nowych plików; poznamy je dopiero przy pobieraniu.
    files.retain(|f| f.scanned != Some(false) && (is_archive(Path::new(&f.name)) || is_titled(f)));
    files
}

/// Wersja z katalogu, jeśli jest nowsza od zainstalowanej.
pub fn newer_version(entry: &Entry, installed: &InstalledMod) -> Option<semver::Version> {
    let version = creator::lenient_version(entry.version.as_deref()?)?;
    (version > installed.version).then_some(version)
}

/// Katalogi, w których szukamy aktualizacji.
#[derive(Clone, Default)]
pub struct UpdateSources {
    /// Czy pytać też o mody dla dorosłych.
    pub adult: bool,
    pub service: Option<Arc<dyn Catalog>>,
    pub nexus: Option<Arc<dyn Catalog>>,
    pub network: Option<Arc<dyn Catalog>>,
    pub addons: Option<Arc<dyn AddonSource>>,
}

impl UpdateSources {
    fn latest(
        &self,
        game: &Game,
        id: &str,
        installed: &InstalledMod,
    ) -> modnet_catalog::Result<Option<Entry>> {
        if let Some(addon) = game.profile.addon(id) {
            let Some(source) = self.addons.as_ref().filter(|_| addon.github.is_some()) else {
                return Ok(None);
            };
            return Ok(Some(Entry {
                key: format!("{ADDON_KEY}{id}"),
                id: id.to_owned(),
                name: addon.name.clone(),
                version: Some(source.latest(addon)?.version.to_string()),
                ..Entry::default()
            }));
        }
        self.find(game, id, installed.origin.as_deref())
    }

    /// Bieżący wpis moda o tym identyfikatorze.
    pub fn find(
        &self,
        game: &Game,
        id: &str,
        origin: Option<&str>,
    ) -> modnet_catalog::Result<Option<Entry>> {
        let catalog = if origin.is_some() {
            &self.network
        } else if id.starts_with(ID_PREFIX) {
            &self.nexus
        } else {
            &self.service
        };
        match catalog {
            Some(catalog) => catalog.latest(&game.catalog_ref(self.adult), id, origin),
            None => Ok(None),
        }
    }
}

/// Początek klucza wpisu, który jest aktualizacją dodatku.
pub const ADDON_KEY: &str = "dodatek:";

/// Pyta katalogi o nowsze wersje. Błąd przy jednym modzie nie przerywa sprawdzania reszty.
pub fn find_updates(
    game: &Game,
    installed: &[(String, InstalledMod)],
    sources: &UpdateSources,
) -> Updates {
    let (mut found, mut errors) = (Vec::new(), Vec::new());
    for (id, entry) in installed {
        match sources.latest(game, id, entry) {
            Ok(Some(latest)) => {
                if let Some(version) = newer_version(&latest, entry) {
                    found.push(Update {
                        id: id.clone(),
                        version: version.to_string(),
                        entry: latest,
                    });
                }
            }
            Ok(None) => {}
            Err(error) => errors.push(format!("{}: {error}", entry.name)),
        }
    }
    Updates { found, errors }
}

/// Pobiera mod z katalogu i instaluje go od razu, jeśli nie wymaga to żadnej decyzji.
pub fn get_mod(
    game: &Game,
    catalog: &dyn Catalog,
    entry: Entry,
    file: Option<RemoteFile>,
    thumbnails: Option<&Path>,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    let file = match file {
        Some(file) => file,
        None => {
            let mut files = usable(catalog.files(&entry).map_err(text)?);
            match files.len() {
                0 => return Err(no_file(&entry)),
                1 => files.remove(0),
                // Autor wskazał jeden główny plik, a reszta to dodatki.
                _ if files.iter().filter(|f| f.is_main).count() == 1 => {
                    files.retain(|f| f.is_main);
                    files.remove(0)
                }
                _ => return Ok(Outcome::Step(Step::Files(Files { entry, files }))),
            }
        }
    };
    match fetch_mod(game, catalog, entry, file, thumbnails, tools, progress)? {
        Ok(source) => add_mod(game, source, Vec::new(), tools, progress),
        Err(step) => Ok(Outcome::Step(step)),
    }
}

fn no_file(entry: &Entry) -> String {
    format!(
        "{}: serwis nie ma sprawdzonego pliku ZIP, 7z ani RAR.",
        entry.name
    )
}

/// Pobiera plik wskazany linkiem ze strony Nexus Mods.
///
/// Link może otworzyć dowolna strona, więc przed instalacją zawsze pytamy o zgodę.
pub fn get_linked(
    game: &Game,
    nexus: &dyn NexusService,
    link: &FileLink,
    thumbnails: Option<&Path>,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    let (entry, file) = nexus.linked(&game.catalog_ref(true), link).map_err(text)?;
    let file = usable(vec![file]).pop().ok_or_else(|| no_file(&entry))?;
    let step = match fetch_mod(game, nexus, entry, file, thumbnails, tools, progress)? {
        Ok(source) => open_mod(game, source, Vec::new()).map_err(text)?,
        Err(step) => step,
    };
    Ok(Outcome::Step(step))
}

/// Pobiera wybrany plik. Zwraca krok, gdy trzeba go pobrać w przeglądarce.
fn fetch_mod(
    game: &Game,
    catalog: &dyn Catalog,
    mut entry: Entry,
    file: RemoteFile,
    thumbnails: Option<&Path>,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<std::result::Result<ModSource, Step>, String> {
    let dir = tempfile::tempdir().map_err(text)?;
    progress.show(&entry.name, 0, file.size);
    let downloaded = catalog.download(&file, dir.path(), &|done| {
        progress.done.store(done, Ordering::Relaxed);
        !progress.is_cancelled()
    });
    let path = match downloaded {
        Ok(path) => path,
        Err(modnet_catalog::Error::NeedsBrowser(url)) => {
            let folder = tools.downloads.clone();
            let Some(path) = folder
                .as_ref()
                .and_then(|dir| wait::find_file(dir, &file, None))
            else {
                let wait = Wait::for_mod(entry, file, url, folder);
                return Ok(Err(Step::Wait(Box::new(wait))));
            };
            path
        }
        Err(error) => return Err(text(error)),
    };
    separate_extra(&mut entry, &file);
    progress.show(&entry.name, 1, 1);
    if let Some(dir) = thumbnails {
        // Bez miniatury mod działa tak samo, więc błąd nie przerywa instalacji.
        let _ = save_thumbnail(catalog, &entry, dir);
    }
    let (wanted_addons, notes) = requirements(game, catalog, &entry);
    Ok(Ok(ModSource {
        path,
        origin: Some(entry),
        publish: false,
        wanted_addons,
        notes,
        _temp: Some(Arc::new(dir)),
    }))
}

/// Dzieli wymagania z opisu moda na dodatki, które umiemy zainstalować, i uwagi o reszcie.
fn requirements(game: &Game, catalog: &dyn Catalog, entry: &Entry) -> (Vec<String>, Vec<String>) {
    // Sam mod działa bez tej wiedzy, a brakujące dodatki widać zwykle też po plikach.
    let needed = catalog.requirements(entry).unwrap_or_default();
    let (mut addons, mut others) = (Vec::new(), Vec::new());
    for requirement in needed {
        let known = game.profile.addons.iter();
        match known
            .into_iter()
            .find(|a| a.nexus_mod == Some(requirement.number))
        {
            Some(addon) => addons.push(addon.id.clone()),
            None => others.push(requirement.name),
        }
    }
    let notes = (!others.is_empty()).then(|| {
        format!(
            "Według autora ten mod wymaga też innych modów: {}.",
            others.join(", ")
        )
    });
    (addons, notes.into_iter().collect())
}

/// Zapisuje miniaturę, żeby była widoczna na liście zainstalowanych także bez internetu.
fn save_thumbnail(
    catalog: &dyn Catalog,
    entry: &Entry,
    dir: &Path,
) -> std::result::Result<(), String> {
    let url = entry.thumbnail.as_deref().ok_or("brak miniatury")?;
    let bytes = catalog.image(url).map_err(text)?;
    fs::create_dir_all(dir).map_err(text)?;
    fs::write(dir.join(&entry.id), bytes).map_err(text)
}

/// Otwiera mod. Mod sprawdzony przez serwis, bez kodu i konfliktów, instaluje bez pytania.
pub fn add_mod(
    game: &Game,
    source: ModSource,
    excluded: Vec<RelPath>,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    // Plików z sieci NotVanilla nikt nie sprawdza, więc zawsze decyduje użytkownik.
    let from_catalog = source
        .origin
        .as_ref()
        .is_some_and(|entry| entry.publisher.is_none());
    match open_mod(game, source, excluded).map_err(text)? {
        Step::Confirm(step)
            if from_catalog
                && step.preview.code.is_empty()
                && step.preview.conflicts.is_empty() =>
        {
            install(game, *step, tools, progress)
        }
        step => Ok(Outcome::Step(step)),
    }
}

/// Archiwa z folderu pobranych, które wyglądają na mody do tej gry.
pub fn local_mods(game: &Game, dir: &Path) -> Vec<PathBuf> {
    recent_archives(dir)
        .into_iter()
        .map(|(_, path)| path)
        .filter(|path| creator::is_candidate(path, &game.profile, &game.root))
        .collect()
}

/// Najnowsze archiwa w folderze z czasem zmiany.
pub fn recent_archives(dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut archives: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_archive(path))
        .filter_map(|path| {
            let meta = fs::metadata(&path).ok().filter(|m| m.is_file())?;
            Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), path))
        })
        .collect();
    archives.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    archives.truncate(LOCAL_LIMIT);
    archives
}

fn is_archive(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["zip", "7z", "rar"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

pub fn load(game: &Game) -> Result<View> {
    if Engine::is_managed(&game.root) {
        let engine = Engine::open(&game.root, &game.profile)?;
        // Gra mogła zapisać ustawienia bez klawiszy modów albo dostać nowe dodatki i skrypty.
        let _ = engine.refresh();
        Ok(view(&engine))
    } else {
        // Samo zajrzenie do gry nie powinno niczego w niej zakładać.
        Ok(View {
            history: Vec::new(),
            configs: Vec::new(),
            outdated: None,
            game_build: None,
            state: State::new(&game.profile.id),
            unmanaged: Vec::new(),
            recovered: false,
            missing: Vec::new(),
        })
    }
}

pub fn view(engine: &Engine) -> View {
    let history = engine.history().into_iter();
    View {
        history: history
            .map(|point| Change {
                id: point.id,
                at: point.at,
                action: point.action,
            })
            .collect(),
        configs: engine.config_files(),
        outdated: engine.game_changed().then(|| engine.fragile_mods()),
        game_build: engine.game_build(),
        state: engine.state().clone(),
        unmanaged: engine.unmanaged_code(),
        recovered: engine.recovered(),
        missing: engine.missing_for_installed(),
    }
}

/// Otwiera gotową paczkę albo rozpoznaje zwykły mod z internetu.
fn open_mod(game: &Game, source: ModSource, excluded: Vec<RelPath>) -> Result<Step> {
    let mut contents = Contents::open(&source.path)?;
    if Package::is_package(&contents) {
        drop(contents);
        let package = Package::open(&source.path)?;
        if source.publish {
            return publish_step(&package, source);
        }
        return confirm(game, package, source, Vec::new());
    }
    for dir in &excluded {
        contents.exclude_dir(dir)?;
    }
    let label = label(&source.path);
    let folder = creator::slug(source.origin.as_ref().map_or(&label, |entry| &entry.name));
    let draft = match creator::analyze(&mut contents, &game.profile, &game.root, &folder) {
        Ok(draft) => draft,
        Err(Error::Variants {
            first,
            second,
            target,
        }) => {
            let options = creator::variant_dirs(&first, &second);
            if options.is_empty() {
                return Err(Error::Variants {
                    first,
                    second,
                    target,
                });
            }
            return Ok(Step::Variants(Variants {
                source,
                excluded,
                options,
                file: target.file_name().to_owned(),
            }));
        }
        Err(error) => return Err(error),
    };
    if let Some(entry) = &source.origin {
        // Nazwę, autora i wersję znamy z katalogu, więc nie trzeba o nie pytać.
        let version = entry.version.as_deref().and_then(creator::lenient_version);
        let details = Details {
            id: entry.id.clone(),
            name: entry.name.clone(),
            version: version.or(draft.version.clone()).unwrap_or(FIRST_VERSION),
            authors: Some(entry.author.clone())
                .filter(|author| !author.is_empty())
                .into_iter()
                .collect(),
        };
        let package = creator::assemble(contents, &draft, &details, &game.profile.id)?;
        return confirm(game, package, source, draft_notes(&draft));
    }
    Ok(Step::Describe(Box::new(Describe {
        source,
        name: draft.name.clone().unwrap_or(label),
        author: String::new(),
        version: draft.version.clone().unwrap_or(FIRST_VERSION).to_string(),
        contents,
        draft,
    })))
}

const FIRST_VERSION: semver::Version = semver::Version::new(1, 0, 0);

fn draft_notes(draft: &Draft) -> Vec<String> {
    let mut notes: Vec<String> = draft.warning().map(str::to_owned).into_iter().collect();
    if !draft.skipped.is_empty() {
        let names: Vec<String> = draft
            .skipped
            .iter()
            .take(5)
            .map(|(path, reason)| format!("{path} ({reason})"))
            .collect();
        let more = if draft.skipped.len() > names.len() {
            " i inne"
        } else {
            ""
        };
        notes.push(format!(
            "Pominięte pliki: {}. {}{more}",
            draft.skipped.len(),
            names.join(", ")
        ));
    }
    notes
}

pub fn describe_done(game: &Game, mut step: Describe, details: &Details) -> Result<Step> {
    if step.source.publish {
        let dir = tempfile::tempdir().map_err(|cause| Error::Io {
            context: "folder tymczasowy".into(),
            cause,
        })?;
        let path = dir
            .path()
            .join(format!("{}-{}.zip", details.id, details.version));
        let package = creator::build(
            &mut step.contents,
            &step.draft,
            details,
            &game.profile.id,
            &path,
        )?;
        let source = ModSource {
            _temp: Some(Arc::new(dir)),
            ..ModSource::to_publish(path)
        };
        return publish_step(&package, source);
    }
    let package = creator::assemble(step.contents, &step.draft, details, &game.profile.id)?;
    confirm(game, package, step.source, Vec::new())
}

fn publish_step(package: &Package, source: ModSource) -> Result<Step> {
    let is_zip = source
        .path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    if !is_zip {
        return Err(Error::Package(
            "opublikować można tylko paczkę w pliku ZIP; spakuj ten mod do ZIP".into(),
        ));
    }
    let manifest = package.manifest();
    let mut files = 0;
    for game in &manifest.games {
        files = files.max(package.files_for(game)?.len());
    }
    Ok(Step::Publish(Box::new(Publish {
        name: manifest.name.clone(),
        version: manifest.version.to_string(),
        author: manifest.authors.join(", "),
        games: manifest.games.clone(),
        description: manifest.description.clone(),
        files,
        size: fs::metadata(&source.path).map_or(0, |m| m.len()),
        source,
        rights: false,
    })))
}

/// Pilnuje, żeby mod z katalogu nie podszył się pod inny, już zainstalowany.
fn check_identity(state: &State, package: &Package, source: &ModSource) -> Result<Option<String>> {
    let manifest = package.manifest();
    if is_addon(&manifest.id) {
        // Pod taką nazwą inne mody dostałyby obcy program zamiast prawdziwego dodatku.
        return Err(Error::Package(
            "identyfikatory zaczynające się od „dodatek.” są zastrzeżone dla dodatków".into(),
        ));
    }
    let publisher = source.origin.as_ref().and_then(|e| e.publisher.clone());
    if let Some(entry) = source.origin.as_ref().filter(|_| publisher.is_some()) {
        let same_version = entry.version.as_deref() == Some(&manifest.version.to_string());
        if manifest.id != entry.id || !same_version {
            return Err(Error::Package(
                "paczka zawiera inny mod lub inną wersję, niż podaje wpis w katalogu".into(),
            ));
        }
    }
    let Some(installed) = state.mods.get(&manifest.id) else {
        return Ok(None);
    };
    if installed.origin == publisher {
        return Ok(None);
    }
    if source.origin.is_some() {
        return Err(Error::Package(format!(
            "masz już mod {} od innego wydawcy; jeśli chcesz go zastąpić, najpierw go usuń",
            installed.name
        )));
    }
    Ok(Some(
        "Ten mod masz z sieci NotVanilla. Po instalacji z pliku nie będzie już dostawał \
         aktualizacji od swojego wydawcy."
            .into(),
    ))
}

fn confirm(
    game: &Game,
    mut package: Package,
    source: ModSource,
    mut notes: Vec<String>,
) -> Result<Step> {
    let engine = Engine::open(&game.root, &game.profile)?;
    notes.extend(check_identity(engine.state(), &package, &source)?);
    let publisher = source.origin.as_ref().and_then(|e| e.publisher.clone());
    package.set_origin(publisher.clone());
    package.set_wanted_addons(source.wanted_addons.clone());
    engine.inspect(&mut package)?;
    let preview = engine.preview(&package)?;
    let addons = preview
        .addons
        .iter()
        .filter_map(|id| game.profile.addon(id));
    let addons = addons.map(|addon| addon.name.clone()).collect();
    let mut rivals: Vec<(String, String)> = Vec::new();
    for conflict in &preview.conflicts {
        let id = &conflict.mod_id;
        if rivals.iter().all(|(known, _)| known != id) {
            let name = engine.state().mods.get(id).map_or(id, |m| &m.name);
            rivals.push((id.clone(), name.clone()));
        }
    }
    notes.extend(source.notes.iter().cloned());
    notes.extend(preview.notes(&game.profile, &game.root));
    Ok(Step::Confirm(Box::new(Confirm {
        _source: source,
        publisher,
        notes,
        package,
        preview,
        addons,
        trust: false,
        overwrite: false,
        rivals,
        disable_rivals: false,
        extras: Extras::default(),
    })))
}

/// Instaluje brakujące dodatki, a po nich mod.
pub fn install(
    game: &Game,
    mut step: Confirm,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    if tools.backup_saves
        && let Some(saves) = toolbox::saves(game, tools)
        && let Err(error) = saves.backup()
    {
        // Brak kopii to powód do ostrzeżenia, a nie do zatrzymania instalacji.
        step.notes
            .push(format!("Nie udało się zrobić kopii zapisów gry: {error}"));
    }
    let mut engine = Engine::open(&game.root, &game.profile).map_err(text)?;
    if step.disable_rivals {
        for (id, _) in &step.rivals {
            // Po wcześniejszej przerwie na dodatek ten mod może być już wyłączony.
            if engine.state().mods.get(id).is_some_and(|m| m.enabled) {
                engine.set_mod_enabled(id, false).map_err(text)?;
            }
        }
    }
    let missing = engine.preview(&step.package).map_err(text)?.addons;
    match add_addons(
        &mut engine,
        game,
        missing,
        &mut step.extras,
        tools,
        progress,
    ) {
        Ok(None) => {}
        // Dodatki zainstalowane do tej pory już są w grze, więc okno musi poznać jej stan.
        Ok(Some((addon, problem))) => {
            let bits = game.profile.bits(&game.root);
            let step = Pending::Mod(Box::new(step));
            let wait = Wait::for_addon(addon, bits, step, tools.downloads.clone(), problem);
            return Ok(Outcome::Partial {
                view: view(&engine),
                next: Box::new(Ok(Step::Wait(Box::new(wait)))),
            });
        }
        Err(error) => {
            return Ok(Outcome::Partial {
                view: view(&engine),
                next: Box::new(Err(error)),
            });
        }
    }
    let name = step.package.manifest().name.clone();
    progress.show(&name, 1, 1);
    let scripts = engine.script_merges();
    let options = InstallOptions {
        allow_overwrite: step.overwrite,
    };
    let installed = engine.preview(&step.package).and_then(|preview| {
        for id in &preview.relies_on {
            step.package.require(id);
        }
        engine.install(&mut step.package, options)
    });
    let saved = match installed {
        Ok(saved) => saved,
        Err(error) => {
            return Ok(Outcome::Partial {
                view: view(&engine),
                next: Box::new(Err(text(error))),
            });
        }
    };
    let mut details = Vec::new();
    if !step.extras.added.is_empty() {
        let added = step.extras.added.join(", ");
        details.push(format!("Doinstalowane dodatki: {added}."));
    }
    details.extend(step.extras.details(game));
    details.extend(step.notes);
    details.extend(describe_saved(&saved));
    let merges = engine.script_merges();
    if merges != scripts {
        details.extend(describe_scripts(&merges));
    }
    if !engine.state().enabled {
        details.push("Mody są teraz wyłączone, więc zadziała po ich włączeniu.".into());
    }
    Ok(Outcome::Changed {
        message: format!("Zainstalowano: {name}"),
        details,
        view: view(&engine),
    })
}

/// Co stało się ze skryptami, które zmienia kilka modów.
fn describe_scripts(merges: &ScriptMerges) -> Vec<String> {
    let mut lines = Vec::new();
    if !merges.merged.is_empty() {
        let files = merges.merged.join(", ");
        lines.push(format!(
            "Połączone zmiany kilku modów w skryptach: {files}."
        ));
    }
    lines.extend(merges.conflicts.iter().map(|script| {
        format!(
            "W skrypcie {} działają tylko zmiany {}, bo {} zmienia te same miejsca.",
            script.file,
            script.winner,
            script.lost.join(", ")
        )
    }));
    lines
}

/// Dodatek do pobrania ręcznie i powód, jeśli automatyczne pobieranie zawiodło.
type Manual = (Addon, Option<String>);

/// Instaluje po kolei brakujące dodatki; kończy na pierwszym, który musi pobrać użytkownik.
fn add_addons(
    engine: &mut Engine,
    game: &Game,
    missing: Vec<String>,
    step: &mut Extras,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Option<Manual>, String> {
    for id in missing {
        if step.skipped.contains(&id) {
            continue;
        }
        let Some(addon) = game.profile.addon(&id) else {
            continue;
        };
        if engine.state().mods.get(&id).is_some_and(|m| !m.enabled) {
            engine.set_mod_enabled(&id, true).map_err(text)?;
            step.added.push(addon.name.clone());
            continue;
        }
        let given = step.provided.take_if(|(provided, _)| *provided == id);
        let file = given.map(|(_, path)| path).or_else(|| {
            // Najnowsze wydanie z GitHuba jest pewniejsze niż plik leżący w pobranych.
            let folder = tools.downloads.as_ref().filter(|_| addon.github.is_none());
            wait::find_fresh_addon(folder?, addon, game.profile.bits(&game.root))
        });
        let source = tools.addons.as_deref().filter(|_| addon.github.is_some());
        if source.is_none() && file.is_none() {
            return Ok(Some((addon.clone(), None)));
        }
        match fetch_addon(engine, game, addon, file.as_deref(), source, progress) {
            Ok(notes) => {
                step.notes.extend(notes);
                step.added.push(addon.name.clone());
            }
            Err(_) if progress.is_cancelled() => return Err("przerwano pobieranie".into()),
            Err(error) if file.is_none() => return Ok(Some((addon.clone(), Some(error)))),
            Err(error) => return Err(format!("{}: {error}", addon.name)),
        }
    }
    Ok(None)
}

fn fetch_addon(
    engine: &mut Engine,
    game: &Game,
    addon: &Addon,
    file: Option<&Path>,
    source: Option<&dyn AddonSource>,
    progress: &Progress,
) -> std::result::Result<Vec<String>, String> {
    let installing = file.is_some().into();
    progress.show(&addon.name, installing, installing);
    install_addon(
        engine,
        &game.profile,
        addon,
        file,
        source,
        &|done, total| {
            progress.show(&addon.name, done, total);
            !progress.is_cancelled()
        },
    )
    .map_err(text)
}

/// Pobiera i instaluje dodatki, których brakuje modom będącym już w grze.
pub fn complete(
    game: &Game,
    mut extras: Extras,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    let mut engine = Engine::open(&game.root, &game.profile).map_err(text)?;
    let missing = engine.missing_for_installed();
    let next = match add_addons(&mut engine, game, missing, &mut extras, tools, progress) {
        Ok(None) => {
            let message = if extras.added.is_empty() {
                "Nie doinstalowano żadnego dodatku.".into()
            } else {
                format!("Doinstalowane dodatki: {}", extras.added.join(", "))
            };
            return Ok(Outcome::Changed {
                message,
                details: extras.details(game),
                view: view(&engine),
            });
        }
        Ok(Some((addon, problem))) => {
            let bits = game.profile.bits(&game.root);
            let step = Pending::Components(extras);
            let wait = Wait::for_addon(addon, bits, step, tools.downloads.clone(), problem);
            Ok(Step::Wait(Box::new(wait)))
        }
        Err(error) => Err(error),
    };
    Ok(Outcome::Partial {
        view: view(&engine),
        next: Box::new(next),
    })
}

/// Pobiera nowsze wydanie zainstalowanego dodatku.
pub fn update_addon(
    game: &Game,
    id: &str,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    let addon = game.profile.addon(id).ok_or("nieznany dodatek")?;
    let source = tools.addons.as_deref();
    let mut engine = Engine::open(&game.root, &game.profile).map_err(text)?;
    let mut details = fetch_addon(&mut engine, game, addon, None, source, progress)?;
    // Nowe wydanie może potrzebować innych dodatków. Czego nie da się pobrać, pokaże okno.
    let (missing, mut extras) = (engine.missing_for_installed(), Extras::default());
    let _ = add_addons(&mut engine, game, missing, &mut extras, tools, progress);
    details.append(&mut extras.notes);
    Ok(Outcome::Changed {
        message: format!("Zaktualizowano: {}", addon.name),
        details,
        view: view(&engine),
    })
}

/// Instaluje mod, który użytkownik pobrał w przeglądarce.
pub fn use_download(
    game: &Game,
    catalog: &dyn Catalog,
    mut entry: Entry,
    (file, path): (&RemoteFile, PathBuf),
    thumbnails: Option<&Path>,
    tools: &Tools,
    progress: &Progress,
) -> std::result::Result<Outcome, String> {
    separate_extra(&mut entry, file);
    if let Some(dir) = thumbnails {
        let _ = save_thumbnail(catalog, &entry, dir);
    }
    let (wanted_addons, notes) = requirements(game, catalog, &entry);
    let source = ModSource {
        origin: Some(entry),
        wanted_addons,
        notes,
        ..path.into()
    };
    add_mod(game, source, Vec::new(), tools, progress)
}

// ---- zestawy ----

/// Zmiana zestawów modów.
pub enum SetChange {
    Use(String),
    Create(String),
    /// Zapamiętuje w używanym zestawie to, co jest teraz włączone.
    Save,
    Rename(String, String),
    Delete(String),
}

pub fn change_set(game: &Game, change: &SetChange) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    let message = match change {
        SetChange::Use(name) => {
            engine.use_set(name)?;
            format!("Działa zestaw: {name}")
        }
        SetChange::Create(name) => {
            engine.create_set(name)?;
            format!("Zapisano zestaw: {}", name.trim())
        }
        SetChange::Save => {
            engine.save_set()?;
            "Zapisano zmiany w zestawie.".into()
        }
        SetChange::Rename(old, new) => {
            engine.rename_set(old, new)?;
            format!("Zestaw nazywa się teraz: {}", new.trim())
        }
        SetChange::Delete(name) => {
            engine.delete_set(name)?;
            format!("Usunięto zestaw: {name}")
        }
    };
    Ok(Outcome::Changed {
        message,
        details: Vec::new(),
        view: view(&engine),
    })
}

pub fn uninstall(game: &Game, id: &str, name: &str) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    let saved = engine.uninstall(id)?;
    Ok(Outcome::Changed {
        message: format!("Usunięto: {name}"),
        details: describe_saved(&saved),
        view: view(&engine),
    })
}

pub fn set_enabled(game: &Game, enabled: bool) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    engine.set_enabled(enabled)?;
    Ok(Outcome::Changed {
        message: if enabled {
            "Mody są włączone.".into()
        } else {
            "Mody są wyłączone, a w grze leżą oryginalne pliki.".into()
        },
        details: Vec::new(),
        view: view(&engine),
    })
}

pub fn set_mod_enabled(game: &Game, id: &str, name: &str, enabled: bool) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    engine.set_mod_enabled(id, enabled)?;
    let verb = if enabled { "Włączono" } else { "Wyłączono" };
    Ok(Outcome::Changed {
        message: format!("{verb}: {name}"),
        details: Vec::new(),
        view: view(&engine),
    })
}

/// Pliki tego moda przykryją pliki innych.
pub fn raise(game: &Game, id: &str, name: &str) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    engine.raise(id)?;
    Ok(Outcome::Changed {
        message: format!("Pierwszeństwo ma teraz: {name}"),
        details: Vec::new(),
        view: view(&engine),
    })
}

/// Liczba plików każdego moda i to, które włączone mody przykrywają ich część.
pub fn mod_files(state: &State) -> BTreeMap<&str, ModFiles<'_>> {
    let mut mods: BTreeMap<&str, ModFiles> = BTreeMap::new();
    for record in state.files.values() {
        let top = state.covering_layer(record).map(|top| top.mod_id.as_str());
        for layer in &record.layers {
            let files = mods.entry(&layer.mod_id).or_default();
            files.count += 1;
            if let Some(top) = top.filter(|top| *top != layer.mod_id) {
                let name = state.mods.get(top).map_or(top, |entry| &entry.name);
                files.covered_by.insert(name);
            }
        }
    }
    mods
}

/// Pliki jednego moda.
#[derive(Default)]
pub struct ModFiles<'a> {
    pub count: usize,
    /// Nazwy włączonych modów, które przykrywają część tych plików.
    pub covered_by: BTreeSet<&'a str>,
}

pub fn check(game: &Game) -> Result<Outcome> {
    let drifted = Engine::open(&game.root, &game.profile)?.status()?;
    Ok(Outcome::Checked(drifted))
}

pub fn repair(game: &Game) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    let repaired = engine.repair()?;
    Ok(Outcome::Changed {
        message: format!("Odtworzone pliki: {repaired}"),
        details: Vec::new(),
        view: view(&engine),
    })
}

fn describe_saved(saved: &[PathBuf]) -> Vec<String> {
    if saved.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        "Te pliki zmieniły się po instalacji moda, więc zachowano ich kopie. \
         Jeśli zmieniła je aktualizacja gry, zweryfikuj pliki gry w Steam."
            .to_owned(),
    ];
    lines.extend(saved.iter().map(|p| p.display().to_string()));
    lines
}

fn label(source: &Path) -> String {
    let name = if source.is_dir() {
        source.file_name()
    } else {
        source.file_stem()
    };
    name.map_or("mod".into(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use modnet_core::Profiles;

    fn game(root: &Path) -> Game {
        Game {
            profile: Profiles::builtin()
                .unwrap()
                .get("half-life")
                .unwrap()
                .clone(),
            root: root.to_path_buf(),
            manual: false,
        }
    }

    #[test]
    fn launches_through_steam_only_in_steam_library() {
        let dir = tempfile::tempdir().unwrap();
        let steam = game(&dir.path().join("SteamApps/common/Half-Life"));
        assert_eq!(steam.steam_url().as_deref(), Some("steam://rungameid/70"));

        let other = game(dir.path());
        assert!(!other.can_launch(), "bez pliku gry nie ma czego uruchomić");
        let exe = if cfg!(windows) { "hl.exe" } else { "hl_linux" };
        fs::write(dir.path().join(exe), "x").unwrap();
        let command = other.launcher().unwrap();
        assert_eq!(command.get_program(), dir.path().join(exe).as_os_str());
        assert_eq!(command.get_current_dir(), Some(dir.path()));
    }

    #[test]
    #[cfg(windows)]
    fn frosty_starts_the_game_only_with_mods() {
        let dir = tempfile::tempdir().unwrap();
        let mut unbound = game(dir.path());
        let profiles = Profiles::builtin().unwrap();
        unbound.profile = profiles.get("nfs-unbound").unwrap().clone();
        let mods = dir.path().join("FrostyModManager/Mods/NeedForSpeedUnbound");
        fs::create_dir_all(&mods).unwrap();
        fs::write(dir.path().join("NeedForSpeedUnbound.exe"), "x").unwrap();
        fs::write(
            dir.path().join("FrostyModManager/FrostyModManager.exe"),
            "x",
        )
        .unwrap();
        let program = || unbound.launcher().unwrap().get_program().to_owned();
        assert!(
            program()
                .to_string_lossy()
                .ends_with("NeedForSpeedUnbound.exe")
        );

        fs::write(mods.join("a.fbmod"), "x").unwrap();
        let command = unbound.launcher().unwrap();
        assert!(
            program()
                .to_string_lossy()
                .ends_with("FrostyModManager.exe")
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-launch", "NotVanilla"]
        );
        assert!(
            command
                .get_current_dir()
                .unwrap()
                .ends_with("FrostyModManager")
        );
    }

    #[test]
    fn compares_versions_leniently() {
        let installed = InstalledMod {
            name: "Mod".into(),
            version: semver::Version::new(1, 2, 0),
            requires: Default::default(),
            conflicts: Vec::new(),
            enabled: true,
            origin: None,
            installed_at: 0,
        };
        let newer = |version: Option<&str>| {
            let entry = Entry {
                version: version.map(str::to_owned),
                ..Entry::default()
            };
            newer_version(&entry, &installed).map(|v| v.to_string())
        };
        assert_eq!(newer(Some("1.3")).as_deref(), Some("1.3.0"));
        assert_eq!(newer(Some("1.2")), None);
        assert_eq!(newer(Some("1.1.9")), None);
        assert_eq!(newer(Some("finalna")), None);
        assert_eq!(newer(None), None);
    }
}
