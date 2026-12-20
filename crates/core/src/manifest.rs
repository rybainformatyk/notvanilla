//! Manifest `mod.toml`: deklaratywny opis moda, bez żadnych skryptów.

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::relpath::RelPath;

pub const FILE_NAME: &str = "mod.toml";
pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub version: Version,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// Identyfikatory profili gier, np. `gta4`.
    pub games: Vec<String>,
    pub files: Vec<FileRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<Dependency>,
    /// Identyfikatory modów, z którymi ten mod nie działa.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external: Vec<External>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    /// Plik albo folder w paczce.
    pub from: RelPath,
    /// Miejsce w folderze gry; brak oznacza główny folder gry.
    #[serde(default)]
    pub to: Option<RelPath>,
    /// Plik ustawień: aktualizacja moda zachowa zmiany użytkownika.
    #[serde(default)]
    pub config: bool,
    /// Ogranicza regułę do wybranych gier z listy `games`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
    #[serde(default)]
    pub version: VersionReq,
}

/// Składnik, którego nie wolno dołączać do paczki (np. Script Hook V).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct External {
    pub name: String,
    /// Plik w folderze gry, po którym poznajemy, że składnik jest zainstalowany.
    pub file: RelPath,
    pub url: String,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| Error::Manifest(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Zapisuje manifest, sprawdzając go tymi samymi regułami co przy odczycie.
    pub fn to_toml(&self) -> Result<String> {
        let text = toml::to_string(self).map_err(|e| Error::Manifest(e.to_string()))?;
        Self::parse(&text)?;
        Ok(text)
    }

    fn validate(&self) -> Result<()> {
        let fail = |message: String| Err(Error::Manifest(message));
        if self.schema != SCHEMA {
            return fail(format!(
                "nieobsługiwana wersja formatu {} (znam {SCHEMA})",
                self.schema
            ));
        }
        let dependency_ids = self.requires.iter().map(|d| &d.id);
        for id in [&self.id]
            .into_iter()
            .chain(dependency_ids)
            .chain(&self.conflicts)
        {
            if !is_valid_id(id) {
                return fail(format!(
                    "identyfikator {id:?} może mieć tylko znaki a-z, 0-9, '.', '-', '_'"
                ));
            }
        }
        if self.name.trim().is_empty() {
            return fail("pusta nazwa moda".into());
        }
        if self.games.is_empty() || self.files.is_empty() {
            return fail("listy games i files nie mogą być puste".into());
        }
        // Te teksty trafiają do terminala, więc nie mogą zawierać sekwencji sterujących.
        let texts = [&self.name, &self.description]
            .into_iter()
            .chain(&self.authors)
            .chain(&self.games)
            .chain(&self.license)
            .chain(&self.homepage)
            .chain(self.external.iter().flat_map(|e| [&e.name, &e.url]));
        for text in texts {
            if text.chars().any(|c| c.is_control() && c != '\n') {
                return fail("tekst zawiera znaki sterujące".into());
            }
        }
        let urls = self
            .homepage
            .iter()
            .chain(self.external.iter().map(|e| &e.url));
        for url in urls {
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return fail(format!("adres {url:?} musi zaczynać się od http(s)://"));
            }
        }
        for rule in &self.files {
            if let Some(game) = rule.games.iter().find(|g| !self.games.contains(g)) {
                return fail(format!("reguła plików wskazuje grę {game:?} spoza games"));
            }
        }
        Ok(())
    }
}

pub fn is_valid_id(id: &str) -> bool {
    id.len() <= 100
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"
schema = 1
id = "autor.mod"
name = "Mod"
version = "1.0.0"
games = ["gta4"]
"#;

    #[test]
    fn accepts_minimal_manifest() {
        let text = format!("{BASE}\n[[files]]\nfrom = \"a.asi\"");
        assert_eq!(Manifest::parse(&text).unwrap().id, "autor.mod");
    }

    #[test]
    fn rejects_bad_manifests() {
        for tail in [
            "",
            "files = []",
            "[[files]]\nfrom = \"../a.asi\"",
            "[[files]]\nfrom = \"a.asi\"\nto = \"C:/Windows/a.asi\"",
            "[[files]]\nfrom = \"a.asi\"\nrun = \"cmd.exe\"",
            "[[files]]\nfrom = \"a.asi\"\ngames = [\"gta5\"]",
            "description = \"\\u001b[2J\"\n[[files]]\nfrom = \"a.asi\"",
            "homepage = \"javascript:alert(1)\"\n[[files]]\nfrom = \"a.asi\"",
            "conflicts = [\"../x\"]\n[[files]]\nfrom = \"a.asi\"",
        ] {
            let text = format!("{BASE}\n{tail}");
            assert!(Manifest::parse(&text).is_err(), "powinno odrzucić:\n{tail}");
        }
    }
}
