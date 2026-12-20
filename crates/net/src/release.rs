//! Mod opublikowany w sieci, zapisany jako torrent według NIP-35.

use modnet_catalog::text::{clean, paragraphs};
use modnet_core::manifest::is_valid_id;
use semver::Version;

use crate::event::{Event, TORRENT_KIND, from_hex};

/// Znacznik, po którym przekaźniki znajdują mody tego programu.
pub const APP_TAG: &str = "modnet";
const MAX_SIZE: u64 = 50 * 1024 * 1024 * 1024;
const MAX_TRACKERS: usize = 8;
const ARCHIVES: [&str; 3] = [".zip", ".7z", ".rar"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub event_id: String,
    /// Klucz publiczny wydawcy; tożsamość potwierdza tylko on, a nie nazwa autora.
    pub publisher: String,
    pub created_at: u64,
    pub id: String,
    pub name: String,
    pub version: Version,
    pub author: String,
    pub description: String,
    pub license: String,
    pub games: Vec<String>,
    pub info_hash: String,
    pub file: String,
    pub size: u64,
    pub trackers: Vec<String>,
}

pub fn game_tag(game: &str) -> String {
    format!("{APP_TAG}-{game}")
}

impl Release {
    /// Odczytuje wpis. `None`, gdy podpis jest zły albo danych brakuje lub są podejrzane.
    pub fn from_event(event: &Event) -> Option<Self> {
        if event.kind != TORRENT_KIND {
            return None;
        }
        let first = |name: &str| event.tag(name)?.first().map(String::as_str);
        let [id, version, ..] = event.tag(APP_TAG)? else {
            return None;
        };
        let mut files = event.tags_named("file");
        let ([file, size, ..], None) = (files.next()?, files.next()) else {
            return None;
        };
        let size: u64 = size.parse().ok()?;
        let lower = file.to_lowercase();
        let safe_file = ARCHIVES.iter().any(|ext| lower.ends_with(ext))
            && clean(file) == *file
            && !file.contains(['/', '\\', ':']);
        let info_hash = first("x")?;
        let valid = is_valid_id(id)
            && safe_file
            && (1..=MAX_SIZE).contains(&size)
            && from_hex(info_hash).is_some_and(|hash| hash.len() == 20);
        let name = clean(first("title")?);
        if !valid || name.is_empty() {
            return None;
        }
        let text = |name: &str| first(name).map(clean).unwrap_or_default();
        let prefix = game_tag("");
        let release = Self {
            event_id: event.id.clone(),
            publisher: event.pubkey.clone(),
            created_at: event.created_at,
            id: id.clone(),
            name,
            version: Version::parse(version).ok()?,
            author: text("author"),
            description: paragraphs(&event.content),
            license: text("license"),
            games: event
                .tags_named("t")
                .filter_map(|tag| tag.first()?.strip_prefix(&prefix).map(str::to_owned))
                .collect(),
            info_hash: info_hash.to_owned(),
            file: file.clone(),
            size,
            trackers: event
                .tags_named("tracker")
                .filter_map(|tag| tag.first())
                .filter(|url| is_tracker(url))
                .take(MAX_TRACKERS)
                .cloned()
                .collect(),
        };
        // Podpis na końcu, bo jego sprawdzenie kosztuje najwięcej.
        event.is_authentic().then_some(release)
    }

    pub fn tags(&self) -> Vec<Vec<String>> {
        let tag = |parts: &[&str]| parts.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        let size = self.size.to_string();
        let mut tags = vec![
            tag(&["title", &self.name]),
            tag(&["x", &self.info_hash]),
            tag(&["file", &self.file, &size]),
            tag(&[APP_TAG, &self.id, &self.version.to_string()]),
            tag(&["i", "tcat:games,mod"]),
            tag(&["t", APP_TAG]),
        ];
        for (name, value) in [("author", &self.author), ("license", &self.license)] {
            if !value.is_empty() {
                tags.push(tag(&[name, value]));
            }
        }
        tags.extend(self.games.iter().map(|game| tag(&["t", &game_tag(game)])));
        tags.extend(self.trackers.iter().map(|url| tag(&["tracker", url])));
        tags
    }

