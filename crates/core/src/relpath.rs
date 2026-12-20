//! Ścieżki względne, które na żadnym systemie nie wyjdą poza folder bazowy.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

const RESERVED: [&str; 6] = ["con", "prn", "aux", "nul", "conin$", "conout$"];
const MAX_LEN: usize = 1024;

/// Sprawdzona ścieżka względna z separatorem `/`.
///
/// Reguły Windows obowiązują wszędzie, bo ta sama paczka trafia na oba systemy.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct RelPath(String);

impl RelPath {
    pub fn parse(raw: &str) -> Result<Self> {
        let fail = |reason| {
            Err(Error::UnsafePath {
                path: raw.to_owned(),
                reason,
            })
        };
        if raw.len() > MAX_LEN {
            return fail("za długa");
        }
        let unified = raw.replace('\\', "/");
        if unified.starts_with('/') {
            return fail("ścieżka bezwzględna");
        }
        let mut parts = Vec::new();
        for part in unified.split('/') {
            match part {
                "" | "." => continue,
                ".." => return fail("wychodzi do folderu nadrzędnego"),
                _ => {}
            }
            if part
                .chars()
                .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            {
                return fail("niedozwolony znak");
            }
            if part.ends_with(['.', ' ']) {
                return fail("nazwa kończy się kropką lub spacją");
            }
            if is_reserved(part) {
                return fail("nazwa zastrzeżona w systemie Windows");
            }
            parts.push(part);
        }
        if parts.is_empty() {
            return fail("pusta ścieżka");
        }
        Ok(Self(parts.join("/")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Klucz do porównań: gry na Windows nie rozróżniają wielkości liter.
    pub fn key(&self) -> String {
        self.0.to_lowercase()
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    pub fn join(&self, tail: &RelPath) -> RelPath {
        RelPath(format!("{}/{}", self.0, tail.0))
    }

    /// Część ścieżki wewnątrz `dir` albo `None`, jeśli leży gdzie indziej.
    pub fn strip_dir(&self, dir: &RelPath) -> Option<RelPath> {
        let tail = self.0.strip_prefix(&dir.0)?.strip_prefix('/')?;
        Some(RelPath(tail.to_owned()))
    }

    /// Foldery nadrzędne, od najpłytszego.
    pub fn parents(&self) -> impl Iterator<Item = RelPath> + '_ {
        self.0
            .match_indices('/')
            .map(|(end, _)| RelPath(self.0[..end].to_owned()))
    }

    pub fn to_path(&self, root: &Path) -> PathBuf {
        let mut path = root.to_path_buf();
        path.extend(self.0.split('/'));
        path
    }

    /// Szuka istniejącego pliku bez względu na wielkość liter.
    pub fn find_in(&self, root: &Path) -> Option<PathBuf> {
        let mut current = root.to_path_buf();
        for part in self.0.split('/') {
            let exact = current.join(part);
            current = if exact.exists() {
                exact
            } else {
                let wanted = part.to_lowercase();
                fs::read_dir(&current)
                    .ok()?
                    .flatten()
                    .find(|e| {
                        e.file_name()
                            .to_str()
                            .is_some_and(|n| n.to_lowercase() == wanted)
                    })?
                    .path()
            };
        }
        Some(current)
    }
}

fn is_reserved(part: &str) -> bool {
    let lower = part.to_lowercase();
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    if RESERVED.contains(&stem) {
        return true;
    }
    ["com", "lpt"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            let mut chars = n.chars();
            matches!(chars.next(), Some('0'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
        })
    })
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<RelPath> for String {
    fn from(path: RelPath) -> Self {
        path.0
    }
}

impl TryFrom<String> for RelPath {
    type Error = Error;

    fn try_from(raw: String) -> Result<Self> {
        Self::parse(&raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escapes_and_windows_traps() {
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a/../../x",
            "a\\..\\x",
            "/etc/passwd",
            "\\\\serwer\\x",
            "C:\\x",
            "C:x",
            "plik.txt:strumien",
            "nul",
            "a/CON.txt",
            "com1.dll",
            "lpt¹",
            "kropka.",
            "spacja ",
            "a\0b",
            "a\x1b[31m",
            "co?",
        ] {
            assert!(RelPath::parse(bad).is_err(), "powinno odrzucić {bad:?}");
        }
    }

    #[test]
    fn normalizes_valid_paths() {
        let path = RelPath::parse("./scripts\\\\Mod/a.cs").unwrap();
        assert_eq!(path.as_str(), "scripts/Mod/a.cs");
        assert_eq!(path.key(), "scripts/mod/a.cs");
        let parents: Vec<_> = path.parents().map(String::from).collect();
        assert_eq!(parents, ["scripts", "scripts/Mod"]);
        for good in ["com10.dll", "console.asi", "..a", "Zażółć/gęślą.ini"] {
            assert!(RelPath::parse(good).is_ok(), "powinno przyjąć {good:?}");
        }
    }
}
