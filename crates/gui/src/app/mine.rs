//! Zakładka z zainstalowanymi modami: zestawy, stan, lista albo kafelki.

use std::collections::BTreeMap;

use egui::{
    Align, Color32, Context, Label, Layout, Rect, RichText, ScrollArea, Sense, Stroke,
    TextureHandle, Ui, UiBuilder, vec2,
};
use modnet_core::addon::is_addon;

use super::screens::BOTTOM_SPACE;
use super::tools::Tool;
use super::{App, SetName};
use crate::art;
use crate::dialogs;
use crate::jobs::{self, Game, Job, Outcome, SetChange};
use crate::lang::{tr, tr_join};
use crate::theme::{self, icon, pal};
use crate::widgets::{self, Btn};

const TILE_WIDTH: f32 = 230.0;
const TILE_GAP: f32 = 14.0;

impl App {
    pub(super) fn mine_tab(&mut self, ui: &mut Ui, game: &Game) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.play_button(ui, game, false);
                self.mode_button(ui, false);
                self.mode_label(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let name = RichText::new(&game.profile.name).font(theme::title(40.0));
                    ui.add(Label::new(name).truncate());
                });
            });
        });
        ui.add_space(4.0);
        self.toolbar(ui, game);
        self.sets(ui);
        ui.add_space(4.0);
        ScrollArea::vertical()
            .id_salt("moje mody")
            .auto_shrink(false)
            .show(ui, |ui| {
                self.status_card(ui, game, false);
                self.warnings(ui, game);
                self.drift_card(ui);
                self.local_card(ui);
                self.mod_list(ui, game);
                ui.add_space(BOTTOM_SPACE);
            });
    }

    fn toolbar(&mut self, ui: &mut Ui, game: &Game) {
        let idle = !self.is_working();
        let has_mods = self.view.as_ref().is_some_and(|v| !v.state.mods.is_empty());
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                let title = tr("Archiwum z modem").into_owned();
                let button = Btn::primary("Dodaj mod z pliku").icon(icon::PLUS);
                if ui.add(button).clicked() {
                    self.job = Some(Job::spawn(
                        ui.ctx(),
                        "Czekam na wybór pliku",
                        false,
                        move || {
                            let dialog = rfd::FileDialog::new()
                                .set_title(title)
                                .add_filter("Archiwa", &["zip", "ZIP", "7z", "7Z", "rar", "RAR"]);
                            Ok::<_, String>(Outcome::PickedMod(dialog.pick_file()))
                        },
                    ));
                }
                let title = tr("Folder z rozpakowanym modem").into_owned();
                let button = Btn::secondary("Dodaj z folderu").icon(icon::FOLDER);
                if ui.add(button).clicked() {
                    self.job = Some(Job::spawn(
                        ui.ctx(),
                        "Czekam na wybór folderu",
                        false,
                        move || {
                            let dialog = rfd::FileDialog::new().set_title(title);
                            Ok::<_, String>(Outcome::PickedMod(dialog.pick_folder()))
                        },
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if game.manual && ui.add(Btn::ghost("Usuń z listy")).clicked() {
                        self.forget_game();
                    }
                    let button = Btn::ghost("Aktualizacje").icon(icon::UPDATE);
                    if has_mods && self.browse.is_some() && ui.add(button).clicked() {
                        self.check_updates(ui.ctx());
                    }
                    let button = Btn::ghost("Sprawdź pliki").icon(icon::SHIELD);
                    if has_mods && ui.add(button).clicked() {
                        self.notice = None;
                        self.run(ui.ctx(), "Sprawdzam pliki", false, jobs::check);
                    }
                });
            });
        });
    }

    /// Zestawy modów przełączane jednym kliknięciem.
    fn sets(&mut self, ui: &mut Ui) {
        let Some(view) = self.view.as_ref().filter(|v| !v.state.mods.is_empty()) else {
            return;
        };
        let state = &view.state;
        let idle = !self.is_working();
        let changed = state.active_set_changed();
        let mut change = None;
        let (mut naming, mut removing) = (None, None);
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let row = Layout::left_to_right(Align::Center);
                ui.allocate_ui_with_layout(vec2(60.0, 30.0), row, |ui| {
                    ui.label(theme::bold("Zestawy", 15.0));
                });
                for (name, mods) in &state.sets {
                    let active = state.active_set.as_ref() == Some(name);
                    let working = active && state.enabled && !changed;
                    let button = if working {
                        Btn::primary(name).icon(icon::CHECK)
                    } else {
                        Btn::secondary(name)
                    };
                    let button = button.label(format!("Użyj zestawu: {name}")).small();
                    let hint = if active && changed {
                        "Włączone są teraz inne mody niż w zestawie. Kliknij, aby do niego wrócić."
                            .to_owned()
                    } else {
                        format!("Włączone mody: {}", mods.len())
                    };
                    if ui.add(button).on_hover_text(tr(&hint)).clicked() && !working {
                        change = Some(SetChange::Use(name.clone()));
                    }
                }
                let button = Btn::primary("Zapisz zmiany").small();
                let hint = "Zapamiętuje w tym zestawie włączone teraz mody";
                if changed && ui.add(button).on_hover_text(tr(hint)).clicked() {
                    change = Some(SetChange::Save);
                }
                let button = Btn::ghost("Nowy zestaw").icon(icon::PLUS).small();
                let hint = "Zapamiętuje włączone teraz mody pod wybraną nazwą";
                if ui.add(button).on_hover_text(tr(hint)).clicked() {
                    naming = Some(SetName {
                        old: None,
                        text: String::new(),
                    });
                }
                if let Some(name) = &state.active_set {
                    if ui.add(Btn::ghost("Zmień nazwę").small()).clicked() {
                        naming = Some(SetName {
                            old: Some(name.clone()),
                            text: name.clone(),
                        });
                    }
                    if ui.add(Btn::remove("Usuń zestaw").small()).clicked() {
                        removing = Some(name.clone());
                    }
                }
            });
        });
        if naming.is_some() {
            self.naming = naming;
        }
        if removing.is_some() {
            self.removing_set = removing;
        }
        if let Some(change) = change {
            self.change_set(ui.ctx(), change);
        }
    }

    /// Okna zestawów. Zwraca `true`, gdy któreś jest otwarte.
    pub(super) fn set_dialogs(&mut self, ctx: &Context) -> bool {
        if let Some(naming) = &mut self.naming {
            match dialogs::ask_name(ctx, naming.old.is_none(), &mut naming.text) {
                Some(true) => {
                    if let Some(SetName { old, text }) = self.naming.take() {
                        let change = match old {
                            Some(old) => SetChange::Rename(old, text),
                            None => SetChange::Create(text),
                        };
                        self.change_set(ctx, change);
                    }
                }
                Some(false) => self.naming = None,
                None => {}
            }
            return true;
        }
        let Some(name) = self.removing_set.clone() else {
            return false;
        };
        let text = format!("Zniknie tylko zestaw {name}. Mody zostaną takie, jakie są.");
        if let Some(sure) = dialogs::ask(ctx, "Usunąć zestaw?", &text, "Usuń z listy") {
            self.removing_set = None;
            if sure {
                self.change_set(ctx, SetChange::Delete(name));
            }
        }
        true
    }

    /// Nazwy dodatków, których brakuje włączonym modom.
    fn missing_addons<'a>(&self, game: &'a Game) -> Vec<&'a str> {
        let missing = self.view.iter().flat_map(|view| &view.missing);
        let known = missing.filter_map(|id| game.profile.addon(id));
        known.map(|addon| addon.name.as_str()).collect()
    }

    /// Ryzyko w grze online i kod, którego NotVanilla nie kontroluje.
    fn warnings(&self, ui: &mut Ui, game: &Game) {
        let Some(view) = &self.view else {
            return;
        };
        let enabled = view.state.enabled;
        if view.state.mods.is_empty() && enabled {
            return;
        }
        if let (true, Some(warning)) = (enabled, &game.profile.online_warning) {
            // Część po kropce to polecenie dla terminala; tu jest przycisk na banerze.
            let warning = warning.split(" Przed grą online").next().unwrap_or(warning);
            widgets::strip(ui, icon::WARNING, pal().warn, warning);
        }
        if !view.unmanaged.is_empty() {
            let title = if enabled {
                "Kod spoza NotVanilla, którego przełącznik nie wyłączy"
            } else {
                "Przed grą online usuń ręcznie kod spoza NotVanilla"
            };
            theme::card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                dialogs::list(
                    ui,
                    &format!("{title}: {}", view.unmanaged.len()),
                    pal().warn,
                    !enabled,
                    view.unmanaged.iter().map(|p| p.to_string()),
                );
            });
        }
    }

    fn drift_card(&mut self, ui: &mut Ui) {
        if self.drifted.is_empty() {
            return;
        }
        let idle = !self.is_working();
        let mut repair = false;
        theme::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            dialogs::list(
                ui,
                &format!("Pliki inne niż po instalacji: {}", self.drifted.len()),
                pal().warn,
                true,
                self.drifted
                    .iter()
                    .map(|f| format!("{}: {}", tr(&f.drift.to_string()), f.path)),
            );
            widgets::note(
                ui,
                "Naprawa odtworzy brakujące i cofnięte pliki. Twoje zmiany zostaną.",
            );
            let button = Btn::primary("Napraw").icon(icon::REPAIR).small();
            repair = ui.add_enabled(idle, button).clicked();
        });
        if repair {
            self.run(ui.ctx(), "Naprawiam pliki", true, jobs::repair);
        }
    }

    /// Mody, które użytkownik pobrał już wcześniej w przeglądarce.
    fn local_card(&mut self, ui: &mut Ui) {
        if self.local.is_empty() {
            return;
        }
        let idle = !self.is_working();
        let mut chosen = None;
        section(ui, "Gotowe do dodania z folderu pobranych");
        for (index, path) in self.local.iter().enumerate() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let cover = art::placeholder(ui.ctx(), &name);
            mod_row(ui, &cover, Some(&name), &name, None, |ui| {
                let button = Btn::secondary("Dodaj").icon(icon::PLUS).small();
                if ui.add_enabled(idle, button).clicked() {
                    chosen = Some(index);
                }
            });
        }
        if let Some(index) = chosen {
            let path = self.local.remove(index);
            self.queue.push_back(super::Queued::File(path.into()));
        }
    }

    /// Najważniejsza rzecz, którą trzeba wiedzieć o modach, i przycisk, który ją załatwia.
    /// `always` pokazuje kartę także wtedy, gdy nie ma modów albo są wyłączone.
    pub(super) fn status_card(&mut self, ui: &mut Ui, game: &Game, always: bool) {
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let quiet = if !view.state.enabled {
            Some((
                "Gra działa na oryginalnych plikach",
                "Włącz mody, gdy skończysz grać online.",
            ))
        } else if view.state.mods.is_empty() {
            Some((
                "Ta gra nie ma jeszcze modów",
                "Znajdź je w wyszukiwarce albo przeciągnij plik z modem na to okno.",
            ))
        } else {
            None
        };
        if let Some((title, text)) = quiet {
            if always {
                let status = Status {
                    glyph: icon::MOD,
                    color: pal().info,
                    title,
                    text: tr(text).into_owned(),
                    button: None,
                };
                status.show(ui, true);
            }
            return;
        }
        let missing = self.missing_addons(game);
        let updates = self.updates.len();
        let addons = view.state.mods.keys().filter(|id| is_addon(id)).count();
        let status = if let Some(hunt) = &view.state.hunt {
            Status {
                glyph: icon::HUNT,
                color: pal().info,
                title: "Trwa szukanie winnego moda",
                text: tr_join([
                    format!("Próba {}", hunt.round),
                    "część modów jest na razie wyłączona".into(),
                ]),
                button: Some(("Wróć do szukania", icon::HUNT, Solution::Tool(Tool::Hunt))),
            }
        } else if !missing.is_empty() {
            Status {
                glyph: icon::WARNING,
                color: pal().warn,
                title: "Część modów nie zadziała",
                text: tr(&format!("Brakuje dodatków: {}", missing.join(", "))).into_owned(),
                button: Some(("Pobierz brakujące", icon::DOWNLOAD, Solution::Addons)),
            }
        } else if let Some(outdated) = view.outdated.as_ref().filter(|names| !names.is_empty()) {
            Status {
                glyph: icon::WARNING,
                color: pal().warn,
                title: "Gra się zaktualizowała, więc sprawdź mody",
                text: outdated.join(", "),
                button: Some(("Co zrobić", icon::DIAGNOSE, Solution::Tool(Tool::Diagnosis))),
            }
        } else if updates > 0 {
            let names = self.updates.iter().filter_map(|update| {
                let entry = view.state.mods.get(&update.id)?;
                Some(entry.name.as_str())
            });
            Status {
                glyph: icon::UPDATE,
                color: pal().info,
                title: "Są nowsze wersje",
                text: names.collect::<Vec<_>>().join(", "),
                button: (updates > 1).then_some((
                    "Zaktualizuj wszystkie",
                    icon::UPDATE,
                    Solution::UpdateAll,
                )),
            }
        } else {
            let text = if self.update_scan.is_some() {
                tr("Sprawdzam, czy są nowsze wersje").into_owned()
            } else {
                let mods = view.state.mods.len() - addons;
                tr_join([format!("Mody: {mods}"), format!("dodatki: {addons}")])
            };
            Status {
                glyph: icon::SUCCESS,
                color: pal().success,
                title: "Modom niczego nie brakuje",
                text,
                button: None,
            }
        };
        let Some(solution) = status.show(ui, !self.is_working()) else {
            return;
        };
        match solution {
            Solution::Addons => self.complete(ui.ctx(), jobs::Extras::default()),
            Solution::UpdateAll => self.row_action(ui.ctx(), RowAction::UpdateAll),
            Solution::Tool(tool) => self.open_tool(tool),
        }
    }

    fn mod_list(&mut self, ui: &mut Ui, game: &Game) {
        let Some(view) = &self.view else {
            return;
        };
        if view.state.mods.is_empty() {
            let text = if game.profile.layout.is_some() {
                "Przeciągnij na to okno folder albo plik ZIP, 7z lub RAR z modem."
            } else {
                "Przeciągnij na to okno paczkę z modem. W tej grze działają na razie tylko \
                 paczki z plikiem mod.toml."
            };
            widgets::empty_state(ui, icon::MOD, "Nie masz jeszcze modów", text);
            return;
        }
        self.list_controls(ui);
        let (newest, tiles) = (self.settings.newest_first, self.settings.tiles);
        let rows = self.rows(ui.ctx());
        let filter = self.filter.trim().to_lowercase();
        let mut rows: Vec<Row> = rows
            .into_iter()
            .filter(|row| row.name.to_lowercase().contains(&filter))
            .collect();
        rows.sort_by_cached_key(|row| {
            let age = std::cmp::Reverse(if newest { row.installed_at } else { 0 });
            (age, row.name.to_lowercase())
        });
        if rows.is_empty() {
            widgets::note(ui, "Żaden zainstalowany mod nie pasuje do filtra.");
        }
        // Użytkownika interesują jego mody; to, co zainstalowało się przy okazji, jest niżej.
        let (addons, mods): (Vec<Row>, Vec<Row>) =
            rows.into_iter().partition(|row| is_addon(&row.id));
        let idle = !self.is_working();
        let mut action = None;
        for (index, group) in [mods, addons].into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            if index == 1 {
                section(ui, "Dodatki potrzebne modom");
            }
            if tiles {
                let space = ui.available_width() + TILE_GAP;
                let columns = ((space / (TILE_WIDTH + TILE_GAP)) as usize).max(1);
                let width = space / columns as f32 - TILE_GAP;
                for line in group.chunks(columns) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = TILE_GAP;
                        for row in line {
                            action = action.take().or(tile(ui, row, width, idle));
                        }
                    });
                    ui.add_space(TILE_GAP - 8.0);
                }
                continue;
            }
            for row in &group {
                let initial = row.is_placeholder.then_some(row.name.as_str());
                mod_row(
                    ui,
                    &row.picture,
                    initial,
                    &row.name,
                    Some(&row.info),
                    |ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            action = action.take().or(row_buttons(ui, row, false, true));
                        });
                    },
                );
            }
        }
        if let Some(action) = action {
            self.row_action(ui.ctx(), action);
        }
    }

    /// Nagłówek listy: filtr, kolejność i wygląd.
    fn list_controls(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        let many = self.view.as_ref().map_or(0, |view| view.state.mods.len()) >= FILTER_FROM;
        let mut changed = false;
        let row = Layout::left_to_right(Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), row, |ui| {
            ui.label(RichText::new(tr("Zainstalowane")).font(theme::title(24.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Układ od prawej do lewej, więc opcje też są odwrócone.
                let options = [
                    (true, icon::TILES, "Pokaż kafelki"),
                    (false, icon::LIST, "Pokaż listę"),
                ];
                let chosen = widgets::icon_choice(ui, self.settings.tiles, &options);
                if let Some(tiles) = chosen {
                    self.settings.tiles = tiles;
                    changed = true;
                }
                ui.add_space(6.0);
                let options = [(false, "Nazwa"), (true, "Ostatnio dodane")];
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let newest = self.settings.newest_first;
                    let space = ui.available_width() - if many { 490.0 } else { 220.0 };
                    ui.add_space(space.max(0.0));
                    if many {
                        let hint = "Szukaj na liście";
                        widgets::search(ui, "Filtr modów", hint, &mut self.filter, 220.0);
                    }
                    if let Some(newest) = widgets::segmented(ui, newest, &options) {
                        self.settings.newest_first = newest;
                        changed = true;
                    }
                });
            });
        });
        if changed {
            self.save_settings();
        }
    }

    /// Dane wszystkich zainstalowanych modów, gotowe do pokazania.
    pub(super) fn rows(&mut self, ctx: &Context) -> Vec<Row> {
        let Some(view) = &self.view else {
            return Vec::new();
        };
        let state = &view.state;
        let mut files: BTreeMap<&str, usize> = BTreeMap::new();
        for layer in state.files.values().flat_map(|record| &record.layers) {
            *files.entry(&layer.mod_id).or_default() += 1;
        }
        let mut rows = Vec::new();
        for (id, entry) in &state.mods {
            let update = self.updates.iter().find(|update| update.id == *id);
            let queued = update.is_some_and(|u| self.queued_keys().any(|key| key == u.entry.key));
            let covered = entry.enabled && jobs::is_covered(state, id);
            let count = files.get(id.as_str()).copied().unwrap_or(0);
            let mut info = vec![if entry.version == semver::Version::new(0, 0, 0) {
                "Wersja nieznana".to_owned()
            } else {
                format!("Wersja {}", entry.version)
            }];
            info.push(format!("pliki: {count}"));
            if let Some(update) = update {
                info.push(format!("dostępna {}", update.version));
            }
            if let Some(publisher) = &entry.origin {
                info.push(format!("od {}", modnet_net::short_npub(publisher)));
            }
            if !entry.enabled {
                info.push("wyłączony".into());
            }
            let users: Vec<&str> = state
                .mods
                .values()
                .filter(|other| is_addon(id) && other.requires.contains_key(id))
                .map(|other| other.name.as_str())
                .collect();
            if !users.is_empty() {
                info.push(format!("potrzebuje go: {}", users.join(", ")));
            }
            if covered {
                info.push("część plików przykrywa inny mod".into());
            }
            let picture = self.thumbnails.as_ref().map(|dir| dir.join(id));
            let picture = self.art.get(ctx, picture.as_deref());
            let picture = picture.map(|p| p.texture.clone());
            rows.push(Row {
                id: id.clone(),
                name: entry.name.clone(),
                info: tr_join(info),
                is_placeholder: picture.is_none(),
                picture: picture.unwrap_or_else(|| art::placeholder(ctx, id)),
                enabled: entry.enabled,
                installed_at: entry.installed_at,
                covered,
                editable: view.configs.iter().any(|file| file.mod_id == *id),
                update: update.map(|update| update.entry.clone()),
                queued,
            });
        }
        rows
    }

    pub(super) fn row_action(&mut self, ctx: &Context, action: RowAction) {
        let installed = |app: &Self, id: &str| {
            let view = app.view.as_ref()?;
            let entry = view.state.mods.get(id)?;
            Some((entry.name.clone(), entry.enabled))
        };
        match action {
            RowAction::UpdateAll => {
                for update in self.updates.clone() {
                    self.enqueue(update.entry, None);
                }
            }
            RowAction::Update(entry) => self.enqueue(*entry, None),
            RowAction::Edit(id) => self.edit_mod(id),
            RowAction::Remove(id) => {
                self.removing = installed(self, &id).map(|(name, _)| (id, name));
            }
            RowAction::Toggle(id) => {
                if let Some((name, enabled)) = installed(self, &id) {
                    self.run(ctx, "Przełączam mod", true, move |game| {
                        jobs::set_mod_enabled(game, &id, &name, !enabled)
                    });
                }
            }
            RowAction::Raise(id) => {
                if let Some((name, _)) = installed(self, &id) {
                    self.run(ctx, "Zmieniam kolejność", true, move |game| {
                        jobs::raise(game, &id, &name)
                    });
                }
            }
        }
    }
}

