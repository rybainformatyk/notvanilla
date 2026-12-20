mod mine;
mod network;
mod screens;
mod start;
mod tools;

use std::collections::{HashMap, VecDeque};
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use egui::{Context, Ui};
use modnet_catalog::{
    AddonSource, Catalog, Entry, GameBanana, GitHub, Nexus, NexusService, RemoteFile, SteamCovers,
};
use modnet_core::engine::DriftedFile;
use modnet_core::steam::Installation;
use modnet_core::{Profiles, RelPath, discover, steam};
use modnet_net::{Config, ModList, Network, PeerFirst, PeerOptions};

pub use screens::BOTTOM_SPACE;
pub use tools::line;

use crate::art::{Art, CoverSource};
use crate::browse::{Browse, Source};
use crate::details::ModDetails;
use crate::jobs::{
    self, Extras, Game, Job, ModSource, Outcome, Pending, Progress, SetChange, Step, Tools, Update,
    UpdateSources, Updates, View,
};
use crate::settings::{Settings, cache_dir, config_dir, data_dir, downloads_dir};
use crate::task::Task;
use crate::toolbox::{self, Plan};
use crate::wait::{Goal, Wait};
use crate::{lang, theme};

/// Skąd aplikacja sama bierze gry i mody. Puste w testach.
#[derive(Default)]
pub struct Services {
    pub catalog: Option<Arc<dyn Catalog>>,
    pub nexus: Option<Arc<dyn NexusService>>,
    /// Wydania dodatków wymaganych przez mody.
    pub addons: Option<Arc<dyn AddonSource>>,
    /// Sieć NotVanilla; działa dopiero, gdy użytkownik włączy ją w ustawieniach.
    pub network: Option<Arc<Network>>,
    /// Folder sprawdzany pod kątem już pobranych modów.
    pub downloads: Option<PathBuf>,
    /// Foldery przeszukiwane w poszukiwaniu gier.
    pub game_dirs: Vec<PathBuf>,
    /// Foldery klienta Steam, z których bierzemy grafiki gier.
    pub steam_dirs: Vec<PathBuf>,
    /// Okładki gier, których nie ma w pamięci Steama.
    pub covers: Option<CoverSource>,
    /// Miejsce na miniatury zainstalowanych modów i okładki gier.
    pub cache: Option<PathBuf>,
    /// Miejsce na udostępniane pliki i kopie zapisów gier.
    pub data: Option<PathBuf>,
    /// Wolno czytać dziennik awarii systemu.
    pub system: bool,
}

