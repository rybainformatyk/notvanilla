//! Narzędzia: diagnoza, szukanie winnego moda, cofanie zmian, zapisy, ustawienia i dysk.

use egui::{Align, Context, Id, Label, Layout, RichText, ScrollArea, Ui, vec2};
use modnet_core::RelPath;
use modnet_core::addon::is_addon;
use modnet_core::config::ConfigFile;
use modnet_core::diagnose::{Finding, Fix, Level};
use modnet_core::ini::{Document, Entry};
use modnet_core::saves::Backup;
use modnet_net::{ModList, Pack};

use super::mine::{Row, mod_row, row_buttons, section};
use super::screens::BOTTOM_SPACE;
use super::{App, Notice};
use crate::dialogs;
use crate::jobs::{self, Extras, Game, Job, Outcome};
use crate::lang::{tr, tr_join};
use crate::theme::{self, icon, pal};
use crate::toolbox::{self, Data, Folders, HuntStep, Trash, Usage};
use crate::widgets::{self, Btn};

const MENU_WIDTH: f32 = 216.0;
/// Tyle ustawień pokazujemy naraz; do reszty prowadzi filtr.
const SETTINGS_LIMIT: usize = 300;
/// Od tylu ustawień pojawia się wyszukiwarka.
const FILTER_FROM: usize = 8;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Diagnosis,
    Hunt,
    History,
    Saves,
    Config,
    Link,
    Shortcuts,
    Disk,
}

const TOOLS: [(Tool, &str, &str); 8] = [
    (Tool::Diagnosis, icon::DIAGNOSE, "Gra nie działa"),
    (Tool::Hunt, icon::HUNT, "Znajdź winny mod"),
    (Tool::History, icon::HISTORY, "Cofnij zmiany"),
    (Tool::Saves, icon::SAVES, "Zapisy gry"),
    (Tool::Config, icon::SLIDERS, "Ustawienia modów"),
    (Tool::Link, icon::LINK, "Zestaw linkiem"),
    (Tool::Shortcuts, icon::DESKTOP, "Skróty na pulpicie"),
    (Tool::Disk, icon::DISK, "Miejsce na dysku"),
];

#[derive(Default)]
pub struct ToolsPage {
    tool: Tool,
    /// Dane trzeba odczytać od nowa.
    stale: bool,
    findings: Option<Vec<Finding>>,
    disk: Option<Box<Usage>>,
    saves: Option<Saves>,
    editing: Editing,
    restoring: Option<Backup>,
    list_name: String,
    list_text: String,
    pasted: String,
    paste_error: bool,
}

/// Foldery z zapisami i ich kopie; `None`, gdy nie wiemy, gdzie gra trzyma zapisy.
type Saves = Option<(Vec<std::path::PathBuf>, Vec<Backup>)>;

/// Otwarty plik ustawień jednego moda.
struct Editor {
    file: ConfigFile,
    document: Document,
    entries: Vec<Entry>,
    /// Wartości zapisane w pliku, w kolejności `entries`.
    saved: Vec<String>,
    section: String,
    filter: String,
}

/// Który mod i który z jego plików jest otwarty.
#[derive(Default)]
struct Editing {
    mod_id: Option<String>,
    path: Option<RelPath>,
    /// Ten plik już czytano, więc po błędzie nie próbujemy w kółko.
    tried: bool,
    editor: Option<Editor>,
}

impl ToolsPage {
    /// Przy najbliższym pokazaniu odczyta dane od nowa.
    pub fn refresh(&mut self) {
        self.stale = true;
    }

    /// Zapomina dane poprzedniej gry.
    pub fn clear(&mut self) {
        *self = Self {
            tool: self.tool,
            stale: true,
            ..Self::default()
        };
    }

    pub fn receive(&mut self, data: Data) {
        match data {
            Data::Findings(findings) => self.findings = Some(findings),
            Data::Disk(usage) => self.disk = Some(usage),
            Data::Saves(saves) => self.saves = Some(saves),
            Data::Config(file, document) => {
                let old = self.editing.editor.take();
                let old = old.filter(|old| old.file == file);
                let (section, filter) = old.map(|o| (o.section, o.filter)).unwrap_or_default();
                let entries = document.entries();
                self.editing.editor = Some(Editor {
                    saved: entries.iter().map(|entry| entry.value.clone()).collect(),
                    entries,
                    file,
                    document,
                    section,
                    filter,
                });
            }
        }
    }

    /// Zmiana w grze się udała, więc wpisane ustawienia są już w pliku.
    pub fn saved(&mut self) {
        if let Some(editor) = &mut self.editing.editor {
            let values = editor.entries.iter().map(|entry| entry.value.clone());
            editor.saved = values.collect();
        }
    }
}

impl App {
    pub(super) fn open_tool(&mut self, tool: Tool) {
        self.tab = super::Tab::Tools;
        self.tools_page.tool = tool;
        self.tools_page.editing = Editing::default();
        self.tools_page.refresh();
    }

