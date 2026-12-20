//! Zakładka z wyszukiwarką modów w internecie.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align, Color32, Context, CursorIcon, Label, Layout, Rect, Role, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, vec2,
};
use modnet_catalog::nexus::ID_PREFIX;
use modnet_catalog::{Catalog, Entry, GameRef, Page, Sort};
use modnet_core::state::InstalledMod;
use modnet_net::{ModList, Network, Pack};

use crate::app::{BOTTOM_SPACE, line};
use crate::art;
use crate::images::Images;
use crate::jobs;
use crate::lang::tr;
use crate::task::Task;
use crate::theme::{self, icon};
use crate::widgets::{self, Btn};

/// Tyle sekund przerwy w pisaniu uruchamia szukanie.
const TYPING_PAUSE: f64 = 0.45;
const CARD_WIDTH: f32 = 244.0;
const CARD_GAP: f32 = 16.0;
/// Wysokość części karty pod obrazkiem.
const CARD_TEXT: f32 = 112.0;
/// Kolejna strona wczytuje się, gdy do końca listy zostaje tyle punktów.
const PRELOAD: f32 = 500.0;
/// Bok pól na okładce moda.
const TICK: f32 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Serwis GameBanana.
    Service,
    Nexus,
    /// Sieć NotVanilla, w której publikują użytkownicy.
    Network,
    /// Gotowe zestawy opublikowane przez graczy.
    Packs,
    /// Mody odłożone na później.
    Saved,
}

/// Co użytkownik wybrał na liście.
pub enum Event {
    Install(Vec<Entry>),
    Open(Box<Entry>),
    /// Zapisz na później albo usuń z zapisanych.
    Save(Box<Entry>),
    OpenPack(ModList),
    RemovePack(Pack),
    EnableNetwork,
}

/// Stan programu, od którego zależy wygląd kart.
pub struct Situation<'a> {
    pub installed: &'a BTreeMap<String, InstalledMod>,
    /// Klucz moda, który się teraz pobiera.
    pub active: Option<&'a str>,
    pub queued: Vec<&'a str>,
    pub network_on: bool,
    pub saved: &'a [Entry],
}

/// Co można teraz zrobić z modem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    Available,
    /// Zainstalowana jest starsza wersja; tu numer nowej.
    Update(String),
    Queued,
    /// Właśnie się pobiera lub instaluje.
    Active,
    Installed,
}

impl Situation<'_> {
    pub fn is_saved(&self, entry: &Entry) -> bool {
        self.saved.iter().any(|saved| saved.key == entry.key)
    }

    pub fn mark(&self, entry: &Entry) -> Mark {
        if self.active == Some(entry.key.as_str()) {
            return Mark::Active;
        }
        if self.queued.contains(&entry.key.as_str()) {
            return Mark::Queued;
        }
        // Ten sam identyfikator od innego wydawcy to inny mod.
        let installed = self.installed.get(&entry.id);
        match installed.filter(|m| m.origin == entry.publisher) {
            Some(installed) => match jobs::newer_version(entry, installed) {
                Some(version) => Mark::Update(version.to_string()),
                None => Mark::Installed,
            },
            None => Mark::Available,
        }
    }
}

impl Mark {
    /// Napis zamiast przycisku, gdy nic nie trzeba robić.
    pub fn show(&self, ui: &mut Ui) {
        let accent = theme::accent(ui.ctx());
        let (glyph, text, color) = match self {
            Self::Active => (None, "W toku", accent),
            Self::Queued => (Some(icon::WAIT), "W kolejce", theme::pal().weak),
            Self::Installed => (Some(icon::CHECK), "Zainstalowany", theme::pal().success),
            Self::Available | Self::Update(_) => return,
        };
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.set_height(30.0);
            match glyph {
                Some(glyph) => widgets::icon(ui, glyph, 15.0, color),
                None => {
                    ui.add(egui::Spinner::new().size(16.0).color(color));
                }
            }
            ui.label(theme::bold(text, 14.0).color(color));
        });
    }
}

