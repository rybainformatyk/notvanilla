//! Silnik instalowania modów: paczki, profile gier i odwracalne wdrażanie plików.

pub mod addon;
mod archive;
mod bindings;
mod bits;
pub mod config;
pub mod creator;
pub mod diagnose;
pub mod discover;
pub mod disk;
mod dlclist;
pub mod engine;
pub mod error;
mod frosty;
pub mod history;
pub mod hunt;
pub mod ini;
pub mod manifest;
pub mod package;
mod packed;
pub mod places;
mod plugins;
pub mod profile;
pub mod relpath;
pub mod saves;
pub mod scripts;
pub mod state;
pub mod steam;
mod store;

pub use engine::{Engine, InstallOptions, Preview};
pub use error::{Error, Result};
pub use package::{Contents, Package};
pub use profile::{GameProfile, Profiles};
pub use relpath::RelPath;