    /// Cofa zmianę z punktu przywracania.
    pub(super) fn undo(&mut self, ctx: &Context, id: u64) {
        self.notice = None;
        self.run(ctx, "Cofam zmianę", true, move |game| {
            toolbox::restore(game, id)
        });
    }

    fn folders(&self) -> Folders {
        Folders {
            thumbnails: self.thumbnails.clone(),
            shared: self.shared_dir.clone(),
        }
    }

    /// Odczytuje dane otwartego narzędzia, gdy są nieaktualne.
    fn load_tool(&mut self, ctx: &Context) {
        if !self.tools_page.stale || self.is_working() {
            return;
        }
        self.tools_page.stale = false;
        let tools = self.tools.clone();
        match self.tools_page.tool {
            Tool::Diagnosis => {
                self.run(ctx, "Sprawdzam grę", false, move |game| {
                    toolbox::diagnose(game, &tools)
                });
            }
            Tool::Saves => self.run(ctx, "Szukam zapisów gry", false, move |game| {
                Ok::<_, String>(toolbox::list_saves(game, &tools))
            }),
            Tool::Disk => {
                let folders = self.folders();
                self.run(ctx, "Liczę zajęte miejsce", false, move |game| {
                    toolbox::disk(game, &tools, &folders)
                });
            }
            Tool::Config => self.tools_page.editing.tried = false,
            _ => {}
        }
    }

