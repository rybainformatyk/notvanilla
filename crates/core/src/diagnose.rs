//! Odpowiedź na pytanie „dlaczego gra nie działa?”: stan plików, logi modów i awarie z Windows.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::bits;
use crate::engine::{Engine, extension};
use crate::error::Result;
use crate::history::now;

/// Starsze logi i awarie opisują już inny zestaw modów.
const RECENT: u64 = 30 * 24 * 3600;
/// Błędy są na końcu logu, a całe logi bywają ogromne.
const LOG_TAIL: u64 = 128 * 1024;
const MAX_LINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Prawie na pewno psuje grę albo mod.
    Problem,
    /// Warto sprawdzić.
    Hint,
}

/// Co może zrobić przycisk przy znalezisku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    None,
    /// Pobierz brakujące dodatki.
    Addons,
    /// Odtwórz pliki modów.
    Repair,
    /// Wyłącz jeden mod.
    Disable(String),
    /// Włącz wszystkie mody.
    Enable,
    /// Uznaj, że mody działają z nową wersją gry.
    AcceptUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub text: String,
    /// Dowody, np. linie z logu.
    pub details: Vec<String>,
    pub fix: Fix,
}

/// Awaria programu zapisana przez Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    pub at: u64,
    /// Nazwa pliku programu.
    pub program: String,
    /// Plik, w którym doszło do awarii.
    pub module: String,
    pub module_path: String,
    pub code: String,
}

/// Plik moda, który działa teraz w grze.
struct Owner {
    id: String,
    name: String,
}

impl Engine {
    /// Szuka przyczyn problemów, od najpewniejszych. `crashes` to awarie zgłoszone przez system.
    pub fn diagnose(&self, crashes: &[Crash]) -> Result<Vec<Finding>> {
        let mut found = Vec::new();
        self.check_state(&mut found)?;
        self.check_bits(&mut found);
        let owners = self.owners();
        self.check_crashes(crashes, &owners, &mut found);
        self.check_logs(&owners, &mut found);
        found.sort_by_key(|finding| finding.level);
        Ok(found)
    }

    fn check_state(&self, found: &mut Vec<Finding>) -> Result<()> {
        if !self.state.enabled && !self.state.mods.is_empty() {
            found.push(Finding {
                level: Level::Hint,
                title: "Mody są wyłączone".into(),
                text: "Dlatego nie widać ich w grze.".into(),
                details: Vec::new(),
                fix: Fix::Enable,
            });
        }
        let missing = self.missing_for_installed();
        if !missing.is_empty() {
            let names = missing.iter().filter_map(|id| self.profile.addon(id));
            found.push(Finding {
                level: Level::Problem,
                title: "Brakuje programów, których wymagają mody".into(),
                text: "Bez nich mody się nie wczytają, a gra może się zamykać.".into(),
                details: names.map(|addon| addon.name.clone()).collect(),
                fix: Fix::Addons,
            });
        }
        let drifted = self.status()?;
        if !drifted.is_empty() {
            let lines = drifted.iter().map(|f| format!("{}: {}", f.path, f.drift));
            found.push(Finding {
                level: Level::Problem,
                title: format!("Pliki modów inne niż po instalacji: {}", drifted.len()),
                text: "Mógł je cofnąć Steam albo usunąć antywirus.".into(),
                details: lines.take(20).collect(),
                fix: Fix::Repair,
            });
        }
        let plugins = self.inactive_plugins();
        if !plugins.is_empty() {
            found.push(Finding {
                level: Level::Problem,
                title: format!("Wtyczki wyłączone na liście gry: {}", plugins.len()),
                text: "Gra pomija wtyczki, których nie ma na jej liście. Możesz je włączyć \
                       w menu gry."
                    .into(),
                details: plugins,
                fix: Fix::None,
            });
        }
        let conflicts = self.script_merges().conflicts;
        if !conflicts.is_empty() {
            let lines = conflicts.iter().map(|script| {
                let lost = script.lost.join(", ");
                format!("{}: {} zamiast {lost}", script.file, script.winner)
            });
            found.push(Finding {
                level: Level::Problem,
                title: format!(
                    "Skrypty, których nie udało się połączyć: {}",
                    conflicts.len()
                ),
                text: "Mody zmieniają w nich te same miejsca, więc działa tylko jeden z nich. \
                       Wyłącz któryś albo połącz pliki ręcznie programem Script Merger."
                    .into(),
                details: lines.take(20).collect(),
                fix: Fix::None,
            });
        }
        for addon in &self.profile.addons {
            let active = self.state.mods.contains_key(&addon.id) && self.state.is_active(&addon.id);
            for rival in addon.rivals(&self.root).filter(|_| active) {
                found.push(Finding {
                    level: Level::Problem,
                    title: format!("{} nie działa razem z {rival}", addon.name),
                    text: "Oba programy zmieniają w grze to samo, więc może się zamykać. \
                           Usuń jeden z nich."
                        .into(),
                    details: Vec::new(),
                    fix: Fix::None,
                });
            }
        }
        if self.game_changed() {
            let names = self.fragile_mods();
            found.push(Finding {
                level: if names.is_empty() {
                    Level::Hint
                } else {
                    Level::Problem
                },
                title: "Gra zaktualizowała się po instalacji modów".into(),
                text: "Mody z własnym kodem często trzeba wtedy też zaktualizować.".into(),
                details: names,
                fix: Fix::AcceptUpdate,
            });
        }
        Ok(())
    }

