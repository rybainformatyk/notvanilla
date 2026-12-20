//! Strona startowa: duża gra, przycisk „Graj” i półka z pozostałymi grami.

use egui::{
    Align, CursorIcon, Image, Label, Layout, Rect, Response, RichText, Role, ScrollArea, Sense,
    Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, WidgetInfo, vec2,
};

use super::screens::{BOTTOM_SPACE, game_cover};
use super::tools::Tool;
use super::{App, Notice, Tab};
use crate::jobs::{self, Game};
use crate::lang::tr;
use crate::theme::{self, icon, pal};
use crate::widgets::{self, Btn};

const COVER: egui::Vec2 = egui::Vec2::new(120.0, 180.0);
const CAPTION: f32 = 26.0;
/// Miejsce na logo albo nazwę gry.
const TITLE: f32 = 150.0;
/// Wysokość strony do końca pierwszego rzędu gier.
const PAGE: f32 = 628.0;
/// Tyle wystaje drugi rząd gier, żeby było widać, że można przewinąć.
const PEEK: f32 = 46.0;

impl App {
    /// Każda część ma stałe miejsce, więc zmiana gry niczego nie przesuwa.
    pub(super) fn start_tab(&mut self, ui: &mut Ui, game: &Game) {
        let free = ui.available_height();
        let loaded = self.view.is_some();
        let id = egui::Id::unique("dane gry");
        let shown = ui.ctx().animate_bool_with_time(id, loaded, 0.2);
        ScrollArea::vertical()
            .id_salt("start")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space((free - PAGE - PEEK).max(12.0));
                let bottom = Layout::bottom_up(Align::Min);
                slot(ui, TITLE, bottom, |ui| self.game_title(ui, game));
                ui.add_space(6.0);
                let row = Layout::left_to_right(Align::Center);
                slot(ui, 20.0, row, |ui| {
                    let path = RichText::new(game.root.display().to_string());
                    ui.add(Label::new(path.color(pal().weak).small()).truncate());
                });
                ui.add_space(12.0);
                slot(ui, 56.0, row, |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    self.play_button(ui, game, true);
                    if self.view.is_none() {
                        self.slow_spinner(ui);
                        return;
                    }
                    ui.multiply_opacity(shown);
                    let empty = self.view.as_ref().is_some_and(|v| v.state.mods.is_empty());
                    if empty && self.can_browse() {
                        let button = Btn::secondary("Znajdź mody").icon(icon::SEARCH).large();
                        if ui.add(button).clicked() {
                            self.switch_tab(Tab::Browse);
                        }
                    }
                    self.mode_button(ui, true);
                    ui.add_space(6.0);
                    self.mode_label(ui);
                });
                ui.add_space(14.0);
                slot(ui, 64.0, Layout::top_down(Align::Min), |ui| {
                    ui.multiply_opacity(shown);
                    ui.set_max_width(ui.available_width().min(760.0));
                    self.status_card(ui, game, true);
                });
                ui.add_space(8.0);
                slot(ui, 30.0, row, |ui| {
                    ui.multiply_opacity(shown);
                    self.shortcuts_row(ui, game);
                });
                ui.add_space(14.0);
                self.shelf(ui);
                ui.add_space(BOTTOM_SPACE * 0.4);
            });
    }

    fn game_title(&mut self, ui: &mut Ui, game: &Game) {
        let name = &game.profile.name;
        // Logo są zwykle białe, więc na jasnym tle zastępuje je napis.
        let logo = self.art.game(game.profile.steam_app_id).logo;
        let logo = logo.filter(|_| !pal().light);
        if let Some(logo) = self.art.get(ui.ctx(), logo.as_deref()) {
            let full = logo.texture.resolution_vec2();
            let size = full * (420.0 / full.x).min(TITLE / full.y);
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, name));
            Image::from_texture(&logo.texture).paint_at(ui, rect);
        } else if logo.is_none_or(|path| !self.art.is_loading(&path)) {
            // Długa nazwa dostaje mniejszą czcionkę, żeby zmieścić się w jednej linii.
            let width = ui.available_width();
            let font = [76.0, 60.0, 46.0].into_iter().find(|size| {
                let font = theme::title(*size);
                let text = ui.painter().layout_no_wrap(name.clone(), font, pal().text);
                text.size().x <= width
            });
            let text = RichText::new(name).font(theme::title(font.unwrap_or(36.0)));
            ui.add(Label::new(text).truncate());
        }
    }

    /// Najczęstsze czynności poza samym graniem.
    fn shortcuts_row(&mut self, ui: &mut Ui, game: &Game) {
        let last = self.view.as_ref().and_then(|view| view.history.first());
        let last = last.map(|change| (change.id, change.action.clone()));
        let has_mods = self.view.as_ref().is_some_and(|v| !v.state.mods.is_empty());
        let idle = !self.is_working();
        let button = Btn::ghost("Otwórz folder gry").icon(icon::FOLDER).small();
        if ui.add(button).clicked()
            && let Err(error) = game.open_folder()
        {
            let text = format!("Nie udało się otworzyć folderu: {error}");
            self.notice = Some(Notice::error(text));
        }
        let button = Btn::ghost("Kopia zapisów gry").icon(icon::SAVES).small();
        if !game.profile.saves.is_empty() && ui.add(button).clicked() {
            self.open_tool(Tool::Saves);
        }
        let button = Btn::ghost("Gra nie działa?").icon(icon::DIAGNOSE).small();
        if has_mods && ui.add(button).clicked() {
            self.open_tool(Tool::Diagnosis);
        }
        if let Some((id, action)) = last {
            let label = format!("Cofnij: {action}");
            let mut short: String = label.chars().take(UNDO_LENGTH).collect();
            if short.len() < label.len() {
                short.push('…');
            }
            let button = Btn::ghost(&short).label(&label).icon(icon::UNDO).small();
            if ui.add_enabled(idle, button).clicked() {
                self.undo(ui.ctx(), id);
            }
        }
    }

    /// Gry na komputerze, a po nich te, które NotVanilla obsługuje, ale ich nie znalazł.
    pub(super) fn shelf(&mut self, ui: &mut Ui) {
        let idle = !self.is_working();
        let (mut chosen, mut pick, mut steam) = (None, false, None);
        slot(ui, 34.0, Layout::left_to_right(Align::Center), |ui| {
            ui.label(RichText::new(tr("Gry")).font(theme::title(24.0)));
            if self.game_scan.is_some() {
                ui.add(egui::Spinner::new().size(14.0).color(pal().weak));
                ui.label(theme::weak("Szukam gier na dyskach").small());
            }
        });
        ui.add_space(8.0);
        let absent: Vec<_> = self
            .profiles
            .iter()
            .filter(|profile| self.games.iter().all(|game| game.profile.id != profile.id))
            .map(|profile| (profile.name.clone(), profile.steam_app_id))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 10.0);
            // Wczytywanie gry trwa chwilę, więc karty nie mogą wtedy przygasać: to by migało.
            let sense = if idle { Sense::click() } else { Sense::hover() };
            for (index, game) in self.games.iter().enumerate() {
                let app_id = game.profile.steam_app_id;
                let cover = self.art.cover(ui.ctx(), app_id, false);
                let state = if index == self.selected {
                    CardState::Selected
                } else {
                    CardState::Installed
                };
                if shelf_card(ui, &game.profile.name, cover, state, sense).clicked() {
                    chosen = Some(index);
                }
            }
            pick = add_card(ui, sense).clicked();
            for (name, app_id) in absent {
                let cover = self.art.cover(ui.ctx(), app_id, true);
                let card = shelf_card(ui, &name, cover, CardState::Absent, sense);
                egui::Popup::menu(&card).show(|ui| {
                    ui.set_width(240.0);
                    ui.label(theme::weak("Nie ma jej na tym komputerze.").small());
                    let button = Btn::ghost("Zainstaluj przez Steam").icon(icon::DOWNLOAD);
                    if app_id.is_some() && ui.add(button).clicked() {
                        steam = app_id;
                    }
                    let button = Btn::ghost("Mam ją, wskaż folder").icon(icon::FOLDER);
                    pick |= ui.add(button).clicked();
                });
            }
        });
        if let Some(index) = chosen {
            self.select_game(index);
        }
        if let Some(Err(error)) = steam.map(jobs::install_from_steam) {
            let text = format!("Nie udało się otworzyć Steama: {error}");
            self.notice = Some(Notice::error(text));
        }
        if pick {
            self.choose_game_folder(ui.ctx());
        }
    }
}

