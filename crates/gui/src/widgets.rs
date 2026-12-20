//! Własne kontrolki, żeby przyciski, zakładki i obrazy wyglądały wszędzie tak samo.

use egui::emath::GuiRounding as _;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Image, Mesh, Pos2, Rect, Response, Role, Sense,
    Shape, Stroke, StrokeKind, TextureHandle, Ui, Vec2, Widget, WidgetInfo, pos2, vec2,
};

use crate::lang::tr;
use crate::theme::{self, pal};

/// Wysokość górnego paska.
pub const TOP_BAR: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
    /// Usuwanie na liście: spokojne, dopóki nie najedzie się kursorem.
    Remove,
    /// Potwierdzenie usunięcia.
    Danger,
}

pub struct Btn<'a> {
    text: &'a str,
    label: Option<String>,
    icon: Option<&'static str>,
    kind: Kind,
    size: BtnSize,
    icon_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnSize {
    Small,
    Normal,
    Large,
}

impl<'a> Btn<'a> {
    fn new(text: &'a str, kind: Kind) -> Self {
        Self {
            text,
            label: None,
            icon: None,
            kind,
            size: BtnSize::Normal,
            icon_only: false,
        }
    }

    pub fn primary(text: &'a str) -> Self {
        Self::new(text, Kind::Primary)
    }

    pub fn secondary(text: &'a str) -> Self {
        Self::new(text, Kind::Secondary)
    }

    pub fn ghost(text: &'a str) -> Self {
        Self::new(text, Kind::Ghost)
    }

    pub fn remove(text: &'a str) -> Self {
        Self::new(text, Kind::Remove)
    }

    pub fn danger(text: &'a str) -> Self {
        Self::new(text, Kind::Danger)
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn small(mut self) -> Self {
        self.size = BtnSize::Small;
        self
    }

    /// Najważniejszy przycisk ekranu.
    pub fn large(mut self) -> Self {
        self.size = BtnSize::Large;
        self
    }

    /// Sama ikona; tekst trafia do podpowiedzi i czytników ekranu.
    pub fn icon_only(mut self) -> Self {
        self.icon_only = true;
        self
    }

    /// Dokładniejsza nazwa dla czytników ekranu.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Tło i kolor tekstu dla stopnia najechania od 0 do 1.
    fn colors(&self, ui: &Ui, hover: f32, pressed: bool) -> (Color32, Color32) {
        let lighten = |color: Color32| {
            let color = color.lerp_to_gamma(pal().weak, 0.22 * hover);
            if pressed {
                color.lerp_to_gamma(pal().weak, 0.3)
            } else {
                color
            }
        };
        match self.kind {
            Kind::Primary => {
                let accent = theme::accent(ui.ctx());
                let fill = pal().text.lerp_to_gamma(accent, hover);
                let color = pal()
                    .background
                    .lerp_to_gamma(theme::text_on(accent), hover);
                (if pressed { lighten(fill) } else { fill }, color)
            }
            Kind::Danger => (
                lighten(theme::pal().danger),
                theme::text_on(theme::pal().danger),
            ),
            Kind::Secondary => (lighten(theme::pal().raised), theme::pal().text),
            Kind::Ghost => (
                pal().text.gamma_multiply(0.1 * hover),
                theme::pal().weak.lerp_to_gamma(theme::pal().text, hover),
            ),
            Kind::Remove => (
                theme::pal().danger.gamma_multiply(0.16 * hover),
                theme::pal().weak.lerp_to_gamma(theme::pal().danger, hover),
            ),
        }
    }
}

impl Widget for Btn<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let (height, font, padding) = match self.size {
            BtnSize::Small => (30.0, 14.0, 11.0),
            BtnSize::Normal => (40.0, 15.0, 17.0),
            BtnSize::Large => (56.0, 24.0, 30.0),
        };
        let layout = |text: &str, font| {
            ui.painter()
                .layout_no_wrap(tr(text).into_owned(), font, Color32::PLACEHOLDER)
        };
        let icon = self.icon.map(|i| layout(i, theme::icons(font + 2.0)));
        let face = if self.size == BtnSize::Large {
            theme::title(font)
        } else {
            theme::semibold(font)
        };
        let text = (!self.icon_only).then(|| layout(self.text, face));
        let icon_width = icon.as_ref().map_or(0.0, |g| g.size().x);
        let text_width = text.as_ref().map_or(0.0, |g| g.size().x);
        let gap = if icon.is_some() && text.is_some() {
            7.0
        } else {
            0.0
        };
        let content = icon_width + gap + text_width;
        let width = if self.icon_only {
            height
        } else {
            content + 2.0 * padding
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let label = self.label.as_deref().unwrap_or(self.text);
        let label = tr(label).into_owned();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &label));
        if ui.is_rect_visible(rect) {
            let hover = ui.ctx().animate_bool(response.id, response.hovered());
            let (fill, color) = self.colors(
                ui,
                hover,
                response.is_pointer_button_down_on() && hover > 0.0,
            );
            ui.painter()
                .rect_filled(rect, f32::from(theme::RADIUS), fill);
            if response.has_focus() {
                let ring = Stroke::new(2.0, theme::pal().text);
                ui.painter()
                    .rect_stroke(rect.expand(2.0), 6.0, ring, StrokeKind::Outside);
            }
            let mut x = rect.center().x - content / 2.0;
            for (galley, advance) in [(icon, icon_width + gap), (text, text_width)] {
                if let Some(galley) = galley {
                    let y = rect.center().y - galley.size().y / 2.0;
                    let position = pos2(x, y).round_to_pixels(ui.pixels_per_point());
                    ui.painter().galley(position, galley, color);
                    x += advance;
                }
            }
        }
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if self.icon_only {
            response.on_hover_text(label)
        } else {
            response
        }
    }
}

