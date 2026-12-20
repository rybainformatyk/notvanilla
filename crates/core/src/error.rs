use std::io;

use crate::relpath::RelPath;

pub type Result<T> = std::result::Result<T, Error>;

/// Plik, który należy już do innego zainstalowanego moda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: RelPath,
    pub mod_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{context}: {cause}")]
    Io { context: String, cause: io::Error },
    #[error("niebezpieczna ścieżka {path:?}: {reason}")]
    UnsafePath { path: String, reason: &'static str },
    #[error("błędny manifest mod.toml: {0}")]
    Manifest(String),
    #[error("błędny profil gry: {0}")]
    Profile(String),
    #[error("błędna paczka: {0}")]
    Package(String),
    #[error("archiwum gry {0}")]
    Archive(String),
    #[error(
        "archiwum {0} zmienił inny program, więc nie da się go bezpiecznie edytować; \
         zweryfikuj pliki gry (np. w Steam) i spróbuj ponownie"
    )]
    ArchiveChanged(RelPath),
    #[error("uszkodzony stan instalacji: {0}")]
    State(String),
    #[error("mod nie obsługuje gry {game} (obsługuje: {supported})")]
    WrongGame { game: String, supported: String },
    #[error("mod próbuje podmienić chroniony plik gry: {0}")]
    Protected(RelPath),
    #[error(
        "{file} jest {found}-bitowy, a gra {game}-bitowa, więc by z nim nie działała; \
         pobierz wersję {game}-bitową"
    )]
    Bits { file: RelPath, found: u8, game: u8 },
    #[error("kolizja ścieżek: {0}")]
    PathClash(String),
    #[error(
        "{first} i {second} trafiłyby w to samo miejsce ({target}); jeśli to warianty moda, \
         pomiń zbędny folder (--exclude \"FOLDER\") albo wybierz jeden (--from \"FOLDER\")"
    )]
    Variants {
        first: RelPath,
        second: RelPath,
        target: RelPath,
    },
    #[error("{0} jest dowiązaniem (symlink); odmawiam zapisu poza folder gry")]
    Symlink(String),
    #[error("konflikt z innymi modami:\n{}", list_conflicts(.0))]
    Conflicts(Vec<Conflict>),
    #[error("brakuje wymaganych modów: {}", .0.join(", "))]
    MissingDependencies(Vec<String>),
    #[error("mody wykluczają się: {0} i {1}")]
    Incompatible(String, String),
    #[error("mod {id} jest potrzebny innym modom: {}", .dependents.join(", "))]
    RequiredBy { id: String, dependents: Vec<String> },
    #[error("mod {0} nie jest zainstalowany")]
    NotInstalled(String),
    #[error("nie ma zestawu {0}")]
    NoSuchSet(String),
    #[error("zła nazwa zestawu: {0}")]
    SetName(&'static str),
    #[error("szukanie winnego moda: {0}")]
    Hunt(&'static str),
    #[error("inna kopia programu pracuje właśnie na tej grze")]
    Locked,
    #[error("uszkodzony plik w magazynie modów ({0}); zainstaluj mod ponownie")]
    CorruptBlob(String),
    #[error(
        "operacja nie powiodła się ({cause}), a wycofanie zmian też zawiodło ({rollback}); \
         zamknij grę i uruchom program ponownie, a wycofywanie zostanie dokończone"
    )]
    RollbackFailed {
        cause: Box<Error>,
        rollback: Box<Error>,
    },
}

fn list_conflicts(conflicts: &[Conflict]) -> String {
    let lines: Vec<String> = conflicts
        .iter()
        .map(|c| format!("  {} (mod {})", c.path, c.mod_id))
        .collect();
    lines.join("\n")
}

pub(crate) trait IoContext<T> {
    fn context(self, describe: impl FnOnce() -> String) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn context(self, describe: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|cause| Error::Io {
            context: describe(),
            cause,
        })
    }
}