/// Najdłuższy napis na przycisku cofania.
const UNDO_LENGTH: usize = 38;

/// Część strony o stałej wysokości, niezależnej od tego, co w niej jest.
fn slot(ui: &mut Ui, height: f32, layout: Layout, content: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    content(&mut child);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardState {
    Selected,
    Installed,
    /// Obsługiwana gra, której nie ma na tym komputerze.
    Absent,
}

fn shelf_card(
    ui: &mut Ui,
    name: &str,
    cover: Option<&TextureHandle>,
    state: CardState,
    sense: Sense,
) -> Response {
    let size = COVER + vec2(0.0, CAPTION);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let (selected, absent) = (state == CardState::Selected, state == CardState::Absent);
    let label = if absent {
        tr(&format!("Niezainstalowana: {name}")).into_owned()
    } else {
        name.to_owned()
    };
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, &label));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let chosen = response.id.with("wybrana");
    let chosen = ui.ctx().animate_bool(chosen, selected);
    let picture = Rect::from_min_size(rect.min, COVER);
    if absent && cover.is_none() {
        ui.painter().rect_filled(picture, 3.0, pal().raised);
        ui.painter().text(
            picture.center(),
            egui::Align2::CENTER_CENTER,
            name.chars().next().unwrap_or_default(),
            theme::title(64.0),
            pal().weak,
        );
    } else {
        game_cover(ui, picture, name, cover);
    }
    // Niewybrane gry są przygaszone, a pod kursorem wracają do pełnych kolorów.
    let dim = if absent { 0.68 } else { 0.45 * (1.0 - chosen) };
    let shade = dim * (1.0 - if absent { 0.45 * hover } else { hover });
    let shade = pal().background.gamma_multiply(shade);
    ui.painter().rect_filled(picture, 3.0, shade);
    if absent {
        let border = Stroke::new(1.0, pal().border);
        ui.painter()
            .rect_stroke(picture, 3.0, border, StrokeKind::Inside);
    }
    let focus = if response.has_focus() { 1.0 } else { chosen };
    if focus > 0.0 {
        let line = Stroke::new(3.0, theme::accent(ui.ctx()).gamma_multiply(focus));
        ui.painter()
            .rect_stroke(picture, 3.0, line, StrokeKind::Inside);
    }
    let caption = egui::pos2(rect.left(), picture.bottom() + 6.0);
    let mut text = egui::text::LayoutJob::simple_singleline(
        // Pełna nazwa nie mieści się pod okładką i wszystkie części wyglądałyby tak samo.
        name.replace("Grand Theft Auto:", "GTA")
            .replace("Grand Theft Auto", "GTA"),
        theme::semibold(13.5),
        pal().weak.lerp_to_gamma(pal().text, hover.max(chosen)),
    );
    text.wrap = egui::text::TextWrapping::truncate_at_width(COVER.x);
    let text = ui.painter().layout_job(text);
    ui.painter().galley(caption, text, pal().text);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn add_card(ui: &mut Ui, sense: Sense) -> Response {
    let label = tr("Wskaż folder gry");
    let (rect, response) = ui.allocate_exact_size(COVER + vec2(0.0, CAPTION), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label.as_ref()));
    let rect = Rect::from_min_size(rect.min, COVER);
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let color = pal().weak.lerp_to_gamma(pal().text, hover);
    ui.painter().rect(
        rect,
        3.0,
        pal().text.gamma_multiply(0.04 + 0.05 * hover),
        Stroke::new(1.0, pal().border),
        StrokeKind::Inside,
    );
    widgets::paint_icon(ui, rect.center(), icon::PLUS, 30.0, color);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}
