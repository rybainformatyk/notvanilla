//! Zdarzenie Nostr (NIP-01): podpisany wpis w katalogu.

use k256::schnorr::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identity::Identity;

/// Torrent według NIP-35.
pub const TORRENT_KIND: u32 = 2003;
/// Opis pliku (NIP-94).
pub const FILE_KIND: u32 = 1063;
/// Prośba o usunięcie własnych wpisów (NIP-09).
pub const DELETE_KIND: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u32,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub sig: String,
}

impl Event {
    pub fn sign(
        identity: &Identity,
        created_at: u64,
        kind: u32,
        tags: Vec<Vec<String>>,
        content: String,
    ) -> Self {
        let mut event = Self {
            id: String::new(),
            pubkey: identity.public_key(),
            created_at,
            kind,
            tags,
            content,
            sig: String::new(),
        };
        let hash = event.hash();
        event.id = to_hex(&hash);
        event.sig = identity.sign(&hash);
        event
    }

    /// Czy identyfikator zgadza się z treścią, a podpis z kluczem autora.
    pub fn is_authentic(&self) -> bool {
        let hash = self.hash();
        if self.id != to_hex(&hash) {
            return false;
        }
        let key = from_hex(&self.pubkey).and_then(|k| VerifyingKey::from_slice(&k).ok());
        let signature = from_hex(&self.sig).and_then(|s| Signature::try_from(s.as_slice()).ok());
        match (key, signature) {
            (Some(key), Some(signature)) => key.verify_raw(&hash, &signature).is_ok(),
            _ => false,
        }
    }

    /// Wartości pierwszego znacznika o tej nazwie.
    pub fn tag(&self, name: &str) -> Option<&[String]> {
        self.tags
            .iter()
            .find(|tag| tag.first().is_some_and(|first| first == name))
            .map(|tag| &tag[1..])
    }

    pub fn tags_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [String]> + 'a {
        self.tags
            .iter()
            .filter(move |tag| tag.first().is_some_and(|first| first == name))
            .map(|tag| &tag[1..])
    }

    fn hash(&self) -> [u8; 32] {
        let data = (
            0,
            &self.pubkey,
            self.created_at,
            self.kind,
            &self.tags,
            &self.content,
        );
        let text = serde_json::to_string(&data).unwrap_or_default();
        Sha256::digest(text.as_bytes()).into()
    }
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Tylko małe litery, bo tak wymaga Nostr, a jeden zapis ułatwia porównywanie.
pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let valid = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if !text.len().is_multiple_of(2) || !text.bytes().all(valid) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_every_change() {
        let identity = Identity::generate();
        let tags = vec![vec!["title".to_owned(), "Zażółć \"gęślą\"\n".to_owned()]];
        let event = Event::sign(&identity, 5, TORRENT_KIND, tags, "opis\t".into());
        assert!(event.is_authentic());
        let mut changed = event.clone();
        changed.content.push('!');
        assert!(!changed.is_authentic());
        // Nawet z poprawionym identyfikatorem podpis się nie zgadza.
        changed.id = to_hex(&changed.hash());
        assert!(!changed.is_authentic());
        let mut other = event.clone();
        other.pubkey = Identity::generate().public_key();
        assert!(!other.is_authentic());
        let mut broken = event;
        broken.sig = "zz".into();
        assert!(!broken.is_authentic());
    }

    #[test]
    fn hex_is_strict() {
        assert_eq!(from_hex("00ff"), Some(vec![0, 255]));
        for bad in ["0", "FF", "+1", "żż"] {
            assert_eq!(from_hex(bad), None, "{bad}");
        }
    }
}