impl Services {
    pub fn online() -> Self {
        let network = data_dir().zip(config_dir()).map(|(data, config)| {
            Arc::new(Network::new(
                data.join("siec"),
                config.join("nostr.key"),
                Config::default(),
                PeerOptions::default(),
            ))
        });
        let covers = SteamCovers::new();
        Self {
            network,
            covers: Some(Arc::new(move |app_id| covers.cover(app_id).ok())),
            catalog: Some(Arc::new(GameBanana::new())),
            nexus: Some(Arc::new(Nexus::new(None))),
            addons: Some(Arc::new(GitHub::new())),
            downloads: downloads_dir(),
            game_dirs: discover::usual_places(),
            steam_dirs: steam::install_dirs(),
            cache: cache_dir(),
            data: data_dir(),
            system: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Start,
    Mine,
    Browse,
    Sharing,
    Tools,
}

/// Coś do zrobienia, gdy skończy się bieżące zadanie.
enum Queued {
    File(ModSource),
    Share(PathBuf),
    /// Mod z katalogu, z wybranym już plikiem albo bez.
    Download(Box<Entry>, Option<RemoteFile>),
}

pub struct App {
    art: Art,
    backdrop: screens::Backdrop,
    /// Liczba modów w menu; przy zmianie gry zostaje stara, aż wczyta się nowa.
    mod_count: usize,
    thumbnails: Option<PathBuf>,
    shared_dir: Option<PathBuf>,
    tools_page: tools::ToolsPage,
    /// Zestaw z linku, dla którego trzeba znaleźć mody.
    wanted_list: Option<ModList>,
    /// Znalezione mody czekające na zgodę.
    plan: Option<Plan>,
    browse: Option<Browse>,
    nexus: Option<Arc<dyn NexusService>>,
    tools: Tools,
    /// Wydania dodatków prosto od autorów, z pominięciem sieci.
    releases: Option<Arc<dyn AddonSource>>,
    network: Option<Arc<Network>>,
    /// Wygląd, język i sieć są już takie jak w ustawieniach.
    started: bool,
    sharing: network::Sharing,
    settings_dialog: Option<network::SettingsDialog>,
    details: Option<ModDetails>,
    updates: Vec<Update>,
    /// Aktualizacje sprawdzane w tle po wczytaniu gry.
    update_scan: Option<Task<Updates>>,
    /// Gry, dla których już to zrobiono, razem z wynikiem.
    checked: HashMap<PathBuf, Vec<Update>>,
    /// Szukany fragment nazwy na liście zainstalowanych.
    filter: String,
    tab: Tab,
    downloads: Option<PathBuf>,
    local: Vec<PathBuf>,
    local_scan: Option<Task<Vec<PathBuf>>>,
    game_dirs: Vec<PathBuf>,
    game_scan: Option<Task<Vec<Installation>>>,
    profiles: Profiles,
    settings: Settings,
    games: Vec<Game>,
    selected: usize,
    view: Option<View>,
    job: Option<Job>,
    step: Option<Step>,
    queue: VecDeque<Queued>,
    notice: Option<Notice>,
    drifted: Vec<DriftedFile>,
    removing: Option<(String, String)>,
    /// Zestaw, którego nazwę wpisuje użytkownik.
    naming: Option<SetName>,
    removing_set: Option<String>,
    closing: bool,
}

struct SetName {
    /// Zestaw, który zmienia nazwę; `None` przy nowym.
    old: Option<String>,
    text: String,
}

/// Komunikat na dole okna.
struct Notice {
    is_error: bool,
    text: String,
    details: Vec<String>,
    /// Czas pokazania; sukcesy po chwili znikają same.
    shown_at: Option<f64>,
    /// Punkt przywracania sprzed zmiany, którą opisuje komunikat.
    undo: Option<u64>,
}

impl Notice {
    fn success(text: impl Into<String>) -> Self {
        Self {
            is_error: false,
            text: text.into(),
            details: Vec::new(),
            shown_at: None,
            undo: None,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::success(text)
        }
    }
}

impl App {
    pub fn new(profiles: Profiles, settings: Settings, services: Services) -> Self {
        let games = steam::discover(&profiles)
            .into_iter()
            .map(found_game)
            .collect();
        Self::with_games(profiles, settings, services, games)
    }

    /// Wersja bez wyszukiwania w Steam; `games` uzupełniają foldery z ustawień.
    pub fn with_games(
        profiles: Profiles,
        settings: Settings,
        services: Services,
        games: Vec<Game>,
    ) -> Self {
        if let Some(nexus) = &services.nexus {
            nexus.set_key(settings.nexus_key.clone());
        }
        let online =
            services.catalog.is_some() || services.nexus.is_some() || services.network.is_some();
        let (mut catalog, mut addons) = (services.catalog, services.addons);
        let releases = addons.clone();
        if let Some(network) = &services.network {
            // Dopóki sieć jest wyłączona, pliki idą prosto ze źródła.
            catalog = catalog.map(|c| Arc::new(PeerFirst::new(network.clone(), c)) as _);
            addons = addons.map(|a| Arc::new(PeerFirst::new(network.clone(), a)) as _);
        }
        let mut app = Self {
            art: Art::new(
                services.steam_dirs,
                services
                    .covers
                    .zip(services.cache.as_ref().map(|dir| dir.join("okladki"))),
            ),
            backdrop: screens::Backdrop::default(),
            mod_count: 0,
            thumbnails: services.cache.map(|dir| dir.join("miniatury")),
            shared_dir: services.data.as_ref().map(|dir| dir.join("siec")),
            tools_page: tools::ToolsPage::default(),
            wanted_list: None,
            plan: None,
            browse: online.then(|| {
                let nexus = services.nexus.clone();
                let nexus = nexus.map(|n| n as Arc<dyn Catalog>);
                Browse::new(catalog, nexus, services.network.clone())
            }),
            nexus: services.nexus,
            releases,
            tools: Tools {
                addons,
                downloads: services.downloads.clone(),
                saves: services.data.map(|dir| dir.join("zapisy")),
                backup_saves: settings.backup_saves,
                system: services.system,
            },
            network: services.network,
            started: false,
            sharing: network::Sharing::default(),
            settings_dialog: None,
            details: None,
            updates: Vec::new(),
            update_scan: None,
            checked: HashMap::new(),
            filter: String::new(),
            tab: Tab::Start,
            downloads: services.downloads,
            local: Vec::new(),
            local_scan: None,
            game_dirs: services.game_dirs,
            game_scan: None,
            profiles,
            games,
            selected: 0,
            view: None,
            job: None,
            step: None,
            queue: VecDeque::new(),
            notice: None,
            drifted: Vec::new(),
            removing: None,
            naming: None,
            removing_set: None,
            closing: false,
            settings,
        };
        for dir in app.settings.games.clone() {
            app.add_game(&dir);
        }
        app.selected = 0;
        app
    }

    /// Trwa operacja na modach, więc przyciski są nieaktywne.
    fn is_working(&self) -> bool {
        self.job.is_some()
    }

    /// Trwa cokolwiek, także szukanie w tle.
    pub fn is_busy(&self) -> bool {
        self.is_working()
            || self.local_scan.is_some()
            || self.update_scan.is_some()
            || self.game_scan.is_some()
            || self.details.as_ref().is_some_and(ModDetails::is_busy)
            || (self.tab == Tab::Sharing && self.sharing.is_busy())
            || (self.tab == Tab::Browse && self.browse.as_ref().is_some_and(Browse::is_busy))
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.started {
            self.started = true;
            lang::set(self.settings.language);
            theme::set_look(&ctx, self.settings.light);
            self.apply_network(&ctx, false);
        }
        self.handle_close(&ctx);
        self.finish_job(&ctx);
        self.finish_scans(&ctx);
        let mut dropped = ctx.input(|i| -> Vec<PathBuf> {
            let files = i.raw.dropped_files.iter();
            files.map(|f| f.path().to_path_buf()).collect()
        });
        if self.job.is_none()
            && !dropped.is_empty()
            && let Some(Step::Wait(wait)) = self.step.take_if(|s| matches!(s, Step::Wait(_)))
        {
            // Właśnie na ten plik czekamy.
            self.resume(&ctx, *wait, dropped.remove(0));
        }
        let share = self.tab == Tab::Sharing;
        self.queue.extend(dropped.into_iter().map(|path| {
            if share {
                Queued::Share(path)
            } else {
                Queued::File(path.into())
            }
        }));
        self.start_next(&ctx);

        self.screens(ui);
    }

    // ---- zadania ----

    fn run<E: std::fmt::Display + 'static>(
        &mut self,
        ctx: &Context,
        label: &'static str,
        writes: bool,
        work: impl FnOnce(&Game) -> Result<Outcome, E> + Send + 'static,
    ) {
        let Some(game) = self.games.get(self.selected).cloned() else {
            return;
        };
        self.job = Some(Job::spawn(ctx, label, writes, move || work(&game)));
    }

    /// Działanie, które może coś pobierać.
    fn run_tracked(
        &mut self,
        ctx: &Context,
        label: &'static str,
        progress: Progress,
        work: impl FnOnce(&Game, &Tools, &Progress) -> Result<Outcome, String> + Send + 'static,
    ) {
        self.notice = None;
        let progress = Arc::new(progress);
        let shared = progress.clone();
        let tools = self.tools.clone();
        self.run(ctx, label, true, move |game| work(game, &tools, &shared));
        if let Some(job) = &mut self.job {
            job.progress = Some(progress);
        }
    }

    fn install(&mut self, ctx: &Context, step: jobs::Confirm) {
        let progress = Progress::installing(&step.package.manifest().name);
        self.run_tracked(
            ctx,
            "Instaluję mod",
            progress,
            move |game, tools, progress| jobs::install(game, step, tools, progress),
        );
    }

    /// Kontynuuje to, co czekało na dodatek.
    fn proceed(&mut self, ctx: &Context, pending: Pending) {
        match pending {
            Pending::Mod(step) => self.install(ctx, *step),
            Pending::Components(extras) => self.complete(ctx, extras),
        }
    }

    /// Dogrywa dodatki, których brakuje modom będącym już w grze.
    fn complete(&mut self, ctx: &Context, extras: Extras) {
        self.run_tracked(
            ctx,
            "Pobieram dodatki",
            Progress::installing("dodatki"),
            move |game, tools, progress| jobs::complete(game, extras, tools, progress),
        );
    }

    /// Plik, na który czekaliśmy, już jest.
    fn resume(&mut self, ctx: &Context, wait: Wait, path: PathBuf) {
        match wait.goal {
            Goal::Addon {
                addon, mut step, ..
            } => {
                step.extras().provided = Some((addon.id, path));
                self.proceed(ctx, step);
            }
            Goal::Mod { entry, file } => {
                let Some(catalog) = self.browse.as_ref().and_then(|b| b.catalog_for(&entry)) else {
                    return;
                };
                let thumbnails = self.thumbnails.clone();
                let progress = Progress::installing(&entry.name);
                self.run_tracked(
                    ctx,
                    "Instaluję mod",
                    progress,
                    move |game, tools, progress| {
                        let file = (&file, path);
                        let thumbnails = thumbnails.as_deref();
                        jobs::use_download(
                            game, &*catalog, entry, file, thumbnails, tools, progress,
                        )
                    },
                );
            }
        }
    }

    fn show_step(&mut self, ctx: &Context, mut step: Step) {
        if let Step::Wait(wait) = &mut step {
            wait.start(ctx);
            ctx.open_url(egui::OpenUrl::new_tab(&wait.url));
        }
        self.step = Some(step);
    }

    fn change_set(&mut self, ctx: &Context, change: SetChange) {
        self.notice = None;
        self.run(ctx, "Zmieniam zestaw", true, move |game| {
            jobs::change_set(game, &change)
        });
    }

    /// Pobiera i instaluje mod z wyszukiwarki.
    fn get_mod(&mut self, ctx: &Context, entry: Entry, file: Option<RemoteFile>) {
        let progress = Progress::downloading(&entry);
        if entry.key.starts_with(jobs::ADDON_KEY) {
            self.run_tracked(
                ctx,
                "Pobieram dodatek",
                progress,
                move |game, tools, progress| jobs::update_addon(game, &entry.id, tools, progress),
            );
            return;
        }
        let Some(catalog) = self.browse.as_ref().and_then(|b| b.catalog_for(&entry)) else {
            return;
        };
        let thumbnails = self.thumbnails.clone();
        self.run_tracked(
            ctx,
            "Pobieram mod",
            progress,
            move |game, tools, progress| {
                let thumbnails = thumbnails.as_deref();
                jobs::get_mod(game, &*catalog, entry, file, thumbnails, tools, progress)
            },
        );
    }

    /// Dodaje mod do kolejki, chyba że już w niej jest.
    fn enqueue(&mut self, entry: Entry, file: Option<RemoteFile>) {
        let known = self.queued_keys().any(|key| key == entry.key);
        if !known {
            self.queue
                .push_back(Queued::Download(Box::new(entry), file));
        }
    }

    fn queued_keys(&self) -> impl Iterator<Item = &str> {
        self.queue.iter().filter_map(|queued| match queued {
            Queued::Download(entry, _) => Some(entry.key.as_str()),
            _ => None,
        })
    }

    /// Klucz moda, który się teraz pobiera.
    fn active_key(&self) -> Option<&str> {
        let progress = self.job.as_ref()?.progress.as_ref()?;
        Some(&progress.key)
    }

    fn check_updates(&mut self, ctx: &Context) {
        if let Some(search) = self.update_search() {
            self.update_scan = None;
            self.notice = None;
            self.run(ctx, "Szukam aktualizacji", false, move |game| {
                Ok::<_, String>(Outcome::Updates(search(game)))
            });
        }
    }

    /// Po wczytaniu gry sprawdza aktualizacje bez przeszkadzania użytkownikowi.
    fn check_updates_quietly(&mut self, ctx: &Context) {
        let Some(game) = self.games.get(self.selected).cloned() else {
            return;
        };
        if let Some(known) = self.checked.get(&game.root) {
            self.updates.clone_from(known);
            self.drop_old_updates();
        } else if self.settings.check_updates
            && let Some(search) = self.update_search()
        {
            self.update_scan = Some(Task::spawn(ctx, move || search(&game)));
        }
    }

    /// Zostawia tylko wersje nowsze od zainstalowanych.
    fn drop_old_updates(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        self.updates.retain(|update| {
            let entry = view.state.mods.get(&update.id);
            entry.is_some_and(|m| jobs::newer_version(&update.entry, m).is_some())
        });
    }

    fn update_search(&self) -> Option<impl FnOnce(&Game) -> Updates + Send + use<>> {
        let (view, browse) = (self.view.as_ref()?, self.browse.as_ref()?);
        if view.state.mods.is_empty() {
            return None;
        }
        let installed: Vec<_> = view
            .state
            .mods
            .iter()
            .map(|(id, entry)| (id.clone(), entry.clone()))
            .collect();
        let sources = self.sources(browse);
        Some(move |game: &Game| jobs::find_updates(game, &installed, &sources))
    }

    /// Skąd można pobrać mod o znanym identyfikatorze.
    fn sources(&self, browse: &Browse) -> UpdateSources {
        let network = browse.catalog(Source::Network);
        UpdateSources {
            adult: self.settings.adult,
            service: browse.catalog(Source::Service),
            nexus: browse.catalog(Source::Nexus),
            network: network.filter(|_| self.network_on()),
            addons: self.tools.addons.clone(),
        }
    }

    /// Otwiera zestaw z linku. Zwraca `false`, gdy to nie jest link do zestawu.
    pub fn open_link(&mut self, link: &str) -> bool {
        let list = ModList::from_link(link);
        let is_link = list.is_some();
        if is_link {
            self.wanted_list = list;
        }
        is_link
    }

    /// Szuka modów z zestawu, a wcześniej przełącza okno na właściwą grę.
    fn find_listed(&mut self, ctx: &Context, list: ModList) {
        let current = self.games.get(self.selected);
        if current.is_none_or(|game| game.profile.id != list.game) {
            let position = self.games.iter().position(|g| g.profile.id == list.game);
            if let Some(index) = position {
                self.select_game(index);
                self.wanted_list = Some(list);
                return;
            }
            let name = self.profiles.get(&list.game).map(|p| p.name.clone());
            let name = name.unwrap_or(list.game);
            let text = format!("Ten zestaw jest do gry, której nie ma na liście: {name}");
            self.notice = Some(Notice::error(text));
            return;
        }
        let (Some(view), Some(browse)) = (&self.view, &self.browse) else {
            return;
        };
        let (state, sources) = (view.state.clone(), self.sources(browse));
        self.notice = None;
        self.run(ctx, "Szukam modów z zestawu", false, move |game| {
            let plan = toolbox::plan(game, list, &state, &sources);
            Ok::<_, String>(Outcome::Plan(plan))
        });
    }

    /// Szuka gier na dyskach i modów w folderze pobranych.
    fn start_scans(&mut self, ctx: &Context) {
        let dirs = mem::take(&mut self.game_dirs);
        if !dirs.is_empty() {
            let profiles = self.profiles.clone();
            self.game_scan = Some(Task::spawn(ctx, move || discover::scan(&dirs, &profiles)));
        }
    }

    fn scan_downloads(&mut self, ctx: &Context) {
        self.local.clear();
        if let (Some(dir), Some(game)) = (self.downloads.clone(), self.games.get(self.selected)) {
            let game = game.clone();
            self.local_scan = Some(Task::spawn(ctx, move || jobs::local_mods(&game, &dir)));
        }
    }

    fn finish_scans(&mut self, ctx: &Context) {
        self.start_scans(ctx);
        if let Some(result) = self.game_scan.as_ref().and_then(Task::poll) {
            self.game_scan = None;
            for found in result.unwrap_or_default() {
                if self.games.iter().all(|g| g.root != found.root) {
                    self.games.push(found_game(found));
                }
            }
        }
        if let Some(result) = self.update_scan.as_ref().and_then(Task::poll) {
            self.update_scan = None;
            // Brak internetu nie jest powodem, by przeszkadzać komunikatem.
            if let (Some(updates), Some(game)) = (result, self.games.get(self.selected)) {
                if updates.errors.is_empty() {
                    let found = updates.found.clone();
                    self.checked.insert(game.root.clone(), found);
                }
                self.updates = updates.found;
                self.drop_old_updates();
            }
        }
        if let Some(result) = self.local_scan.as_ref().and_then(Task::poll) {
            self.local_scan = None;
            self.local = result.unwrap_or_default();
        }
    }

    /// Gdy nic się nie dzieje, wczytuje stan gry albo bierze kolejny mod z kolejki.
    fn start_next(&mut self, ctx: &Context) {
        let asking = self.step.is_some()
            || self.removing.is_some()
            || self.naming.is_some()
            || self.plan.is_some()
            || self.removing_set.is_some();
        if self.job.is_some() || asking || self.closing {
            return;
        }
        if self.games.is_empty() {
            if !self.queue.is_empty() {
                self.queue.clear();
                self.notice = Some(Notice::error("Najpierw wskaż folder gry."));
            }
        } else if self.view.is_none() {
            // Po błędzie wczytywania czekamy na użytkownika, zamiast próbować w kółko.
            if self.notice.is_none() {
                self.scan_downloads(ctx);
                self.run(ctx, "Wczytuję mody", false, |game| {
                    jobs::load(game).map(Outcome::Loaded)
                });
            }
        } else if let Some(list) = self.wanted_list.take() {
            self.find_listed(ctx, list);
        } else {
            match self.queue.pop_front() {
                Some(Queued::File(source)) => self.open_mod(ctx, source, Vec::new()),
                Some(Queued::Share(path)) => self.share_file(ctx, path),
                Some(Queued::Download(entry, file)) => self.get_mod(ctx, *entry, file),
                None => {}
            }
        }
    }

    fn open_mod(&mut self, ctx: &Context, source: ModSource, excluded: Vec<RelPath>) {
        if let Some(entry) = &source.origin {
            // Mod z katalogu może się od razu zainstalować.
            let progress = Progress::installing(&entry.name);
            self.run_tracked(
                ctx,
                "Sprawdzam mod",
                progress,
                move |game, tools, progress| jobs::add_mod(game, source, excluded, tools, progress),
            );
            return;
        }
        self.notice = None;
        let tools = self.tools.clone();
        self.run(ctx, "Sprawdzam mod", false, move |game| {
            jobs::add_mod(game, source, excluded, &tools, &Progress::default())
        });
    }

    fn finish_job(&mut self, ctx: &Context) {
        let Some(result) = self.job.as_ref().and_then(Job::poll) else {
            return;
        };
        self.job = None;
        let cancelled = self.closing;
        match result {
            Err(_) if cancelled => {}
            Err(message) => self.notice = Some(Notice::error(message)),
            Ok(Outcome::Loaded(view)) => {
                if view.recovered {
                    self.notice = Some(Notice::success(
                        "Poprzednia operacja została przerwana, więc wycofano jej zmiany.",
                    ));
                }
                self.view = Some(view);
                self.check_updates_quietly(ctx);
            }
            Ok(Outcome::Step(step)) => self.show_step(ctx, step),
            Ok(Outcome::Partial { view, next }) => {
                self.view = Some(view);
                match *next {
                    Ok(step) => self.show_step(ctx, step),
                    Err(_) if cancelled => {}
                    Err(message) => self.notice = Some(Notice::error(message)),
                }
            }
            Ok(Outcome::Changed {
                view,
                message,
                details,
            }) => {
                let undo = self.new_restore_point(&view);
                self.tools_page.saved();
                // Zaktualizowane i usunięte mody znikają z listy aktualizacji.
                self.view = Some(view);
                self.tools_page.refresh();
                self.drop_old_updates();
                self.art.forget_missing();
                self.drifted.clear();
                self.notice = Some(Notice {
                    details,
                    undo,
                    ..Notice::success(message)
                });
            }
            Ok(Outcome::Finished(message)) => {
                self.tools_page.refresh();
                self.notice = Some(Notice::success(message));
            }
            Ok(Outcome::Tool(data)) => self.tools_page.receive(data),
            Ok(Outcome::Plan(plan)) => self.plan = Some(plan),
            Ok(Outcome::Checked(drifted)) => {
                if drifted.is_empty() {
                    self.notice = Some(Notice::success("Wszystkie pliki modów są na miejscu."));
                }
                self.drifted = drifted;
            }
            Ok(Outcome::PickedMod(path)) => {
                self.queue
                    .extend(path.map(|path| Queued::File(path.into())));
            }
            Ok(Outcome::PickedShare(path)) => self.queue.extend(path.map(Queued::Share)),
            Ok(Outcome::Updates(updates)) => self.show_updates(updates),
            Ok(Outcome::Done(message)) => {
                self.sharing.refresh();
                self.reload_browse();
                self.notice = Some(Notice::success(message));
            }
            Ok(Outcome::Published(publication)) => {
                self.sharing.refresh();
                self.reload_browse();
                let total = publication.accepted.len() + publication.refused.len();
                let mut details = vec![
                    format!(
                        "Wpis przyjęły przekaźniki: {} z {total}.",
                        publication.accepted.len()
                    ),
                    "Inni pobiorą mod, gdy NotVanilla jest u Ciebie włączony.".to_owned(),
                ];
                details.extend(
                    publication
                        .refused
                        .iter()
                        .map(|(url, error)| format!("{url}: {error}")),
                );
                self.notice = Some(Notice {
                    details,
                    ..Notice::success(format!("Opublikowano: {}", publication.shared.name))
                });
            }
            Ok(Outcome::PickedGame(path)) => {
                if let Some(path) = path {
                    self.pick_game(path);
                }
            }
        }
    }

    /// Zmiana, którą można od razu cofnąć z komunikatu.
    fn new_restore_point(&self, view: &View) -> Option<u64> {
        let newest = view.history.first()?.id;
        let known = self.view.as_ref()?;
        let known = known.history.iter().any(|change| change.id == newest);
        // W trakcie szukania winnego cofa się je w narzędziach.
        (!known && view.state.hunt.is_none()).then_some(newest)
    }

    fn show_updates(&mut self, Updates { found, errors }: Updates) {
        let notice = match (found.len(), errors.is_empty()) {
            (0, true) => Notice::success("Nie znaleziono nowszych wersji."),
            (0, false) => Notice::error("Nie udało się sprawdzić wszystkich modów."),
            (count, _) => Notice::success(format!("Dostępne aktualizacje: {count}")),
        };
        self.notice = Some(Notice {
            details: errors,
            ..notice
        });
        self.updates = found;
    }

    fn reload_browse(&mut self) {
        if let Some(browse) = &mut self.browse {
            browse.reload();
        }
    }

    /// Nie pozwala zamknąć okna w połowie zmieniania plików gry.
    fn handle_close(&mut self, ctx: &Context) {
        let writing = self.job.as_ref().is_some_and(|job| job.writes);
        if ctx.input(|i| i.viewport().close_requested()) && writing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.cancel_download();
            self.closing = true;
        } else if self.closing && !writing {
            self.closing = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn cancel_download(&self) {
        if let Some(progress) = self.job.as_ref().and_then(|job| job.progress.as_ref()) {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn can_browse(&self) -> bool {
        let (Some(game), Some(browse)) = (self.games.get(self.selected), &self.browse) else {
            return false;
        };
        browse.can_search(&game.catalog_ref(self.settings.adult))
    }

    // ---- gry ----

    /// Dodaje grę z folderu i ją zaznacza. Zwraca `false`, gdy nie ma w nim znanej gry.
    fn add_game(&mut self, dir: &std::path::Path) -> bool {
        let found: Vec<Game> = self
            .profiles
            .iter()
            .filter_map(|profile| {
                let root = profile.locate(dir)?;
                Some(Game {
                    profile: profile.clone(),
                    root: dunce::canonicalize(&root).unwrap_or(root),
                    manual: true,
                })
            })
            .collect();
        for game in &found {
            let known = self
                .games
                .iter()
                .position(|g| g.root == game.root && g.profile.id == game.profile.id);
            self.selected = known.unwrap_or_else(|| {
                self.games.push(game.clone());
                self.games.len() - 1
            });
        }
        !found.is_empty()
    }

    fn pick_game(&mut self, dir: PathBuf) {
        if !self.add_game(&dir) {
            self.notice = Some(Notice::error(format!(
                "W folderze {} nie ma obsługiwanej gry.",
                dir.display()
            )));
            return;
        }
        self.reset_view();
        if !self.settings.games.contains(&dir) {
            self.settings.games.push(dir);
            self.save_settings();
        }
    }

    fn forget_game(&mut self) {
        if self.selected >= self.games.len() {
            return;
        }
        let game = self.games.remove(self.selected);
        self.settings.games.retain(|dir| {
            let root = game.profile.locate(dir);
            root.and_then(|r| dunce::canonicalize(r).ok()) != Some(game.root.clone())
        });
        self.save_settings();
        self.selected = 0;
        self.reset_view();
    }

    fn save_settings(&mut self) {
        if let Err(error) = self.settings.save() {
            self.notice = Some(Notice::error(format!("Nie zapisano ustawień: {error}")));
        }
    }

    fn reset_view(&mut self) {
        self.view = None;
        self.notice = None;
        self.drifted.clear();
        self.local.clear();
        self.local_scan = None;
        self.updates.clear();
        self.update_scan = None;
        self.filter.clear();
        self.details = None;
        // Mody z kolejki były wybrane dla poprzedniej gry.
        self.queue
            .retain(|queued| !matches!(queued, Queued::Download(..)));
        self.plan = None;
        self.tools_page.clear();
    }
}

fn found_game(found: Installation) -> Game {
    Game {
        profile: found.profile,
        root: found.root,
        manual: false,
    }
}
