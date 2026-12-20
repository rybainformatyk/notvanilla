//! Kolory, kroje pisma i ogólny styl okna.

use std::cell::Cell;
use std::sync::Arc;

use crate::lang::tr;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Id,
    Margin, RichText, Shadow, Stroke, TextStyle, Theme, Vec2, Visuals,
};

/// Kolory okna w jednym z motywów.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub light: bool,
    /// Kolor programu; używany też, gdy gra nie ma grafiki, z której można wziąć własny.
    pub brand: Color32,
    pub success: Color32,
    pub info: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub background: Color32,
    /// Okna i menu leżące nad resztą.
    pub panel: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub border: Color32,
    field: Color32,
    strong_border: Color32,
}

const DARK: Palette = Palette {
    light: false,
    brand: Color32::from_rgb(255, 122, 61),
    success: Color32::from_rgb(96, 211, 148),
    info: Color32::from_rgb(134, 182, 255),
    warn: Color32::from_rgb(245, 196, 94),
    danger: Color32::from_rgb(255, 120, 112),
    text: Color32::from_rgb(242, 242, 244),
    weak: Color32::from_rgb(163, 166, 174),
    background: Color32::from_rgb(10, 10, 12),
    panel: Color32::from_rgb(20, 20, 23),
    surface: Color32::from_rgb(24, 25, 28),
    raised: Color32::from_rgb(46, 48, 53),
    border: Color32::from_rgb(48, 50, 56),
    field: Color32::from_rgb(8, 8, 10),
    strong_border: Color32::from_rgb(84, 87, 96),
};

const LIGHT: Palette = Palette {
    light: true,
    brand: Color32::from_rgb(196, 70, 16),
    success: Color32::from_rgb(20, 112, 66),
    info: Color32::from_rgb(28, 88, 184),
    warn: Color32::from_rgb(134, 84, 0),
    danger: Color32::from_rgb(186, 36, 30),
    text: Color32::from_rgb(20, 21, 24),
    weak: Color32::from_rgb(86, 90, 99),
    background: Color32::from_rgb(236, 237, 240),
    panel: Color32::from_rgb(250, 250, 251),
    surface: Color32::from_rgb(252, 252, 253),
    raised: Color32::from_rgb(221, 223, 228),
    border: Color32::from_rgb(206, 209, 215),
    field: Color32::WHITE,
    strong_border: Color32::from_rgb(150, 154, 163),
};

thread_local! {
    /// Okno rysuje się w jednym wątku, więc paleta nie musi być globalna.
    static PALETTE: Cell<Palette> = const { Cell::new(DARK) };
}

pub fn pal() -> Palette {
    PALETTE.get()
}

pub const RADIUS: u8 = 4;

/// Ikony z kroju Phosphor (`assets/fonts`).
pub mod icon {
    pub const SEARCH: &str = "\u{e30c}";
    pub const HEART: &str = "\u{e2a8}";
    pub const TRASH: &str = "\u{e4a6}";
    pub const PLUS: &str = "\u{e3d4}";
    pub const FOLDER: &str = "\u{e256}";
    pub const DOWNLOAD: &str = "\u{e20c}";
    pub const CHECK: &str = "\u{e182}";
    pub const SUCCESS: &str = "\u{e184}";
    pub const WARNING: &str = "\u{e4e0}";
    pub const ERROR: &str = "\u{e4e2}";
    pub const CLOSE: &str = "\u{e4f6}";
    pub const GAME: &str = "\u{e26e}";
    pub const MOD: &str = "\u{e596}";
    pub const ARCHIVE: &str = "\u{eb2a}";
    pub const REPAIR: &str = "\u{e5d4}";
    pub const POWER: &str = "\u{e3da}";
    pub const OPEN: &str = "\u{e5de}";
    pub const SHIELD: &str = "\u{e40c}";
    pub const RETRY: &str = "\u{e036}";
    pub const OFFLINE: &str = "\u{e4f2}";
    pub const DROP: &str = "\u{e010}";
    pub const SETTINGS: &str = "\u{e272}";
    pub const PLAY: &str = "\u{e3d0}";
    pub const NETWORK: &str = "\u{e288}";
    pub const SHARE: &str = "\u{e408}";
    pub const USERS: &str = "\u{e68e}";
    pub const UPDATE: &str = "\u{e030}";
    pub const COPY: &str = "\u{e1ca}";
    pub const UPLOAD: &str = "\u{e4c0}";
    pub const PREVIOUS: &str = "\u{e138}";
    pub const NEXT: &str = "\u{e13a}";
    pub const BLOCK: &str = "\u{e3de}";
    pub const RAISE: &str = "\u{e52a}";
    pub const WAIT: &str = "\u{e2b2}";
    pub const UNDO: &str = "\u{e08a}";
    pub const HISTORY: &str = "\u{e1a0}";
    pub const DIAGNOSE: &str = "\u{e7ea}";
    pub const HUNT: &str = "\u{e1d6}";
    pub const SAVES: &str = "\u{e248}";
    pub const SLIDERS: &str = "\u{e434}";
    pub const LINK: &str = "\u{e2e2}";
    pub const DISK: &str = "\u{e29e}";
    pub const LIST: &str = "\u{e2f2}";
    pub const TILES: &str = "\u{e464}";
    pub const DOWN: &str = "\u{e136}";
    pub const SAVED: &str = "\u{e0ea}";
    pub const WORKS: &str = "\u{e48e}";
    pub const BROKEN: &str = "\u{e48c}";
    pub const PACKS: &str = "\u{e466}";
    pub const DESKTOP: &str = "\u{e560}";
    pub const CHECKED: &str = "\u{e186}";
    pub const UNCHECKED: &str = "\u{e45e}";
    pub const CLEAN: &str = "\u{ec54}";
}