pub struct Browse {
    service: Option<Arc<dyn Catalog>>,
    nexus: Option<Arc<dyn Catalog>>,
    network: Option<Arc<Network>>,
    source: Source,
    /// Mody zaznaczone do wspólnej instalacji.
    selected: Vec<Entry>,
    packs: Option<Result<Packs, String>>,
    packs_task: Option<Task<Result<Packs, String>>>,
    query: String,
    sort: Sort,
    /// Gra i źródło, dla których pokazano wyniki.
    shown: Option<(GameRef, Source)>,
    entries: Vec<Entry>,
    total: u64,
    page: u32,
    is_last: bool,
    task: Option<Task<Result<Page, String>>>,
    error: Option<String>,
    typed_at: Option<f64>,
    /// Obrazy mają tylko serwisy: adresy z sieci mogłyby zdradzać IP obcym serwerom.
    images: Option<Images>,
}

struct Packs {
    list: Vec<Pack>,
    /// Klucz tego użytkownika: swoje zestawy może wycofać.
    mine: String,
}

impl Browse {
    pub fn new(
        service: Option<Arc<dyn Catalog>>,
        nexus: Option<Arc<dyn Catalog>>,
        network: Option<Arc<Network>>,
    ) -> Self {
        let pictures: Vec<_> = service.iter().chain(&nexus).cloned().collect();
        Self {
            images: (!pictures.is_empty()).then(|| Images::new(pictures)),
            source: Source::Service,
            selected: Vec::new(),
            packs: None,
            packs_task: None,
            service,
            nexus,
            network,
            query: String::new(),
            sort: Sort::Popular,
            shown: None,
            entries: Vec::new(),
            total: 0,
            page: 0,
            is_last: true,
            task: None,
            error: None,
            typed_at: None,
        }
    }

    /// Katalog, z którego pochodzi wpis.
    pub fn catalog_for(&self, entry: &Entry) -> Option<Arc<dyn Catalog>> {
        self.catalog(if entry.publisher.is_some() {
            Source::Network
        } else if entry.id.starts_with(ID_PREFIX) {
            Source::Nexus
        } else {
            Source::Service
        })
    }

    pub fn catalog(&self, source: Source) -> Option<Arc<dyn Catalog>> {
        match source {
            Source::Service => self.service.clone(),
            Source::Nexus => self.nexus.clone(),
            Source::Network => self.network.clone().map(|n| n as Arc<dyn Catalog>),
            Source::Packs | Source::Saved => None,
        }
    }

    pub fn can_search(&self, game: &GameRef) -> bool {
        self.sources(game)
            .iter()
            .any(|(source, _)| *source != Source::Saved)
    }

    fn sources(&self, game: &GameRef) -> Vec<(Source, &'static str)> {
        let service = self.service.is_some() && game.gamebanana.is_some();
        [
            (service, Source::Service, "GameBanana"),
            (
                self.nexus.is_some() && game.nexus.is_some(),
                Source::Nexus,
                "Nexus Mods",
            ),
            (self.network.is_some(), Source::Network, "Sieć NotVanilla"),
            (self.network.is_some(), Source::Packs, "Zestawy graczy"),
            (true, Source::Saved, "Zapisane"),
        ]
        .into_iter()
        .filter(|(available, ..)| *available)
        .map(|(_, source, name)| (source, name))
        .collect()
    }

    pub fn is_busy(&self) -> bool {
        self.task.is_some() || self.typed_at.is_some() || self.packs_task.is_some()
    }

    /// Przy następnym pokazaniu wczyta listę od nowa.
    pub fn reload(&mut self) {
        self.shown = None;
        self.packs = None;
    }

    pub fn images(&mut self) -> Option<&mut Images> {
        self.images.as_mut()
    }

