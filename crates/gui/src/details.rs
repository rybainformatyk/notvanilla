//! Okno z opisem, galerią i plikami moda z katalogu.

use std::sync::Arc;

use egui::{Align, Context, Label, Layout, ScrollArea, Sense, Ui, vec2};
use modnet_catalog::{Catalog, Details, Entry, RemoteFile};
use modnet_net::{Network, Votes};

use crate::art;
use crate::browse::Mark;
use crate::dialogs;
use crate::images::Images;
use crate::jobs;
use crate::lang::tr;
use crate::task::Task;
use crate::theme::{self, icon, pal};
use crate::widgets::{self, Btn};

const WIDTH: f32 = 680.0;

pub enum Choice {
    Close,
    Install(Option<RemoteFile>),
    /// Zapisz na później albo usuń z zapisanych.
    Save,
    /// Nie pokazuj więcej modów tego wydawcy.
    Hide(String),
}

type Loaded = (Details, Vec<RemoteFile>);

/// Skąd brać oceny graczy.
#[derive(Clone)]
pub struct Community {
    pub network: Arc<Network>,
    pub game: String,
    /// Wersja gry tego użytkownika.
    pub build: Option<String>,
}

impl Community {
    /// Wysyła głos, jeśli jest, i czyta oceny.
    fn votes(&self, id: &str, vote: Option<bool>) -> Result<Votes, String> {
        let build = self.build.as_deref();
        if let Some(works) = vote {
            let sent = self.network.vote(&self.game, id, build, works);
            sent.map_err(|e| e.to_string())?;
        }
        let votes = self.network.votes(&self.game, id, build);
        votes.map_err(|e| e.to_string())
    }
}

pub struct ModDetails {
    pub entry: Entry,
    /// `None`, gdy sieć NotVanilla jest wyłączona.
    community: Option<Community>,
    votes: Option<Result<Votes, String>>,
    votes_task: Option<Task<Result<Votes, String>>>,
    task: Option<Task<Result<Loaded, String>>>,
    loaded: Option<Loaded>,
    error: Option<String>,
    picture: usize,
}

impl ModDetails {
    pub fn open(
        ctx: &Context,
        catalog: Arc<dyn Catalog>,
        entry: Entry,
        community: Option<Community>,
    ) -> Self {
        let wanted = entry.clone();
        let task = Task::spawn(ctx, move || {
            let details = catalog.details(&wanted).map_err(|e| e.to_string())?;
            let files = catalog.files(&wanted).map_err(|e| e.to_string())?;
            Ok((details, jobs::usable(files)))
        });
        let mut details = Self {
            entry,
            community,
            votes: None,
            votes_task: None,
            task: Some(task),
            loaded: None,
            error: None,
            picture: 0,
        };
        details.ask_votes(ctx, None);
        details
    }

    fn ask_votes(&mut self, ctx: &Context, vote: Option<bool>) {
        if let Some(community) = self.community.clone() {
            let id = self.entry.id.clone();
            let task = Task::spawn(ctx, move || community.votes(&id, vote));
            self.votes_task = Some(task);
        }
    }

