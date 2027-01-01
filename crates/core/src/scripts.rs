//! Łączenie skryptów, które zmienia kilka modów naraz. Wiedźmin 3 wczytuje z nich tylko
//! wersję pierwszego moda, więc pozostałe przestałyby działać.
//!
//! Zmiany każdego moda liczymy względem skryptu z gry i składamy w jeden plik we własnym
//! folderze moda, który gra wczytuje przed innymi. Plików modów nie ruszamy.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use similar::{Algorithm, DiffTag, capture_diff_slices};

use crate::bindings::section;
use crate::engine::Engine;
use crate::error::{IoContext, Result};
use crate::plugins::TextFile;
use crate::profile::Scripts;
use crate::relpath::RelPath;
use crate::store;

const RECORD: &str = "skrypty.json";
/// Największy skrypt gry ma niecały megabajt.
const MAX_SCRIPT: u64 = 8 * 1024 * 1024;

/// Skrypt, w którym mody zmieniają te same miejsca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptConflict {
    pub file: String,
    /// Folder moda, którego zmiany działają.
    pub winner: String,
    /// Foldery modów, których zmian w tym pliku nie widać.
    pub lost: Vec<String>,
}

/// Co zrobiliśmy; tylko te pliki wolno potem usunąć.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    /// Skrót wszystkiego, z czego powstały połączone pliki.
    inputs: String,
    /// Połączone skrypty i skróty ich treści.
    files: BTreeMap<RelPath, String>,
    conflicts: Vec<ScriptConflict>,
    /// Dopisaliśmy swój folder do kolejności modów.
    #[serde(default)]
    listed: bool,
}

/// Wynik łączenia skryptów.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScriptMerges {
    /// Skrypty połączone z kilku modów.
    pub merged: Vec<String>,
    pub conflicts: Vec<ScriptConflict>,
}

/// Skrypt zmieniany przez kilka modów, od najważniejszego.
struct Shared {
    path: RelPath,
    base: Vec<u8>,
    versions: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16,
}

/// Starsze mody bywają zapisane w UTF-16 albo stronie kodowej systemu.
fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        let (units, _) = rest.as_chunks();
        let units = units.iter().map(|unit| u16::from_le_bytes(*unit));
        let text = char::decode_utf16(units).collect::<std::result::Result<String, _>>();
        return Some((text.ok()?, Encoding::Utf16));
    }
    if bytes.contains(&0) {
        return None;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    };
    Some((text, Encoding::Utf8))
}

fn encode(lines: &[&str], encoding: Encoding) -> Vec<u8> {
    let text: String = lines.iter().map(|line| format!("{line}\r\n")).collect();
    match encoding {
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf16 => [0xfeff]
            .into_iter()
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect(),
    }
}

/// Linie bez końcowych odstępów, które edytory zmieniają same.
fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim_end).collect()
}

/// Miejsce w oryginale i linie, które mod tam wstawia.
type Edit<'a> = (Range<usize>, Vec<&'a str>);

fn edits<'a>(base: &[&'a str], changed: &[&'a str]) -> Vec<Edit<'a>> {
    let mut found: Vec<Edit> = Vec::new();
    for op in capture_diff_slices(Algorithm::Patience, base, changed) {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let new = &changed[op.new_range()];
        // Usunięcie i wstawienie w tym samym miejscu to jedna zmiana.
        match found.last_mut() {
            Some((range, text)) if range.end == op.old_range().start => {
                range.end = op.old_range().end;
                text.extend(new);
            }
            _ => found.push((op.old_range(), new.to_vec())),
        }
    }
    found
}

/// Nakłada na oryginał zmiany z obu wersji. `None`, gdy dotykają tego samego miejsca:
/// zgadywanie kolejności mogłoby dać skrypt, który tylko wygląda na poprawny.
fn merge<'a>(base: &[&'a str], first: &[&'a str], second: &[&'a str]) -> Option<Vec<&'a str>> {
    let (first, second) = (edits(base, first), edits(base, second));
    let apart = |a: &Edit, b: &Edit| a.0.end < b.0.start || b.0.end < a.0.start;
    let new: Vec<&Edit> = second.iter().filter(|edit| !first.contains(edit)).collect();
    if !new.iter().all(|b| first.iter().all(|a| apart(a, b))) {
        return None;
    }
    let mut all: Vec<&Edit> = first.iter().chain(new).collect();
    all.sort_by_key(|(range, _)| (range.start, range.end));
    let (mut merged, mut at) = (Vec::new(), 0);
    for (range, text) in all {
        merged.extend(&base[at..range.start]);
        merged.extend(text);
        at = range.end;
    }
    merged.extend(&base[at..]);
    Some(merged)
}