    pub(super) fn tools_tab(&mut self, ui: &mut Ui, game: &Game) {
        self.load_tool(ui.ctx());
        ui.add_space(14.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(MENU_WIDTH, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(MENU_WIDTH);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (tool, glyph, label) in TOOLS {
                        let selected = self.tools_page.tool == tool;
                        if widgets::menu_item(ui, selected, glyph, label).clicked() {
                            self.open_tool(tool);
                        }
                    }
                },
            );
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let tool = self.tools_page.tool;
                let title = TOOLS.iter().find(|(known, ..)| *known == tool);
                let title = title.map_or("", |(_, _, label)| label);
                ui.label(RichText::new(tr(title)).font(theme::title(40.0)));
                ScrollArea::vertical()
                    .id_salt(("narzedzie", title, &self.tools_page.editing.mod_id))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(820.0));
                        match tool {
                            Tool::Diagnosis => self.diagnosis(ui),
                            Tool::Hunt => self.hunt(ui, game),
                            Tool::History => self.history(ui),
                            Tool::Saves => self.saves(ui),
                            Tool::Config => self.configs(ui, game),
                            Tool::Link => self.link(ui, game),
                            Tool::Shortcuts => self.shortcuts(ui, game),
                            Tool::Disk => self.disk(ui),
                        }
                        ui.add_space(BOTTOM_SPACE);
                    });
            });
        });
    }

    // ---- diagnoza ----

    fn diagnosis(&mut self, ui: &mut Ui) {
        widgets::note(
            ui,
            "Program sprawdza pliki modów, logi w folderze gry i awarie zapisane przez system.",
        );
        let idle = !self.is_working();
        let Some(findings) = &self.tools_page.findings else {
            loading(ui, !idle);
            return;
        };
        ui.add_space(4.0);
        if findings.is_empty() {
            widgets::empty_state(
                ui,
                icon::SUCCESS,
                "Nie widać żadnego problemu",
                "Jeśli gra i tak się psuje, użyj narzędzia „Znajdź winny mod”.",
            );
        }
        let mut chosen = None;
        for finding in findings {
            let (glyph, color) = match finding.level {
                Level::Problem => (icon::WARNING, pal().warn),
                Level::Hint => (icon::SEARCH, pal().info),
            };
            theme::card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    widgets::icon(ui, glyph, 22.0, color);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add(Label::new(theme::bold(&finding.title, 16.0)).wrap());
                        widgets::note(ui, &finding.text);
                        for line in &finding.details {
                            let line = RichText::new(tr(line)).color(pal().weak).small();
                            ui.add(Label::new(line).wrap().selectable(true));
                        }
                        let button = match &finding.fix {
                            Fix::None => None,
                            Fix::Addons => Some(("Pobierz brakujące", icon::DOWNLOAD)),
                            Fix::Repair => Some(("Napraw", icon::REPAIR)),
                            Fix::Disable(_) => Some(("Wyłącz ten mod", icon::POWER)),
                            Fix::Enable => Some(("Włącz mody", icon::POWER)),
                            Fix::AcceptUpdate => Some(("Mody działają dobrze", icon::CHECK)),
                        };
                        if let Some((label, glyph)) = button {
                            let button = Btn::primary(label).icon(glyph).small();
                            if ui.add_enabled(idle, button).clicked() {
                                chosen = Some(finding.fix.clone());
                            }
                        }
                    });
                });
            });
        }
        ui.add_space(6.0);
        let button = Btn::secondary("Sprawdź jeszcze raz").icon(icon::RETRY);
        if ui.add_enabled(idle, button).clicked() {
            self.tools_page.findings = None;
            self.tools_page.refresh();
        }
        if let Some(fix) = chosen {
            self.apply_fix(ui.ctx(), fix);
        }
    }

    fn apply_fix(&mut self, ctx: &Context, fix: Fix) {
        match fix {
            Fix::None => {}
            Fix::Addons => self.complete(ctx, Extras::default()),
            Fix::Repair => self.run(ctx, "Naprawiam pliki", true, jobs::repair),
            Fix::Enable => self.run(ctx, "Włączam mody", true, |game| {
                jobs::set_enabled(game, true)
            }),
            Fix::AcceptUpdate => self.run(ctx, "Zapisuję", true, toolbox::accept_update),
            Fix::Disable(id) => {
                let entry = self.view.as_ref().and_then(|v| v.state.mods.get(&id));
                if let Some(name) = entry.map(|entry| entry.name.clone()) {
                    self.run(ctx, "Przełączam mod", true, move |game| {
                        jobs::set_mod_enabled(game, &id, &name, false)
                    });
                }
            }
        }
    }

    // ---- szukanie winnego ----

    fn hunt(&mut self, ui: &mut Ui, game: &Game) {
        let Some(view) = &self.view else {
            return;
        };
        let state = &view.state;
        let idle = !self.is_working();
        let mut step = None;
        if let Some(hunt) = &state.hunt {
            let left = format!(
                "Próba {}. Zostało ich najwyżej: {}",
                hunt.round,
                hunt.rounds_left()
            );
            ui.label(theme::bold(left, 16.0));
            let names = hunt.testing.iter().filter_map(|id| state.mods.get(id));
            let names: Vec<&str> = names.map(|entry| entry.name.as_str()).collect();
            theme::card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                widgets::note(ui, "Teraz włączone są tylko te podejrzane mody:");
                ui.add(Label::new(theme::bold(names.join(", "), 15.0)).wrap());
            });
            widgets::note(
                ui,
                "Uruchom grę i sprawdź, czy problem nadal występuje. Potem zamknij grę \
                 i powiedz, co się stało.",
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                self.play_button(ui, game, false);
                for (label, glyph, answer) in [
                    ("Gra działa", icon::WORKS, HuntStep::Works),
                    ("Nadal się psuje", icon::BROKEN, HuntStep::Broken),
                ] {
                    let button = Btn::secondary(label).icon(glyph);
                    if ui.add_enabled(idle, button).clicked() {
                        step = Some(answer);
                    }
                }
                let button = Btn::ghost("Przerwij szukanie");
                if ui.add_enabled(idle, button).clicked() {
                    step = Some(HuntStep::Stop);
                }
            });
        } else {
            widgets::note(
                ui,
                "Gra się psuje i nie wiadomo, przez który mod? Program włączy połowę modów, \
                 a Ty sprawdzisz, czy gra działa. Po kilku próbach zostaje jeden winny. \
                 Na koniec pozostałe mody wrócą do poprzedniego stanu.",
            );
            let mods = state.mods.iter();
            let mods = mods.filter(|(id, entry)| entry.enabled && !is_addon(id));
            let count = mods.count();
            ui.add_space(6.0);
            let button = Btn::primary("Zacznij szukanie").icon(icon::HUNT);
            let ready = idle && count > 1 && state.enabled;
            if ui.add_enabled(ready, button).clicked() {
                step = Some(HuntStep::Start);
            }
            if count < 2 || !state.enabled {
                widgets::note(
                    ui,
                    "Do szukania potrzebne są co najmniej dwa włączone mody.",
                );
            }
        }
        if let Some(step) = step {
            self.notice = None;
            self.run(ui.ctx(), "Przełączam mody", true, move |game| {
                toolbox::hunt(game, step)
            });
        }
    }

    // ---- historia ----

    fn history(&mut self, ui: &mut Ui) {
        widgets::note(
            ui,
            "Przed każdą zmianą program zapamiętuje stan modów. Powrót też da się cofnąć.",
        );
        let Some(view) = &self.view else {
            return;
        };
        if view.history.is_empty() {
            widgets::empty_state(
                ui,
                icon::HISTORY,
                "Nie ma jeszcze czego cofać",
                "Zmiany pojawią się tu po zainstalowaniu pierwszego moda.",
            );
            return;
        }
        ui.add_space(4.0);
        let idle = !self.is_working();
        let mut chosen = None;
        for change in &view.history {
            line(ui, &change.action, &when(change.at), |ui| {
                let button = Btn::secondary("Cofnij do stanu sprzed")
                    .label(format!("Cofnij: {}", change.action))
                    .icon(icon::UNDO)
                    .small();
                if ui.add_enabled(idle, button).clicked() {
                    chosen = Some(change.id);
                }
            });
        }
        if let Some(id) = chosen {
            self.undo(ui.ctx(), id);
        }
    }

    // ---- zapisy ----

    fn saves(&mut self, ui: &mut Ui) {
        let idle = !self.is_working();
        let Some(saves) = &self.tools_page.saves else {
            loading(ui, !idle);
            return;
        };
        let Some((folders, backups)) = saves else {
            widgets::empty_state(
                ui,
                icon::SAVES,
                "Nie wiadomo, gdzie ta gra trzyma zapisy",
                "Skopiuj je ręcznie, zanim zainstalujesz duże mody.",
            );
            return;
        };
        widgets::note(
            ui,
            "Mod potrafi zepsuć zapis gry. Program robi kopię przed każdą instalacją moda, \
             jeśli od ostatniej coś się zmieniło, i trzyma 15 najnowszych.",
        );
        for folder in folders {
            let path = RichText::new(folder.display().to_string());
            ui.add(Label::new(path.small()).truncate());
        }
        if folders.is_empty() {
            widgets::strip(
                ui,
                icon::SEARCH,
                pal().info,
                "Nie ma jeszcze zapisów tej gry. Pojawią się po pierwszej grze.",
            );
        }
        ui.add_space(6.0);
        let mut make = false;
        let button = Btn::primary("Zrób kopię teraz").icon(icon::SAVES);
        if ui
            .add_enabled(idle && !folders.is_empty(), button)
            .clicked()
        {
            make = true;
        }
        let mut chosen = None;
        if !backups.is_empty() {
            section(ui, "Kopie");
        }
        for backup in backups {
            line(ui, &when(backup.at), &dialogs::size(backup.size), |ui| {
                let button = Btn::secondary("Przywróć").icon(icon::UNDO).small();
                if ui.add_enabled(idle, button).clicked() {
                    chosen = Some(backup.clone());
                }
            });
        }
        if chosen.is_some() {
            self.tools_page.restoring = chosen;
        }
        if make {
            let tools = self.tools.clone();
            self.run(ui.ctx(), "Kopiuję zapisy gry", true, move |game| {
                toolbox::backup_saves(game, &tools)
            });
        }
    }

    /// Okna narzędzi. Zwraca `true`, gdy któreś jest otwarte.
    pub(super) fn tool_dialogs(&mut self, ctx: &Context) -> bool {
        let Some(backup) = self.tools_page.restoring.clone() else {
            return false;
        };
        let text = format!(
            "Wrócą zapisy z: {}. Obecne trafią najpierw do nowej kopii. Zamknij grę, \
             zanim potwierdzisz.",
            when(backup.at)
        );
        if let Some(sure) = dialogs::ask(ctx, "Przywrócić zapisy gry?", &text, "Przywróć zapisy")
        {
            self.tools_page.restoring = None;
            if sure {
                let tools = self.tools.clone();
                self.run(ctx, "Przywracam zapisy gry", true, move |game| {
                    toolbox::restore_saves(game, &tools, &backup)
                });
            }
        }
        true
    }

    // ---- ustawienia modów ----

    /// Otwiera ustawienia wybranego moda.
    pub(super) fn edit_mod(&mut self, id: String) {
        self.open_tool(Tool::Config);
        self.tools_page.editing.mod_id = Some(id);
    }

    /// Najpierw wybór moda, potem strona tego jednego moda.
    fn configs(&mut self, ui: &mut Ui, game: &Game) {
        let rows = self.rows(ui.ctx());
        let chosen = self.tools_page.editing.mod_id.as_deref();
        if let Some(row) = rows.iter().find(|row| Some(row.id.as_str()) == chosen) {
            self.mod_page(ui, game, row);
            return;
        }
        if rows.is_empty() {
            widgets::empty_state(
                ui,
                icon::SLIDERS,
                "Nie masz jeszcze modów",
                "Gdy jakiś zainstalujesz, tutaj zmienisz jego klawisze i inne opcje.",
            );
            return;
        }
        widgets::note(ui, "Wybierz mod, który chcesz zmienić.");
        ui.add_space(4.0);
        let (ready, rest): (Vec<_>, Vec<_>) = rows.iter().partition(|row| row.editable);
        let mut opened = None;
        for (group, title) in [(ready, None), (rest, Some("Bez pliku ustawień"))] {
            if let Some(title) = title.filter(|_| !group.is_empty()) {
                section(ui, title);
            }
            for row in group {
                let initial = row.is_placeholder.then_some(row.name.as_str());
                let rect = mod_row(
                    ui,
                    &row.picture,
                    initial,
                    &row.name,
                    Some(&row.info),
                    |ui| {
                        widgets::icon(ui, icon::NEXT, 18.0, pal().weak);
                    },
                );
                let id = ui.scope_id().with(("mod", &row.id));
                let response = ui.interact(rect, id, egui::Sense::click());
                let label = tr(&format!("Edytuj: {}", row.name)).into_owned();
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label)
                });
                if response.hovered() || response.has_focus() {
                    let line = egui::Stroke::new(1.5, theme::accent(ui.ctx()));
                    let radius = f32::from(theme::RADIUS);
                    let inside = egui::StrokeKind::Inside;
                    ui.painter().rect_stroke(rect, radius, line, inside);
                }
                let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    opened = Some(row.id.clone());
                }
            }
        }
        if let Some(id) = opened {
            self.edit_mod(id);
        }
    }

    fn mod_page(&mut self, ui: &mut Ui, game: &Game, row: &Row) {
        let idle = !self.is_working();
        let files: Vec<ConfigFile> = self.view.as_ref().map_or_else(Vec::new, |view| {
            let files = view.configs.iter().filter(|file| file.mod_id == row.id);
            files.cloned().collect()
        });
        let editing = &mut self.tools_page.editing;
        let dirty = editing.editor.as_ref().is_some_and(|e| e.changes() > 0);
        let button = Btn::ghost("Wszystkie mody").icon(icon::PREVIOUS).small();
        if ui.add_enabled(!dirty, button).clicked() {
            *editing = Editing::default();
            return;
        }
        let initial = row.is_placeholder.then_some(row.name.as_str());
        let mut action = None;
        mod_row(
            ui,
            &row.picture,
            initial,
            &row.name,
            Some(&row.info),
            |ui| {
                ui.add_enabled_ui(idle && !dirty, |ui| {
                    action = row_buttons(ui, row, false, false);
                });
            },
        );
        if let Some(action) = action {
            self.row_action(ui.ctx(), action);
            return;
        }
        let wanted = files
            .iter()
            .find(|file| Some(&file.path) == editing.path.as_ref())
            .or(files.first());
        let Some(wanted) = wanted else {
            let text = if row.enabled {
                "Część modów tworzy go dopiero po pierwszym uruchomieniu gry."
            } else {
                "Włącz ten mod, żeby zobaczyć jego ustawienia."
            };
            widgets::empty_state(ui, icon::SLIDERS, "Ten mod nie ma pliku ustawień", text);
            return;
        };
        if files.len() > 1 {
            let names = files.iter().map(|file| file.path.file_name());
            let current = files.iter().position(|file| file == wanted).unwrap_or(0);
            let chosen = ui
                .add_enabled_ui(!dirty, |ui| chips(ui, current, names))
                .inner;
            if let Some(index) = chosen {
                editing.path = Some(files[index].path.clone());
                editing.tried = false;
                return;
            }
        }
        if idle && !dirty && !editing.tried {
            editing.tried = true;
            let file = wanted.clone();
            self.run(ui.ctx(), "Czytam ustawienia", false, move |game| {
                toolbox::read_config(game, file)
            });
        }
        self.editor(ui, game, wanted);
    }

    fn editor(&mut self, ui: &mut Ui, game: &Game, file: &ConfigFile) {
        let idle = !self.is_working();
        let editor = self.tools_page.editing.editor.as_mut();
        let Some(editor) = editor.filter(|editor| editor.file == *file) else {
            return;
        };
        let (mut save, mut open) = (false, false);
        let changes = editor.changes();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            let button = Btn::primary("Zapisz ustawienia").icon(icon::CHECK).small();
            save = ui.add_enabled(idle && changes > 0, button).clicked();
            if changes > 0 {
                let button = Btn::ghost("Odrzuć zmiany").icon(icon::UNDO).small();
                if ui.add_enabled(idle, button).clicked() {
                    editor.discard();
                }
                ui.label(theme::weak(format!("Niezapisane zmiany: {changes}")));
            } else {
                let button = Btn::ghost("Otwórz w edytorze").icon(icon::OPEN).small();
                open = ui.add(button).clicked();
                let path = RichText::new(file.path.as_str()).color(pal().weak);
                ui.add(Label::new(path.small()).truncate());
            }
        });
        if editor.entries.is_empty() {
            widgets::empty_state(
                ui,
                icon::SLIDERS,
                "Tego pliku nie da się pokazać jako listy ustawień",
                "Otwórz go w edytorze tekstu.",
            );
        } else {
            editor.show(ui);
        }
        if open && let Err(error) = game.open_file(&file.path) {
            let text = format!("Nie udało się otworzyć pliku: {error}");
            self.notice = Some(Notice::error(text));
        } else if save {
            let (path, mut document) = (file.path.clone(), editor.document.clone());
            for (entry, saved) in editor.entries.iter().zip(&editor.saved) {
                if entry.value != *saved {
                    document.set(entry.line, &entry.value);
                }
            }
            self.notice = None;
            self.run(ui.ctx(), "Zapisuję ustawienia", true, move |game| {
                toolbox::save_config(game, &path, &document)
            });
        }
    }

    // ---- zestaw linkiem ----

    fn link(&mut self, ui: &mut Ui, game: &Game) {
        let Some(view) = &self.view else {
            return;
        };
        widgets::note(
            ui,
            "Link zawiera tylko listę włączonych modów. Kto go otworzy, pobierze je \
             z tych samych stron co Ty.",
        );
        let page = &mut self.tools_page;
        if page.list_name.is_empty() {
            page.list_name.clone_from(&game.profile.name);
        }
        let (list, local) = toolbox::shareable(&game.profile.id, &page.list_name, &view.state);
        let mut publish = None;
        section(ui, "Przekaż swoje mody");
        theme::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if list.mods.is_empty() {
                widgets::note(ui, "Nie masz włączonego moda, który pochodzi z internetu.");
                return;
            }
            let label = ui.label(tr("Nazwa"));
            let field = egui::TextEdit::singleline(&mut page.list_name)
                .char_limit(60)
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY);
            ui.add(field).labelled_by(label.id);
            let count = format!("Mody w zestawie: {}", list.mods.len());
            widgets::note(ui, &count);
            if !local.is_empty() {
                let text = format!("Bez modów dodanych z pliku: {}", local.join(", "));
                widgets::strip(ui, icon::WARNING, pal().warn, &text);
            }
            let named = !page.list_name.trim().is_empty();
            let button = Btn::primary("Kopiuj link").icon(icon::COPY);
            if ui.add_enabled(named, button).clicked() {
                ui.ctx().copy_text(list.to_link());
                let text = "Link jest w schowku. Wyślij go znajomemu.";
                self.notice = Some(Notice::success(text));
            }
        });
        let network_on = self.network.is_some() && self.settings.network.enabled;
        if network_on && !list.mods.is_empty() {
            section(ui, "Opublikuj dla wszystkich");
            theme::card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let label = ui.label(tr("Opis"));
                let field = egui::TextEdit::multiline(&mut page.list_text)
                    .hint_text(tr("Dla kogo jest ten zestaw i co zmienia"))
                    .char_limit(2000)
                    .margin(egui::Margin::symmetric(10, 8))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY);
                ui.add(field).labelled_by(label.id);
                widgets::note(
                    ui,
                    "Zestaw zobaczą wszyscy w wyszukiwarce, w części „Zestawy graczy”, \
                     podpisany Twoim kluczem wydawcy.",
                );
                let ready = self.job.is_none() && !page.list_name.trim().is_empty();
                let button = Btn::secondary("Opublikuj zestaw").icon(icon::SHARE);
                if ui.add_enabled(ready, button).clicked() {
                    publish = Some((list, page.list_text.clone()));
                }
            });
        }
        section(ui, "Otwórz zestaw od kogoś");
        let mut opened = None;
        theme::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let label = ui.label(tr("Link do zestawu"));
            let field = egui::TextEdit::singleline(&mut page.pasted)
                .hint_text(modnet_net::LINK)
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY);
            if ui.add(field).labelled_by(label.id).changed() {
                page.paste_error = false;
            }
            if page.paste_error {
                let text = "To nie jest link do zestawu modów albo jest niepełny.";
                ui.colored_label(pal().danger, tr(text));
            }
            let ready = !page.pasted.trim().is_empty();
            let button = Btn::primary("Otwórz zestaw").icon(icon::PACKS);
            if ui.add_enabled(ready, button).clicked() {
                opened = ModList::from_link(&page.pasted);
                page.paste_error = opened.is_none();
                if opened.is_some() {
                    page.pasted.clear();
                }
            }
        });
        if opened.is_some() {
            self.wanted_list = opened;
        }
        if let Some((list, text)) = publish
            && let Some(network) = self.network.clone()
        {
            self.notice = None;
            let work = move || {
                network.publish_pack(&list, &text).map(|_| {
                    let name = list.name.trim();
                    Outcome::Done(format!("Opublikowano zestaw: {name}"))
                })
            };
            self.job = Some(Job::spawn(ui.ctx(), "Publikuję zestaw", true, work));
        }
    }

    pub(super) fn remove_pack(&mut self, ctx: &Context, pack: Pack) {
        if let Some(network) = self.network.clone() {
            let work = move || {
                network
                    .remove_pack(&pack)
                    .map(|()| Outcome::Done(format!("Wycofano zestaw: {}", pack.list.name)))
            };
            self.job = Some(Job::spawn(ctx, "Wycofuję zestaw", true, work));
        }
    }

    // ---- skróty ----

    fn shortcuts(&mut self, ui: &mut Ui, game: &Game) {
        widgets::note(
            ui,
            "Skrót sam włącza albo wyłącza mody i od razu uruchamia grę. Przydaje się, gdy \
             raz grasz z modami, a raz online.",
        );
        ui.add_space(6.0);
        let ready = !self.is_working() && game.can_launch();
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            for (label, glyph, mods) in [
                ("Graj z modami", icon::PLAY, true),
                ("Graj bez modów", icon::SHIELD, false),
            ] {
                let button = Btn::secondary(label).icon(glyph);
                if ui.add_enabled(ready, button).clicked() {
                    chosen = Some(mods);
                }
            }
        });
        if !game.can_launch() {
            widgets::note(ui, "Nie znaleziono programu, którym uruchamia się tę grę.");
        }
        if let Some(mods) = chosen {
            self.notice = None;
            self.run(ui.ctx(), "Zakładam skrót", false, move |game| {
                toolbox::make_shortcut(game, mods)
            });
        }
    }

    // ---- dysk ----

    fn disk(&mut self, ui: &mut Ui) {
        let idle = !self.is_working();
        let Some(usage) = &self.tools_page.disk else {
            loading(ui, !idle);
            return;
        };
        let mut trash = None;
        for (title, text, size, kind) in [
            (
                "Kopie do cofania zmian",
                "Usunięte mody i ich stare wersje. Po wyczyszczeniu nie cofniesz dotychczasowych \
                 zmian.",
                usage.game.history,
                Some(Trash::History),
            ),
            (
                "Twoje zmienione pliki",
                "Pliki, które były zmienione po instalacji, odłożone przy usuwaniu modów.",
                usage.game.saved,
                Some(Trash::Saved),
            ),
            (
                "Obrazki modów",
                "Miniatury z katalogów. Znikną z listy modów do następnej instalacji.",
                usage.thumbnails,
                Some(Trash::Thumbnails),
            ),
            (
                "Oryginalne pliki gry",
                "Potrzebne, żeby wyłączyć albo usunąć mody.",
                usage.game.originals,
                None,
            ),
            (
                "Kopie zapisów gry",
                "Program trzyma 15 najnowszych.",
                usage.saves,
                None,
            ),
            (
                "Pliki wysyłane innym",
                "Przestaniesz je wysyłać w zakładce Udostępnianie.",
                usage.shared,
                None,
            ),
        ] {
            line(ui, title, text, |ui| {
                if let Some(kind) = kind {
                    let button = Btn::remove("Wyczyść")
                        .label(format!("Wyczyść: {title}"))
                        .icon(icon::CLEAN)
                        .small();
                    if ui.add_enabled(idle && size > 0, button).clicked() {
                        trash = Some(kind);
                    }
                }
                ui.label(RichText::new(dialogs::size(size)).font(theme::title(20.0)));
            });
        }
        section(ui, "Największe mody");
        let state = self.view.as_ref().map(|view| &view.state.mods);
        let mut mods: Vec<(&str, u64)> = usage
            .game
            .mods
            .iter()
            .filter_map(|(id, size)| Some((state?.get(id)?.name.as_str(), *size)))
            .collect();
        mods.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        let largest = mods.first().map_or(1, |(_, size)| (*size).max(1));
        if mods.is_empty() {
            widgets::note(ui, "W tej grze nie ma jeszcze modów.");
        }
        for (name, size) in mods.into_iter().take(20) {
            size_bar(ui, name, size, size as f32 / largest as f32);
        }
        if let Some(trash) = trash {
            let folders = self.folders();
            self.notice = None;
            self.run(ui.ctx(), "Zwalniam miejsce", true, move |game| {
                toolbox::clean(game, trash, &folders)
            });
        }
    }
}