/// Pozycja menu na górnym pasku, z kreską w kolorze gry.
pub fn tab(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let label = tr(label);
    let label = label.as_ref();
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), theme::title(20.0), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x, TOP_BAR);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), selected, label));
    let shown = ui.ctx().animate_bool(response.id, selected);
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("kursor"), response.hovered());
    let color = theme::pal()
        .weak
        .lerp_to_gamma(theme::pal().text, shown.max(hover));
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(rect.left(), y), galley, color);
    let line = Rect::from_center_size(
        pos2(rect.center().x, rect.bottom() - 1.5),
        vec2(rect.width() * shown, 3.0),
    );
    let accent = theme::accent(ui.ctx()).gamma_multiply(shown);
    ui.painter().rect_filled(line, 1.5, accent);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Licznik w kółku przy prawym górnym rogu elementu.
pub fn badge(ui: &Ui, beside: Rect, count: usize, color: Color32) {
    let center = pos2(beside.right() + 8.0, beside.center().y - 11.0);
    let text = if count > 9 {
        "9+".to_owned()
    } else {
        count.to_string()
    };
    ui.painter().circle_filled(center, 8.5, color);
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        text,
        theme::semibold(11.5),
        theme::pal().background,
    );
}

/// Przełącznik kilku opcji; zwraca nowo wybraną.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: T, options: &[(T, &str)]) -> Option<T> {
    let mut chosen = None;
    egui::Frame::new()
        .fill(theme::pal().surface.gamma_multiply(0.88))
        .stroke(Stroke::new(1.0, theme::pal().border))
        .corner_radius(theme::RADIUS)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for &(value, label) in options {
                let label = tr(label);
                let label = label.as_ref();
                let galley = ui.painter().layout_no_wrap(
                    label.to_owned(),
                    theme::semibold(14.5),
                    Color32::PLACEHOLDER,
                );
                let size = vec2(galley.size().x + 26.0, 32.0);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let selected = value == current;
                response.widget_info(|| {
                    WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label)
                });
                let shown = ui.ctx().animate_bool(response.id, selected);
                ui.painter()
                    .rect_filled(rect, 2.0, pal().text.gamma_multiply(shown));
                let color = if response.hovered() {
                    pal().text
                } else {
                    pal().weak
                };
                let color = color.lerp_to_gamma(pal().background, shown);
                let position = rect.center() - galley.size() / 2.0;
                ui.painter().galley(position, galley, color);
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                    chosen = Some(value);
                }
            }
        });
    chosen
}

/// Co zaszło w polu wyszukiwania.
pub struct Search {
    pub changed: bool,
    /// Enter albo wyczyszczenie: nie ma na co czekać.
    pub submitted: bool,
}