    /// Zwraca wybór użytkownika.
    pub fn show(&mut self, ui: &mut Ui, game: &GameRef, situation: &Situation) -> Option<Event> {
        let ctx = ui.ctx().clone();
        self.receive();
        let sources = self.sources(game);
        if sources.iter().all(|(source, _)| *source != self.source)
            && let Some((first, _)) = sources.first()
        {
            self.source = *first;
        }
        if self.shown.as_ref().is_some_and(|(known, _)| known != game) {
            // Zaznaczenie i zestawy dotyczyły innej gry.
            self.selected.clear();
            self.packs = None;
            self.packs_task = None;
        }
        // Zainstalowane w międzyczasie nie są już do wybrania.
        self.selected.retain(|entry| {
            let mark = situation.mark(entry);
            matches!(mark, Mark::Available | Mark::Update(_))
        });
        let from_network = matches!(self.source, Source::Network | Source::Packs);
        let off = from_network && !situation.network_on;
        self.controls(ui, &sources, off);
        if off {
            self.task = None;
            self.typed_at = None;
            self.shown = None;
            ui.add_space(6.0);
            return network_offer(ui).then_some(Event::EnableNetwork);
        }
        let wanted = (game.clone(), self.source);
        if self.shown.as_ref() != Some(&wanted) {
            self.shown = Some(wanted);
            self.search(&ctx);
        }
        if self
            .typed_at
            .is_some_and(|at| ctx.input(|i| i.time) - at >= TYPING_PAUSE)
        {
            self.search(&ctx);
        }
        ui.add_space(6.0);
        if self.source == Source::Packs {
            return self.show_packs(ui, game);
        }
        let event = self.results(ui, situation);
        event.or(self.selection_bar(ui))
    }