/// Od tylu modów lista ma filtr.
const FILTER_FROM: usize = 6;

/// Działanie wybrane w wierszu zainstalowanego moda.
pub(super) enum RowAction {
    /// Otwiera ustawienia moda.
    Edit(String),
    Toggle(String),
    Remove(String),
    Raise(String),
    Update(Box<modnet_catalog::Entry>),
    UpdateAll,
}

pub(super) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(tr(title)).font(theme::title(24.0)));
}

/// Wiersz listy: obrazek, nazwa z opisem i przyciski po prawej.
/// `initial` to nazwa, której pierwsza litera trafia na okładkę zastępczą.
pub(super) fn mod_row(
    ui: &mut Ui,
    picture: &TextureHandle,
    initial: Option<&str>,
    name: &str,
    info: Option<&str>,
    button: impl FnOnce(&mut Ui),
) -> Rect {
    theme::card()
        .inner_margin(egui::Margin::symmetric(10, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(82.0, 48.0), Sense::hover());
                widgets::cover(ui, picture, rect, 3, 0.5);
                if let Some(name) = initial {
                    widgets::initial(ui, rect, name);
                }
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    button(ui);
                    ui.add_space(8.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(if info.is_some() { 4.0 } else { 14.0 });
                        ui.add(Label::new(theme::bold(name, 16.0)).truncate())
                            .on_hover_text(name);
                        if let Some(info) = info {
                            ui.add(Label::new(theme::weak(info).small()).truncate());
                        }
                    });
                });
            });
        })
        .response
        .rect
}

