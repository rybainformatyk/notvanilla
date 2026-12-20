use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

/// Praca w osobnym wątku, której wynik odbiera okno.
pub struct Task<T>(Receiver<T>);

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            // Odbiorca znika, gdy wynik nie jest już potrzebny.
            let _ = sender.send(work());
            ctx.request_repaint();
        });
        Self(receiver)
    }

    /// `None`, gdy praca trwa; `Some(None)`, gdy wątek się załamał.
    pub fn poll(&self) -> Option<Option<T>> {
        match self.0.try_recv() {
            Ok(value) => Some(Some(value)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}
