//! Sumy kontrolne gotowego pliku.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use md5::Md5;
use sha2::{Digest, Sha256};

use crate::Checksum;

/// Sumy jednego pliku, zapisane małymi literami.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sums {
    pub md5: String,
    pub sha256: String,
}

impl Sums {
    pub fn of(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let (mut md5, mut sha256) = (Md5::new(), Sha256::new());
        let mut buffer = vec![0u8; 128 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            md5.update(&buffer[..read]);
            sha256.update(&buffer[..read]);
        }
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            md5: hex(&md5.finalize()),
            sha256: hex(&sha256.finalize()),
        })
    }

    pub fn matches(&self, expected: &Checksum) -> bool {
        match expected {
            Checksum::Md5(sum) => sum.eq_ignore_ascii_case(&self.md5),
            Checksum::Sha256(sum) => sum.eq_ignore_ascii_case(&self.sha256),
        }
    }
}
