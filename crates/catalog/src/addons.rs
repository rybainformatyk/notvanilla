//! Pobieranie dodatków wymaganych przez mody z wydań ich autorów na GitHubie.

use std::path::{Path, PathBuf};

use modnet_core::addon::{self, version_of};
use modnet_core::profile::Addon;
use modnet_core::{Engine, GameProfile, InstallOptions};
use semver::Version;
use serde_json::Value;

use crate::http::{Http, check_host};
use crate::text::clean;
use crate::{Checksum, Error, RemoteFile, Result};

/// Najnowsze wydanie dodatku.
#[derive(Debug, Clone)]
pub struct AddonRelease {
    pub version: Version,
    pub file: RemoteFile,
}

pub trait AddonSource: Send + Sync {
    fn latest(&self, addon: &Addon) -> Result<AddonRelease>;

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf>;
}

/// Instaluje dodatek z pliku `file` albo najnowszy z `source`, także jako aktualizację.
/// Zwraca wskazówki dla użytkownika. `progress` dostaje pobrane i wszystkie bajty.
pub fn install_addon(
    engine: &mut Engine,
    profile: &GameProfile,
    addon: &Addon,
    file: Option<&Path>,
    source: Option<&dyn AddonSource>,
    progress: &dyn Fn(u64, u64) -> bool,
) -> Result<Vec<String>> {
    let temp = tempfile::tempdir()?;
    let (path, version) = match file {
        Some(path) => {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            (path.to_path_buf(), version_of(&name))
        }
        None => {
            let source = source.ok_or_else(|| Error::Response("brak źródła dodatków".into()))?;
            let AddonRelease { version, file } = source.latest(addon)?;
            let size = file.size;
            let path = source.download(&file, temp.path(), &|done| progress(done, size))?;
            (path, version)
        }
    };
    let mut package = addon::package(&path, addon, version, profile, engine.root())?;
    for dep in &addon.requires {
        // Wymaganie, które użytkownik wgrał do gry sam, nie jest modem i nie da się go usunąć.
        if engine.state().mods.contains_key(dep) {
            package.require(dep);
        }
    }
    let preview = engine.preview(&package)?;
    let notes = preview.notes(profile, engine.root());
    // Wydania dodatków bywają dzielone, więc ten sam plik może należeć do dwóch.
    let options = InstallOptions {
        allow_overwrite: preview
            .conflicts
            .iter()
            .all(|conflict| profile.addon(&conflict.mod_id).is_some()),
    };
    engine.install(&mut package, options)?;
    Ok(notes)
}

#[derive(Debug, Clone)]
pub struct GitHub {
    http: Http,
}

impl Default for GitHub {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHub {
    pub fn new() -> Self {
        Self {
            http: Http::new("GitHub"),
        }
    }