impl Editor {
    fn changes(&self) -> usize {
        let pairs = self.entries.iter().zip(&self.saved);
        pairs
            .filter(|(entry, saved)| entry.value != **saved)
            .count()
    }

    fn discard(&mut self) {
        for (entry, saved) in self.entries.iter_mut().zip(&self.saved) {
            entry.value.clone_from(saved);
        }
    }

    fn show(&mut self, ui: &mut Ui) {
        if self.entries.len() >= FILTER_FROM {
            let hint = "Szukaj ustawienia";
            widgets::search(ui, "Filtr ustawień", hint, &mut self.filter, 320.0);
        }
        let filter = self.filter.trim().to_lowercase();
        let mut sections: Vec<String> = Vec::new();
        for entry in &self.entries {
            if !sections.contains(&entry.section) {
                sections.push(entry.section.clone());
            }
        }
        // Widać jedną grupę naraz; szukanie obejmuje wszystkie.
        let grouped = filter.is_empty() && sections.len() > 1;
        if grouped {
            let current = sections.iter().position(|name| *name == self.section);
            let current = current.unwrap_or(0);
            let general = tr("Ogólne");
            let names = sections.iter().map(|name| match name.as_str() {
                "" => general.as_ref(),
                name => name,
            });
            let chosen = chips(ui, current, names).unwrap_or(current);
            self.section.clone_from(&sections[chosen]);
            sections = vec![self.section.clone()];
        }
        // Przy wyborze grup nazwa otwartej jest już na jej przycisku.
        let titles = !grouped;
        let mut shown = 0;
        for section in sections {
            let mut title = (titles && !section.is_empty()).then_some(&section);
            for (entry, saved) in self.entries.iter_mut().zip(&self.saved) {
                if entry.section != section {
                    continue;
                }
                let text = format!("{} {} {}", entry.section, entry.key, entry.comment);
                if !text.to_lowercase().contains(&filter) {
                    continue;
                }
                shown += 1;
                if shown > SETTINGS_LIMIT {
                    let text = "Jest ich więcej. Wpisz fragment nazwy, żeby je znaleźć.";
                    widgets::note(ui, text);
                    return;
                }
                if let Some(title) = title.take() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).font(theme::title(22.0)));
                }
                setting(ui, entry, saved);
            }
        }
        if shown == 0 {
            widgets::note(ui, "Żadne ustawienie nie pasuje do filtra.");
        }
    }
}

