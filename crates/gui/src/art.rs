//! Grafiki z dysku: banery i okładki z pamięci Steama oraz miniatury zainstalowanych modów.

use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::ecolor::{hsv_from_rgb, rgb_from_hsv};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use modnet_core::steam::{self, Artwork};

use crate::task::Task;
use crate::theme;

const MAX_SIDE: u32 = 4096;
/// Większe obrazy z internetu zmniejszamy, bo okno i tak ich nie pokaże w całości.
const PREVIEW_SIDE: u32 = 1280;
const MAX_FILE: u64 = 16 * 1024 * 1024;
/// Tyle plików wczytujemy naraz.
const MAX_LOADING: usize = 4;
const HUES: usize = 24;

pub struct Picture {
    pub texture: TextureHandle,
    /// Najmocniejszy kolor obrazu, rozjaśniony tak, by był czytelny na ciemnym tle.
    pub accent: Option<Color32>,
}

/// Pobiera okładkę gry o podanym numerze w Steamie.
pub type CoverSource = Arc<dyn Fn(u32) -> Option<Vec<u8>> + Send + Sync>;

enum Slot {
    Loading(Task<Option<(ColorImage, Option<Color32>)>>),
    Ready(Option<Picture>),
}

pub struct Art {
    steam_dirs: Vec<PathBuf>,
    /// Skąd brać okładki, których nie ma w Steamie na dysku, i gdzie je zapisywać.
    covers: Option<(CoverSource, PathBuf)>,
    games: HashMap<u32, Artwork>,
    /// Pliki w kolorze i w odcieniach szarości.
    files: HashMap<(PathBuf, bool), Slot>,
}

impl Art {
    pub fn new(steam_dirs: Vec<PathBuf>, covers: Option<(CoverSource, PathBuf)>) -> Self {
        Self {
            steam_dirs,
            covers,
            games: HashMap::new(),
            files: HashMap::new(),
        }
    }

    pub fn game(&mut self, app_id: Option<u32>) -> Artwork {
        let Some(app_id) = app_id else {
            return Artwork::default();
        };
        let dirs = &self.steam_dirs;
        self.games
            .entry(app_id)
            .or_insert_with(|| steam::artwork(dirs, app_id))
            .clone()
    }

    /// Obraz albo `None`, gdy go nie ma lub jeszcze się wczytuje.
    pub fn get(&mut self, ctx: &Context, path: Option<&Path>) -> Option<&Picture> {
        self.fetch(ctx, path?, false, None)
    }

    /// Obraz dopiero się wczyta, więc nie wiadomo, czy w ogóle jest.
    pub fn is_loading(&self, path: &Path) -> bool {
        let slot = self.files.get(&(path.to_path_buf(), false));
        !matches!(slot, Some(Slot::Ready(_)))
    }

    /// Okładka gry z dysku albo z internetu; `gray` usuwa z niej kolory.
    pub fn cover(
        &mut self,
        ctx: &Context,
        app_id: Option<u32>,
        gray: bool,
    ) -> Option<&TextureHandle> {
        let picture = if let Some(path) = self.game(app_id).cover {
            self.fetch(ctx, &path, gray, None)
        } else {
            let app_id = app_id?;
            let (source, dir) = self.covers.clone()?;
            let path = dir.join(format!("{app_id}.jpg"));
            self.fetch(ctx, &path, gray, Some((source, app_id)))
        };
        picture.map(|picture| &picture.texture)
    }

    fn fetch(
        &mut self,
        ctx: &Context,
        path: &Path,
        gray: bool,
        remote: Option<(CoverSource, u32)>,
    ) -> Option<&Picture> {
        let key = (path.to_path_buf(), gray);
        if !self.files.contains_key(&key) {
            let loading = self.files.values();
            let loading = loading.filter(|s| matches!(s, Slot::Loading(_))).count();
            if loading >= MAX_LOADING {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return None;
            }
            let file = path.to_path_buf();
            let task = Task::spawn(ctx, move || {
                if let Some((source, app_id)) = remote.filter(|_| !file.is_file()) {
                    let bytes = source(app_id)?;
                    // Zapis się nie uda, gdy dysk jest pełny; okładkę i tak da się pokazać.
                    let _ = store(&file, gray, &bytes);
                    return prepare(&bytes, gray);
                }
                load(&file, gray)
            });
            self.files.insert(key.clone(), Slot::Loading(task));
        }
        let slot = self.files.get_mut(&key)?;
        if let Slot::Loading(task) = slot
            && let Some(result) = task.poll()
        {
            *slot = Slot::Ready(result.flatten().map(|(image, accent)| Picture {
                texture: ctx.load_texture(
                    format!("{}{}", path.display(), if gray { " (szary)" } else { "" }),
                    image,
                    TextureOptions::LINEAR,
                ),
                accent,
            }));
        }
        match slot {
            Slot::Ready(picture) => picture.as_ref(),
            Slot::Loading(_) => None,
        }
    }

