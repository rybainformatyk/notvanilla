//! Foldery użytkownika, w których gry trzymają zapisy i ustawienia.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Places {
    pub documents: Option<PathBuf>,
    pub local: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

/// Początki ścieżek dozwolone w profilach.
pub(crate) const ROOTS: [&str; 4] = ["{documents}/", "{local}/", "{home}/", "{game}/"];

impl Places {
    /// Foldery tego komputera, a dla gry z Protona te z jej własnego środowiska.
    #[cfg(windows)]
    pub fn system(_: &Path, _: Option<u32>) -> Self {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        // Dokumenty bywają przeniesione, np. do OneDrive, więc pytamy system.
        let folders = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders");
        let documents = folders.and_then(|key| key.get_value::<String, _>("Personal"));
        let home = std::env::home_dir();
        Self {
            documents: documents
                .ok()
                .map(PathBuf::from)
                .or_else(|| Some(home.as_ref()?.join("Documents"))),
            local: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
            home,
        }
    }

    #[cfg(not(windows))]
    pub fn system(root: &Path, app_id: Option<u32>) -> Self {
        let is_steam = |dir: &&Path| {
            dir.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("steamapps"))
        };
        let (Some(apps), Some(app_id)) = (root.ancestors().find(is_steam), app_id) else {
            return Self::default();
        };
        let home = apps.join(format!("compatdata/{app_id}/pfx/drive_c/users/steamuser"));
        Self {
            documents: Some(home.join("Documents")),
            local: Some(home.join("AppData/Local")),
            home: Some(home),
        }
    }

    /// Zamienia ścieżkę z profilu, np. `{documents}/Gra/Zapisy`, na prawdziwą.
    pub fn resolve(&self, pattern: &str, root: &Path) -> Option<PathBuf> {
        let (place, rest) = pattern.split_once('/')?;
        let base = match place {
            "{documents}" => self.documents.as_deref()?,
            "{local}" => self.local.as_deref()?,
            "{home}" => self.home.as_deref()?,
            "{game}" => root,
            _ => return None,
        };
        let parts = rest.split('/');
        Some(parts.fold(base.to_path_buf(), |dir, part| dir.join(part)))
    }
}
