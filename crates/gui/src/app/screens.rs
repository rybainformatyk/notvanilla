//! Rama okna: tło z grafiką gry, górne menu, komunikaty i okna dialogowe.

use std::sync::atomic::Ordering;
use std::time::Duration;

use egui::{
    Align, Align2, Area, Color32, Context, CursorIcon, Label, Layout, Margin, Order, Rect,
    Response, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, Ui, WidgetInfo,
    pos2, vec2,
};

use super::{App, Notice, Tab};
use crate::browse::{Event, Situation};
use crate::details::{Choice, Community, ModDetails};
use crate::dialogs::{self, Action};
use crate::jobs::{self, Game, Job, Outcome, Step};
use crate::lang::tr;
use crate::theme::{self, icon, pal};
use crate::wait::Goal;
use crate::widgets::{self, Btn, TOP_BAR};

const MARGIN: i8 = 28;
/// Czas przejścia między grafikami gier, w sekundach.
const FADE: f64 = 0.35;
const TOAST_WIDTH: f32 = 520.0;
/// Wolne miejsce pod listami, żeby komunikat nie zasłaniał ostatniej pozycji.
pub const BOTTOM_SPACE: f32 = 84.0;
/// Krótsze zadania nie pokazują komunikatu, bo tylko by mignął.
const QUIET_TIME: Duration = Duration::from_millis(350);
/// Od tej szerokości na pasku mieszczą się nazwa programu i nazwa gry.
const WIDE: f32 = 1000.0;

/// Tło okna. Przy zmianie gry stara grafika przechodzi płynnie w nową.
#[derive(Default)]
pub(super) struct Backdrop {
    shown: Scene,
    old: Scene,
    /// Kiedy zaczęło się przejście.
    since: f64,
}

#[derive(Clone, Default)]
struct Scene {
    picture: Option<TextureHandle>,
    accent: Option<Color32>,
}

impl Backdrop {
    /// Zwraca, jaka część przejścia już minęła.
    fn update(&mut self, ctx: &Context, next: Option<Scene>) -> f32 {
        let now = ctx.input(|i| i.time);
        let id = |scene: &Scene| scene.picture.as_ref().map(TextureHandle::id);
        if let Some(next) = next
            && id(&next) != id(&self.shown)
        {
            self.old = std::mem::replace(&mut self.shown, next);
            self.since = now;
        }
        let part = ((now - self.since) / FADE).clamp(0.0, 1.0) as f32;
        if part < 1.0 {
            ctx.request_repaint();
        } else {
            self.old = Scene::default();
        }
        part
    }
}