/// Zainstalowany mod na liście.
pub(super) struct Row {
    pub id: String,
    pub name: String,
    pub info: String,
    pub picture: TextureHandle,
    pub is_placeholder: bool,
    /// Mod ma plik ustawień.
    pub editable: bool,
    pub enabled: bool,
    installed_at: u64,
    covered: bool,
    update: Option<modnet_catalog::Entry>,
    queued: bool,
}

/// Przyciski moda, od prawej do lewej. `edit` dodaje przejście do ustawień.
pub(super) fn row_buttons(ui: &mut Ui, row: &Row, compact: bool, edit: bool) -> Option<RowAction> {
    let mut action = None;
    let verb = if row.enabled { "Wyłącz" } else { "Włącz" };
    let label = format!("{verb} mod: {}", row.name);
    if widgets::switch(ui, row.enabled, &label).clicked() {
        action = Some(RowAction::Toggle(row.id.clone()));
    }
    let button = Btn::remove("Usuń").icon(icon::TRASH).small();
    let button = if compact { button.icon_only() } else { button };
    if ui.add(button).clicked() {
        action = Some(RowAction::Remove(row.id.clone()));
    }
    let button = Btn::ghost("Edytuj")
        .label(format!("Edytuj: {}", row.name))
        .icon(icon::SLIDERS)
        .small();
    let button = if compact { button.icon_only() } else { button };
    if edit && row.editable && ui.add(button).clicked() {
        action = Some(RowAction::Edit(row.id.clone()));
    }
    let button = Btn::ghost("Daj pierwszeństwo")
        .label(format!("Daj pierwszeństwo: {}", row.name))
        .icon(icon::RAISE)
        .small()
        .icon_only();
    if row.covered && ui.add(button).clicked() {
        action = Some(RowAction::Raise(row.id.clone()));
    }
    let button = Btn::primary("Zaktualizuj").icon(icon::UPDATE).small();
    let button = if compact { button.icon_only() } else { button };
    if let Some(entry) = &row.update
        && ui.add_enabled(!row.queued, button).clicked()
    {
        action = Some(RowAction::Update(Box::new(entry.clone())));
    }
    action
}

