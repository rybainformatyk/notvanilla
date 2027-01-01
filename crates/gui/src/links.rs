//! Linki `notvanilla://` i `nxm://` kliknięte w przeglądarce.
//!
//! System uruchamia dla każdego linku nowy program. Jeśli okno już jest otwarte, nowy program
//! zostawia mu link w folderze i kończy pracę. Folder należy do użytkownika, więc w odróżnieniu
//! od portu sieciowego nikt inny nie podrzuci tam niczego.

use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::Context;

const LOCK: &str = "okno.lock";
const FOLDER: &str = "linki";
const MAX_LINK: u64 = 64 * 1024;
/// Co tyle zaglądamy do folderu; sprawdzenie pustego folderu nic nie kosztuje.
const PAUSE: Duration = Duration::from_millis(400);
/// Link, którego nikt nie odebrał, bo okno właśnie się zamykało, nie może wrócić po dniu.
const FRESH: Duration = Duration::from_secs(120);

/// Argument, po którym system podaje link.
pub const ARGUMENT: &str = "--link";

pub fn is_link(text: &str) -> bool {
    let scheme = text.trim_start().split(':').next().unwrap_or_default();
    super::protocol::SCHEMES
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known))
}

/// Linki, z którymi uruchomiono program.
///
/// Treść linku pochodzi ze strony internetowej. Po `--link` czytamy więc tylko jeden argument:
/// reszta mogłaby być próbą podania programowi innych poleceń.
pub fn from_args(arguments: &[String]) -> Vec<String> {
    let given = match arguments {
        [first, rest @ ..] if first == ARGUMENT => &rest[..rest.len().min(1)],
        all => all,
    };
    given.iter().filter(|a| is_link(a)).cloned().collect()
}

/// Oddaje linki otwartemu już oknu. `false`, gdy żadnego nie ma.
pub fn forward(dir: &Path, links: &[String]) -> bool {
    let send = || -> std::io::Result<bool> {
        if !dir.join(LOCK).is_file() || lock(dir)?.is_some() {
            return Ok(false);
        }
        let folder = dir.join(FOLDER);
        fs::create_dir_all(&folder)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.map_or(0, |time| time.as_nanos());
        for (index, link) in links.iter().enumerate() {
            // Okno nie może przeczytać linku zapisanego do połowy.
            let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
            temp.write_all(link.as_bytes())?;
            temp.persist(folder.join(format!("{time:030}-{index}.link")))?;
        }
        Ok(true)
    };
    send().unwrap_or(false)
}

/// Blokada pierwszego okna; `None`, gdy ma ją inne.
fn lock(dir: &Path) -> std::io::Result<Option<File>> {
    let file = File::create(dir.join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Czeka w tle na linki z kolejnych uruchomień. Drugie okno przejmuje je, gdy pierwsze się zamknie.
pub fn listen(dir: &Path, ctx: &Context) -> Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    let (dir, ctx) = (dir.to_path_buf(), ctx.clone());
    thread::spawn(move || {
        let _ = fs::create_dir_all(&dir);
        let mut held = None;
        loop {
            if held.is_none() {
                held = lock(&dir).ok().flatten();
            }
            if held.is_some() {
                for link in collect(&dir.join(FOLDER)) {
                    if sender.send(link).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
            thread::sleep(PAUSE);
        }
    });
    receiver
}

fn collect(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "link"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|path| {
            let mut text = String::new();
            let file = File::open(&path).ok()?;
            let age = file.metadata().ok()?.modified().ok()?.elapsed();
            let read = file.take(MAX_LINK).read_to_string(&mut text);
            // Pliku, którego nie da się usunąć, nie otwieramy, bo wracałby bez końca.
            fs::remove_file(&path).ok()?;
            let fresh = age.map_or(true, |age| age < FRESH);
            (read.is_ok() && fresh && is_link(&text)).then_some(text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_page_cannot_add_other_arguments() {
        let text = |list: &[&str]| -> Vec<String> { list.iter().map(|s| (*s).into()).collect() };
        let link = "nxm://a/mods/1/files/2";
        assert_eq!(from_args(&text(&["--link", link])), [link]);
        assert_eq!(from_args(&text(&["--link", link, link])), [link]);
        assert_eq!(from_args(&text(&["NotVanilla://zestaw/x"])).len(), 1);
        for none in [
            &["--link"][..],
            &["--link", "--play", link],
            &["https://x.pl"],
            &[],
        ] {
            assert!(from_args(&text(none)).is_empty(), "{none:?}");
        }
    }

    #[test]
    fn open_window_receives_links_from_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let links = [
            "nxm://a/mods/1/files/2".to_owned(),
            "notvanilla://x".to_owned(),
        ];
        assert!(!forward(dir.path(), &links), "nie ma żadnego okna");
        assert!(!dir.path().join(FOLDER).exists());

        let first = lock(dir.path()).unwrap().unwrap();
        assert!(forward(dir.path(), &links));
        assert!(forward(dir.path(), &["https://zly.pl".into()]));
        let folder = dir.path().join(FOLDER);
        let old = folder.join("000.link");
        fs::write(&old, "nxm://stary").unwrap();
        let hour = SystemTime::now() - Duration::from_secs(3600);
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(hour)
            .unwrap();
        assert_eq!(collect(&folder), links);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        drop(first);
        let receiver = listen(dir.path(), &Context::default());
        let start = std::time::Instant::now();
        while !forward(dir.path(), &links[..1]) {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            links[0]
        );
    }
}