    /// Numer najnowszego wydania w repozytorium `repo`; wersje próbne się nie liczą.
    pub fn latest_version(&self, repo: &str) -> Result<Version> {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let release = self.http.json(&url, &[])?;
        Ok(version_of(release["tag_name"].as_str().unwrap_or_default()))
    }
}

impl AddonSource for GitHub {
    fn latest(&self, addon: &Addon) -> Result<AddonRelease> {
        let repo = addon
            .github
            .as_deref()
            .ok_or_else(|| Error::Response(format!("{} nie ma wydań na GitHubie", addon.name)))?;
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        match self.http.json(&url, &[]) {
            Ok(json) => parse_release(&json, addon, repo),
            // GitHub pozwala na 60 pytań na godzinę, a samych plików ten limit nie dotyczy.
            Err(error) => known_release(addon, repo).ok_or(error),
        }
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        check_host(&file.url, &["github.com"])?;
        self.http.download(&file.url, file, dir, progress)
    }
}

/// Część autorów podaje wersję tylko w nazwie pliku.
fn release_version(tag: &str, file: &str) -> Version {
    Some(version_of(tag))
        .filter(|version| *version != Version::new(0, 0, 0))
        .unwrap_or_else(|| version_of(file))
}

fn known_release(addon: &Addon, repo: &str) -> Option<AddonRelease> {
    let known = addon.known.as_ref()?;
    let (tag, name) = (&known.tag, &known.file);
    Some(AddonRelease {
        version: release_version(tag, name),
        file: RemoteFile {
            name: name.clone(),
            url: format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
            size: known.size,
            checksum: Some(Checksum::Sha256(known.sha256.clone())),
            description: String::new(),
            scanned: None,
            is_main: true,
        },
    })
}

fn parse_release(json: &Value, addon: &Addon, repo: &str) -> Result<AddonRelease> {
    let tag = json["tag_name"].as_str().unwrap_or_default();
    let assets = json["assets"].as_array().into_iter().flatten();
    // GitHub nie rozróżnia wielkości liter w nazwach i podaje je raz tak, raz inaczej.
    let prefix = format!("https://github.com/{repo}/releases/download/").to_lowercase();
    let file = assets
        .filter_map(|asset| {
            let sum = asset["digest"].as_str();
            let name = clean(asset["name"].as_str()?);
            let size = asset["size"].as_u64()?;
            // Przy starszych wydaniach GitHub nie podaje sumy, ale profil gry może ją znać.
            let known = addon.known.as_ref();
            let known = known.filter(|k| k.tag == tag && k.file == name && k.size == size);
            let sum = sum
                .and_then(|s| s.strip_prefix("sha256:"))
                .or(known.map(|k| k.sha256.as_str()));
            Some(RemoteFile {
                name,
                url: asset["browser_download_url"].as_str()?.to_owned(),
                size,
                checksum: sum.map(|s| Checksum::Sha256(s.to_owned())),
                description: String::new(),
                scanned: None,
                is_main: true,
            })
        })
        .find(|file| {
            addon.matches_asset(&file.name) && file.url.to_lowercase().starts_with(&prefix)
        })
        .ok_or_else(|| {
            Error::Response(format!(
                "najnowsze wydanie {} nie ma spodziewanego pliku; pobierz go ze strony {}",
                addon.name, addon.page
            ))
        })?;
    Ok(AddonRelease {
        version: release_version(tag, &file.name),
        file,
    })
}

#[cfg(test)]
mod tests {
    use modnet_core::Profiles;
    use serde_json::json;

    use super::*;

    #[test]
    fn every_github_addon_has_a_known_release() {
        let profiles = Profiles::builtin().unwrap();
        for addon in profiles.iter().flat_map(|p| &p.addons) {
            if let Some(repo) = &addon.github {
                let release = known_release(addon, repo).unwrap();
                assert!(release.version.major + release.version.minor > 0);
                assert!(
                    matches!(release.file.checksum, Some(Checksum::Sha256(s)) if s.len() == 64)
                );
            }
        }
    }

    #[test]
    fn picks_the_right_asset_with_checksum() {
        let profiles = Profiles::builtin().unwrap();
        let game = profiles.get("cyberpunk2077").unwrap();
        let addon = game.addon("dodatek.red4ext").unwrap();
        let asset = |name: &str, repo: &str| {
            json!({"name": name, "size": 5, "digest": "sha256:ab",
                   "browser_download_url":
                       format!("https://github.com/{repo}/releases/download/v1/{name}")})
        };
        let release = json!({"tag_name": "v1.32.3", "assets": [
            asset("red4ext-symbols-1.32.3.zip", "WopsS/RED4ext"),
            asset("red4ext-1.32.3.zip", "kto/inny"),
            asset("red4ext-1.32.3.zip", "wopss/RED4ext"),
        ]});
        let found = parse_release(&release, addon, "WopsS/RED4ext").unwrap();
        assert_eq!(found.version.to_string(), "1.32.3");
        assert!(found.file.url.contains("/wopss/RED4ext/"));
        assert_eq!(found.file.checksum, Some(Checksum::Sha256("ab".into())));
        assert!(parse_release(&json!({"assets": []}), addon, "WopsS/RED4ext").is_err());

        // Starsze wydanie bez sumy z GitHuba bierze ją z profilu, o ile to ten sam plik.
        let known = addon.known.as_ref().unwrap();
        let old = |size: u64| {
            let url = format!(
                "https://github.com/WopsS/RED4ext/releases/download/{}/{}",
                known.tag, known.file
            );
            let asset = json!({"name": known.file, "size": size, "browser_download_url": url});
            let release = json!({"tag_name": known.tag, "assets": [asset]});
            parse_release(&release, addon, "WopsS/RED4ext")
                .unwrap()
                .file
                .checksum
        };
        assert_eq!(
            old(known.size),
            Some(Checksum::Sha256(known.sha256.clone()))
        );
        assert_eq!(old(1), None);
    }
}
