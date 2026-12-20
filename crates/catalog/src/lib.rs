//! Katalogi modów w internecie. Interfejs jest wspólny dla serwisów GameBanana i Nexus Mods
//! oraz własnej, zdecentralizowanej sieci (`modnet-net`).

pub mod addons;
mod gamebanana;
mod http;
pub mod nexus;
pub mod steam;
pub mod sums;
pub mod text;

use std::io;
use std::path::{Path, PathBuf};

pub use addons::{AddonRelease, AddonSource, GitHub, install_addon};
pub use gamebanana::GameBanana;
pub use modnet_core::profile::NexusGame;
pub use nexus::{Account, Nexus, NexusService};
use serde::{Deserialize, Serialize};
pub use steam::SteamCovers;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("nie udało się połączyć z {host}: {cause}")]
    Network { host: String, cause: String },
    #[error("serwis odpowiedział w nieznany sposób: {0}")]
    Response(String),
    #[error("odrzucono podejrzany adres: {0}")]
    Url(String),
    #[error("pobrany plik {0} jest uszkodzony (zła suma kontrolna); spróbuj ponownie")]
    Checksum(String),
    #[error("plik {0} jest większy, niż podaje serwis")]
    TooLarge(String),
    /// Serwis pozwala pobrać ten plik tylko przyciskiem na swojej stronie.
    #[error("ten plik trzeba pobrać ze strony: {0}")]
    NeedsBrowser(String),
    #[error("Nexus Mods: {0}")]
    Key(&'static str),
    #[error(transparent)]
    Core(#[from] modnet_core::Error),
    #[error("przerwano pobieranie")]
    Cancelled,
    #[error("{0}")]
    Torrent(String),
    #[error("{0}")]
    Publish(String),
    #[error("zapis pliku: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Popular,
    Newest,
}

/// Gra, dla której szukamy modów.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRef {
    /// Identyfikator profilu, np. `gta4`.
    pub id: String,
    pub gamebanana: Option<u32>,
    pub nexus: Option<NexusGame>,
    /// Czy pokazywać mody oznaczone w serwisie jako przeznaczone dla dorosłych.
    pub adult: bool,
}

/// Mod na liście wyników.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Niepowtarzalny klucz wpisu w katalogu.
    pub key: String,
    /// Identyfikator, pod którym mod się instaluje.
    pub id: String,
    /// Klucz publiczny wydawcy. Takich modów nikt nie sprawdza przed publikacją.
    pub publisher: Option<String>,
    pub name: String,
    pub author: String,
    pub category: String,
    pub version: Option<String>,
    pub likes: u64,
    pub page_url: String,
    pub thumbnail: Option<String>,
    /// Data ostatniej zmiany (czas uniksowy); 0, gdy nieznana.
    pub updated: u64,
}

/// Dane widoczne dopiero po otwarciu moda.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub description: String,
    pub images: Vec<String>,
    pub downloads: Option<u64>,
    pub license: String,
}

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// Liczba wszystkich wyników w serwisie.
    pub total: u64,
    pub is_last: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub name: String,
    pub size: u64,
    pub description: String,
    pub url: String,
    /// Suma kontrolna, jeśli serwis ją podaje.
    pub checksum: Option<Checksum>,
    /// Wynik skanera serwisu; `None`, gdy katalog nie sprawdza plików.
    pub scanned: Option<bool>,
    /// Autor oznaczył plik jako główny, a nie dodatkowy.
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    Md5(String),
    Sha256(String),
}

/// Inny mod z tego samego serwisu, bez którego ten nie działa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    pub number: u64,
    pub name: String,
}

pub trait Catalog: Send + Sync {
    /// Wyszukuje mody; puste `query` oznacza przeglądanie według `sort`. Strony od 1.
    fn browse(&self, game: &GameRef, query: &str, sort: Sort, page: u32) -> Result<Page>;

    fn details(&self, entry: &Entry) -> Result<Details>;

    /// Bieżący wpis zainstalowanego moda; `None`, gdy nie pochodzi z tego katalogu.
    fn latest(&self, game: &GameRef, id: &str, origin: Option<&str>) -> Result<Option<Entry>>;

    fn files(&self, entry: &Entry) -> Result<Vec<RemoteFile>>;

    /// Wymagania podane przez autora moda.
    fn requirements(&self, _: &Entry) -> Result<Vec<Requirement>> {
        Ok(Vec::new())
    }

    /// Pobiera plik do `dir`. `progress` dostaje liczbę bajtów i zwraca `false`, by przerwać.
    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf>;

    fn image(&self, url: &str) -> Result<Vec<u8>>;
}