/// Pole wyszukiwania z ikoną i przyciskiem czyszczenia.
pub fn search(ui: &mut Ui, label: &str, hint: &str, query: &mut String, width: f32) -> Search {
    let id = ui.scope_id().with(label);
    let (label, hint) = (tr(label), tr(hint));
    let border = if ui.memory(|m| m.has_focus(id)) {
        theme::accent(ui.ctx())
    } else {
        theme::pal().border
    };
    let mut result = Search {
        changed: false,
        submitted: false,
    };
    egui::Frame::new()
        .fill(theme::pal().surface.gamma_multiply(0.88))
        .stroke(Stroke::new(1.0, border))
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin {
            left: 12,
            right: 5,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            let row = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(vec2(width, 32.0), row, |ui| {
                ui.set_width(width);
                icon(ui, theme::icon::SEARCH, 17.0, theme::pal().weak);
                let field = egui::TextEdit::singleline(query)
                    .id(id)
                    .hint_text(hint.as_ref())
                    .frame(egui::Frame::NONE)
                    .desired_width(ui.available_width() - 38.0);
                let response = ui.add(field);
                response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, label.as_ref()));
                result.changed = response.changed();
                result.submitted =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !query.is_empty() {
                    let clear = Btn::ghost("Wyczyść")
                        .icon(theme::icon::CLOSE)
                        .small()
                        .icon_only();
                    if ui.add(clear).clicked() {
                        query.clear();
                        result.submitted = true;
                    }
                }
            });
        });
    result
}

/// Przełącznik włączone/wyłączone.
pub fn switch(ui: &mut Ui, on: bool, label: &str) -> Response {
    let label = tr(label);
    let label = label.as_ref();
    let (rect, response) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, label));
    let shown = ui.ctx().animate_bool(response.id, on);
    let hover = if response.hovered() { 0.12 } else { 0.0 };
    let fill = theme::pal()
        .raised
        .lerp_to_gamma(theme::accent(ui.ctx()), shown)
        .lerp_to_gamma(theme::pal().text, hover);
    let track = rect.shrink2(vec2(0.0, 1.0));
    ui.painter().rect_filled(track, 4.0, fill);
    if response.has_focus() {
        let ring = Stroke::new(2.0, theme::pal().text);
        ui.painter()
            .rect_stroke(track.expand(2.0), 6.0, ring, StrokeKind::Outside);
    }
    let x = egui::lerp(track.left() + 10.0..=track.right() - 10.0, shown);
    let knob = theme::pal()
        .text
        .lerp_to_gamma(theme::text_on(theme::accent(ui.ctx())), shown);
    let knob_rect = Rect::from_center_size(pos2(x, track.center().y), vec2(14.0, 16.0));
    ui.painter().rect_filled(knob_rect, 2.0, knob);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Duża pierwsza litera nazwy na okładce zastępczej.
pub fn initial(ui: &Ui, rect: Rect, name: &str) {
    let Some(letter) = name.chars().find(|c| c.is_alphanumeric()) else {
        return;
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter.to_uppercase(),
        theme::title((rect.height() * 0.5).min(64.0)),
        Color32::WHITE.gamma_multiply(0.75),
    );
}

/// Data zmiany w słowach, np. „3 dni temu”.
pub fn ago(timestamp: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = now.saturating_sub(timestamp) / 86_400;
    let text: String = match days {
        0 => "dzisiaj".into(),
        1 => "wczoraj".into(),
        2..=59 => format!("{days} dni temu"),
        60..=364 => format!("{} mies. temu", days / 30),
        365..=729 => "rok temu".into(),
        _ => {
            let years = days / 365;
            let few = matches!(years % 10, 2..=4) && !matches!(years % 100, 12..=14);
            if few {
                format!("{years} lata temu")
            } else {
                format!("{years} lat temu")
            }
        }
    };
    tr(&text).into_owned()
}

/// Ikona o stałej szerokości, pomijana przez czytniki ekranu.
pub fn icon(ui: &mut Ui, glyph: &str, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size + 2.0), Sense::hover());
    paint_icon(ui, rect.center(), glyph, size, color);
}

pub fn paint_icon(ui: &Ui, center: Pos2, glyph: &str, size: f32, color: Color32) {
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        theme::icons(size),
        color,
    );
}

/// Obraz wypełniający całe pole; nadmiar jest przycinany, a nie rozciągany.
pub fn cover(
    ui: &Ui,
    texture: &TextureHandle,
    rect: Rect,
    radius: impl Into<CornerRadius>,
    anchor_y: f32,
) {
    cover_faded(ui, texture, rect, radius, anchor_y, 1.0);
}

/// To samo co `cover`, ale o podanej widoczności od 0 do 1.
pub fn cover_faded(
    ui: &Ui,
    texture: &TextureHandle,
    rect: Rect,
    radius: impl Into<CornerRadius>,
    anchor_y: f32,
    opacity: f32,
) {
    let size = texture.resolution_vec2();
    if size.x <= 0.0 || size.y <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let part = rect.size() / (size * scale);
    let min = pos2((1.0 - part.x) / 2.0, (1.0 - part.y) * anchor_y);
    Image::from_texture(texture)
        .uv(Rect::from_min_size(min, part))
        .tint(Color32::WHITE.gamma_multiply(opacity))
        .corner_radius(radius)
        .paint_at(ui, rect);
}