/// Pliki w folderze i podfolderach, względem niego.
fn walk(dir: &Path) -> Vec<(RelPath, PathBuf)> {
    let (mut found, mut queue) = (Vec::new(), vec![(None::<RelPath>, dir.to_path_buf())]);
    while let Some((prefix, dir)) = queue.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|n| RelPath::parse(n).ok()) else {
                continue;
            };
            let name = prefix.as_ref().map_or(name.clone(), |p| p.join(&name));
            // Dowiązania mogłyby prowadzić w kółko.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => queue.push((Some(name), entry.path())),
                Ok(kind) if kind.is_file() => found.push((name, entry.path())),
                _ => {}
            }
        }
    }
    found
}

fn read_script(path: &Path) -> Option<Vec<u8>> {
    let size = fs::metadata(path).ok()?.len();
    (size <= MAX_SCRIPT).then(|| fs::read(path).ok())?
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

impl Engine {
    /// Łączy na nowo skrypty modów, jeśli coś się w nich zmieniło, a gdy nie są już
    /// potrzebne, usuwa połączone pliki.
    pub(crate) fn sync_scripts(&self) -> Result<()> {
        let Some(rule) = &self.profile.scripts else {
            return Ok(());
        };
        let old = self.script_record();
        let shared = self.shared_scripts(rule);
        if shared.is_empty() && old == Record::default() {
            return Ok(());
        }
        let folder = rule.dir.join(&rule.merged);
        let output = folder.join(&rule.inside);
        let inputs = fingerprint(&shared);
        let present = |path: &RelPath| output.join(path).find_in(&self.root).is_some();
        if inputs == old.inputs && old.files.keys().all(present) {
            return self.list_merged(rule, old);
        }

        let mut contents = BTreeMap::new();
        let mut next = Record {
            inputs,
            listed: old.listed,
            ..Record::default()
        };
        for script in &shared {
            let (merged, lost) = combine(script);
            if let Some(bytes) = merged {
                next.files.insert(script.path.clone(), hash(&bytes));
                contents.insert(&script.path, bytes);
            }
            if !lost.is_empty() {
                next.conflicts.push(ScriptConflict {
                    file: script.path.to_string(),
                    winner: script.versions[0].0.clone(),
                    lost,
                });
            }
        }

        // Najpierw pamiętamy, co zapisujemy, żeby po przerwaniu dało się to posprzątać.
        // Bez skrótu wejścia następna próba zacznie od nowa.
        let mut both = Record {
            inputs: String::new(),
            ..next.clone()
        };
        for (path, hash) in &old.files {
            both.files.entry(path.clone()).or_insert(hash.clone());
        }
        self.save_scripts(&both)?;
        self.keep_edited(&output, &old)?;
        for path in old.files.keys().filter(|p| !next.files.contains_key(*p)) {
            if let Some(file) = output.join(path).find_in(&self.root) {
                fs::remove_file(&file).context(|| format!("usuwanie {}", file.display()))?;
            }
        }
        for (path, bytes) in contents {
            let target = output.join(path).to_path(&self.root);
            let dir = target.parent().unwrap_or(&self.root);
            fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
            store::write_atomic(dir, &target, &bytes)?;
        }
        remove_empty_dirs(&folder.to_path(&self.root));
        self.list_merged(rule, next)
    }

    /// Skrypty połączone z kilku modów i te, których nie dało się połączyć.
    pub fn script_merges(&self) -> ScriptMerges {
        if self.profile.scripts.is_none() {
            return ScriptMerges::default();
        }
        let record = self.script_record();
        ScriptMerges {
            merged: record.files.keys().map(RelPath::to_string).collect(),
            conflicts: record.conflicts,
        }
    }

    fn script_record(&self) -> Record {
        fs::read(self.meta.join(RECORD))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_scripts(&self, record: &Record) -> Result<()> {
        let path = self.meta.join(RECORD);
        if record.files.is_empty() && record.conflicts.is_empty() && !record.listed {
            return match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error).context(|| format!("usuwanie {}", path.display()))
                }
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec_pretty(record).unwrap_or_default();
        store::write_atomic(&self.meta, &path, &bytes)
    }

    /// Połączony skrypt poprawiony ręcznie odkładamy, zanim go zastąpimy.
    fn keep_edited(&self, output: &RelPath, old: &Record) -> Result<()> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let saved = self.meta.join("saved").join(format!("{millis}-skrypty"));
        for (path, known) in &old.files {
            let file = output.join(path).find_in(&self.root);
            let Some(bytes) = file.and_then(|file| fs::read(file).ok()) else {
                continue;
            };
            if hash(&bytes) != *known {
                let target = path.to_path(&saved);
                let dir = target.parent().unwrap_or(&saved);
                fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
                store::write_atomic(dir, &target, &bytes)?;
            }
        }
        Ok(())
    }

    /// Skrypty gry zmieniane przez co najmniej dwa mody, w tym jeden zainstalowany tutaj.
    fn shared_scripts(&self, rule: &Scripts) -> Vec<Shared> {
        let Some(dir) = rule.dir.find_in(&self.root) else {
            return Vec::new();
        };
        let order = self.mod_order(rule);
        let mut folders: Vec<(u32, String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let key = name.to_lowercase();
            let (enabled, priority) = order.get(&key).copied().unwrap_or((true, u32::MAX));
            if enabled && key.starts_with(&rule.prefix) && key != rule.merged.key() {
                folders.push((priority, name, entry.path()));
            }
        }
        folders.sort_by_cached_key(|(priority, name, _)| (*priority, name.to_lowercase()));

        let mut taken: BTreeSet<String> = BTreeSet::new();
        let mut found: BTreeMap<String, (RelPath, Vec<(String, PathBuf)>)> = BTreeMap::new();
        for (_, name, path) in folders {
            let Some(scripts) = rule.inside.find_in(&path) else {
                continue;
            };
            for (path, file) in walk(&scripts) {
                let key = path.key();
                if !key.ends_with(".ws") {
                    continue;
                }
                if rule
                    .ignore
                    .iter()
                    .any(|dir| dir.eq_ignore_ascii_case(&name))
                {
                    // Ktoś połączył ten skrypt innym programem i to jego wersja ma działać.
                    taken.insert(key);
                    continue;
                }
                let entry = found.entry(key).or_insert_with(|| (path, Vec::new()));
                entry.1.push((name.clone(), file));
            }
        }

        let ours = |folder: &str, path: &RelPath| {
            let key = format!("{}/{folder}/{}/{path}", rule.dir, rule.inside).to_lowercase();
            let record = self.state.files.get(&key);
            record.is_some_and(|record| self.state.active_layer(record).is_some())
        };
        found
            .into_iter()
            .filter(|(key, (path, versions))| {
                versions.len() > 1
                    && !taken.contains(key)
                    && versions.iter().any(|(folder, _)| ours(folder, path))
            })
            .filter_map(|(_, (path, versions))| {
                // Nowego skryptu, którego gra nie ma, nie da się porównać z oryginałem.
                let base = read_script(&rule.base.join(&path).find_in(&self.root)?)?;
                let versions = versions
                    .into_iter()
                    .map(|(folder, file)| Some((folder, read_script(&file)?)))
                    .collect::<Option<_>>()?;
                Some(Shared {
                    path,
                    base,
                    versions,
                })
            })
            .collect()
    }

    fn order_file(&self, rule: &Scripts) -> Option<PathBuf> {
        let path = self.places.resolve(&rule.order, &self.root)?;
        path.is_file().then_some(path)
    }

    /// Mody ustawione w grze: czy włączone i na którym miejscu; mniej znaczy ważniejszy.
    fn mod_order(&self, rule: &Scripts) -> BTreeMap<String, (bool, u32)> {
        let mut order = BTreeMap::new();
        let file = self.order_file(rule).and_then(|path| TextFile::read(&path));
        let mut current = None;
        for line in file.iter().flat_map(|file| &file.lines) {
            let line = line.trim_start_matches('\u{feff}').trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                current = Some(name.to_lowercase());
            } else if let (Some(name), Some((key, value))) = (&current, line.split_once('=')) {
                let entry = order.entry(name.clone()).or_insert((true, u32::MAX));
                match (key.trim().to_lowercase().as_str(), value.trim()) {
                    ("enabled", value) => entry.0 = value != "0",
                    ("priority", value) => entry.1 = value.parse().unwrap_or(u32::MAX),
                    _ => {}
                }
            }
        }
        order
    }

    /// Bez pliku z kolejnością decyduje alfabet, a nazwa folderu jest w nim pierwsza.
    /// Gdy plik jest, mody spoza niego są na końcu, więc trzeba dopisać też nasz folder.
    fn list_merged(&self, rule: &Scripts, mut record: Record) -> Result<()> {
        if let Some(path) = self.order_file(rule)
            && let Some(mut file) = TextFile::read(&path)
        {
            let before = file.lines.clone();
            let name = rule.merged.as_str();
            match section(&file.lines, name) {
                None if !record.files.is_empty() => {
                    let entry = [&format!("[{name}]"), "Enabled=1", "Token=0", "Priority=0"];
                    file.lines.extend(entry.map(str::to_owned));
                    record.listed = true;
                }
                Some(range) if record.files.is_empty() && record.listed => {
                    file.lines.drain(range.start - 1..range.end);
                    record.listed = false;
                }
                Some(range) if !record.files.is_empty() => {
                    for line in &mut file.lines[range] {
                        let is_priority = |key: &str| key.trim().eq_ignore_ascii_case("priority");
                        if line
                            .split_once('=')
                            .is_some_and(|(key, _)| is_priority(key))
                        {
                            "Priority=0".clone_into(line);
                        }
                    }
                }
                _ => {}
            }
            if file.lines != before {
                self.save_scripts(&record)?;
                file.write(&path, &self.root)?;
            }
        } else {
            record.listed = false;
        }
        if record == self.script_record() {
            return Ok(());
        }
        self.save_scripts(&record)
    }
}