    pub fn magnet(&self) -> String {
        magnet(&self.info_hash, &self.trackers)
    }
}

pub(crate) fn magnet(info_hash: &str, trackers: &[impl AsRef<str>]) -> String {
    let mut magnet = format!("magnet:?xt=urn:btih:{info_hash}");
    for tracker in trackers {
        magnet.push_str("&tr=");
        for byte in tracker.as_ref().bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                    magnet.push(char::from(byte));
                }
                _ => magnet.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    magnet
}

/// Tylko UDP: adres HTTP pozwalałby wpisowi wysyłać żądania w dowolne miejsce.
fn is_tracker(url: &str) -> bool {
    url.len() <= 200
        && url.strip_prefix("udp://").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'/'))
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::identity::Identity;

    pub fn sample() -> Release {
        Release {
            event_id: String::new(),
            publisher: String::new(),
            created_at: 7,
            id: "autor.mod".into(),
            name: "Mod".into(),
            version: Version::new(1, 2, 0),
            author: "Autor".into(),
            description: "Opis".into(),
            license: "MIT".into(),
            games: vec!["gta4".into(), "gta5-legacy".into()],
            info_hash: "ab".repeat(20),
            file: "autor.mod-1.2.0.zip".into(),
            size: 10,
            trackers: vec!["udp://tracker.example.org:80/announce".into()],
        }
    }

    fn signed(tags: Vec<Vec<String>>) -> Event {
        Event::sign(&Identity::generate(), 7, TORRENT_KIND, tags, "Opis".into())
    }

    #[test]
    fn survives_round_trip() {
        let event = signed(sample().tags());
        let read = Release::from_event(&event).unwrap();
        let expected = Release {
            event_id: event.id.clone(),
            publisher: event.pubkey.clone(),
            ..sample()
        };
        assert_eq!(read, expected);
        assert!(
            read.magnet()
                .ends_with("&tr=udp%3A%2F%2Ftracker.example.org%3A80%2Fannounce")
        );
    }

    #[test]
    fn rejects_suspicious_entries() {
        let change = |name: &str, values: &[&str]| {
            let mut tags = sample().tags();
            let tag = tags.iter_mut().find(|t| t[0] == name).unwrap();
            tag.truncate(1);
            tag.extend(values.iter().map(|v| (*v).to_owned()));
            Release::from_event(&signed(tags))
        };
        assert!(change("title", &["Inny"]).is_some());
        let bad: [(&str, &[&str]); 11] = [
            ("file", &["../a.zip", "10"]),
            ("file", &["C:a.zip", "10"]),
            ("file", &["a.exe", "10"]),
            ("file", &["a\u{202e}.zip", "10"]),
            ("file", &["a.zip", "0"]),
            ("file", &["a.zip", "99999999999999"]),
            ("x", &["abc"]),
            ("title", &[" "]),
            (APP_TAG, &["Zły Id", "1.0.0"]),
            (APP_TAG, &["a", "beta"]),
            (APP_TAG, &["a"]),
        ];
        for (name, values) in bad {
            assert!(change(name, values).is_none(), "{name} {values:?}");
        }
        let mut tags = sample().tags();
        tags.push(vec!["file".into(), "b.zip".into(), "1".into()]);
        assert!(Release::from_event(&signed(tags)).is_none(), "dwa pliki");
        let mut forged = signed(sample().tags());
        forged.content = "Podmieniony".into();
        assert!(Release::from_event(&forged).is_none());
        for bad in ["http://192.168.0.1/", "udp://", "udp://a b"] {
            assert!(!is_tracker(bad), "{bad}");
        }
    }
}