/// Jedno ustawienie: nazwa z opisem po lewej, wartość po prawej.
fn setting(ui: &mut Ui, entry: &mut Entry, saved: &str) {
    let frame = theme::card().inner_margin(egui::Margin::symmetric(14, 8));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(other) = opposite(&entry.value) {
                    let on = is_on(&entry.value);
                    if widgets::switch(ui, on, &entry.key).clicked() {
                        entry.value = other;
                    }
                } else {
                    let field = egui::TextEdit::singleline(&mut entry.value)
                        .id(Id::unique("ustawienie").with(entry.line))
                        .margin(egui::Margin::symmetric(8, 6))
                        .desired_width(220.0);
                    let response = ui.add(field);
                    let key = entry.key.clone();
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::TextInput, true, &key)
                    });
                }
                if entry.value != saved {
                    let button = Btn::ghost("Przywróć wartość")
                        .label(format!("Przywróć wartość: {}", entry.key))
                        .icon(icon::UNDO)
                        .small()
                        .icon_only();
                    if ui.add(button).clicked() {
                        saved.clone_into(&mut entry.value);
                    }
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if entry.comment.is_empty() {
                        ui.add_space(8.0);
                    }
                    let key = RichText::new(&entry.key).font(theme::semibold(15.0));
                    ui.add(Label::new(key).truncate());
                    if !entry.comment.is_empty() {
                        let text = RichText::new(&entry.comment).color(pal().weak).small();
                        ui.add(Label::new(text).wrap());
                    }
                });
            });
        });
    });
}