    fn controls(&mut self, ui: &mut Ui, sources: &[(Source, &str)], off: bool) {
        ui.add_space(6.0);
        let mut source = None;
        let (mut search_now, mut reload) = (false, false);
        let is_list = matches!(self.source, Source::Packs | Source::Saved);
        ui.horizontal(|ui| {
            source = widgets::segmented(ui, self.source, sources);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.task.is_some() || self.packs_task.is_some() {
                    ui.add(egui::Spinner::new().size(18.0).color(theme::pal().weak));
                } else if self.source == Source::Packs && !off {
                    let button = Btn::ghost("Odśwież").icon(icon::RETRY).small();
                    reload = ui.add(button).clicked();
                } else if self.error.is_none() && !is_list && !off {
                    ui.label(theme::weak(format!("Znaleziono: {}", self.total)));
                }
            });
        });
        if reload {
            self.packs = None;
        }
        if off || is_list {
            if let Some(source) = source {
                self.source = source;
            }
            return;
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 270.0).clamp(240.0, 720.0);
            let hint = "Szukaj modów, np. shotgun";
            let field = widgets::search(ui, "Wyszukiwarka", hint, &mut self.query, width);
            if field.changed {
                self.typed_at = Some(ui.input(|i| i.time));
                let pause = Duration::from_secs_f64(TYPING_PAUSE);
                ui.ctx().request_repaint_after(pause);
            }
            search_now = field.submitted;
            // Serwisy sortują wyniki wyszukiwania same, więc wybór dotyczy tylko przeglądania.
            if self.source != Source::Network && self.query.trim().is_empty() {
                let options = [(Sort::Popular, "Popularne"), (Sort::Newest, "Najnowsze")];
                if let Some(sort) = widgets::segmented(ui, self.sort, &options) {
                    self.sort = sort;
                    search_now = true;
                }
            }
        });
        if let Some(source) = source {
            self.source = source;
        } else if search_now {
            self.search(ui.ctx());
        }
    }

    fn search(&mut self, ctx: &Context) {
        self.typed_at = None;
        self.entries.clear();
        if let Some(images) = &mut self.images {
            images.clear();
        }
        self.total = 0;
        self.page = 0;
        self.is_last = true;
        self.task = None;
        self.error = None;
        self.load_next(ctx);
    }

    fn load_next(&mut self, ctx: &Context) {
        let Some((game, source)) = self.shown.clone() else {
            return;
        };
        let Some(catalog) = self.catalog(source) else {
            return;
        };
        self.error = None;
        let (query, sort, page) = (self.query.clone(), self.sort, self.page + 1);
        // Zastąpienie zadania porzuca wynik poprzedniego, już nieaktualnego szukania.
        self.task = Some(Task::spawn(ctx, move || {
            catalog
                .browse(&game, &query, sort, page)
                .map_err(|e| e.to_string())
        }));
    }

    fn receive(&mut self) {
        let Some(result) = self.task.as_ref().and_then(Task::poll) else {
            return;
        };
        self.task = None;
        match result.unwrap_or_else(|| Err("wewnętrzny błąd wyszukiwania".into())) {
            Ok(page) => {
                self.page += 1;
                self.total = page.total;
                self.is_last = page.is_last;
                for entry in page.entries {
                    // Między stronami lista mogła się przesunąć i powtórzyć wpis.
                    if self.entries.iter().all(|e| e.key != entry.key) {
                        self.entries.push(entry);
                    }
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Zestawy modów opublikowane przez graczy.
    fn show_packs(&mut self, ui: &mut Ui, game: &GameRef) -> Option<Event> {
        if let Some(result) = self.packs_task.as_ref().and_then(Task::poll) {
            self.packs_task = None;
            let failed = || Err("wewnętrzny błąd wyszukiwania".into());
            self.packs = Some(result.unwrap_or_else(failed));
        }
        if self.packs.is_none()
            && self.packs_task.is_none()
            && let Some(network) = self.network.clone()
        {
            let game = game.id.clone();
            self.packs_task = Some(Task::spawn(ui.ctx(), move || {
                let list = network.packs(&game).map_err(|e| e.to_string())?;
                let mine = network.identity().map_err(|e| e.to_string())?;
                let mine = mine.public_key();
                Ok(Packs { list, mine })
            }));
        }
        let (mut event, mut again) = (None, false);
        ScrollArea::vertical()
            .id_salt("zestawy")
            .auto_shrink(false)
            .show(ui, |ui| {
                match &self.packs {
                    None => {}
                    Some(Err(error)) => {
                        widgets::empty_state(ui, icon::OFFLINE, "Brak wyników", error);
                        ui.vertical_centered(|ui| {
                            let button = Btn::primary("Szukaj ponownie").icon(icon::RETRY);
                            again = ui.add(button).clicked();
                        });
                    }
                    Some(Ok(packs)) if packs.list.is_empty() => widgets::empty_state(
                        ui,
                        icon::PACKS,
                        "Nie ma jeszcze zestawów do tej gry",
                        "Swój opublikujesz w Narzędziach, w części „Zestaw linkiem”.",
                    ),
                    Some(Ok(packs)) => {
                        for pack in &packs.list {
                            event = event.take().or(show_pack(ui, pack, &packs.mine));
                        }
                    }
                }
                ui.add_space(BOTTOM_SPACE);
            });
        if again {
            self.packs = None;
        }
        event
    }

    /// Pasek z działaniem na wszystkich zaznaczonych modach.
    fn selection_bar(&mut self, ui: &mut Ui) -> Option<Event> {
        if self.selected.is_empty() {
            return None;
        }
        let (mut install, mut clear) = (false, false);
        let area = ui.max_rect();
        egui::Area::new(egui::Id::unique("zaznaczone"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(area.center_bottom() - vec2(0.0, 18.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::pal().panel)
                    .stroke(Stroke::new(1.0, theme::accent(ui.ctx())))
                    .corner_radius(theme::RADIUS)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(40.0);
                            let count = format!("Zaznaczono: {}", self.selected.len());
                            ui.label(theme::bold(count, 15.0));
                            ui.add_space(8.0);
                            let button = Btn::primary("Zainstaluj zaznaczone");
                            install = ui.add(button.icon(icon::DOWNLOAD)).clicked();
                            clear = ui.add(Btn::ghost("Odznacz")).clicked();
                        });
                    });
            });
        if install {
            return Some(Event::Install(std::mem::take(&mut self.selected)));
        }
        if clear {
            self.selected.clear();
        }
        None
    }

    fn results(&mut self, ui: &mut Ui, situation: &Situation) -> Option<Event> {
        let ctx = ui.ctx().clone();
        let mut event = None;
        let mut more = false;
        let is_saved = self.source == Source::Saved;
        let entries = if is_saved {
            situation.saved.to_vec()
        } else {
            Vec::new()
        };
        let entries = if is_saved { &entries } else { &self.entries };
        let selected = &mut self.selected;
        if let Some(images) = &mut self.images {
            images.receive(&ctx);
        }
        ScrollArea::vertical()
            .id_salt("wyniki")
            .auto_shrink(false)
            .show(ui, |ui| {
                let loading = self.task.is_some();
                if is_saved && entries.is_empty() {
                    widgets::empty_state(
                        ui,
                        icon::SAVED,
                        "Nie masz zapisanych modów",
                        "Kliknij zakładkę w rogu obrazka moda, żeby wrócić do niego później.",
                    );
                } else if entries.is_empty() && !loading && self.error.is_none() && self.is_last {
                    let searched = !self.query.trim().is_empty();
                    let text = match (self.source, searched) {
                        (Source::Service | Source::Nexus, _) => {
                            "Spróbuj innego słowa, najlepiej po angielsku."
                        }
                        (_, true) => "Spróbuj innego słowa.",
                        (_, false) => {
                            "Do tej gry nikt jeszcze nic nie opublikował. Swój mod dodasz \
                             w zakładce Udostępnianie."
                        }
                    };
                    widgets::empty_state(ui, icon::SEARCH, "Nic nie znaleziono", text);
                }
                ui.spacing_mut().item_spacing = Vec2::splat(CARD_GAP);
                let space = ui.available_width() + CARD_GAP;
                let columns = ((space / (CARD_WIDTH + CARD_GAP)) as usize).max(1);
                let width = space / columns as f32 - CARD_GAP;
                let size = vec2(width, (width * 9.0 / 16.0).round() + CARD_TEXT);
                if entries.is_empty() && loading {
                    placeholders(ui, columns, size);
                }
                for row in entries.chunks(columns) {
                    ui.horizontal_top(|ui| {
                        for entry in row {
                            let marks = Marks {
                                mark: situation.mark(entry),
                                saved: situation.is_saved(entry),
                                selected: selected.iter().any(|e| e.key == entry.key),
                            };
                            match card(ui, entry, size, &marks, self.images.as_mut()) {
                                Some(CardEvent::Select) if marks.selected => {
                                    selected.retain(|known| known.key != entry.key);
                                }
                                Some(CardEvent::Select) => selected.push(entry.clone()),
                                Some(CardEvent::Other(chosen)) => event = Some(chosen),
                                None => {}
                            }
                        }
                    });
                }
                if !self.is_last && !loading && self.error.is_none() {
                    let (end, _) = ui.allocate_exact_size(vec2(1.0, 1.0), Sense::hover());
                    more = end.intersects(ui.clip_rect().expand(PRELOAD));
                }
                if loading && !entries.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Spinner::new().size(24.0).color(theme::pal().weak));
                    });
                }
                if let Some(error) = self.error.clone() {
                    widgets::empty_state(ui, icon::OFFLINE, "Brak wyników", &error);
                    ui.vertical_centered(|ui| {
                        let button = Btn::primary("Szukaj ponownie").icon(icon::RETRY);
                        more = ui.add(button).clicked();
                    });
                } else if !is_saved && !entries.is_empty() && self.is_last {
                    ui.vertical_centered(|ui| {
                        ui.label(theme::weak("To już wszystkie wyniki.").small());
                    });
                }
                if !is_saved && !entries.is_empty() {
                    ui.vertical_centered(|ui| {
                        let adult = self.shown.as_ref().is_some_and(|(game, _)| game.adult);
                        let source = match self.source {
                            Source::Service if adult => "Mody pochodzą z GameBanana.",
                            Source::Nexus if adult => "Mody pochodzą z Nexus Mods.",
                            Source::Service => {
                                "Mody pochodzą z GameBanana. Treści dla dorosłych są ukryte."
                            }
                            Source::Nexus => {
                                "Mody pochodzą z Nexus Mods. Treści dla dorosłych są ukryte."
                            }
                            _ => {
                                "Mody publikują użytkownicy i nikt ich nie sprawdza. Instaluj \
                                 tylko od osób, którym ufasz."
                            }
                        };
                        ui.label(theme::weak(source).small());
                    });
                }
                ui.add_space(BOTTOM_SPACE);
            });
        if more {
            self.load_next(&ctx);
        }
        event
    }
}