/// Kafelek z dużym obrazkiem moda.
fn tile(ui: &mut Ui, row: &Row, width: f32, idle: bool) -> Option<RowAction> {
    let picture_height = (width * 9.0 / 16.0).round();
    let (rect, _) = ui.allocate_exact_size(vec2(width, picture_height + 98.0), Sense::hover());
    let radius = f32::from(theme::RADIUS);
    let fill = pal().surface.gamma_multiply(0.88);
    ui.painter().rect_filled(rect, radius, fill);
    let picture = Rect::from_min_size(rect.min, vec2(width, picture_height));
    let corners = widgets::top_corners();
    widgets::cover(ui, &row.picture, picture, corners, 0.5);
    if row.is_placeholder {
        widgets::initial(ui, picture, &row.name);
    }
    if !row.enabled {
        let shade = pal().background.gamma_multiply(0.6);
        ui.painter().rect_filled(picture, corners, shade);
    }
    let border = Stroke::new(1.0, pal().border);
    ui.painter()
        .rect_stroke(rect, radius, border, egui::StrokeKind::Inside);
    let body = Rect::from_min_max(picture.left_bottom(), rect.max).shrink2(vec2(12.0, 9.0));
    let builder = UiBuilder::new()
        .id_salt(&row.id)
        .max_rect(body)
        .layout(Layout::top_down(Align::Min));
    // Osobny `Ui` nie przesuwa kursora, więc odstęp między kafelkami zostaje.
    let mut child = ui.new_child(builder);
    let ui = &mut child;
    let mut action = None;
    ui.spacing_mut().item_spacing.y = 2.0;
    let name = RichText::new(&row.name)
        .font(theme::semibold(15.5))
        .color(pal().text);
    ui.add(Label::new(name).truncate()).on_hover_text(&row.name);
    let info = RichText::new(&row.info).color(pal().weak).small();
    ui.add(Label::new(info).truncate()).on_hover_text(&row.info);
    ui.add_enabled_ui(idle, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            action = row_buttons(ui, row, true, true);
        });
    });
    action
}