/// Pary wartości, które pokazujemy jako przełącznik.
const SWITCHES: [(&str, &str); 3] = [("true", "false"), ("yes", "no"), ("on", "off")];

fn is_on(value: &str) -> bool {
    SWITCHES
        .iter()
        .any(|(on, _)| value.eq_ignore_ascii_case(on))
}

/// Przeciwna wartość zapisana tą samą wielkością liter, np. „False” dla „True”.
fn opposite(value: &str) -> Option<String> {
    let other = SWITCHES.iter().find_map(|(on, off)| {
        if value.eq_ignore_ascii_case(on) {
            Some(*off)
        } else {
            value.eq_ignore_ascii_case(off).then_some(*on)
        }
    })?;
    let upper = |c: char| c.is_ascii_uppercase();
    Some(if value.chars().all(upper) {
        other.to_uppercase()
    } else if value.starts_with(upper) {
        other[..1].to_uppercase() + &other[1..]
    } else {
        other.to_owned()
    })
}

/// Rząd nazw do wyboru, zawijany, gdy się nie mieści.
fn chips<'a>(ui: &mut Ui, current: usize, names: impl Iterator<Item = &'a str>) -> Option<usize> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (index, name) in names.enumerate() {
            let button = if index == current {
                Btn::primary(name)
            } else {
                Btn::secondary(name)
            };
            if ui.add(button.small()).clicked() && index != current {
                chosen = Some(index);
            }
        }
    });
    chosen
}