const SEMIBOLD: &str = "semibold";
const TITLE: &str = "tytul";
const ICONS: &str = "ikony";

fn named(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, named(SEMIBOLD))
}

pub fn title(size: f32) -> FontId {
    FontId::new(size, named(TITLE))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, named(ICONS))
}

pub fn bold(text: impl AsRef<str>, size: f32) -> RichText {
    RichText::new(tr(text.as_ref()))
        .font(semibold(size))
        .color(pal().text)
}

pub fn weak(text: impl AsRef<str>) -> RichText {
    RichText::new(tr(text.as_ref())).color(pal().weak)
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let files: [(&str, &'static [u8]); 4] = [
        (
            "barlow",
            include_bytes!("../assets/fonts/Barlow-Regular.ttf"),
        ),
        (
            SEMIBOLD,
            include_bytes!("../assets/fonts/Barlow-SemiBold.ttf"),
        ),
        (
            TITLE,
            include_bytes!("../assets/fonts/BarlowCondensed-SemiBold.ttf"),
        ),
        (ICONS, include_bytes!("../assets/fonts/Phosphor-Bold.ttf")),
    ];
    for (name, bytes) in files {
        let data = Arc::new(FontData::from_static(bytes));
        fonts.font_data.insert(name.into(), data);
    }
    // Wbudowane kroje zostają na końcu dla znaków, których Barlow nie ma, np. greckich.
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let with_fallback = |name: &str| {
        let mut names = vec![name.to_owned()];
        names.extend(fallback.iter().cloned());
        names
    };
    fonts
        .families
        .insert(FontFamily::Proportional, with_fallback("barlow"));
    for name in [SEMIBOLD, TITLE, ICONS] {
        fonts.families.insert(named(name), with_fallback(name));
    }
    fonts
}

pub fn apply(ctx: &Context) {
    ctx.set_fonts(fonts());
    set_look(ctx, false);
}

/// Przełącza jasny i ciemny motyw.
pub fn set_look(ctx: &Context, light: bool) {
    let pal = if light { LIGHT } else { DARK };
    PALETTE.set(pal);
    ctx.set_theme(if light { Theme::Light } else { Theme::Dark });
    let mut visuals = if light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.panel_fill = pal.background;
    visuals.window_fill = pal.panel;
    visuals.window_stroke = Stroke::new(1.0, pal.border);
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.popup_shadow = Shadow {
        offset: [0, 12],
        blur: 36,
        spread: 0,
        color: Color32::from_black_alpha(if light { 50 } else { 160 }),
    };
    visuals.extreme_bg_color = pal.field;
    visuals.hyperlink_color = pal.info;
    visuals.weak_text_color = Some(pal.weak);
    visuals.warn_fg_color = pal.warn;
    visuals.error_fg_color = pal.danger;
    let widgets = &mut visuals.widgets;
    for widget in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(RADIUS);
        widget.fg_stroke.color = pal.text;
    }
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    widgets.inactive.bg_fill = pal.raised;
    widgets.inactive.weak_bg_fill = pal.raised;
    widgets.inactive.bg_stroke = Stroke::new(1.0, pal.strong_border);
    let hovered = pal.raised.lerp_to_gamma(pal.text, 0.1);
    widgets.hovered.bg_fill = hovered;
    widgets.hovered.weak_bg_fill = hovered;
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.icon_width = 18.0;
        style.spacing.icon_width_inner = 11.0;
        style.interaction.selectable_labels = false;
        style.text_styles = [
            (TextStyle::Heading, title(30.0)),
            (TextStyle::Body, FontId::proportional(15.5)),
            (TextStyle::Button, semibold(15.0)),
            (TextStyle::Small, FontId::proportional(13.5)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
        ]
        .into();
    });
    // Kolor gry trzeba wpisać do nowego stylu od początku.
    ctx.data_mut(|data| data.remove::<Color32>(accent_id()));
    set_accent(ctx, None);
}

fn accent_id() -> Id {
    Id::unique("kolor gry")
}

/// Kolor wiodący: z grafiki wybranej gry albo domyślny.
pub fn accent(ctx: &Context) -> Color32 {
    ctx.data(|data| data.get_temp(accent_id()))
        .unwrap_or(pal().brand)
}

pub fn set_accent(ctx: &Context, color: Option<Color32>) {
    let mut color = color.unwrap_or(pal().brand);
    // Na jasnym tle kolor z grafiki musi być ciemniejszy, żeby dało się go odczytać.
    while pal().light && luminance(color) > 0.16 {
        color = color.lerp_to_gamma(Color32::BLACK, 0.08);
    }
    if ctx.data(|data| data.get_temp(accent_id())) == Some(color) {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(accent_id(), color));
    ctx.global_style_mut(|style| {
        style.visuals.selection.bg_fill = color.gamma_multiply(0.35);
        style.visuals.selection.stroke = Stroke::new(1.5, color);
        style.visuals.text_cursor.stroke = Stroke::new(2.0, color);
    });
}

/// Jasność postrzegana, od 0 do 1.
pub fn luminance(color: Color32) -> f32 {
    let channel = |value: u8| (f32::from(value) / 255.0).powf(2.2);
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

/// Kolor tekstu czytelny na podanym tle.
pub fn text_on(background: Color32) -> Color32 {
    if luminance(background) > 0.2 {
        Color32::from_rgb(18, 16, 14)
    } else {
        Color32::WHITE
    }
}

pub fn card() -> Frame {
    Frame::new()
        .fill(pal().surface.gamma_multiply(0.88))
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(16, 14))
}
