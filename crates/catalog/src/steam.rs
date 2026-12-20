//! Okładki gier z publicznego serwera Steama, dla gier, których nie ma na dysku.

use crate::Result;
use crate::http::Http;

#[derive(Debug, Clone)]
pub struct SteamCovers(Http);

impl SteamCovers {
    pub fn new() -> Self {
        Self(Http::new("Steam"))
    }

    /// Pionowa okładka gry w formacie JPEG.
    pub fn cover(&self, app_id: u32) -> Result<Vec<u8>> {
        let host = "https://cdn.cloudflare.steamstatic.com/steam/apps";
        self.0
            .image(&format!("{host}/{app_id}/library_600x900.jpg"))
    }
}

impl Default for SteamCovers {
    fn default() -> Self {
        Self::new()
    }
}