/// Wyjaśnia, co oznacza włączenie sieci; zwraca `true`, gdy użytkownik się zgodził.
pub fn network_offer(ui: &mut Ui) -> bool {
    let mut accepted = false;
    widgets::empty_state(
        ui,
        icon::NETWORK,
        "Sieć NotVanilla jest wyłączona",
        "To katalog modów bez właściciela i serwera. Mody publikują użytkownicy, a pliki \
         krążą bezpośrednio między nimi przez BitTorrent.",
    );
    ui.vertical_centered(|ui| {
        ui.set_max_width(560.0);
        for (glyph, text) in [
            (
                icon::USERS,
                "Inni uczestnicy zobaczą Twój adres IP, jak przy każdym torrencie.",
            ),
            (
                icon::WARNING,
                "Nikt nie sprawdza modów przed publikacją. Przed instalacją program zawsze zapyta.",
            ),
            (
                icon::UPLOAD,
                "Mody i loadery pobierasz najpierw od innych graczy, a pobrane wysyłasz im dalej.",
            ),
        ] {
            ui.horizontal(|ui| {
                widgets::icon(ui, glyph, 18.0, theme::accent(ui.ctx()));
                ui.add(Label::new(tr(text)).wrap());
            });
        }
        ui.add_space(12.0);
        let button = Btn::primary("Włącz sieć NotVanilla").icon(icon::NETWORK);
        accepted = ui.add(button).clicked();
        ui.label(theme::weak("Wyłączysz ją w ustawieniach.").small());
    });
    accepted
}