/// Przejście kolorów między rogami: lewy górny, prawy górny, prawy dolny, lewy dolny.
pub fn gradient(ui: &Ui, rect: Rect, colors: [Color32; 4]) {
    let mut mesh = Mesh::default();
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (position, color) in corners.into_iter().zip(colors) {
        mesh.colored_vertex(position, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(mesh));
}

/// Kolorowy pasek z ikoną i wyjaśnieniem.
pub fn strip(ui: &mut Ui, glyph: &str, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.1))
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin::symmetric(14, 11))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                icon(ui, glyph, 17.0, color);
                let text = egui::RichText::new(tr(text)).color(color);
                ui.add(egui::Label::new(text).wrap());
            });
        });
}

/// Pusty ekran: ikona, tytuł i wskazówka, co zrobić dalej.
pub fn empty_state(ui: &mut Ui, glyph: &str, title: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(26.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
        paint_icon(ui, rect.center(), glyph, 44.0, theme::accent(ui.ctx()));
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr(title)).font(theme::title(32.0)));
        ui.set_max_width(ui.available_width().min(480.0));
        ui.label(theme::weak(text));
        ui.add_space(8.0);
    });
}

/// Napis wyjaśniający, zawijany do szerokości miejsca.
pub fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(theme::weak(text)).wrap());
}

/// Zaokrąglenie obrazka na górze karty.
pub fn top_corners() -> CornerRadius {
    CornerRadius {
        nw: theme::RADIUS,
        ne: theme::RADIUS,
        sw: 0,
        se: 0,
    }
}

/// Pole wyboru rysowane na okładce moda; ikony dla stanu wyłączonego i włączonego.
pub fn tick(ui: &mut Ui, rect: Rect, on: bool, glyphs: [&str; 2], label: &str) -> Response {
    let label = tr(label).into_owned();
    let id = ui.scope_id().with(&label);
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, &label));
    let fill = if on {
        theme::accent(ui.ctx())
    } else {
        pal().background.gamma_multiply(0.82)
    };
    let radius = f32::from(theme::RADIUS);
    ui.painter().rect_filled(rect, radius, fill);
    let (glyph, color) = if on {
        (glyphs[1], theme::text_on(fill))
    } else {
        (glyphs[0], pal().text)
    };
    paint_icon(ui, rect.center(), glyph, 15.0, color);
    if response.has_focus() || response.hovered() {
        let ring = Stroke::new(1.5, pal().text);
        ui.painter()
            .rect_stroke(rect, radius, ring, StrokeKind::Inside);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Pozycja pionowego menu: ikona i nazwa, z kreską przy wybranej.
pub fn menu_item(ui: &mut Ui, selected: bool, glyph: &str, label: &str) -> Response {
    let label = tr(label);
    let size = vec2(ui.available_width(), 42.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), selected, label.as_ref()));
    let shown = ui.ctx().animate_bool(response.id, selected);
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("kursor"), response.hovered());
    let fill = pal().text.gamma_multiply((0.09 * shown).max(0.05 * hover));
    ui.painter()
        .rect_filled(rect, f32::from(theme::RADIUS), fill);
    let accent = theme::accent(ui.ctx());
    let line = Rect::from_min_size(rect.min, vec2(3.0, rect.height() * shown));
    ui.painter().rect_filled(line, 0.0, accent);
    let color = pal().weak.lerp_to_gamma(pal().text, shown.max(hover));
    let icon_at = pos2(rect.left() + 24.0, rect.center().y);
    paint_icon(ui, icon_at, glyph, 18.0, color);
    ui.painter().text(
        pos2(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label.as_ref(),
        theme::semibold(15.0),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Przełącznik z samych ikon, np. lista albo kafelki; zwraca nowo wybraną opcję.
pub fn icon_choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: T,
    options: &[(T, &'static str, &str)],
) -> Option<T> {
    let mut chosen = None;
    ui.spacing_mut().item_spacing.x = 2.0;
    for &(value, glyph, label) in options {
        let button = if value == current {
            Btn::secondary(label)
        } else {
            Btn::ghost(label)
        };
        let button = button.icon(glyph).small().icon_only();
        if ui.add(button).clicked() && value != current {
            chosen = Some(value);
        }
    }
    chosen
}
