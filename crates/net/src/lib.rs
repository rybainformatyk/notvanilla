//! Zdecentralizowana sieć modów: katalog w Nostr, pliki przez BitTorrent.
//!
//! Nikt nie sprawdza wpisów przed publikacją, więc wszystko, co przychodzi z sieci,
//! jest traktowane jak dane od obcej osoby: podpis, rozmiar i nazwa pliku są sprawdzane,
//! a instalacja zawsze wymaga zgody użytkownika.

mod community;
mod event;
mod identity;
mod mirror;
mod network;
mod popular;
mod relay;
mod release;
mod torrent;

pub use community::{DATA_KIND, LINK, ModList, ModRef, Pack, Votes};
pub use event::{Event, FILE_KIND, TORRENT_KIND};
pub use identity::{Identity, npub, short_npub};
pub use mirror::PeerFirst;
pub use network::{Config, DEFAULT_RELAYS, Network, Publication, check_relay};
pub use popular::popular_addons;
pub use release::Release;
pub use torrent::{PeerOptions, Shared, SharedStatus, Torrents};