    /// Wtyczki dla innej architektury niż gra.
    fn check_bits(&self, found: &mut Vec<Finding>) {
        let Some(game) = self.profile.bits(&self.root) else {
            return;
        };
        for record in self.state.files.values() {
            let Some(index) = self.state.active_layer(record) else {
                continue;
            };
            let id = &record.layers[index].mod_id;
            let path = record.path.to_path(&self.root);
            if extension(&record.path) == "asi"
                && let Some(bits) = bits::of_file(&path)
                && bits != game
            {
                found.push(Finding {
                    level: Level::Problem,
                    title: format!("{} jest do innej wersji gry", self.mod_name(id)),
                    text: format!(
                        "{} jest {bits}-bitowy, a gra {game}-bitowa.",
                        record.path.file_name()
                    ),
                    details: Vec::new(),
                    fix: Fix::Disable(id.clone()),
                });
            }
        }
    }

    fn mod_name(&self, id: &str) -> String {
        let entry = self.state.mods.get(id);
        entry.map_or_else(|| id.to_owned(), |m| m.name.clone())
    }

    /// Nazwy plików działających modów, po których rozpoznamy winnego.
    fn owners(&self) -> BTreeMap<String, Owner> {
        let mut owners = BTreeMap::new();
        for record in self.state.files.values() {
            let Some(index) = self.state.active_layer(record) else {
                continue;
            };
            let id = &record.layers[index].mod_id;
            let name = record.path.file_name().to_lowercase();
            // Krótkie nazwy trafiałyby się w logach przypadkiem.
            let code = ["asi", "dll", "cs", "vb", "lua", "reds", "esp", "esm", "esl"];
            if name.len() >= 6 && code.contains(&extension(&record.path).as_str()) {
                let owner = Owner {
                    id: id.clone(),
                    name: self.mod_name(id),
                };
                owners.insert(name, owner);
            }
        }
        owners
    }