/// Połączona treść, jeśli różni się od wersji najważniejszego moda, i mody, których zmian
/// nie udało się dołożyć.
fn combine(script: &Shared) -> (Option<Vec<u8>>, Vec<String>) {
    let (winner, others) = script
        .versions
        .split_first()
        .expect("co najmniej dwie wersje");
    let everyone = || others.iter().map(|(name, _)| name.clone()).collect();
    let (Some((base, encoding)), Some((first, _))) = (decode(&script.base), decode(&winner.1))
    else {
        return (None, everyone());
    };
    let texts: Vec<Option<(String, Encoding)>> =
        others.iter().map(|(_, bytes)| decode(bytes)).collect();
    let (base, first) = (lines(&base), lines(&first));
    let (mut merged, mut lost) = (first.clone(), Vec::new());
    for ((name, _), text) in others.iter().zip(&texts) {
        let other = text.as_ref().map(|(text, _)| lines(text));
        match other.and_then(|other| merge(&base, &merged, &other)) {
            Some(next) => merged = next,
            None => lost.push(name.clone()),
        }
    }
    ((merged != first).then(|| encode(&merged, encoding)), lost)
}

fn fingerprint(shared: &[Shared]) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut add = |bytes: &[u8]| {
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    for script in shared {
        add(script.path.as_str().as_bytes());
        add(&script.base);
        add(&(script.versions.len() as u64).to_le_bytes());
        for (name, bytes) in &script.versions {
            add(name.as_bytes());
            add(bytes);
        }
    }
    hasher.finalize().to_hex().to_string()
}

