//! Lista dodatków GTA V (`dlclist.xml`). Nowy samochód gra wczyta dopiero, gdy jest na liście,
//! a ta leży w zaszyfrowanym archiwum `update.rpf`. Archiwum zostaje nietknięte: listę
//! składamy z folderów dodatków i zapisujemy obok, a wtyczka RageOpenV podaje ją grze.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::error::{IoContext, Result};
use crate::plugins::TextFile;
use crate::profile::DlcList;
use crate::scripts::remove_empty_dirs;
use crate::store;

const RECORD: &str = "dodatki.json";
/// Tak gra nazywa folder z dodatkami.
const DEVICE: &str = "dlcpacks:/";

/// Co zapisaliśmy; tylko to wolno potem usunąć.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Record {
    /// Skrót całego naszego pliku; brak oznacza, że plik założył ktoś inny.
    file: Option<String>,
    /// Wpisy modów. Zostają znane także wtedy, gdy ktoś poprawi nasz plik i przestanie być nasz.
    added: BTreeSet<String>,
}

/// Dodatek z samej gry. Mod może podmienić taki plik, ale miejsca na liście nie zmienia.
fn is_official(rule: &DlcList, name: &str) -> bool {
    let name = name.to_lowercase();
    rule.order.contains(&name) || dated(&name).is_some()
}

/// Miejsce na liście: kolejność dodatków Rockstar ma znaczenie, a dodatki modów są na końcu.
fn position(rule: &DlcList, name: &str, is_mod: bool) -> (u8, usize, u8, String) {
    let name = name.to_lowercase();
    if let Some(at) = rule.order.iter().position(|known| *known == name) {
        return (0, at, 0, name);
    }
    match dated(&name) {
        Some((date, rank)) => (1, date, rank, name),
        None => (if is_mod { 3 } else { 2 }, 0, 0, name),
    }
}

/// Rozkłada nazwę dodatku Rockstar, np. `patch2024_01_g9ec`, na datę i kolejność w jej obrębie.
fn dated(name: &str) -> Option<(usize, u8)> {
    let (rest, is_patch) = match name.strip_prefix("patch") {
        Some(rest) => (rest, true),
        None => (name.strip_prefix("mp")?, false),
    };
    let (rest, is_g9) = match rest.strip_suffix("_g9ec") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let (year, number) = rest.split_once('_')?;
    let digits = |text: &str, len| text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(year, 4) || !digits(number, 2) {
        return None;
    }
    let rank = match (is_patch, is_g9) {
        (false, false) => 0,
        (true, false) => 1,
        (true, true) => 2,
        (false, true) => 3,
    };
    Some((format!("{year}{number}").parse().ok()?, rank))
}

/// Wpis z linii pliku, w zapisie wspólnym dla wszystkich odmian.
fn item(line: &str) -> Option<String> {
    let line = line.trim().to_lowercase().replace('\\', "/");
    let value = line.strip_prefix("<item>")?.strip_suffix("</item>")?;
    Some(value.trim().to_owned())
}

fn entry(name: &str) -> String {
    format!("{DEVICE}{}/", name.replace('&', "&amp;"))
}

fn line(entry: &str) -> String {
    format!("\t\t<Item>{entry}</Item>")
}