    /// Każe wczytać plik od nowa, bo właśnie się zmienił.
    pub fn forget_missing(&mut self) {
        self.files
            .retain(|_, slot| !matches!(slot, Slot::Ready(None)));
    }
}

/// Zapisuje w całości albo wcale, żeby przerwany zapis nie zostawił uszkodzonego obrazu.
fn store(path: &Path, gray: bool, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = path.with_extension(if gray { "czesc-s" } else { "czesc" });
    fs::write(&part, bytes)?;
    fs::rename(part, path)
}

fn load(path: &Path, gray: bool) -> Option<(ColorImage, Option<Color32>)> {
    if fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    prepare(&fs::read(path).ok()?, gray)
}

fn prepare(bytes: &[u8], gray: bool) -> Option<(ColorImage, Option<Color32>)> {
    if gray {
        let image = open(bytes, MAX_SIDE)?.grayscale().to_rgba8();
        return Some((to_color_image(&image), None));
    }
    let image = decode(bytes, MAX_SIDE)?;
    let accent = accent(image.pixels());
    Some((image, accent))
}

pub fn decode(bytes: &[u8], max_side: u32) -> Option<ColorImage> {
    Some(to_color_image(&open(bytes, max_side)?.to_rgba8()))
}

/// Obraz z internetu, zmniejszony do rozmiaru przydatnego w oknie.
pub fn decode_preview(bytes: &[u8]) -> Option<ColorImage> {
    let image = open(bytes, MAX_SIDE)?;
    let image = if image.width().max(image.height()) > PREVIEW_SIDE {
        image.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE)
    } else {
        image
    };
    Some(to_color_image(&image.to_rgba8()))
}

fn to_color_image(image: &image::RgbaImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

fn open(bytes: &[u8], max_side: u32) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    // Cudzy obraz nie może zająć dowolnej ilości pamięci.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// Okładka moda bez obrazu: przejście kolorów, zawsze takie samo dla tego samego klucza.
pub fn placeholder(ctx: &Context, key: &str) -> TextureHandle {
    let sum = key
        .bytes()
        .fold(7u32, |sum, byte| sum.wrapping_mul(31) ^ u32::from(byte));
    let index = sum as usize % HUES;
    let id = egui::Id::unique(("okladka", index));
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let (width, height) = (48, 27);
    let hue = index as f32 / HUES as f32;
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let along = (x as f32 / width as f32 + 1.0 - y as f32 / height as f32) / 2.0;
        let color = rgb_from_hsv((
            (hue + 0.09 * along).fract(),
            0.62 - 0.12 * along,
            0.16 + 0.34 * along,
        ));
        let [r, g, b] = color.map(|c| (c * 255.0).round() as u8);
        image::Rgba([r, g, b, 255])
    });
    let name = format!("okladka {index}");
    let texture = ctx.load_texture(name, to_color_image(&image), TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

/// Najczęstszy wyrazisty odcień. `None` dla obrazów szarych.
fn accent(pixels: &[Color32]) -> Option<Color32> {
    // Najwyżej kilkadziesiąt tysięcy próbek; nieparzysty krok nie trafia w same kolumny.
    let step = (pixels.len() / 40_000).max(1) | 1;
    let mut bins = [(0.0f32, 0.0f32, 0.0f32); HUES];
    let mut samples = 0u32;
    for pixel in pixels.iter().step_by(step) {
        samples += 1;
        let [r, g, b, _] = pixel.to_array().map(|c| f32::from(c) / 255.0);
        let (hue, saturation, value) = hsv_from_rgb([r, g, b]);
        if saturation > 0.35 && value > 0.25 {
            let weight = saturation * value;
            let bin = &mut bins[(hue * HUES as f32) as usize % HUES];
            bin.0 += weight;
            bin.1 += weight * hue;
            bin.2 += weight * saturation;
        }
    }
    let (weight, hue, saturation) = bins.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    if samples == 0 || weight < samples as f32 * 0.02 {
        return None;
    }
    let hue = hue / weight;
    let mut saturation = (saturation / weight).clamp(0.55, 0.85);
    loop {
        let color = rgb_from_hsv((hue, saturation, 1.0)).map(|c| (c * 255.0).round() as u8);
        let color = Color32::from_rgb(color[0], color[1], color[2]);
        // Niebieskie i fioletowe trzeba rozjaśnić, żeby tekst był czytelny.
        if theme::luminance(color) >= 0.24 || saturation <= 0.2 {
            return Some(color);
        }
        saturation -= 0.05;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_is_readable_and_ignores_gray() {
        let gray = vec![Color32::from_gray(90); 1000];
        assert_eq!(accent(&gray), None);
        assert_eq!(accent(&[]), None);

        let mut orange = gray.clone();
        orange.extend(vec![Color32::from_rgb(240, 80, 0); 600]);
        let color = accent(&orange).unwrap();
        assert!(color.r() > 240 && color.b() < color.g() && color.g() < color.r());

        let blue = accent(&[Color32::from_rgb(10, 10, 200); 500]).unwrap();
        assert!(theme::luminance(blue) >= 0.24);
    }
}
