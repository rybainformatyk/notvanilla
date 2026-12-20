//! Dodatki, których wymagają mody (np. RED4ext): zamiana pobranego archiwum w paczkę.

use std::path::Path;

use semver::Version;
use tempfile::NamedTempFile;

use crate::bits;
use crate::engine::extension;
use crate::error::{Error, IoContext, Result};
use crate::manifest::{self, FileRule, Manifest};
use crate::package::{Contents, Package};
use crate::profile::{Addon, GameProfile};
use crate::relpath::RelPath;

/// Czytamy tylko to, co potrzebne w grze.
const SKIPPED: [&str; 5] = ["exe", "bat", "cmd", "txt", "md"];

/// Czy ten identyfikator należy do dodatku, a nie do zwykłego moda.
pub fn is_addon(id: &str) -> bool {
    id.starts_with("dodatek.")
}

/// Numer wersji z nazwy wydania lub pliku, np. `v1.7.1.7b` daje 1.7.1.
pub fn version_of(tag: &str) -> Version {
    // Cyfra w środku nazwy, np. w „red4ext” lub „x64”, nie jest wersją.
    let mut word = String::new();
    let start = tag.char_indices().find(|(_, c)| {
        let starts = c.is_ascii_digit() && (word.is_empty() || word.eq_ignore_ascii_case("v"));
        if c.is_alphanumeric() {
            word.push(*c);
        } else {
            word.clear();
        }
        starts
    });
    let mut numbers = tag[start.map_or(tag.len(), |(index, _)| index)..]
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok());
    let mut next = || numbers.next().unwrap_or(0);
    Version::new(next(), next(), next())
}

/// Czy w archiwum jest ten dodatek. Wersja o innej liczbie bitów niż `bits` gry się nie liczy.
pub fn is_inside(path: &Path, addon: &Addon, bits: Option<u8>) -> bool {
    let Ok(mut contents) = open(path, addon) else {
        return false;
    };
    let Some(base) = base_of(&contents, addon) else {
        return false;
    };
    // Gra wczytuje sama biblioteki; programy dodatku działają osobno.
    if !matches!(extension(&addon.marker).as_str(), "dll" | "asi") {
        return true;
    }
    let marker = base
        .map_or(addon.marker.clone(), |base| base.join(&addon.marker))
        .key();
    let Some(marker) = contents.paths().find(|p| p.key() == marker).cloned() else {
        return false;
    };
    let found = contents
        .head(&marker, bits::HEAD)
        .ok()
        .and_then(|head| bits::of_head(&head));
    found.is_none() || bits.is_none() || found == bits
}

/// Robi z archiwum autora paczkę, którą można zainstalować i odinstalować jak mod.
pub fn package(
    path: &Path,
    addon: &Addon,
    version: Version,
    profile: &GameProfile,
    root: &Path,
) -> Result<Package> {
    let editions = profile.layout.as_ref().and_then(|l| l.editions.as_ref());
    let mut contents = open(path, addon)?;
    let base = base_of(&contents, addon)
        .ok_or_else(|| Error::Package(format!("w archiwum nie ma programu {}", addon.name)))?;
    if let Some(base) = base {
        contents = contents.into_subdir(&base)?;
    }
    let files = if addon.files.is_empty() {
        contents
            .paths()
            .filter(|p| {
                // Charakterystyczny plik dodatku bywa programem, ale jest potrzebny.
                let is_marker = p.key() == addon.marker.key();
                let useless =
                    SKIPPED.contains(&extension(p).as_str()) || p.key().starts_with("src/");
                let foreign = editions.is_some_and(|e| e.is_foreign(p.as_str(), root));
                (is_marker || !useless) && !foreign
            })
            .map(|path| FileRule {
                from: path.clone(),
                to: Some(path.clone()),
                config: false,
                games: Vec::new(),
            })
            .collect()
    } else {
        addon.files.clone()
    };
    let manifest = Manifest {
        schema: manifest::SCHEMA,
        id: addon.id.clone(),
        name: addon.name.clone(),
        version,
        authors: Vec::new(),
        description: String::new(),
        license: Some(addon.license.clone()).filter(|l| !l.is_empty()),
        homepage: Some(addon.page.clone()),
        games: vec![profile.id.clone()],
        files,
        requires: Vec::new(),
        conflicts: Vec::new(),
        external: Vec::new(),
    };
    // Te same reguły, co dla manifestów z plików.
    manifest.to_toml()?;
    Ok(Package::new(manifest, contents))
}

/// Otwiera archiwum dodatku, a gdy jego zawartość jest w drugim archiwum, to właśnie tamto.
fn open(path: &Path, addon: &Addon) -> Result<Contents> {
    let mut outer = Contents::open(path)?;
    let Some(inner) = &addon.inner else {
        return Ok(outer);
    };
    let suffix = format!("/{}", inner.key());
    let found = outer
        .paths()
        .find(|p| format!("/{}", p.key()).ends_with(&suffix));
    let Some(found) = found.cloned() else {
        return Err(Error::Package(format!("brak pliku {inner}")));
    };
    let mut temp = NamedTempFile::new().context(|| "plik tymczasowy".to_owned())?;
    outer.copy_to(&found, temp.as_file_mut())?;
    // Otwarte archiwum ma własny uchwyt, więc plik może od razu zniknąć z folderu.
    Contents::open(temp.path())
}

/// Folder w archiwum, w którym zaczyna się zawartość dodatku; `Some(None)` to samo archiwum.
fn base_of(contents: &Contents, addon: &Addon) -> Option<Option<RelPath>> {
    let marker = addon.marker.key();
    let found = contents.paths().filter_map(|path| {
        let key = path.key();
        let rest = key.strip_suffix(&marker)?;
        if rest.is_empty() {
            return Some(None);
        }
        let base = rest.strip_suffix('/')?;
        Some(Some(RelPath::parse(path.as_str().get(..base.len())?).ok()?))
    });
    found.min_by_key(|base| base.as_ref().map_or(0, |b| b.as_str().len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_from_release_names() {
        for (name, version) in [
            ("v1.7.1.7b", "1.7.1"),
            ("red4ext-1.32.3", "1.32.3"),
            ("cet_1_39_2", "1.39.2"),
            ("III.CLEO-v2.2.0", "2.2.0"),
            ("redscript-v1.0.5-windows", "1.0.5"),
            ("ScriptHookV_1.0.3258.0", "1.0.3258"),
            ("Ultimate-ASI-Loader-NoPDB_x64", "0.0.0"),
        ] {
            assert_eq!(version_of(name).to_string(), version, "{name}");
        }
    }
}