    fn check_crashes(
        &self,
        crashes: &[Crash],
        owners: &BTreeMap<String, Owner>,
        found: &mut Vec<Finding>,
    ) {
        let programs: BTreeSet<String> = self
            .profile
            .exe
            .iter()
            .chain(&self.profile.launchers)
            .map(|exe| exe.file_name().to_lowercase())
            .collect();
        let oldest = now().saturating_sub(RECENT);
        let mut modules: BTreeMap<&str, (usize, &Crash)> = BTreeMap::new();
        for crash in crashes {
            if crash.at >= oldest && programs.contains(&crash.program.to_lowercase()) {
                let entry = modules.entry(&crash.module).or_insert((0, crash));
                entry.0 += 1;
            }
        }
        for (module, (count, crash)) in modules {
            let details = vec![
                format!("Awarie w ostatnich 30 dniach: {count}"),
                format!("Plik: {}", crash.module_path),
                format!("Kod błędu Windows: {}", crash.code),
            ];
            found.push(match owners.get(&module.to_lowercase()) {
                Some(owner) => Finding {
                    level: Level::Problem,
                    title: format!("Grę zamyka mod {}", owner.name),
                    text: format!("Windows zapisał awarię gry w pliku {module} z tego moda."),
                    details,
                    fix: Fix::Disable(owner.id.clone()),
                },
                None => Finding {
                    level: Level::Hint,
                    title: format!("Gra zamknęła się z błędem w {module}"),
                    text: "Ten plik nie należy do żadnego moda, więc winny może być mod, \
                           sterownik albo sama gra. Pomoże szukanie winnego moda."
                        .into(),
                    details,
                    fix: Fix::None,
                },
            });
        }
    }

    fn check_logs(&self, owners: &BTreeMap<String, Owner>, found: &mut Vec<Finding>) {
        let mut blamed: BTreeMap<&str, (&Owner, Vec<String>)> = BTreeMap::new();
        for path in self.logs() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let mut others = Vec::new();
            for line in error_lines(&tail(&path)) {
                let lower = line.to_lowercase();
                let owner = owners
                    .iter()
                    .find(|(file, _)| lower.contains(file.as_str()));
                let line = format!("{name}: {line}");
                match owner {
                    Some((_, owner)) => {
                        let lines = &mut blamed.entry(&owner.id).or_insert((owner, Vec::new())).1;
                        lines.push(line);
                    }
                    None => others.push(line),
                }
            }
            if !others.is_empty() {
                found.push(Finding {
                    level: Level::Hint,
                    title: format!("Błędy w pliku {name}"),
                    text: "Nie wiadomo, którego moda dotyczą.".into(),
                    details: last(others),
                    fix: Fix::None,
                });
            }
        }
        for (id, (owner, lines)) in blamed {
            found.push(Finding {
                level: Level::Problem,
                title: format!("{} zgłasza błędy", owner.name),
                text: "Tak wynika z logów w folderze gry.".into(),
                details: last(lines),
                fix: Fix::Disable(id.to_owned()),
            });
        }
    }

    /// Świeże logi z głównego folderu gry i folderów wymienionych w profilu.
    fn logs(&self) -> Vec<PathBuf> {
        let folders = self.profile.log_dirs.iter();
        let folders = folders.filter_map(|dir| self.places.resolve(dir, &self.root));
        let oldest = UNIX_EPOCH + Duration::from_secs(now().saturating_sub(RECENT));
        let mut logs: Vec<PathBuf> = [self.root.clone()]
            .into_iter()
            .chain(folders)
            .flat_map(|dir| fs::read_dir(dir).into_iter().flatten().flatten())
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let meta = entry.metadata().ok().filter(fs::Metadata::is_file);
                let fresh = meta.and_then(|m| m.modified().ok());
                (name.ends_with(".log") || name.ends_with("log.txt"))
                    && fresh.is_some_and(|time| time >= oldest)
            })
            .map(|entry| entry.path())
            .collect();
        logs.sort();
        logs
    }
}

fn last(mut lines: Vec<String>) -> Vec<String> {
    lines.split_off(lines.len().saturating_sub(MAX_LINES))
}

