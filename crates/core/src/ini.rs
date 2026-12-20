//! Pliki ustawień modów: czytanie i zmiana wartości bez ruszania reszty pliku.

/// Jedna linia `klucz = wartość`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Numer linii, po którym zmienia się wartość.
    pub line: usize,
    pub section: String,
    pub key: String,
    pub value: String,
    /// Opis z komentarza nad ustawieniem albo za nim.
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    lines: Vec<String>,
    /// Plik nie jest w UTF-8, więc każdy bajt odpowiada jednemu znakowi.
    single_byte: bool,
}

const COMMENTS: [&str; 3] = [";", "#", "//"];

impl Document {
    pub fn parse(bytes: &[u8]) -> Self {
        let (text, single_byte) = match std::str::from_utf8(bytes) {
            Ok(text) => (text.to_owned(), false),
            Err(_) => (bytes.iter().map(|b| char::from(*b)).collect(), true),
        };
        Self {
            lines: text.split('\n').map(str::to_owned).collect(),
            single_byte,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// `None`, gdy w pliku o starym kodowaniu nie da się zapisać któregoś znaku.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let text = self.text();
        if self.single_byte {
            text.chars().map(|c| u8::try_from(c).ok()).collect()
        } else {
            Some(text.into_bytes())
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let (mut section, mut comment) = (String::new(), String::new());
        let mut entries = Vec::new();
        for (line, raw) in self.lines.iter().enumerate() {
            let text = raw.trim().trim_start_matches('\u{feff}');
            if let Some(prefix) = COMMENTS.iter().find(|c| text.starts_with(**c)) {
                let text =
                    text[prefix.len()..].trim_matches(|c: char| c.is_whitespace() || c == ';');
                if !comment.is_empty() && !text.is_empty() {
                    comment.push(' ');
                }
                comment.push_str(text);
            } else if let Some(name) = text.strip_prefix('[') {
                let name = name.split(']').next().unwrap_or_default();
                name.trim().clone_into(&mut section);
                comment.clear();
            } else if let Some((start, end)) = value_range(raw) {
                let after = raw[end..].trim().trim_start_matches([';', '#', '/']).trim();
                if !after.is_empty() {
                    after.clone_into(&mut comment);
                }
                let key = text.split('=').next().unwrap_or_default();
                entries.push(Entry {
                    line,
                    section: section.clone(),
                    key: key.trim().to_owned(),
                    value: raw[start..end].to_owned(),
                    comment: std::mem::take(&mut comment),
                });
            } else {
                comment.clear();
            }
        }
        entries
    }

    /// Podmienia samą wartość; odstępy i komentarz w tej linii zostają.
    pub fn set(&mut self, line: usize, value: &str) {
        let Some(raw) = self.lines.get_mut(line) else {
            return;
        };
        if let Some((start, end)) = value_range(raw) {
            let value: String = value.chars().filter(|c| !c.is_control()).collect();
            raw.replace_range(start..end, value.trim());
        }
    }
}

/// Położenie wartości w linii, bez odstępów i komentarza na końcu.
fn value_range(raw: &str) -> Option<(usize, usize)> {
    let equals = raw.find('=').filter(|at| !raw[..*at].trim().is_empty())?;
    let tail = &raw[equals + 1..];
    let spaces = tail.len() - tail.trim_start_matches([' ', '\t']).len();
    let start = equals + 1 + spaces;
    let value = &raw[start..];
    if value.starts_with([';', '#']) {
        return Some((start, start));
    }
    // Średnik bez odstępu bywa częścią wartości, np. listy.
    let marks = [" ;", "\t;", " #", "\t#", " //", "\t//"];
    let cut = marks.iter().filter_map(|mark| value.find(mark)).min();
    let value = value[..cut.unwrap_or(value.len())].trim_end();
    Some((start, start + value.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_the_value() {
        let text = "; Klawisze\r\n[Menu]\r\n; Otwiera menu\r\nOpen = F8   ; domyślnie F8\r\n\
                    Speed=1.5\r\nLista=a;b\r\nPusty=\r\nto nie ustawienie\r\n";
        let mut document = Document::parse(text.as_bytes());
        let entries = document.entries();
        let short: Vec<_> = entries
            .iter()
            .map(|e| (e.section.as_str(), e.key.as_str(), e.value.as_str()))
            .collect();
        let expected = [
            ("Open", "F8"),
            ("Speed", "1.5"),
            ("Lista", "a;b"),
            ("Pusty", ""),
        ];
        assert_eq!(short, expected.map(|(key, value)| ("Menu", key, value)));
        assert_eq!(entries[0].comment, "domyślnie F8");
        document.set(entries[0].line, "F10\n[zły]");
        document.set(entries[3].line, "1");
        let expected = text
            .replace("= F8 ", "= F10[zły] ")
            .replace("Pusty=", "Pusty=1");
        assert_eq!(document.text(), expected);
    }

    #[test]
    fn keeps_old_encodings() {
        let bytes = b"Nazwa=\xb3\xf3d\xbc\r\nInne=1\n";
        let mut document = Document::parse(bytes);
        let line = document.entries()[1].line;
        document.set(line, "2");
        let changed = b"Nazwa=\xb3\xf3d\xbc\r\nInne=2\n";
        assert_eq!(document.to_bytes().unwrap(), changed);
        document.set(line, "ł");
        assert_eq!(document.to_bytes(), None);
    }
}
