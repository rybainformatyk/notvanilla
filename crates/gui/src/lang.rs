//! Tłumaczenie tekstów okna. Źródłem jest polski, a `assets/en.txt` zawiera angielskie wersje.
//!
//! Wpis może mieć luki `{}`, więc pasuje też do tekstów składanych w innych modułach,
//! np. błędów z `modnet-core`.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Polish,
    English,
}

/// Więcej zapamiętanych tłumaczeń to już głównie teksty, które nie wrócą.
const REMEMBERED: usize = 4000;

struct Dictionary {
    exact: HashMap<&'static str, &'static str>,
    /// Teksty z lukami, od najdokładniejszych.
    patterns: Vec<(Vec<&'static str>, &'static str)>,
}

static ENGLISH: LazyLock<Dictionary> =
    LazyLock::new(|| Dictionary::parse(include_str!("../assets/en.txt")));

thread_local! {
    static LANGUAGE: Cell<Language> = const { Cell::new(Language::Polish) };
    static KNOWN: RefCell<HashMap<String, String>> = RefCell::default();
    static MISSING: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

pub fn set(language: Language) {
    LANGUAGE.set(language);
}

pub fn current() -> Language {
    LANGUAGE.get()
}

/// Teksty, dla których zabrakło tłumaczenia; testy sprawdzają, że to tylko nazwy.
pub fn missing() -> BTreeSet<String> {
    MISSING.with_borrow(BTreeSet::clone)
}

/// Tekst w wybranym języku. Nieznany, np. nazwa moda, zostaje bez zmian.
pub fn tr(text: &str) -> Cow<'_, str> {
    if LANGUAGE.get() == Language::Polish || text.is_empty() {
        return text.into();
    }
    if let Some(known) = ENGLISH.exact.get(text) {
        return (*known).into();
    }
    if let Some(known) = KNOWN.with_borrow(|known| known.get(text).cloned()) {
        return known.into();
    }
    let translated = ENGLISH.translate(text).unwrap_or_else(|| {
        MISSING.with_borrow_mut(|missing| missing.insert(text.to_owned()));
        text.to_owned()
    });
    KNOWN.with_borrow_mut(|known| {
        if known.len() >= REMEMBERED {
            known.clear();
        }
        known.insert(text.to_owned(), translated.clone());
    });
    translated.into()
}

/// Kilka przetłumaczonych informacji po przecinku.
pub fn tr_join(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<String> = parts.into_iter().map(|p| tr(&p).into_owned()).collect();
    parts.join(", ")
}

impl Dictionary {
    fn parse(text: &'static str) -> Self {
        let (mut exact, mut patterns) = (HashMap::new(), Vec::new());
        for line in text.lines().filter(|line| !line.is_empty()) {
            let Some((from, to)) = line.split_once(" => ") else {
                continue;
            };
            if from.contains("{}") {
                patterns.push((from.split("{}").collect::<Vec<_>>(), to));
            } else {
                exact.insert(from, to);
            }
        }
        patterns.sort_by_key(|(parts, _)| {
            std::cmp::Reverse(parts.iter().map(|part| part.len()).sum::<usize>())
        });
        Self { exact, patterns }
    }

    fn translate(&self, text: &str) -> Option<String> {
        if let Some(known) = self.exact.get(text) {
            return Some((*known).to_owned());
        }
        self.patterns.iter().find_map(|(parts, to)| {
            let values = gaps(text, parts)?;
            let mut result = String::new();
            let mut values = values.into_iter();
            for (index, part) in to.split("{}").enumerate() {
                if index > 0 {
                    let value = values.next().unwrap_or_default();
                    // W luce bywa kolejny komunikat, np. przyczyna błędu.
                    result.push_str(&self.translate(value).unwrap_or_else(|| value.to_owned()));
                }
                result.push_str(part);
            }
            Some(result)
        })
    }
}