/// Usuwa puste foldery razem z `dir`; te z plikami zostają.
pub(crate) fn remove_empty_dirs(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_dirs(&entry.path());
        }
    }
    // Folderu z zawartością system nie usunie.
    let _ = fs::remove_dir(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(base: &str, first: &str, second: &str) -> Option<String> {
        let split = |text: &'static str| text.split(' ').collect::<Vec<_>>();
        let [base, first, second] =
            [base, first, second].map(|text| split(Box::leak(text.to_owned().into_boxed_str())));
        merge(&base, &first, &second).map(|lines| lines.join(" "))
    }

    #[test]
    fn merges_only_separate_changes() {
        let base = "a b c d e f g h";
        for (first, second, wanted) in [
            // Zmiana, wstawienie i usunięcie w różnych miejscach.
            (
                "a X c d e f g h",
                "a b c d e Y g h",
                Some("a X c d e Y g h"),
            ),
            (
                "X a b c d e f g h",
                "a b c d e f g h Y",
                Some("X a b c d e f g h Y"),
            ),
            ("a c d e f g h", "a b c d e f h", Some("a c d e f h")),
            // Ta sama zmiana w obu modach.
            (
                "a X c d e f g h",
                "a X c d e f Y h",
                Some("a X c d e f Y h"),
            ),
            // Jeden mod niczego nie zmienia.
            (base, "a b c X e f g h", Some("a b c X e f g h")),
            // To samo miejsce, wstawki obok siebie i sąsiednie linie.
            ("a X c d e f g h", "a Y c d e f g h", None),
            ("a b X c d e f g h", "a b Y c d e f g h", None),
            ("a X c d e f g h", "a b Y d e f g h", None),
            ("a d e f g h", "a b X c d e f g h", None),
        ] {
            assert_eq!(
                joined(base, first, second).as_deref(),
                wanted,
                "{first} + {second}"
            );
            assert_eq!(
                joined(base, second, first).as_deref(),
                wanted,
                "{second} + {first}"
            );
        }
    }

    #[test]
    fn keeps_text_in_every_encoding() {
        let text = "// Łódź\r\nvar a : int;\r\n";
        let wide = encode(&lines(text), Encoding::Utf16);
        assert!(wide.starts_with(b"\xff\xfe"));
        assert_eq!(decode(&wide).unwrap(), (text.to_owned(), Encoding::Utf16));
        let plain = encode(&lines(text), Encoding::Utf8);
        assert_eq!(plain, text.as_bytes());
        let marked = [b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat();
        assert_eq!(decode(&marked).unwrap().0, text);
        assert_eq!(decode(b"// \xa9 2015").unwrap().0, "// © 2015");
        assert!(decode(b"a\0b").is_none());
        assert!(decode(b"\xff\xfe\x00\xd8").is_none(), "połówka znaku");
    }
}
