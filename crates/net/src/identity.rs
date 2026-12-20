//! Klucz, którym użytkownik podpisuje swoje publikacje.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use bech32::{Bech32, Hrp};
use k256::elliptic_curve::Generate;
use k256::schnorr::SigningKey;

use crate::event::{from_hex, to_hex};

pub struct Identity(SigningKey);

impl Identity {
    pub fn generate() -> Self {
        Self(SigningKey::generate())
    }

    /// Wczytuje klucz z pliku albo tworzy nowy. Uszkodzonego pliku nigdy nie nadpisuje,
    /// bo razem z kluczem przepada możliwość aktualizowania własnych modów.
    pub fn load_or_create(file: &Path) -> io::Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => from_hex(text.trim())
                .and_then(|bytes| SigningKey::from_slice(&bytes).ok())
                .map(Self)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("plik z kluczem {} jest uszkodzony", file.display()),
                    )
                }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let identity = Self::generate();
                let dir = file.parent().unwrap_or(Path::new("."));
                fs::create_dir_all(dir)?;
                // Plik tymczasowy ma od razu prawa tylko dla właściciela.
                let mut temp = tempfile::NamedTempFile::new_in(dir)?;
                temp.write_all(to_hex(&identity.0.to_bytes()).as_bytes())?;
                temp.as_file().sync_all()?;
                temp.persist_noclobber(file)?;
                Ok(identity)
            }
            Err(e) => Err(e),
        }
    }

    pub fn public_key(&self) -> String {
        to_hex(&self.0.verifying_key().to_bytes())
    }

    pub(crate) fn sign(&self, hash: &[u8; 32]) -> String {
        // Losowy dodatek jest zalecany, ale nieobowiązkowy; bez niego podpis jest też bezpieczny.
        let signature = self
            .0
            .sign_raw(hash, &[0; 32])
            .expect("podpis skrótu o stałej długości");
        to_hex(&signature.to_bytes())
    }
}

/// Klucz publiczny w zapisie używanym przez programy Nostr (`npub1...`).
pub fn npub(public_key: &str) -> String {
    let encoded = from_hex(public_key)
        .and_then(|bytes| bech32::encode::<Bech32>(Hrp::parse("npub").ok()?, &bytes).ok());
    encoded.unwrap_or_else(|| public_key.to_owned())
}

/// Skrót do pokazania obok nazwy autora, której nikt nie weryfikuje.
pub fn short_npub(public_key: &str) -> String {
    let full = npub(public_key);
    match (full.get(..10), full.get(full.len().saturating_sub(6)..)) {
        (Some(start), Some(end)) if full.len() > 20 => format!("{start}…{end}"),
        _ => full,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_survives_restart_and_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/klucz");
        let first = Identity::load_or_create(&file).unwrap().public_key();
        assert_eq!(Identity::load_or_create(&file).unwrap().public_key(), first);
        fs::write(&file, "śmieci").unwrap();
        assert!(Identity::load_or_create(&file).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "śmieci");
    }

    #[test]
    fn encodes_npub() {
        // Przykład z NIP-19.
        let key = "7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e";
        let expected = "npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg";
        assert_eq!(npub(key), expected);
        assert_eq!(short_npub(key), "npub10elfc…zvjptg");
    }
}