impl Engine {
    /// Dopisuje do listy gry dodatki działających modów, a bez nich przywraca oryginalną listę.
    pub(crate) fn sync_dlclist(&self) -> Result<()> {
        let Some(rule) = &self.profile.dlclist else {
            return Ok(());
        };
        let record_path = self.meta.join(RECORD);
        let old: Record = fs::read(&record_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let ours = self.mod_packs(rule);
        if ours.is_empty() && old == Record::default() {
            return Ok(());
        }
        let path = rule.file.find_in(&self.root);
        let path = path.unwrap_or_else(|| rule.file.to_path(&self.root));
        let current = store::hash_file(&path)?.map(String::from);
        let next = if current.is_none() || current == old.file {
            self.write_list(rule, &path, &ours)?
        } else {
            self.extend_list(&path, &ours, &old.added)?
        };
        if next == old {
            return Ok(());
        }
        if next == Record::default() {
            return fs::remove_file(&record_path)
                .context(|| format!("usuwanie {}", record_path.display()));
        }
        let bytes = serde_json::to_vec_pretty(&next).unwrap_or_default();
        store::write_atomic(&self.meta, &record_path, &bytes)
    }

    /// Foldery dodatków, które przyniosły działające mody: nazwa małymi literami i właściwa.
    fn mod_packs(&self, rule: &DlcList) -> BTreeMap<String, String> {
        let records = self.state.files.values();
        records
            .filter(|record| self.state.active_layer(record).is_some())
            .filter_map(|record| {
                let inside = rule.dirs.iter().find_map(|dir| {
                    let tail = record.path.key();
                    let tail = tail.strip_prefix(&dir.key())?.strip_prefix('/')?;
                    // Wielkość liter bierzemy z właściwej ścieżki; obie mają te same foldery.
                    let depth = dir.as_str().split('/').count();
                    let name = record.path.as_str().split('/').nth(depth)?;
                    let (_, file) = tail.split_once('/')?;
                    (file == rule.pack.key()).then(|| name.to_owned())
                });
                inside.map(|name| (name.to_lowercase(), name))
            })
            .filter(|(_, name)| !is_official(rule, name))
            .collect()
    }

    /// Cała lista: dodatki z archiwów gry, z jej folderów i z modów.
    fn write_list(
        &self,
        rule: &DlcList,
        path: &std::path::Path,
        ours: &BTreeMap<String, String>,
    ) -> Result<Record> {
        if ours.is_empty() {
            if path.is_file() {
                fs::remove_file(path).context(|| format!("usuwanie {}", path.display()))?;
                let top = rule.file.as_str().split('/').next().unwrap_or_default();
                remove_empty_dirs(&self.root.join(top));
            }
            return Ok(Record::default());
        }
        let mut names = ours.clone();
        for dir in rule.dirs.iter().filter_map(|dir| dir.find_in(&self.root)) {
            for folder in fs::read_dir(dir).into_iter().flatten().flatten() {
                if let Ok(name) = folder.file_name().into_string()
                    && rule.pack.find_in(&folder.path()).is_some()
                {
                    names.entry(name.to_lowercase()).or_insert(name);
                }
            }
        }
        let mut names: Vec<(&String, &String)> = names.iter().collect();
        names.sort_by_cached_key(|(key, _)| position(rule, key, ours.contains_key(*key)));

        let entries = rule.fixed.iter().cloned();
        let entries = entries.chain(names.iter().map(|(_, name)| entry(name)));
        let mut lines: Vec<String> = ["<?xml version=\"1.0\" encoding=\"UTF-8\"?>", ""]
            .into_iter()
            .chain(["<SMandatoryPacksData>", "\t<Paths>"])
            .map(str::to_owned)
            .collect();
        lines.extend(entries.map(|entry| line(&entry)));
        lines.extend(["\t</Paths>", "</SMandatoryPacksData>"].map(str::to_owned));
        let text: String = lines.iter().map(|line| format!("{line}\r\n")).collect();
        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        let next = Record {
            file: Some(hash.clone()),
            added: ours
                .values()
                .map(|name| entry(name).to_lowercase())
                .collect(),
        };
        if store::hash_file(path)?.map(String::from) != Some(hash) {
            let dir = path.parent().unwrap_or(&self.root);
            fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
            store::write_atomic(dir, path, text.as_bytes())?;
        }
        Ok(next)
    }

    /// Listę przygotowaną przez gracza tylko uzupełniamy.
    fn extend_list(
        &self,
        path: &std::path::Path,
        ours: &BTreeMap<String, String>,
        added: &BTreeSet<String>,
    ) -> Result<Record> {
        let kept = || Record {
            file: None,
            added: added.clone(),
        };
        let Some(mut file) = TextFile::read(path) else {
            return Ok(kept());
        };
        let before = file.lines.clone();
        let wanted: BTreeMap<String, String> = ours
            .values()
            .map(|name| (entry(name).to_lowercase(), entry(name)))
            .collect();
        file.lines.retain(|line| {
            let stale = |item: &String| added.contains(item) && !wanted.contains_key(item);
            !item(line).as_ref().is_some_and(stale)
        });
        let present: BTreeSet<String> = file.lines.iter().filter_map(|line| item(line)).collect();
        let is_end = |line: &String| line.trim().eq_ignore_ascii_case("</paths>");
        let Some(end) = file.lines.iter().rposition(is_end) else {
            return Ok(kept());
        };
        let missing = wanted.iter().filter(|(key, _)| !present.contains(*key));
        let missing: Vec<(&String, &String)> = missing.collect();
        let mut next = Record {
            file: None,
            added: added
                .iter()
                .filter(|key| present.contains(*key))
                .cloned()
                .collect(),
        };
        next.added
            .extend(missing.iter().map(|(key, _)| (*key).clone()));
        let new: Vec<String> = missing.iter().map(|(_, entry)| line(entry)).collect();
        file.lines.splice(end..end, new);
        if file.lines != before {
            file.write(path, &self.root)?;
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profiles;

    /// Dodatki z wydania 3725 w kolejności z prawdziwej listy gry.
    #[test]
    fn keeps_the_order_of_the_original_list() {
        let profiles = Profiles::builtin().unwrap();
        for game in ["gta5-legacy", "gta5-enhanced"] {
            let rule = profiles.get(game).unwrap().dlclist.clone().unwrap();
            let mut wanted: Vec<String> = rule.order.clone();
            assert_eq!(rule.fixed.len(), 10);
            // Nowszych dodatków profil nie zna, więc ich kolejność wynika z nazwy.
            let newer = [
                "mp2025_02",
                "patch2025_02",
                "patch2025_02_g9ec",
                "mp2025_02_g9ec",
                "mp2026_01",
                "nieznany",
                "auto",
            ];
            wanted.extend(newer.map(str::to_owned));
            let mut names = wanted.clone();
            names.sort();
            names.sort_by_cached_key(|name| position(&rule, name, name == "auto"));
            assert_eq!(names, wanted);
        }
        assert_eq!(dated("mp2024_1"), None);
        assert_eq!(dated("mpłódź_01"), None);
    }

    #[test]
    fn reads_entries_in_any_spelling() {
        for text in [
            "<Item>dlcpacks:\\Auto\\</Item>",
            "  <item>dlcpacks:/auto/</item>\r",
        ] {
            assert_eq!(item(text).as_deref(), Some("dlcpacks:/auto/"));
        }
        assert_eq!(item("<!-- <Item>dlcpacks:/auto/</Item> -->"), None);
        assert_eq!(entry("A&B"), "dlcpacks:/A&amp;B/");
    }
}