/// Co załatwia przycisk na karcie stanu.
enum Solution {
    Addons,
    UpdateAll,
    Tool(Tool),
}

struct Status {
    glyph: &'static str,
    color: Color32,
    title: &'static str,
    text: String,
    button: Option<(&'static str, &'static str, Solution)>,
}

impl Status {
    /// Zwraca rozwiązanie wybrane przez użytkownika.
    fn show(self, ui: &mut Ui, idle: bool) -> Option<Solution> {
        let mut clicked = false;
        egui::Frame::new()
            .fill(pal().surface.gamma_multiply(0.88))
            .stroke(Stroke::new(1.0, self.color.gamma_multiply(0.45)))
            .corner_radius(theme::RADIUS)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(40.0);
                    widgets::icon(ui, self.glyph, 24.0, self.color);
                    ui.add_space(4.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((label, glyph, _)) = &self.button {
                            let button = Btn::primary(label).icon(glyph).small();
                            clicked = ui.add_enabled(idle, button).clicked();
                            ui.add_space(8.0);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(Label::new(theme::bold(self.title, 15.5)).truncate());
                            let text = RichText::new(&self.text).color(pal().weak).small();
                            ui.add(Label::new(text).truncate())
                                .on_hover_text(&self.text);
                        });
                    });
                });
            });
        self.button
            .filter(|_| clicked)
            .map(|(_, _, solution)| solution)
    }
}
