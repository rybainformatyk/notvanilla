//! Obrazy z katalogu modów, pobierane i dekodowane w tle, dopiero gdy są widoczne.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use modnet_catalog::Catalog;

use crate::art;

const THREADS: usize = 3;

pub struct Images {
    requests: Sender<String>,
    results: Receiver<(String, Option<ColorImage>)>,
    /// `None`, dopóki obraz się pobiera albo gdy się nie udało.
    textures: HashMap<String, Option<TextureHandle>>,
    waiting: usize,
}

impl Images {
    /// Każdy katalog sam odrzuca adresy spoza swojego serwisu.
    pub fn new(catalogs: Vec<Arc<dyn Catalog>>) -> Self {
        let (requests, queue) = channel::<String>();
        let (sender, results) = channel();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..THREADS {
            let (queue, sender, catalogs) = (queue.clone(), sender.clone(), catalogs.clone());
            thread::spawn(move || {
                loop {
                    // Blokada trwa tylko do odebrania adresu, a nie przez całe pobieranie.
                    let next = match queue.lock() {
                        Ok(queue) => queue.recv(),
                        Err(_) => break,
                    };
                    let Ok(url) = next else {
                        break;
                    };
                    let image = catalogs
                        .iter()
                        .find_map(|catalog| catalog.image(&url).ok())
                        .and_then(|bytes| art::decode_preview(&bytes));
                    if sender.send((url, image)).is_err() {
                        break;
                    }
                }
            });
        }
        Self {
            requests,
            results,
            textures: HashMap::new(),
            waiting: 0,
        }
    }

    pub fn get(&mut self, url: &str) -> Option<&TextureHandle> {
        if let Entry::Vacant(slot) = self.textures.entry(url.to_owned()) {
            slot.insert(None);
            // Gdy wątki nie działają, zostaje po prostu okładka zastępcza.
            if self.requests.send(url.to_owned()).is_ok() {
                self.waiting += 1;
            }
        }
        self.textures.get(url)?.as_ref()
    }

    pub fn receive(&mut self, ctx: &Context) {
        while let Ok((url, image)) = self.results.try_recv() {
            self.waiting = self.waiting.saturating_sub(1);
            // Wynik dla listy, której już nie ma, jest zbędny.
            if let (Some(slot), Some(image)) = (self.textures.get_mut(&url), image) {
                *slot = Some(ctx.load_texture(url, image, TextureOptions::LINEAR));
            }
        }
        if self.waiting > 0 {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    pub fn clear(&mut self) {
        self.textures.clear();
    }
}