/// Szare karty widoczne, zanim przyjdą wyniki.
fn placeholders(ui: &mut Ui, columns: usize, size: Vec2) {
    let pulse = (ui.input(|i| i.time) * 3.0).sin() as f32 * 0.5 + 0.5;
    let tone = theme::pal().raised.gamma_multiply(0.45 + 0.35 * pulse);
    for _ in 0..2 {
        ui.horizontal_top(|ui| {
            for _ in 0..columns {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, f32::from(theme::RADIUS), theme::pal().surface);
                let mut picture = rect;
                picture.set_bottom(rect.bottom() - CARD_TEXT);
                painter.rect_filled(picture, widgets::top_corners(), tone);
                for (line, part) in [(16.0, 0.7), (42.0, 0.45)] {
                    let start = picture.left_bottom() + vec2(14.0, line);
                    let bar = Rect::from_min_size(start, vec2(rect.width() * part, 12.0));
                    painter.rect_filled(bar, 4.0, tone);
                }
            }
        });
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

/// Zestaw innego gracza: nazwa, opis i lista modów.
fn show_pack(ui: &mut Ui, pack: &Pack, mine: &str) -> Option<Event> {
    let mut event = None;
    let names: Vec<&str> = pack.list.mods.iter().map(|m| m.name.as_str()).collect();
    let facts = [
        tr(&format!("Mody: {}", names.len())).into_owned(),
        modnet_net::short_npub(&pack.publisher),
        widgets::ago(pack.created_at),
    ];
    line(ui, &pack.list.name, &facts.join("  ·  "), |ui| {
        let button = Btn::primary("Otwórz zestaw")
            .label(format!("Otwórz zestaw: {}", pack.list.name))
            .icon(icon::PACKS)
            .small();
        if ui.add(button).clicked() {
            event = Some(Event::OpenPack(pack.list.clone()));
        }
        let button = Btn::remove("Wycofaj").icon(icon::TRASH).small();
        if pack.publisher == mine && ui.add(button).clicked() {
            event = Some(Event::RemovePack(pack.clone()));
        }
    });
    ui.indent(&pack.event_id, |ui| {
        if !pack.description.is_empty() {
            ui.add(Label::new(&pack.description).wrap());
        }
        let names = egui::RichText::new(names.join(", ")).small();
        ui.add(Label::new(names.color(theme::pal().weak)).wrap());
    });
    ui.add_space(6.0);
    event
}

/// Co widać na karcie moda.
struct Marks {
    mark: Mark,
    saved: bool,
    selected: bool,
}

enum CardEvent {
    Select,
    Other(Event),
}

/// Rysuje kartę moda; kliknięcie poza przyciskami otwiera szczegóły.
fn card(
    ui: &mut Ui,
    entry: &Entry,
    size: Vec2,
    marks: &Marks,
    images: Option<&mut Images>,
) -> Option<CardEvent> {
    let mark = &marks.mark;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let label = tr(&format!("Szczegóły: {}", entry.name)).into_owned();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let hover = ui
        .ctx()
        .animate_bool(response.id, response.contains_pointer());
    let fill = theme::pal()
        .surface
        .lerp_to_gamma(theme::pal().raised, hover * 0.55);
    ui.painter()
        .rect_filled(rect, f32::from(theme::RADIUS), fill);

    let mut picture = rect;
    picture.set_bottom(rect.bottom() - CARD_TEXT);
    if ui.is_rect_visible(rect) {
        let texture = match (images, &entry.thumbnail) {
            (Some(images), Some(url)) => images.get(url),
            _ => None,
        };
        match texture {
            Some(texture) => widgets::cover(ui, texture, picture, widgets::top_corners(), 0.5),
            None => {
                let cover = art::placeholder(ui.ctx(), &entry.id);
                widgets::cover(ui, &cover, picture, widgets::top_corners(), 0.5);
                widgets::initial(ui, picture, &entry.name);
            }
        }
        let shadow = Color32::BLACK.gamma_multiply(0.16 * (1.0 - hover));
        ui.painter()
            .rect_filled(picture, widgets::top_corners(), shadow);
    }
    let border = if marks.selected {
        theme::accent(ui.ctx())
    } else if response.has_focus() {
        theme::pal().text
    } else {
        theme::pal()
            .border
            .lerp_to_gamma(theme::accent(ui.ctx()), hover * 0.8)
    };
    ui.painter().rect_stroke(
        rect,
        f32::from(theme::RADIUS),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut event = response
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
        .then(|| CardEvent::Other(Event::Open(Box::new(entry.clone()))));

    let corner = Rect::from_min_size(picture.min + vec2(8.0, 8.0), Vec2::splat(TICK));
    let mut fields = ui.new_child(
        UiBuilder::new()
            .id_salt((&entry.key, "pola"))
            .max_rect(picture),
    );
    if matches!(mark, Mark::Available | Mark::Update(_)) {
        let label = format!("Zaznacz: {}", entry.name);
        let glyphs = [icon::UNCHECKED, icon::CHECK];
        if widgets::tick(&mut fields, corner, marks.selected, glyphs, &label).clicked() {
            event = Some(CardEvent::Select);
        }
    }
    let corner = corner.translate(vec2(picture.width() - TICK - 16.0, 0.0));
    let verb = if marks.saved {
        "Usuń z zapisanych"
    } else {
        "Zapisz na później"
    };
    let label = format!("{verb}: {}", entry.name);
    let glyphs = [icon::SAVED; 2];
    if widgets::tick(&mut fields, corner, marks.saved, glyphs, &label).clicked() {
        event = Some(CardEvent::Other(Event::Save(Box::new(entry.clone()))));
    }

    let body = Rect::from_min_max(picture.left_bottom(), rect.max).shrink2(vec2(14.0, 11.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(&entry.key)
            .max_rect(body)
            .layout(Layout::top_down(Align::Min)),
    );
    let ui = &mut child;
    ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
    ui.add(Label::new(theme::bold(&entry.name, 16.0)).truncate());
    let publisher = entry.publisher.as_deref().map(modnet_net::short_npub);
    let updated = (entry.updated > 0).then(|| widgets::ago(entry.updated));
    let parts = [
        Some(entry.author.clone()),
        publisher.or(Some(entry.category.clone())),
        updated,
    ];
    let parts: Vec<String> = parts
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect();
    ui.add(Label::new(theme::weak(parts.join("  ·  ")).small()).truncate());
    let mut row = body;
    row.set_top(body.bottom() - 30.0);
    let row = UiBuilder::new()
        .max_rect(row)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(row, |ui| {
        let button = match mark {
            Mark::Available => Some(Btn::primary("Zainstaluj").icon(icon::DOWNLOAD)),
            Mark::Update(_) => Some(Btn::primary("Zaktualizuj").icon(icon::UPDATE)),
            _ => None,
        };
        match button {
            Some(button) => {
                if ui.add(button.small()).clicked() {
                    event = Some(CardEvent::Other(Event::Install(vec![entry.clone()])));
                }
            }
            None => mark.show(ui),
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if entry.likes > 0 {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(theme::weak(entry.likes.to_string()).small());
                widgets::icon(ui, icon::HEART, 14.0, theme::pal().weak);
            }
        });
    });
    event
}