impl App {
    pub(super) fn screens(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.backdrop(ui);
        egui::Panel::top("menu")
            .exact_size(TOP_BAR)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(MARGIN, 0)))
            .show(ui, |ui| self.top_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(MARGIN, 0)))
            .show(ui, |ui| self.main_area(ui));
        self.toasts(&ctx);
        self.dialogs(&ctx);
        let text = if self.tab == Tab::Sharing {
            "Upuść tutaj, aby udostępnić mod"
        } else {
            "Upuść tutaj, aby dodać mod"
        };
        drop_overlay(&ctx, &tr(text));
    }

    /// Grafika gry na całe okno. Poza stroną startową jest tylko delikatnym tłem.
    fn backdrop(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let rect = ctx.content_rect();
        let pal = pal();
        ui.painter().rect_filled(rect, 0.0, pal.background);
        let game = self.games.get(self.selected);
        let app_id = game.and_then(|game| game.profile.steam_app_id);
        let hero = self.art.game(app_id).hero;
        let picture = self.art.get(&ctx, hero.as_deref());
        let next = Scene {
            accent: picture.and_then(|picture| picture.accent),
            picture: picture.map(|picture| picture.texture.clone()),
        };
        // Dopóki nowa grafika się wczytuje, zostaje poprzednia, żeby tło nie mignęło.
        let loading = hero.is_some_and(|path| self.art.is_loading(&path));
        let part = self.backdrop.update(&ctx, (!loading).then_some(next));
        let Backdrop { shown, old, .. } = &self.backdrop;
        let accent = |scene: &Scene| scene.accent.unwrap_or(pal.brand);
        let accent = accent(old).lerp_to_gamma(accent(shown), part);
        theme::set_accent(&ctx, Some(accent));
        let open = ctx.animate_bool_with_time(
            egui::Id::unique("grafika"),
            self.tab == Tab::Start && !self.games.is_empty(),
            0.25,
        );
        // Szeroka grafika zajmuje górę okna, a jej dół rozpływa się w tle.
        let height = rect.height() * egui::lerp(0.5..=0.8, open);
        let mut area = rect;
        area.set_height(height);
        // Nowa grafika zakrywa starą; poświata jest przezroczysta, więc stara musi pod nią zniknąć.
        let left = if shown.picture.is_some() {
            1.0
        } else {
            1.0 - part
        };
        for (scene, opacity) in [(old, left), (shown, part)] {
            if opacity <= 0.0 || (part >= 1.0 && std::ptr::eq(scene, old)) {
                continue;
            }
            if let Some(picture) = &scene.picture {
                widgets::cover_faded(ui, picture, area, 0, 0.3, opacity);
            } else {
                let glow = theme::accent(&ctx).gamma_multiply(0.3 * opacity);
                let none = Color32::TRANSPARENT;
                widgets::gradient(ui, area, [none, glow, none, none]);
            }
        }
        let shade = |alpha: f32| pal.background.gamma_multiply(alpha);
        let veil = egui::lerp(0.8..=0.12, open);
        ui.painter().rect_filled(area, 0.0, shade(veil));
        let (near, far) = (shade(0.9), Color32::TRANSPARENT);
        widgets::gradient(ui, area, [near, far, far, near]);
        let mut lower = area;
        lower.set_top(area.top() + height * 0.25);
        let full = pal.background;
        widgets::gradient(ui, lower, [far, far, full, full]);
        let mut bar = rect;
        bar.set_height(TOP_BAR * 1.6);
        widgets::gradient(ui, bar, [shade(0.85), shade(0.85), far, far]);
    }

    // ---- górne menu ----

    fn top_bar(&mut self, ui: &mut Ui) {
        let wide = ui.available_width() >= WIDE;
        ui.horizontal_centered(|ui| {
            brand_mark(ui);
            if wide {
                ui.label(RichText::new("NotVanilla").font(theme::title(28.0)));
            }
            ui.add_space(if wide { 22.0 } else { 8.0 });
            ui.spacing_mut().item_spacing.x = if wide { 26.0 } else { 18.0 };
            if !self.games.is_empty() {
                self.tabs(ui);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let button = Btn::ghost("Ustawienia").icon(icon::SETTINGS).icon_only();
                if ui.add(button).clicked() {
                    self.open_settings();
                }
                self.release_button(ui, wide);
                self.game_menu(ui, wide);
            });
        });
    }

    /// Prowadzi na stronę nowego wydania; program sam się nie podmienia.
    fn release_button(&self, ui: &mut Ui, wide: bool) {
        let Some(version) = &self.new_version else {
            return;
        };
        let label = format!("Nowa wersja {version}");
        let button = Btn::primary(&label).icon(icon::DOWNLOAD).small();
        let button = if wide { button } else { button.icon_only() };
        let hint = "Otwiera stronę, z której pobierzesz nową wersję NotVanilla";
        if ui.add(button).on_hover_text(tr(hint)).clicked() {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(super::RELEASE_PAGE));
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        if let Some(view) = &self.view {
            self.mod_count = view.state.mods.len();
        }
        let mine = format!("Moje mody ({})", self.mod_count);
        let tabs = [
            (true, Tab::Start, "Start"),
            (self.can_browse(), Tab::Browse, "Szukaj modów"),
            (true, Tab::Mine, mine.as_str()),
            (self.network.is_some(), Tab::Sharing, "Udostępnianie"),
            (true, Tab::Tools, "Narzędzia"),
        ];
        let missing = self.view.as_ref().map_or(0, |view| view.missing.len());
        let mut chosen = None;
        for (available, tab, label) in tabs {
            if !available {
                continue;
            }
            let response = widgets::tab(ui, self.tab == tab, label);
            if tab == Tab::Mine && missing > 0 {
                widgets::badge(ui, response.rect, missing, pal().warn);
            } else if tab == Tab::Mine && !self.updates.is_empty() {
                let accent = theme::accent(ui.ctx());
                widgets::badge(ui, response.rect, self.updates.len(), accent);
            }
            if response.clicked() {
                chosen = Some(tab);
            }
        }
        if let Some(tab) = chosen {
            self.switch_tab(tab);
        }
    }

    pub(super) fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        match tab {
            Tab::Sharing => self.sharing.refresh(),
            Tab::Tools => self.tools_page.refresh(),
            _ => {}
        }
    }

    /// Wybór gry dostępny z każdego ekranu.
    fn game_menu(&mut self, ui: &mut Ui, wide: bool) {
        let Some(game) = self.games.get(self.selected) else {
            return;
        };
        let name = game.profile.name.clone();
        let app_id = game.profile.steam_app_id;
        let cover = self.art.cover(ui.ctx(), app_id, false).cloned();
        let response = game_chip(ui, &name, cover.as_ref(), wide);
        let idle = !self.is_working();
        let mut chosen = None;
        let mut pick = false;
        egui::Popup::menu(&response).show(|ui| {
            ui.set_width(290.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_enabled_ui(idle, |ui| {
                for (index, game) in self.games.iter().enumerate() {
                    let app_id = game.profile.steam_app_id;
                    let cover = self.art.cover(ui.ctx(), app_id, false);
                    let selected = index == self.selected;
                    if game_row(ui, selected, &game.profile.name, cover).clicked() {
                        chosen = Some(index);
                    }
                }
                let button = Btn::ghost("Wskaż folder gry").icon(icon::PLUS);
                pick = ui.add(button).clicked();
            });
        });
        if let Some(index) = chosen {
            self.select_game(index);
        }
        if pick {
            self.choose_game_folder(ui.ctx());
        }
    }

    pub(super) fn select_game(&mut self, index: usize) {
        if index != self.selected {
            self.selected = index;
            self.reset_view();
        }
    }

    pub(super) fn choose_game_folder(&mut self, ctx: &Context) {
        let title = tr("Folder z grą").into_owned();
        let pick = move || {
            let dialog = rfd::FileDialog::new().set_title(title);
            Ok::<_, String>(Outcome::PickedGame(dialog.pick_folder()))
        };
        self.job = Some(Job::spawn(ctx, "Czekam na wybór folderu", false, pick));
    }

    // ---- główna część ----

    fn main_area(&mut self, ui: &mut Ui) {
        let Some(game) = self.games.get(self.selected).cloned() else {
            self.no_games(ui);
            return;
        };
        if self.view.is_none() && self.tab != Tab::Start || self.view_failed() {
            self.view_unavailable(ui, &game);
            return;
        }
        match self.tab {
            Tab::Start => self.start_tab(ui, &game),
            Tab::Browse if self.can_browse() => self.browse_tab(ui, &game),
            Tab::Sharing if self.network.is_some() => self.sharing_tab(ui),
            Tab::Tools => self.tools_tab(ui, &game),
            _ => self.mine_tab(ui, &game),
        }
    }

    /// Kółko pokazywane dopiero, gdy wczytywanie gry trwa dłużej niż mgnienie.
    pub(super) fn slow_spinner(&self, ui: &mut Ui) {
        let slow = self.job.as_ref();
        if slow.is_some_and(|job| job.started.elapsed() >= QUIET_TIME) {
            ui.add(egui::Spinner::new().size(26.0).color(pal().weak));
        } else {
            ui.ctx().request_repaint_after(QUIET_TIME);
        }
    }

    fn view_failed(&self) -> bool {
        self.view.is_none() && !self.is_working() && self.notice.is_some()
    }

    fn no_games(&mut self, ui: &mut Ui) {
        ui.add_space(20.0);
        widgets::empty_state(
            ui,
            icon::GAME,
            "Nie znaleziono żadnej gry",
            "Wskaż folder, w którym gra jest zainstalowana.",
        );
        let idle = !self.is_working();
        ui.vertical_centered(|ui| {
            let button = Btn::primary("Wybierz folder").icon(icon::FOLDER);
            if ui.add_enabled(idle, button).clicked() {
                self.choose_game_folder(ui.ctx());
            }
        });
        ui.add_space(18.0);
        ScrollArea::vertical()
            .id_salt("gry")
            .auto_shrink(false)
            .show(ui, |ui| self.shelf(ui));
    }

    /// Dane gry jeszcze się wczytują albo nie dało się ich wczytać.
    fn view_unavailable(&mut self, ui: &mut Ui, game: &Game) {
        ui.add_space(30.0);
        if !self.view_failed() {
            ui.vertical_centered(|ui| self.slow_spinner(ui));
            return;
        }
        widgets::empty_state(
            ui,
            icon::WARNING,
            "Nie udało się wczytać modów",
            "Sprawdź, czy folder gry istnieje i czy dysk jest podłączony.",
        );
        ui.vertical_centered(|ui| {
            let button = Btn::primary("Spróbuj ponownie").icon(icon::RETRY);
            if ui.add(button).clicked() {
                self.reset_view();
            }
            if game.manual && ui.add(Btn::ghost("Usuń z listy")).clicked() {
                self.forget_game();
            }
        });
    }

    pub(super) fn play_button(&mut self, ui: &mut Ui, game: &Game, large: bool) {
        // W trakcie zmiany plików gra mogłaby wczytać część starych i część nowych.
        let writing = self.job.as_ref().is_some_and(|job| job.writes);
        let button = Btn::primary("Graj").icon(icon::PLAY);
        let button = if large { button.large() } else { button };
        if game.can_launch() && ui.add_enabled(!writing, button).clicked() {
            self.notice = Some(match game.launch() {
                Ok(()) => Notice::success(format!("Uruchamiam: {}", game.profile.name)),
                Err(error) => Notice::error(format!("Nie udało się uruchomić gry: {error}")),
            });
        }
    }

    /// Włączanie i wyłączanie modów, potrzebne przed każdą grą online.
    pub(super) fn mode_button(&mut self, ui: &mut Ui, large: bool) {
        let Some(view) = &self.view else {
            return;
        };
        if view.state.mods.is_empty() && view.state.enabled {
            return;
        }
        let enabled = view.state.enabled;
        let (button, hint) = if enabled {
            (
                Btn::secondary("Wyłącz mody"),
                "Przywraca oryginalne pliki na czas gry online",
            )
        } else {
            (Btn::primary("Włącz mody"), "Ponownie wkłada mody do gry")
        };
        let button = button.icon(icon::POWER);
        let button = if large { button.large() } else { button };
        let response = ui.add_enabled(!self.is_working(), button);
        if response.on_hover_text(tr(hint)).clicked() {
            let label = if enabled {
                "Wyłączam mody"
            } else {
                "Włączam mody"
            };
            self.run(ui.ctx(), label, true, move |game| {
                jobs::set_enabled(game, !enabled)
            });
        }
    }

    /// Napis, czy mody teraz działają.
    pub(super) fn mode_label(&self, ui: &mut Ui) {
        let Some(view) = &self.view else {
            return;
        };
        if view.state.mods.is_empty() && view.state.enabled {
            return;
        }
        let (glyph, color, text) = if view.state.enabled {
            (icon::SUCCESS, pal().success, "Mody włączone")
        } else {
            (icon::SHIELD, pal().info, "Mody wyłączone")
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            widgets::icon(ui, glyph, 18.0, color);
            ui.label(theme::bold(text, 15.0).color(color));
        });
    }

    // ---- wyszukiwarka ----

    fn browse_tab(&mut self, ui: &mut Ui, game: &Game) {
        let Some(mut browse) = self.browse.take() else {
            return;
        };
        let wanted = game.catalog_ref(self.settings.adult);
        let event = self
            .situation()
            .and_then(|situation| browse.show(ui, &wanted, &situation));
        self.browse = Some(browse);
        match event {
            Some(Event::Install(entries)) => {
                for entry in entries {
                    self.enqueue(entry, None);
                }
            }
            Some(Event::Open(entry)) => self.open_details(ui.ctx(), *entry),
            Some(Event::Save(entry)) => self.toggle_saved(*entry),
            Some(Event::OpenPack(list)) => self.wanted_list = Some(list),
            Some(Event::RemovePack(pack)) => self.remove_pack(ui.ctx(), pack),
            Some(Event::EnableNetwork) => self.enable_network(ui.ctx()),
            None => {}
        }
    }

    /// Dodaje mod do zapisanych na później albo go z nich usuwa.
    fn toggle_saved(&mut self, entry: modnet_catalog::Entry) {
        let Some(game) = self.games.get(self.selected) else {
            return;
        };
        let saved = self.settings.saved.entry(game.profile.id.clone());
        let saved = saved.or_default();
        let count = saved.len();
        saved.retain(|known| known.key != entry.key);
        if saved.len() == count {
            saved.push(entry);
        }
        self.save_settings();
    }

    fn situation(&self) -> Option<Situation<'_>> {
        let game = self.games.get(self.selected)?;
        let saved = self.settings.saved.get(&game.profile.id);
        Some(Situation {
            installed: &self.view.as_ref()?.state.mods,
            active: self.active_key(),
            queued: self.queued_keys().collect(),
            network_on: self.network_on(),
            saved: saved.map_or(&[], Vec::as_slice),
        })
    }

    fn open_details(&mut self, ctx: &Context, entry: modnet_catalog::Entry) {
        let network = self.network.clone().filter(|_| self.network_on());
        let game = self.games.get(self.selected);
        let community = network.zip(game).map(|(network, game)| Community {
            network,
            game: game.profile.id.clone(),
            build: self.view.as_ref().and_then(|view| view.game_build.clone()),
        });
        let catalog = self.browse.as_ref().and_then(|b| b.catalog_for(&entry));
        self.details = catalog.map(|catalog| ModDetails::open(ctx, catalog, entry, community));
    }

    /// Zwraca `true`, gdy okno ze szczegółami jest otwarte.
    fn details_window(&mut self, ctx: &Context) -> bool {
        let Some(mut details) = self.details.take() else {
            return false;
        };
        let mut browse = self.browse.take();
        let choice = self.situation().and_then(|situation| {
            let mark = situation.mark(&details.entry);
            let saved = situation.is_saved(&details.entry);
            let images = browse.as_mut().and_then(|b| b.images());
            details.show(ctx, images, &mark, saved)
        });
        self.browse = browse;
        match choice {
            None => self.details = Some(details),
            Some(Choice::Close) => {}
            Some(Choice::Save) => {
                self.toggle_saved(details.entry.clone());
                self.details = Some(details);
            }
            Some(Choice::Install(file)) => self.enqueue(details.entry, file),
            Some(Choice::Hide(publisher)) => {
                let mut settings = self.settings.network.clone();
                settings.blocked.push(publisher);
                self.set_network(ctx, settings);
                self.notice = Some(Notice::success(
                    "Wydawca ukryty. Pokażesz go znowu w ustawieniach.",
                ));
            }
        }
        true
    }

    /// Okno z tym, co pobierze się z czyjegoś zestawu. Zwraca `true`, gdy jest otwarte.
    fn plan_window(&mut self, ctx: &Context) -> bool {
        let Some(plan) = &self.plan else {
            return false;
        };
        match dialogs::show_plan(ctx, plan) {
            Some(true) => {
                if let Some(plan) = self.plan.take() {
                    for entry in plan.wanted {
                        self.enqueue(entry, None);
                    }
                }
            }
            Some(false) => self.plan = None,
            None => {}
        }
        true
    }

    // ---- komunikaty i okna ----

    /// Postęp i wyniki działań; leżą na dole, więc nie przesuwają reszty okna.
    fn toasts(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        if let Some(notice) = &mut self.notice {
            let since = *notice.shown_at.get_or_insert(now);
            let long = notice.undo.is_some() || !notice.details.is_empty();
            let lifetime = if long { 15.0 } else { 6.0 };
            if !notice.is_error {
                let left = since + lifetime - now;
                if left <= 0.0 {
                    self.notice = None;
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64(left));
                }
            }
        }
        let working = self.job.as_ref().is_some_and(|job| {
            let downloading = job.progress.as_ref().is_some_and(|p| p.is_downloading());
            // O wczytywaniu gry mówi już kółko na stronie.
            let visible = downloading || self.view.is_some() && job.started.elapsed() >= QUIET_TIME;
            if !visible {
                ctx.request_repaint_after(QUIET_TIME);
            }
            visible
        });
        if self.notice.is_none() && !working {
            return;
        }
        Area::new(egui::Id::unique("komunikaty"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -20.0))
            .show(ctx, |ui| {
                ui.set_width(TOAST_WIDTH);
                if working {
                    toast(ui, |ui| self.activity(ui));
                }
                if self.notice.is_some() {
                    toast(ui, |ui| self.show_notice(ui));
                }
            });
    }

    fn activity(&self, ui: &mut Ui) {
        let Some(job) = &self.job else {
            return;
        };
        let accent = theme::accent(ui.ctx());
        let Some(progress) = &job.progress else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(18.0).color(accent));
                ui.label(theme::bold(job.label, 15.0));
            });
            return;
        };
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.total.load(Ordering::Relaxed);
        let downloading = progress.is_downloading();
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(18.0).color(accent));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if downloading && ui.add(Btn::ghost("Przerwij").small()).clicked() {
                    self.cancel_download();
                }
                if total > 0 && downloading {
                    let text = format!("{} / {}", dialogs::size(done), dialogs::size(total));
                    ui.label(theme::weak(text));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let verb = if downloading && progress.from_peers && done == 0 {
                        "Szukam osób, które mają"
                    } else if downloading {
                        "Pobieram"
                    } else {
                        "Instaluję"
                    };
                    let text = theme::bold(format!("{verb}: {}", progress.name()), 15.0);
                    ui.add(Label::new(text).truncate());
                });
            });
        });
        let size = vec2(ui.available_width(), 5.0);
        let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
        let part = done as f32 / total.max(1) as f32;
        ui.painter().rect_filled(bar, 2.5, pal().raised);
        let filled = Rect::from_min_size(bar.min, vec2(bar.width() * part.min(1.0), 5.0));
        ui.painter().rect_filled(filled, 2.5, accent);
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }

    fn show_notice(&mut self, ui: &mut Ui) {
        let Some(notice) = &self.notice else {
            return;
        };
        let (mut close, mut undo) = (false, None);
        let idle = self.job.is_none();
        ui.horizontal_top(|ui| {
            let (glyph, color) = if notice.is_error {
                (icon::ERROR, pal().danger)
            } else {
                (icon::SUCCESS, pal().success)
            };
            ui.add_space(1.0);
            ui.vertical(|ui| {
                ui.set_width(24.0);
                ui.add_space(5.0);
                widgets::icon(ui, glyph, 20.0, color);
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let button = Btn::ghost("Zamknij").icon(icon::CLOSE).small().icon_only();
                close = ui.add(button).clicked();
                if let Some(id) = notice.undo {
                    let button = Btn::secondary("Cofnij").icon(icon::UNDO).small();
                    if ui.add_enabled(idle, button).clicked() {
                        undo = Some(id);
                    }
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add_space(5.0);
                    ui.add(Label::new(theme::bold(&notice.text, 15.0)).wrap());
                    for line in &notice.details {
                        ui.add(Label::new(theme::weak(line)).wrap());
                    }
                });
            });
        });
        if let Some(id) = undo {
            self.undo(ui.ctx(), id);
        }
        if close {
            // Bez wczytanej gry pusty komunikat oznaczałby ciągłe ponawianie.
            if self.view.is_some() || self.games.is_empty() {
                self.notice = None;
            }
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        if let Some((id, name)) = &self.removing {
            match dialogs::show_removal(ctx, name) {
                Some(true) => {
                    let (id, name) = (id.clone(), name.clone());
                    self.removing = None;
                    self.run(ctx, "Usuwam mod", true, move |game| {
                        jobs::uninstall(game, &id, &name)
                    });
                }
                Some(false) => self.removing = None,
                None => {}
            }
            return;
        }
        if self.set_dialogs(ctx) || self.stop_sharing_dialog(ctx) || self.tool_dialogs(ctx) {
            return;
        }
        // Krok instalacji jest pilniejszy niż przeglądanie.
        if self.step.is_none() {
            if !self.settings_window(ctx) && !self.plan_window(ctx) {
                self.details_window(ctx);
            }
            return;
        }
        let ready = match &self.step {
            Some(Step::Wait(wait)) => wait.poll(),
            _ => None,
        };
        if let Some(path) = ready
            && let Some(Step::Wait(wait)) = self.step.take()
        {
            self.resume(ctx, *wait, path);
            return;
        }
        let Some(action) = self
            .step
            .as_mut()
            .and_then(|step| dialogs::show_step(ctx, step))
        else {
            return;
        };
        match (self.step.take(), action) {
            (Some(Step::Variants(step)), Action::Exclude(dir)) => {
                let mut excluded = step.excluded;
                excluded.push(dir);
                self.open_mod(ctx, step.source, excluded);
            }
            (Some(Step::Files(step)), Action::Download(file)) => {
                self.get_mod(ctx, step.entry, Some(file));
            }
            (Some(Step::Describe(step)), Action::Next(details)) => {
                self.run(ctx, "Sprawdzam mod", false, move |game| {
                    jobs::describe_done(game, *step, &details).map(Outcome::Step)
                });
            }
            (Some(Step::Confirm(step)), Action::Install) => {
                self.install(ctx, *step);
            }
            (Some(Step::Wait(wait)), Action::Skip) => {
                if let Goal::Addon {
                    addon, mut step, ..
                } = wait.goal
                {
                    step.extras().skipped.push(addon.id);
                    self.proceed(ctx, step);
                }
            }
            (Some(Step::Publish(step)), Action::Publish) => self.publish(ctx, *step),
            // Anulowanie po prostu porzuca krok.
            _ => {}
        }
    }
}

