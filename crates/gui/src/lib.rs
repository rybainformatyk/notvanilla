//! Okienkowa aplikacja NotVanilla. Cała praca na plikach gry odbywa się w `modnet-core`.

mod app;
mod art;
mod browse;
mod details;
mod dialogs;
mod images;
mod jobs;
pub mod lang;
mod settings;
mod task;
pub mod theme;
mod toolbox;
mod wait;
mod widgets;

pub use app::{App, Services};
pub use jobs::Game;
pub use settings::{NetworkSettings, Settings};
pub use toolbox::launch_from_args;
