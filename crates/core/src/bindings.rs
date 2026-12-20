//! Klawisze modów w pliku sterowania gry. Wiedźmin 3 trzyma je w `input.settings`
//! w Dokumentach, a mod przynosi tylko plik z liniami, które trzeba tam dopisać.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::error::{IoContext, Result};
use crate::plugins::TextFile;
use crate::store;

const RECORD: &str = "klawisze.json";
const MAX_FILE: u64 = 1024 * 1024;
const MAX_LINE: usize = 300;

/// Czynność w trybie gry, np. `OpenMCMMenu` w `Exploration`.
type Action = (String, String);

/// Co dopisaliśmy do ustawień gry; tylko to wolno potem usunąć.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Added {
    actions: BTreeSet<Action>,
    sections: BTreeSet<String>,
}

/// Nazwa czynności z linii `IK_Z=(Action=OpenMCMMenu,State=Duration)`.
fn action(line: &str) -> Option<&str> {
    let line = line.trim();
    let (key, value) = line.split_once('=')?;
    let value = value.trim().strip_prefix("(Action=")?.strip_suffix(')')?;
    let name = value.split(',').next()?.trim();
    let safe = line.len() <= MAX_LINE && !line.chars().any(char::is_control);
    (key.trim().starts_with("IK_") && !name.is_empty() && safe).then_some(name)
}

fn header(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

/// Linie sekcji bez nagłówka.
fn section(lines: &[String], name: &str) -> Option<Range<usize>> {
    let start = 1 + lines
        .iter()
        .position(|line| header(line).is_some_and(|found| found.eq_ignore_ascii_case(name)))?;
    let len = lines[start..]
        .iter()
        .position(|line| header(line).is_some());
    Some(start..len.map_or(lines.len(), |len| start + len))
}

impl Engine {
    /// Dopisuje brakujące klawisze działających modów, a usuwa dopisane dla tych, których nie ma.
    ///
    /// Czynności, która ma już w grze jakiś klawisz, nie ruszamy: mógł go wybrać gracz.
    pub fn sync_bindings(&self) -> Result<()> {
        let Some(rule) = &self.profile.bindings else {
            return Ok(());
        };
        let record_path = self.meta.join(RECORD);
        let added: Added = fs::read(&record_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let wanted = self.wanted_bindings(rule);
        if wanted.is_empty() && added == Added::default() {
            return Ok(());
        }
        // Plik tworzy gra przy pierwszym uruchomieniu; niepełny mógłby ją pozbawić sterowania.
        let path = self.places.resolve(&rule.file, &self.root);
        let Some(path) = path.filter(|path| path.is_file()) else {
            return Ok(());
        };
        let Some(mut file) = TextFile::read(&path) else {
            return Ok(());
        };
        let before = file.lines.clone();
        let mut next = added.clone();

        for key in &added.actions {
            if wanted.contains_key(key) {
                continue;
            }
            if let Some(range) = section(&file.lines, &key.0) {
                let mut index = 0;
                file.lines.retain(|line| {
                    let ours = range.contains(&index) && action(line) == Some(key.1.as_str());
                    index += 1;
                    !ours
                });
            }
            next.actions.remove(key);
        }
        for name in &added.sections {
            if wanted.keys().any(|(section, _)| section == name) {
                continue;
            }
            if let Some(range) = section(&file.lines, name)
                && file.lines[range.clone()]
                    .iter()
                    .all(|l| l.trim().is_empty())
            {
                file.lines.drain(range.start - 1..range.end);
            }
            next.sections.remove(name);
        }
        for (key, lines) in &wanted {
            let range = section(&file.lines, &key.0).unwrap_or_else(|| {
                file.lines.push(format!("[{}]", key.0));
                next.sections.insert(key.0.clone());
                file.lines.len()..file.lines.len()
            });
            let present = &file.lines[range.clone()];
            if present.iter().any(|l| action(l) == Some(key.1.as_str())) {
                continue;
            }
            let filled = present.iter().rposition(|l| !l.trim().is_empty());
            let end = range.start + filled.map_or(0, |last| last + 1);
            file.lines.splice(end..end, lines.iter().cloned());
            next.actions.insert(key.clone());
        }

        // Najpierw pamiętamy, co dopisujemy, żeby po przerwaniu dało się to usunąć.
        let save = |record: &Added| {
            let bytes = serde_json::to_vec_pretty(record).unwrap_or_default();
            store::write_atomic(&self.meta, &record_path, &bytes)
        };
        if file.lines != before {
            let mut both = next.clone();
            both.actions.extend(added.actions.iter().cloned());
            both.sections.extend(added.sections.iter().cloned());
            if both != added {
                save(&both)?;
            }
            file.write(&path, &self.root)?;
        }
        if next == Added::default() {
            return match fs::remove_file(&record_path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error).context(|| format!("usuwanie {}", record_path.display()))
                }
                _ => Ok(()),
            };
        }
        if next != added {
            save(&next)?;
        }
        Ok(())
    }

    /// Linie z plików klawiszy działających modów.
    fn wanted_bindings(&self, rule: &crate::profile::Bindings) -> BTreeMap<Action, Vec<String>> {
        let mut wanted: BTreeMap<Action, Vec<String>> = BTreeMap::new();
        let suffix = rule.suffix.to_lowercase();
        let records = self.state.files.values().filter(|record| {
            record.path.strip_dir(&rule.dir).is_some()
                && record.path.file_name().to_lowercase().ends_with(&suffix)
                && self.state.active_layer(record).is_some()
        });
        for record in records {
            let path = record.path.to_path(&self.root);
            if fs::metadata(&path).map_or(u64::MAX, |meta| meta.len()) > MAX_FILE {
                continue;
            }
            let Some(file) = TextFile::read(&path) else {
                continue;
            };
            let mut current = None;
            for line in &file.lines {
                // Plik z Windows może zaczynać się znacznikiem kodowania.
                let line = line.trim_start_matches('\u{feff}').trim();
                if let Some(name) = header(line) {
                    let named = !name.is_empty() && name.len() <= MAX_LINE;
                    current = named.then(|| name.to_owned());
                } else if let (Some(section), Some(action)) = (&current, action(line)) {
                    let key = (section.clone(), action.to_owned());
                    let lines = wanted.entry(key).or_default();
                    if !lines.iter().any(|known| known == line) {
                        lines.push(line.to_owned());
                    }
                }
            }
        }
        wanted
    }
}
