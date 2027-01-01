use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use modnet_catalog::Entry;
use modnet_net::Config;
use serde::{Deserialize, Serialize};

use crate::lang::Language;

/// Ustawienia aplikacji, zapisywane w folderze konfiguracji użytkownika.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Szukanie nowszych wersji modów po otwarciu gry.
    pub check_updates: bool,
    /// Kopia zapisów gry przed każdą instalacją moda.
    pub backup_saves: bool,
    /// Mody oznaczone w serwisach jako przeznaczone dla dorosłych.
    pub adult: bool,
    pub language: Language,
    /// Jasny motyw.
    pub light: bool,
    /// Moje mody jako kafelki, a nie lista.
    pub tiles: bool,
    /// Moje mody od ostatnio dodanych, a nie według nazwy.
    pub newest_first: bool,
    /// Mody odłożone na później, osobno dla każdej gry.
    pub saved: BTreeMap<String, Vec<Entry>>,
    /// Foldery gier wskazane ręcznie.
    pub games: Vec<PathBuf>,
    pub network: NetworkSettings,
    /// Osobisty klucz API z Nexus Mods; pozwala kontom Premium pobierać bez przeglądarki.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nexus_key: Option<String>,
    #[serde(skip)]
    file: Option<PathBuf>,
    /// Dlaczego zamiast zapisanych ustawień są domyślne.
    #[serde(skip)]
    pub problem: Option<LoadProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadProblem {
    /// Plik był uszkodzony i leży teraz pod tą ścieżką.
    Damaged(PathBuf),
    /// Pliku nie dało się odczytać. Zostaje nietknięty, więc zmiany nie będą zapisywane.
    Unreadable(PathBuf),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            check_updates: true,
            backup_saves: true,
            adult: false,
            language: Language::default(),
            light: false,
            tiles: false,
            newest_first: false,
            saved: BTreeMap::new(),
            games: Vec::new(),
            network: NetworkSettings::default(),
            nexus_key: None,
            file: None,
            problem: None,
        }
    }
}

/// Zdecentralizowana sieć modów. Domyślnie wyłączona, bo ujawnia innym adres IP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSettings {
    pub enabled: bool,
    /// Wysyłanie innym pobranych modów i dodatków.
    pub sharing: bool,
    /// Pobieranie i wysyłanie innym popularnych loaderów, także tych niepotrzebnych tutaj.
    pub popular: bool,
    pub upnp: bool,
    pub relays: Vec<String>,
    /// Klucze wydawców ukrytych na liście.
    pub blocked: Vec<String>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        let Config {
            relays,
            sharing,
            upnp,
            blocked,
            ..
        } = Config::default();
        Self {
            enabled: false,
            sharing,
            popular: false,
            upnp,
            relays,
            blocked,
        }
    }
}

impl NetworkSettings {
    pub fn config(&self) -> Config {
        Config {
            relays: self.relays.clone(),
            sharing: self.sharing,
            mirrors: self.enabled,
            upnp: self.upnp,
            blocked: self.blocked.clone(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        config_dir().map_or_else(Self::default, |dir| Self::load_from(&dir.join("gui.json")))
    }

    /// Brak pliku oznacza ustawienia domyślne. Uszkodzony plik też, ale zostaje jego kopia,
    /// bo najbliższy zapis skasowałby klucze, listę gier i mody odłożone na później.
    pub fn load_from(file: &Path) -> Self {
        let loaded = match fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                let backup = file.with_extension("uszkodzony.json");
                match fs::rename(file, &backup) {
                    Ok(()) => LoadProblem::Damaged(backup),
                    Err(_) => LoadProblem::Unreadable(file.to_path_buf()),
                }
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(LoadProblem::Unreadable(file.to_path_buf())),
        };
        let mut settings = loaded.unwrap_or_else(|problem| Self {
            problem: Some(problem),
            ..Self::default()
        });
        if !matches!(settings.problem, Some(LoadProblem::Unreadable(_))) {
            settings.file = Some(file.to_path_buf());
        }
        settings
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let dir = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec_pretty(self)?)?;
        // Bez tego po zaniku zasilania mógłby zostać pusty plik.
        temp.as_file().sync_all()?;
        temp.persist(file)?;
        Ok(())
    }
}

pub fn config_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".config")))?
    };
    Some(base.join("modnet"))
}

/// Folder na dane, które można w każdej chwili skasować.
pub fn cache_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".cache")))?
    };
    Some(base.join("modnet"))
}

/// Folder na dane, których nie da się odtworzyć, np. udostępniane mody.
pub fn data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return cache_dir();
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".local/share")))?;
    Some(base.join("modnet"))
}

/// Folder z plikami pobranymi w przeglądarce.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let configured = fs::read_to_string(home.join(".config/user-dirs.dirs"))
        .ok()
        .and_then(|text| parse_downloads(&text, &home));
    [configured, Some(home.join("Downloads"))]
        .into_iter()
        .flatten()
        .find(|dir| dir.is_dir())
}

/// Czyta wpis `XDG_DOWNLOAD_DIR="$HOME/Pobrane"`.
fn parse_downloads(text: &str, home: &Path) -> Option<PathBuf> {
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = line.trim_matches('"');
    let dir = match value.strip_prefix("$HOME/") {
        Some(inside) => home.join(inside),
        None => PathBuf::from(value),
    };
    // Samo $HOME oznacza, że folder pobranych jest wyłączony.
    (dir.is_absolute() && dir != home).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_settings_are_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui.json");
        assert_eq!(Settings::load_from(&file).problem, None);

        let damaged = "{\"nexus_key\": \"klucz\", ";
        fs::write(&file, damaged).unwrap();
        let settings = Settings::load_from(&file);
        let backup = dir.path().join("gui.uszkodzony.json");
        assert_eq!(settings.problem, Some(LoadProblem::Damaged(backup.clone())));
        settings.save().unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), damaged);
        assert_eq!(Settings::load_from(&file).problem, None);
    }

    #[test]
    fn unreadable_settings_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        // Folderu nie da się odczytać jak pliku w żadnym systemie.
        let file = dir.path().join("gui.json");
        fs::create_dir(&file).unwrap();
        let settings = Settings::load_from(&file);
        assert_eq!(
            settings.problem,
            Some(LoadProblem::Unreadable(file.clone()))
        );
        settings.save().unwrap();
        assert!(file.is_dir());
    }

    #[test]
    fn reads_download_folder() {
        let home = Path::new(if cfg!(windows) { "C:\\u" } else { "/home/u" });
        let text = "# x\nXDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n";
        assert_eq!(parse_downloads(text, home), Some(home.join("Pobrane")));
        assert_eq!(parse_downloads("XDG_DOWNLOAD_DIR=\"$HOME/\"", home), None);
        assert_eq!(parse_downloads("", home), None);
    }
}