fn loading(ui: &mut Ui, working: bool) {
    if working {
        ui.add_space(20.0);
        ui.add(egui::Spinner::new().size(24.0).color(pal().weak));
    }
}

/// Wiersz z opisem po lewej i przyciskiem po prawej.
pub fn line(ui: &mut Ui, title: &str, text: &str, button: impl FnOnce(&mut Ui)) {
    theme::card()
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    button(ui);
                    ui.add_space(8.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(Label::new(theme::bold(title, 15.5)).truncate());
                        let text = tr(text);
                        let label = RichText::new(text.as_ref()).color(pal().weak).small();
                        ui.add(Label::new(label).wrap());
                    });
                });
            });
        });
}

fn size_bar(ui: &mut Ui, name: &str, size: u64, part: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), egui::Sense::hover());
    let mut bar = rect;
    bar.set_width((width * part).max(3.0));
    let accent = theme::accent(ui.ctx());
    let radius = f32::from(theme::RADIUS);
    let back = pal().surface.gamma_multiply(0.88);
    ui.painter().rect_filled(rect, radius, back);
    ui.painter()
        .rect_filled(bar, radius, accent.gamma_multiply(0.35));
    let inner = rect.shrink2(vec2(12.0, 0.0));
    let builder = egui::UiBuilder::new()
        .max_rect(inner)
        .layout(Layout::right_to_left(Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.label(dialogs::size(size));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(Label::new(RichText::new(name).font(theme::semibold(14.5))).truncate());
        });
    });
}

/// Kiedy to było: dzień w słowach, a dla dzisiejszych także ile czasu temu.
fn when(at: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let minutes = now.saturating_sub(at) / 60;
    match minutes {
        0 => tr("przed chwilą").into_owned(),
        1..=59 => tr(&format!("{minutes} min temu")).into_owned(),
        60..=1439 => tr(&format!("{} godz. temu", minutes / 60)).into_owned(),
        _ => {
            let hours = minutes / 60;
            tr_join([widgets::ago(at), format!("{hours} godz. temu")])
        }
    }
}