/// Znak programu: litery NV, takie same jak na ikonie.
fn brand_mark(ui: &mut Ui) {
    const HEIGHT: f32 = 24.0;
    let scale = HEIGHT / 124.0;
    let (rect, _) = ui.allocate_exact_size(vec2(190.0 * scale, HEIGHT), Sense::hover());
    let (text, brand) = (ui.visuals().strong_text_color(), pal().brand);
    // Wypukłe części liter; każda to cztery rogi w układzie ikony.
    let parts = [
        (text, [(0, 0), (27, 0), (27, 124), (0, 124)]),
        (text, [(59, 0), (86, 0), (86, 124), (59, 124)]),
        (text, [(0, 0), (28, 0), (86, 124), (59, 124)]),
        (brand, [(92, 0), (121, 0), (156, 124), (126, 124)]),
        (brand, [(161, 0), (190, 0), (156, 124), (126, 124)]),
    ];
    for (color, corners) in parts {
        let corners = corners.map(|(x, y)| rect.min + vec2(x as f32, y as f32) * scale);
        let shape = egui::Shape::convex_polygon(corners.to_vec(), color, Stroke::NONE);
        ui.painter().add(shape);
    }
}

/// Przycisk z okładką i nazwą wybranej gry.
fn game_chip(ui: &mut Ui, name: &str, cover: Option<&TextureHandle>, wide: bool) -> Response {
    let text =
        ui.painter()
            .layout_no_wrap(name.to_owned(), theme::semibold(15.0), Color32::PLACEHOLDER);
    let text_width = if wide { text.size().x.min(250.0) } else { 0.0 };
    let size = vec2(30.0 + 8.0 + text_width + 30.0, 46.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let label = tr(&format!("Gra: {name}")).into_owned();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let radius = f32::from(theme::RADIUS);
    let fill = pal().text.gamma_multiply(0.1 * hover);
    ui.painter().rect_filled(rect, radius, fill);
    let picture = Rect::from_min_size(rect.min + vec2(4.0, 3.0), vec2(27.0, 40.0));
    game_cover(ui, picture, name, cover);
    if wide {
        let clip = Rect::from_min_size(
            pos2(picture.right() + 9.0, rect.top()),
            vec2(text_width, rect.height()),
        );
        let at = pos2(clip.left(), rect.center().y - text.size().y / 2.0);
        ui.painter()
            .with_clip_rect(clip.intersect(ui.clip_rect()))
            .galley(at, text, pal().text);
    }
    let caret = pos2(rect.right() - 13.0, rect.center().y);
    widgets::paint_icon(ui, caret, icon::DOWN, 13.0, pal().weak);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Okładka gry albo jej zastępstwo z pierwszą literą nazwy.
pub(super) fn game_cover(ui: &Ui, rect: Rect, name: &str, cover: Option<&TextureHandle>) {
    if let Some(texture) = cover {
        widgets::cover(ui, texture, rect, 3, 0.3);
        return;
    }
    let cover = crate::art::placeholder(ui.ctx(), name);
    widgets::cover(ui, &cover, rect, 3, 0.5);
    widgets::initial(ui, rect, name);
}

fn game_row(ui: &mut Ui, selected: bool, name: &str, cover: Option<&TextureHandle>) -> Response {
    let size = vec2(ui.available_width(), 52.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, name));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let shown = if selected { 1.0 } else { hover };
    let fill = pal().text.gamma_multiply(0.09 * shown);
    ui.painter()
        .rect_filled(rect, f32::from(theme::RADIUS), fill);
    let picture = Rect::from_min_size(rect.min + vec2(8.0, 5.0), vec2(28.0, 42.0));
    game_cover(ui, picture, name, cover);
    let color = pal().weak.lerp_to_gamma(pal().text, shown);
    ui.painter().text(
        pos2(picture.right() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        theme::semibold(15.0),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn toast(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(6)
        .shadow(ui.visuals().popup_shadow)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn drop_overlay(ctx: &Context, text: &str) {
    if ctx.input(|i| i.raw.hovered_files.is_empty()) {
        return;
    }
    let layer = egui::LayerId::new(Order::Foreground, egui::Id::unique("upuszczanie"));
    let painter = ctx.layer_painter(layer);
    let rect = ctx.content_rect();
    let accent = theme::accent(ctx);
    painter.rect_filled(rect, 0.0, pal().background.gamma_multiply(0.9));
    painter.rect(
        rect.shrink(24.0),
        6.0,
        accent.gamma_multiply(0.07),
        Stroke::new(2.0, accent),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center() - vec2(0.0, 34.0),
        Align2::CENTER_CENTER,
        icon::DROP,
        theme::icons(54.0),
        accent,
    );
    painter.text(
        rect.center() + vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        text,
        theme::title(32.0),
        pal().text,
    );
}