    pub fn is_busy(&self) -> bool {
        self.task.is_some() || self.votes_task.is_some()
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        mut images: Option<&mut Images>,
        mark: &Mark,
        saved: bool,
    ) -> Option<Choice> {
        if let Some(result) = self.votes_task.as_ref().and_then(Task::poll) {
            self.votes_task = None;
            self.votes = result;
        }
        let mut vote = None;
        if let Some(result) = self.task.as_ref().and_then(Task::poll) {
            self.task = None;
            match result.unwrap_or_else(|| Err("wewnętrzny błąd programu".into())) {
                Ok(loaded) => self.loaded = Some(loaded),
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(images) = images.as_deref_mut() {
            images.receive(ctx);
        }
        let response = dialogs::modal(ctx, "szczegoly").show(ctx, |ui| {
            ui.set_width(WIDTH.min(ctx.content_rect().width() - 100.0));
            let mut choice = None;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close = Btn::ghost("Zamknij").icon(icon::CLOSE).small().icon_only();
                    if ui.add(close).clicked() {
                        choice = Some(Choice::Close);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = egui::RichText::new(&self.entry.name).heading();
                        ui.add(Label::new(title).truncate());
                    });
                });
            });
            let limit = (ctx.content_rect().height() - 230.0).max(180.0);
            ScrollArea::vertical().max_height(limit).show(ui, |ui| {
                self.gallery(ui, images);
                self.facts(ui);
                let installed = matches!(mark, Mark::Installed | Mark::Update(_));
                vote = self.show_votes(ui, installed);
                if let Some(file) = self.contents(ui, mark) {
                    choice = Some(Choice::Install(Some(file)));
                }
            });
            ui.add_space(10.0);
            let footer = dialogs::footer(ui, |ui| self.footer(ui, mark, saved));
            footer.or(choice)
        });
        if vote.is_some() {
            self.ask_votes(ctx, vote);
        }
        let closed = response.should_close().then_some(Choice::Close);
        response.inner.or(closed)
    }

    fn gallery(&mut self, ui: &mut Ui, images: Option<&mut Images>) {
        let mut urls: Vec<&str> = self
            .loaded
            .iter()
            .flat_map(|(details, _)| details.images.iter().map(String::as_str))
            .collect();
        if urls.is_empty() {
            urls.extend(self.entry.thumbnail.as_deref());
        }
        let width = ui.available_width();
        // Bez obrazów wystarczy wąski pasek, żeby opis był widoczny od razu.
        let height = if urls.is_empty() { 110.0 } else { width * 0.5 };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let picture = self.picture.min(urls.len().saturating_sub(1));
        let texture = match (images, urls.get(picture)) {
            (Some(images), Some(url)) => images.get(url),
            _ => None,
        };
        match texture {
            Some(texture) => widgets::cover(ui, texture, rect, theme::RADIUS, 0.5),
            None => {
                let cover = art::placeholder(ui.ctx(), &self.entry.id);
                widgets::cover(ui, &cover, rect, theme::RADIUS, 0.5);
                widgets::initial(ui, rect, &self.entry.name);
            }
        }
        if urls.len() < 2 {
            return;
        }
        let row = egui::Rect::from_min_max(rect.left_bottom() - vec2(0.0, 46.0), rect.max);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row.shrink2(vec2(10.0, 8.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        let last = urls.len() - 1;
        egui::Frame::new()
            .fill(theme::pal().background.gamma_multiply(0.82))
            .corner_radius(8)
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let button = |text, glyph| Btn::ghost(text).icon(glyph).small().icon_only();
                if ui.add(button("Następny obraz", icon::NEXT)).clicked() {
                    self.picture = if picture == last { 0 } else { picture + 1 };
                }
                ui.label(theme::bold(format!("{} / {}", picture + 1, last + 1), 13.5));
                if ui.add(button("Poprzedni obraz", icon::PREVIOUS)).clicked() {
                    self.picture = if picture == 0 { last } else { picture - 1 };
                }
            });
    }

    fn facts(&self, ui: &mut Ui) {
        let entry = &self.entry;
        let mut facts = Vec::new();
        if !entry.author.is_empty() {
            facts.push(tr(&format!("Autor: {}", entry.author)).into_owned());
        }
        if let Some(version) = &entry.version {
            facts.push(tr(&format!("wersja {version}")).into_owned());
        }
        if entry.updated > 0 {
            facts.push(widgets::ago(entry.updated));
        }
        if let Some((details, _)) = &self.loaded {
            if let Some(downloads) = details.downloads {
                facts.push(tr(&format!("pobrania: {downloads}")).into_owned());
            }
            if !details.license.is_empty() {
                facts.push(tr(&format!("licencja: {}", details.license)).into_owned());
            }
        }
        ui.add(Label::new(theme::weak(facts.join("  ·  "))).wrap());
        if let Some(publisher) = &entry.publisher {
            let text = format!(
                "Opublikował {}. Nazwę autora każdy może wpisać dowolną, a pliku nikt nie \
                 sprawdzał.",
                modnet_net::short_npub(publisher)
            );
            widgets::strip(ui, icon::WARNING, theme::pal().warn, &text);
        }
    }

    /// Oceny „działa / nie działa”; zwraca głos oddany teraz.
    fn show_votes(&self, ui: &mut Ui, installed: bool) -> Option<bool> {
        self.community.as_ref()?;
        let mut vote = None;
        theme::card()
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let votes = match &self.votes {
                    Some(Ok(votes)) => *votes,
                    Some(Err(_)) if self.votes_task.is_none() => {
                        widgets::note(ui, "Nie udało się odczytać ocen graczy.");
                        return;
                    }
                    _ => Votes::default(),
                };
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(theme::bold("Oceny graczy", 15.0));
                    for (works, count, label, glyph, color) in [
                        (true, votes.works, "Działa", icon::WORKS, pal().success),
                        (
                            false,
                            votes.broken,
                            "Nie działa",
                            icon::BROKEN,
                            pal().danger,
                        ),
                    ] {
                        let text = format!("{label}: {count}");
                        if !installed {
                            widgets::icon(ui, glyph, 16.0, color);
                            ui.label(theme::bold(text, 14.5));
                            continue;
                        }
                        let button = if votes.mine == Some(works) {
                            Btn::primary(&text)
                        } else {
                            Btn::secondary(&text)
                        };
                        let button = button.icon(glyph).small();
                        if ui.add_enabled(self.votes_task.is_none(), button).clicked() {
                            vote = Some(works);
                        }
                    }
                    if self.votes_task.is_some() {
                        ui.add(egui::Spinner::new().size(16.0).color(pal().weak));
                    }
                });
                if votes.works_here + votes.broken_here > 0 {
                    let text = format!(
                        "Z Twoją wersją gry działa: {}, nie działa: {}",
                        votes.works_here, votes.broken_here
                    );
                    widgets::note(ui, &text);
                }
                let text = if installed {
                    "Twój głos jest publiczny i podpisany kluczem wydawcy."
                } else {
                    "Zagłosujesz, gdy zainstalujesz ten mod."
                };
                ui.label(theme::weak(text).small());
            });
        vote
    }

    /// Opis i lista plików; zwraca plik wybrany przez użytkownika.
    fn contents(&self, ui: &mut Ui, mark: &Mark) -> Option<RemoteFile> {
        if let Some(error) = &self.error {
            widgets::strip(ui, icon::ERROR, theme::pal().danger, error);
            return None;
        }
        let Some((details, files)) = &self.loaded else {
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                ui.add(egui::Spinner::new().size(22.0).color(theme::pal().weak));
            });
            return None;
        };
        ui.add_space(4.0);
        if details.description.is_empty() {
            ui.label(theme::weak("Autor nie dodał opisu."));
        } else {
            ui.add(Label::new(&details.description).wrap().selectable(true));
        }
        ui.add_space(6.0);
        let mut chosen = None;
        match files.as_slice() {
            [] => {
                ui.label(theme::weak(
                    "Ten mod nie ma pliku, który da się zainstalować.",
                ));
            }
            [file] => {
                let text = format!("Plik: {} ({})", file.name, dialogs::size(file.size));
                ui.add(Label::new(theme::weak(text).small()).wrap());
            }
            files => {
                ui.label(theme::bold("Pliki", 16.0));
                let free = matches!(mark, Mark::Available | Mark::Installed | Mark::Update(_));
                for file in files {
                    if dialogs::file_row(ui, file, free) {
                        chosen = Some(file.clone());
                    }
                }
            }
        }
        chosen
    }

    fn footer(&self, ui: &mut Ui, mark: &Mark, saved: bool) -> Option<Choice> {
        let mut choice = None;
        let single = match &self.loaded {
            Some((_, files)) => files.len() == 1,
            None => false,
        };
        match mark {
            Mark::Available | Mark::Update(_) => {
                let button = match mark {
                    Mark::Update(_) => Btn::primary("Zaktualizuj").icon(icon::UPDATE),
                    _ => Btn::primary("Zainstaluj").icon(icon::DOWNLOAD),
                };
                let button = button.label(format!("Zainstaluj: {}", self.entry.name));
                if single && ui.add(button).clicked() {
                    choice = Some(Choice::Install(None));
                }
            }
            _ => {}
        }
        if !self.entry.page_url.is_empty()
            && ui.add(Btn::ghost("Strona moda").icon(icon::OPEN)).clicked()
        {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(&self.entry.page_url));
        }
        let label = if saved {
            "Usuń z zapisanych"
        } else {
            "Zapisz na później"
        };
        if ui.add(Btn::ghost(label).icon(icon::SAVED)).clicked() {
            choice = Some(Choice::Save);
        }
        if let Some(publisher) = &self.entry.publisher
            && ui
                .add(Btn::remove("Ukryj wydawcę").icon(icon::BLOCK))
                .clicked()
        {
            choice = Some(Choice::Hide(publisher.clone()));
        }
        // Napis zajmuje resztę wiersza, więc musi być ostatni.
        mark.show(ui);
        choice
    }
}
