//! Wspólne pobieranie przez HTTPS: limity, sumy kontrolne i czytelne błędy.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use md5::Md5;
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::text::{clean, safe_name};
use crate::{Checksum, Error, RemoteFile, Result};

const MAX_JSON: u64 = 8 * 1024 * 1024;
const MAX_IMAGE: u64 = 4 * 1024 * 1024;
/// Ogólna nazwa: serwis nie musi wiedzieć, kto i czym go odwiedza.
const USER_AGENT: &str = "Mozilla/5.0 (compatible; ModManager)";

#[derive(Debug, Clone)]
pub struct Http {
    agent: Agent,
    /// Nazwa serwisu do komunikatów.
    name: &'static str,
}

impl Http {
    pub fn new(name: &'static str) -> Self {
        let config = Agent::config_builder()
            .https_only(true)
            .user_agent(USER_AGENT)
            .max_redirects(5)
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .tls_config(tls())
            .build();
        Self {
            agent: config.into(),
            name,
        }
    }

    pub fn json(&self, url: &str, query: &[(&str, &str)]) -> Result<Value> {
        let request = self.agent.get(url).query_pairs(query.iter().copied());
        self.read_json(request.call().map_err(|e| self.network(e))?)
    }

    /// Zapytanie z tajnym nagłówkiem. Bez przekierowań, żeby nie trafił pod inny adres.
    /// Kod błędu HTTP zwraca osobno, bo zależy od niego dalsze działanie.
    pub fn json_with_secret(
        &self,
        url: &str,
        header: (&str, &str),
    ) -> Result<std::result::Result<Value, u16>> {
        let request = self
            .agent
            .get(url)
            .config()
            .max_redirects(0)
            .build()
            .header(header.0, header.1);
        match request.call() {
            Ok(response) => self.read_json(response).map(Ok),
            Err(ureq::Error::StatusCode(code)) => Ok(Err(code)),
            Err(error) => Err(self.network(error)),
        }
    }

    pub fn post_json(&self, url: &str, body: &Value) -> Result<Value> {
        let request = self
            .agent
            .post(url)
            .header("content-type", "application/json");
        let response = request.send(body.to_string());
        self.read_json(response.map_err(|e| self.network(e))?)
    }

    fn read_json(&self, mut response: ureq::http::Response<ureq::Body>) -> Result<Value> {
        let body = response.body_mut().with_config().limit(MAX_JSON);
        let bytes = body.read_to_vec().map_err(|e| self.network(e))?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Response(e.to_string()))
    }

    pub fn image(&self, url: &str) -> Result<Vec<u8>> {
        let mut response = self.agent.get(url).call().map_err(|e| self.network(e))?;
        let body = response.body_mut().with_config().limit(MAX_IMAGE);
        body.read_to_vec().map_err(|e| self.network(e))
    }

    /// Pobiera plik spod `url`, sprawdzając rozmiar i sumę z opisu `file`.
    pub fn download(
        &self,
        url: &str,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        let mut response = self.agent.get(url).call().map_err(|e| self.network(e))?;
        let mut reader = response.body_mut().as_reader();
        let target = dir.join(safe_name(&file.name));
        let mut output = File::create_new(&target)?;
        let mut hasher = Hasher::new(file.checksum.as_ref());
        let mut buffer = vec![0u8; 128 * 1024];
        let mut done = 0u64;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|e| self.network(ureq::Error::Io(e)))?;
            if read == 0 {
                break;
            }
            done += read as u64;
            if done > file.size {
                return Err(Error::TooLarge(file.name.clone()));
            }
            hasher.update(&buffer[..read]);
            output.write_all(&buffer[..read])?;
            if !progress(done) {
                return Err(Error::Cancelled);
            }
        }
        output.flush()?;
        if !hasher.matches() {
            return Err(Error::Checksum(file.name.clone()));
        }
        Ok(target)
    }

    fn network(&self, error: ureq::Error) -> Error {
        Error::Network {
            host: self.name.into(),
            cause: match error {
                ureq::Error::StatusCode(code @ (403 | 429)) => format!(
                    "serwer odmówił (błąd {code}), zwykle z powodu limitu zapytań; spróbuj za godzinę"
                ),
                ureq::Error::StatusCode(code) => format!("serwer zwrócił błąd {code}"),
                ureq::Error::Io(_) | ureq::Error::HostNotFound | ureq::Error::Timeout(_) => {
                    format!("sprawdź połączenie z internetem ({error})")
                }
                error => error.to_string(),
            },
        }
    }
}

/// Liczy taką sumę, jaką podaje serwis.
enum Hasher {
    Md5(Md5, String),
    Sha256(Sha256, String),
    None,
}

impl Hasher {
    fn new(expected: Option<&Checksum>) -> Self {
        match expected {
            Some(Checksum::Md5(sum)) => Self::Md5(Md5::new(), sum.to_lowercase()),
            Some(Checksum::Sha256(sum)) => Self::Sha256(Sha256::new(), sum.to_lowercase()),
            None => Self::None,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Md5(hasher, _) => hasher.update(bytes),
            Self::Sha256(hasher, _) => hasher.update(bytes),
            Self::None => {}
        }
    }

    fn matches(self) -> bool {
        let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
        match self {
            Self::Md5(hasher, expected) => hex(&hasher.finalize()) == expected,
            Self::Sha256(hasher, expected) => hex(&hasher.finalize()) == expected,
            Self::None => true,
        }
    }
}

/// Sprawdza, czy adres z odpowiedzi serwisu prowadzi do jednej z jego domen.
pub fn check_host(url: &str, domains: &[&str]) -> Result<()> {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    let trusted = !host.contains('@')
        && domains.iter().any(|domain| {
            host.strip_suffix(domain)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        });
    if trusted {
        Ok(())
    } else {
        Err(Error::Url(clean(url)))
    }
}

#[cfg(not(windows))]
fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .build()
}

#[cfg(windows)]
fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_sums() {
        let check = |sum: Option<Checksum>| {
            let mut hasher = Hasher::new(sum.as_ref());
            hasher.update(b"a");
            hasher.update(b"bc");
            hasher.matches()
        };
        assert!(check(Some(Checksum::Md5(
            "900150983CD24FB0D6963F7D28E17F72".into()
        ))));
        assert!(check(Some(Checksum::Sha256(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()
        ))));
        assert!(!check(Some(Checksum::Sha256("00".into()))));
        assert!(check(None));
    }
}