/// Treść luk, jeśli tekst pasuje do wzorca.
fn gaps<'a>(text: &'a str, parts: &[&str]) -> Option<Vec<&'a str>> {
    let (first, rest) = parts.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut text = text.strip_prefix(first)?.strip_suffix(last)?;
    let mut values = Vec::new();
    for part in middle {
        let (value, tail) = text.split_once(part)?;
        values.push(value);
        text = tail;
    }
    values.push(text);
    Some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_gaps_and_translates_nested_messages() {
        let dictionary = Dictionary::parse(
            "Usuń => Remove\nUsunięto: {} => Removed: {}\n{} z {} plików => {} of {} files\n\
             błąd pliku {}: {} => file error {}: {}\nbrak miejsca => no space left\n",
        );
        let translate = |text| dictionary.translate(text);
        assert_eq!(translate("Usuń").as_deref(), Some("Remove"));
        assert_eq!(
            translate("Usunięto: Auta").as_deref(),
            Some("Removed: Auta")
        );
        assert_eq!(translate("2 z 5 plików").as_deref(), Some("2 of 5 files"));
        let nested = translate("błąd pliku a.txt: brak miejsca");
        assert_eq!(nested.as_deref(), Some("file error a.txt: no space left"));
        assert_eq!(translate("Złoty pistolet"), None);
    }

    /// Wszystkie teksty z polskimi literami w kodzie okna i bibliotek.
    #[test]
    fn every_message_has_a_translation() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut missing = BTreeSet::new();
        for dir in ["gui/src", "core/src", "catalog/src", "net/src"] {
            collect(&crates.join(dir), &mut missing);
        }
        // Opisy dodatków i ostrzeżenia z profili gier też trafiają do okna.
        for entry in std::fs::read_dir(crates.join("core/profiles")).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            for line in text.lines().filter(|line| !line.starts_with('#')) {
                let value = line
                    .split_once(" = \"")
                    .and_then(|(_, v)| v.rsplit_once('"'));
                if let Some((value, _)) = value.filter(|(value, _)| is_polish(value)) {
                    let value = value.replace("\\\"", "\"");
                    if ENGLISH.translate(&value).is_none() {
                        missing.insert(value);
                    }
                }
            }
        }
        assert!(missing.is_empty(), "bez tłumaczenia: {missing:#?}");
    }

    fn is_polish(text: &str) -> bool {
        text.chars().any(|c| "ąćęłńóśźżĄĆĘŁŃÓŚŹŻ".contains(c))
    }

    fn collect(dir: &std::path::Path, missing: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, missing);
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            let code = code.split("#[cfg(test)]").next().unwrap_or_default();
            for text in literals(code) {
                if is_polish(&text) && ENGLISH.translate(&text).is_none() {
                    missing.insert(text);
                }
            }
        }
    }

    /// Napisy z kodu; luki z nazwami zamieniają się w `{}`.
    fn literals(code: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut internal = false;
        for line in split_code(code) {
            match line {
                Piece::Code(code) => {
                    // Komunikaty `expect` i identyfikatory egui nie trafiają na ekran.
                    internal = [".expect(", "unique(", "id_salt(", "unique((", ".with("]
                        .iter()
                        .any(|end| code.trim_end().ends_with(end));
                }
                Piece::Text(text) if !internal => found.push(text),
                Piece::Text(_) => {}
            }
        }
        found
    }

    enum Piece {
        Code(String),
        Text(String),
    }

    fn split_code(code: &str) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut current = String::new();
        let mut chars = code.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '/' if chars.peek() == Some(&'/') => {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '\'' => {
                    // Znak, np. '"', albo czas życia, po którym nie ma apostrofu.
                    let ahead: String = chars.clone().take(3).collect();
                    let length = match ahead.as_bytes() {
                        [b'\\', _, b'\''] => 3,
                        _ if ahead.chars().nth(1) == Some('\'') => 2,
                        _ => 0,
                    };
                    chars.by_ref().take(length).for_each(drop);
                }
                '"' => {
                    pieces.push(Piece::Code(std::mem::take(&mut current)));
                    let mut text = String::new();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                Some('\n') => {
                                    while chars.next_if(|c| c.is_whitespace()).is_some() {}
                                }
                                Some('n') => text.push('\n'),
                                Some(other) => text.push(other),
                                None => {}
                            },
                            '{' => {
                                while chars.next_if(|c| *c != '}').is_some() {}
                                text.push('{');
                            }
                            c => text.push(c),
                        }
                    }
                    pieces.push(Piece::Text(text));
                }
                c => current.push(c),
            }
        }
        pieces
    }
}
