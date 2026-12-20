//! Wyszukiwanie gier zainstalowanych przez Steam.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::profile::{GameProfile, Profiles};
use crate::relpath::RelPath;

#[derive(Debug, Clone)]
pub struct Installation {
    pub profile: GameProfile,
    pub root: PathBuf,
}

pub fn discover(profiles: &Profiles) -> Vec<Installation> {
    discover_in(&install_dirs(), profiles)
}

pub fn discover_in(steam_dirs: &[PathBuf], profiles: &Profiles) -> Vec<Installation> {
    let libraries: BTreeSet<PathBuf> = steam_dirs
        .iter()
        .flat_map(|dir| {
            let index = fs::read_to_string(dir.join("steamapps/libraryfolders.vdf"));
            let extra = index
                .map(|text| vdf_values(&text, "path"))
                .unwrap_or_default();
            [dir.clone()]
                .into_iter()
                .chain(extra.into_iter().map(PathBuf::from))
        })
        .filter_map(|dir| dunce::canonicalize(dir).ok())
        .collect();
    let mut found = Vec::new();
    for library in &libraries {
        for profile in profiles.iter() {
            if let Some(root) = find_game(library, profile) {
                found.push(Installation {
                    profile: profile.clone(),
                    root,
                });
            }
        }
    }
    found
}

fn find_game(library: &Path, profile: &GameProfile) -> Option<PathBuf> {
    let app_id = profile.steam_app_id?;
    let apps = library.join("steamapps");
    let text = fs::read_to_string(apps.join(format!("appmanifest_{app_id}.acf"))).ok()?;
    let name = vdf_values(&text, "installdir").into_iter().next()?;
    let dir = RelPath::parse(&name).ok()?;
    profile.locate(&dir.to_path(&apps.join("common")))
}

/// Grafiki gry, które Steam trzyma na dysku.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artwork {
    /// Szeroki baner bez napisów.
    pub hero: Option<PathBuf>,
    /// Napis z nazwą gry na przezroczystym tle.
    pub logo: Option<PathBuf>,
    /// Pionowa okładka.
    pub cover: Option<PathBuf>,
}

/// Szuka grafik w pamięci podręcznej Steama; jej układ zależy od wersji klienta.
pub fn artwork(steam_dirs: &[PathBuf], app_id: u32) -> Artwork {
    let mut dirs = Vec::new();
    for cache in steam_dirs.iter().map(|d| d.join("appcache/librarycache")) {
        let game = cache.join(app_id.to_string());
        let subdirs = fs::read_dir(&game).into_iter().flatten().flatten();
        let subdirs: Vec<PathBuf> = subdirs.map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.push((game, String::new()));
        dirs.extend(subdirs.into_iter().map(|dir| (dir, String::new())));
        dirs.push((cache, format!("{app_id}_")));
    }
    let find = |name: &str| {
        let exact = dirs
            .iter()
            .map(|(dir, prefix)| dir.join(format!("{prefix}{name}")))
            .find(|path| path.is_file());
        exact.or_else(|| {
            dirs.iter()
                .find_map(|(dir, prefix)| localized(dir, &format!("{prefix}{name}")))
        })
    };
    Artwork {
        hero: find("library_hero.jpg"),
        logo: find("logo.png"),
        cover: find("library_600x900.jpg").or_else(|| find("library_capsule.jpg")),
    }
}

/// Grafika w języku klienta Steam: zamiast `logo.png` jest wtedy np. `logo_polish.png`.
fn localized(dir: &Path, name: &str) -> Option<PathBuf> {
    let (stem, extension) = name.rsplit_once('.')?;
    let files = fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path());
    files
        .filter(|path| {
            let file = path.file_name().and_then(|name| name.to_str());
            let language = file
                .and_then(|file| file.strip_prefix(stem)?.strip_prefix('_'))
                .and_then(|rest| rest.strip_suffix(extension)?.strip_suffix('.'));
            // `library_hero_blur.jpg` to rozmyte tło, a nie język.
            language.is_some_and(|language| {
                language != "blur" && language.bytes().all(|byte| byte.is_ascii_lowercase())
            }) && path.is_file()
        })
        .min()
}

/// Wartości danego klucza z formatu VDF (`"klucz" "wartość"`).
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let mut values = Vec::new();
    for line in text.lines() {
        let tokens = quoted_tokens(line);
        if let [name, value] = tokens.as_slice()
            && name.eq_ignore_ascii_case(key)
        {
            values.push(value.clone());
        }
    }
    values
}

fn quoted_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (&mut current, c) {
            (None, '"') => current = Some(String::new()),
            (None, _) => {}
            (Some(_), '"') => tokens.extend(current.take()),
            (Some(token), '\\') => token.extend(chars.next()),
            (Some(token), c) => token.push(c),
        }
    }
    tokens
}

/// Możliwe miejsca instalacji klienta Steam.
#[cfg(not(windows))]
pub fn install_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };
    [
        ".steam/steam",
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "snap/steam/common/.local/share/Steam",
    ]
    .iter()
    .map(|dir| home.join(dir))
    .collect()
}

/// Możliwe miejsca instalacji klienta Steam.
#[cfg(windows)]
pub fn install_dirs() -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let from_registry = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Valve\\Steam")
        .and_then(|key| key.get_value::<String, _>("SteamPath"))
        .ok()
        .map(PathBuf::from);
    let default = std::env::var_os("ProgramFiles(x86)").map(|dir| PathBuf::from(dir).join("Steam"));
    from_registry.into_iter().chain(default).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_artwork_in_every_cache_layout() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("appcache/librarycache");
        for file in [
            "70/library_hero.jpg",
            "70/a1b2/logo.png",
            "70_library_600x900.jpg",
        ] {
            let path = cache.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let found = artwork(&[dir.path().to_path_buf()], 70);
        assert_eq!(found.hero, Some(cache.join("70/library_hero.jpg")));
        assert_eq!(found.logo, Some(cache.join("70/a1b2/logo.png")));
        assert_eq!(found.cover, Some(cache.join("70_library_600x900.jpg")));
        assert_eq!(artwork(&[dir.path().to_path_buf()], 7), Artwork::default());
    }

    #[test]
    fn finds_artwork_in_the_language_of_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("appcache/librarycache/70");
        for file in [
            "a/library_hero_blur.jpg",
            "a/library_hero_blur_polish.jpg",
            "a/library_hero_polish.jpg",
            "b/logo_polish.png",
            "c/library_capsule_polish.jpg",
        ] {
            let path = cache.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let found = artwork(&[dir.path().to_path_buf()], 70);
        assert_eq!(found.hero, Some(cache.join("a/library_hero_polish.jpg")));
        assert_eq!(found.logo, Some(cache.join("b/logo_polish.png")));
        let cover = cache.join("c/library_capsule_polish.jpg");
        assert_eq!(found.cover, Some(cover));
        // Wersja bez języka ma pierwszeństwo.
        fs::write(cache.join("b/library_hero.jpg"), "x").unwrap();
        let found = artwork(&[dir.path().to_path_buf()], 70);
        assert_eq!(found.hero, Some(cache.join("b/library_hero.jpg")));
    }

    #[test]
    fn reads_windows_paths_from_vdf() {
        let text = "\"0\"\n{\n\t\"path\"\t\t\"D:\\\\Gry\\\\Steam\"\n\t\"label\" \"\"\n}";
        assert_eq!(vdf_values(text, "path"), ["D:\\Gry\\Steam"]);
    }
}