fn tail(path: &Path) -> String {
    let read = || {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

fn error_lines(text: &str) -> Vec<String> {
    const SIGNS: [&str; 9] = [
        "error",
        "exception",
        "failed",
        "fatal",
        "unable to",
        "could not",
        "couldn't",
        "not found",
        "incompatible",
    ];
    const HARMLESS: [&str; 5] = [
        "0 error",
        "no error",
        "without error",
        "0 failed",
        "errors: 0",
    ];
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        let lower = line.to_lowercase();
        let wrong = SIGNS.iter().any(|sign| lower.contains(sign))
            && !HARMLESS.iter().any(|sign| lower.contains(sign));
        if wrong {
            let line: String = line.chars().filter(|c| !c.is_control()).take(240).collect();
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    lines
}

/// Awarie programów z dziennika zdarzeń Windows, od najnowszej.
#[cfg(windows)]
pub fn system_crashes() -> Vec<Crash> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let query = "/q:*[System[Provider[@Name='Application Error'] and (EventID=1000)]]";
    let output = Command::new("wevtutil")
        .args(["qe", "Application", query, "/c:100", "/rd:true", "/f:xml"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    output.map_or_else(
        |_| Vec::new(),
        |output| parse_crashes(&String::from_utf8_lossy(&output.stdout)),
    )
}

#[cfg(not(windows))]
pub fn system_crashes() -> Vec<Crash> {
    Vec::new()
}

/// Dane są w stałej kolejności; starsze wydania Windows nie podają ich nazw.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_crashes(xml: &str) -> Vec<Crash> {
    let events = xml.split("<Event ").skip(1);
    events
        .filter_map(|event| {
            let time = event.split("SystemTime='").nth(1)?.split('\'').next()?;
            let data: Vec<String> = event
                .split("<Data")
                .skip(1)
                .map(|part| {
                    let text = part.split_once('>').map_or("", |(_, rest)| rest);
                    unescape(text.split("</Data>").next().unwrap_or_default())
                })
                .collect();
            Some(Crash {
                at: unix_time(time)?,
                program: data.first()?.clone(),
                module: data.get(3)?.clone(),
                code: data.get(6)?.clone(),
                module_path: data.get(11).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// Czas uniksowy z zapisu `2026-12-20T13:30:12.3Z`.
#[cfg_attr(not(windows), allow(dead_code))]
fn unix_time(text: &str) -> Option<u64> {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse::<u64>().ok());
    let mut next = || numbers.next().flatten();
    let (year, month, day) = (next()?, next()?, next()?);
    let (hour, minute, second) = (next()?, next()?, next()?);
    if year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    // Rok liczony od marca, dzięki czemu dzień przestępny jest ostatni.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    Some((days - 719_468) * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_crashes_from_windows_log() {
        assert_eq!(unix_time("1970-01-01T00:00:00.0Z"), Some(0));
        assert_eq!(unix_time("2026-12-20T13:30:12.3Z"), Some(1_797_773_412));
        let data = [
            "GTAIV.exe",
            "1.2.0.59",
            "6b27",
            "Liberty&apos;s Legacy.asi",
            "1.0",
            "84bd",
            "c0000005",
            "0c",
            "0x46",
            "0x1d",
            "D:\\GTAIV.exe",
            "D:\\Liberty&apos;s Legacy.asi",
        ];
        let plain: String = data.iter().map(|d| format!("<Data>{d}</Data>")).collect();
        let named = plain.replace("<Data>", "<Data Name='X'>");
        for data in [plain, named] {
            let xml = format!(
                "<Event xmlns='x'><System><TimeCreated SystemTime='2026-12-20T13:30:12.3Z'/>\
                 </System><EventData>{data}</EventData></Event><Event xmlns='x'>zepsuty</Event>"
            );
            let crashes = parse_crashes(&xml);
            assert_eq!(crashes.len(), 1);
            assert_eq!(crashes[0].program, "GTAIV.exe");
            assert_eq!(crashes[0].module, "Liberty's Legacy.asi");
            assert_eq!(crashes[0].code, "c0000005");
        }
    }

    #[test]
    fn finds_only_real_errors() {
        let text = "Loaded a.asi\nERROR: cannot run b.asi\n0 errors\nERROR: cannot run b.asi\n";
        assert_eq!(error_lines(text), ["ERROR: cannot run b.asi"]);
    }
}
