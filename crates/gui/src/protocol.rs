//! Rejestracja linków `notvanilla://` i `nxm://` w systemie.
//!
//! Na Linuksie robi to plik `.desktop` z instalatora, więc tu obsługujemy tylko Windows.

/// `nxm` wspólnie używają wszystkie menedżery modów, więc bierzemy go tylko za zgodą.
pub const SCHEMES: [&str; 2] = ["notvanilla", "nxm"];

/// Kto otwiera linki danego rodzaju.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handler {
    Nobody,
    Us,
    /// Inny program; nazwa jego pliku.
    Other(String),
}

/// Uruchomienie instalatora: `--links on` albo `--links off`.
pub fn run_from_args(arguments: &[String]) -> Option<Result<(), String>> {
    let [first, action] = arguments else {
        return None;
    };
    if first != "--links" {
        return None;
    }
    let on = action == "on";
    let mut result = Ok(());
    for scheme in SCHEMES {
        let wanted = match handler(scheme) {
            Handler::Us => !on,
            Handler::Nobody => on,
            // Instalator nie odbiera linków innemu menedżerowi; można to zrobić w ustawieniach.
            Handler::Other(_) => scheme == "notvanilla" && on,
        };
        if wanted {
            result = result.and(set(scheme, on));
        }
    }
    Some(result)
}

#[cfg(windows)]
pub use windows::{handler, repair, set};

#[cfg(not(windows))]
mod other {
    use super::Handler;

    pub fn handler(_: &str) -> Handler {
        Handler::Nobody
    }

    pub fn repair() {}

    pub fn set(_: &str, _: bool) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(not(windows))]
pub use other::{handler, repair, set};

#[cfg(windows)]
mod windows {
    use std::io;
    use std::path::{Path, PathBuf};

    use winreg::RegKey;
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER};

    use super::{Handler, SCHEMES};
    use crate::links::ARGUMENT;

    const CLASSES: &str = r"Software\Classes";
    const COMMAND: &str = r"shell\open\command";
    /// Polecenie programu, który otwierał te linki przed nami.
    const PREVIOUS: &str = "NotVanilla.previous";

    pub fn handler(scheme: &str) -> Handler {
        let Ok(exe) = std::env::current_exe() else {
            return Handler::Nobody;
        };
        handler_in(&RegKey::predef(HKEY_CLASSES_ROOT), scheme, &exe)
    }

    pub fn set(scheme: &str, on: bool) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let classes = RegKey::predef(HKEY_CURRENT_USER).create_subkey(CLASSES);
        let change = classes.and_then(|(classes, _)| {
            if on {
                register(&classes, scheme, &exe)
            } else {
                unregister(&classes, scheme, &exe)
            }
        });
        change.map_err(|e| format!("nie udało się zmienić otwierania linków: {e}"))
    }

    /// Po przeniesieniu programu do innego folderu poprawia ścieżkę w rejestrze.
    pub fn repair() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if let Ok(classes) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(CLASSES) {
            for scheme in SCHEMES {
                let known = command(&classes, scheme).and_then(|text| program(&text));
                let moved = known.is_some_and(|path| {
                    path.file_name() == exe.file_name() && !path.exists() && path != exe
                });
                if moved {
                    let _ = set(scheme, true);
                }
            }
        }
    }

    fn command(classes: &RegKey, scheme: &str) -> Option<String> {
        let key = classes.open_subkey(format!(r"{scheme}\{COMMAND}")).ok()?;
        let text: String = key.get_value("").ok()?;
        (!text.trim().is_empty()).then_some(text)
    }

    /// Ścieżka programu z polecenia, np. `"C:\a b\c.exe" "%1"`.
    fn program(command: &str) -> Option<PathBuf> {
        let command = command.trim();
        let path = match command.strip_prefix('"') {
            Some(rest) => rest.split('"').next()?,
            None => command.split_whitespace().next()?,
        };
        Some(PathBuf::from(path))
    }

    fn is_same(first: &Path, second: &Path) -> bool {
        let text = |path: &Path| path.to_string_lossy().to_lowercase();
        text(first) == text(second)
    }

    fn handler_in(classes: &RegKey, scheme: &str, exe: &Path) -> Handler {
        match command(classes, scheme).and_then(|text| program(&text)) {
            None => Handler::Nobody,
            Some(path) if is_same(&path, exe) => Handler::Us,
            Some(path) => {
                let name = path.file_stem().unwrap_or(path.as_os_str());
                Handler::Other(name.to_string_lossy().into_owned())
            }
        }
    }

    /// Cudzego wpisu nie kasujemy: zmieniamy w nim tylko polecenie i pamiętamy poprzednie.
    fn register(classes: &RegKey, scheme: &str, exe: &Path) -> io::Result<()> {
        let old = command(classes, scheme);
        let (key, _) = classes.create_subkey(scheme)?;
        if key.get_value::<String, _>("").is_err() {
            key.set_value("", &format!("URL:{scheme}"))?;
        }
        key.set_value("URL Protocol", &"")?;
        let (open, _) = key.create_subkey(COMMAND)?;
        let foreign = |text: &String| {
            program(text)
                .is_some_and(|path| !is_same(&path, exe) && path.file_name() != exe.file_name())
        };
        if let Some(old) = old.filter(foreign) {
            open.set_value(PREVIOUS, &old)?;
        }
        open.set_value("", &format!("\"{}\" {ARGUMENT} \"%1\"", exe.display()))
    }

    fn unregister(classes: &RegKey, scheme: &str, exe: &Path) -> io::Result<()> {
        if handler_in(classes, scheme, exe) != Handler::Us {
            return Ok(());
        }
        let (open, _) = classes.create_subkey(format!(r"{scheme}\{COMMAND}"))?;
        match open.get_value::<String, _>(PREVIOUS) {
            Ok(previous) => {
                open.set_value("", &previous)?;
                open.delete_value(PREVIOUS)
            }
            Err(_) => classes.delete_subkey_all(scheme),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Własna gałąź rejestru, usuwana po teście także po błędzie.
        struct Branch(String, RegKey);

        impl Branch {
            fn new() -> Self {
                let name = format!(r"Software\NotVanilla-test-{}", std::process::id());
                let root = RegKey::predef(HKEY_CURRENT_USER);
                let (key, _) = root.create_subkey(&name).unwrap();
                Self(name, key)
            }
        }

        impl Drop for Branch {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
            }
        }

        #[test]
        fn takes_links_over_and_gives_them_back() {
            let branch = Branch::new();
            let (classes, exe) = (&branch.1, Path::new(r"C:\Moje gry\notvanilla.exe"));
            assert_eq!(handler_in(classes, "nxm", exe), Handler::Nobody);
            register(classes, "nxm", exe).unwrap();
            assert_eq!(handler_in(classes, "nxm", exe), Handler::Us);
            assert_eq!(
                command(classes, "nxm").unwrap(),
                r#""C:\Moje gry\notvanilla.exe" --link "%1""#
            );
            unregister(classes, "nxm", exe).unwrap();
            assert!(classes.open_subkey("nxm").is_err());

            let vortex = r#""C:\Vortex\Vortex.exe" "-d" "%1""#;
            let (open, _) = classes.create_subkey(format!(r"nxm\{COMMAND}")).unwrap();
            open.set_value("", &vortex).unwrap();
            assert_eq!(
                handler_in(classes, "nxm", exe),
                Handler::Other("Vortex".into())
            );
            unregister(classes, "nxm", exe).unwrap();
            assert_eq!(
                command(classes, "nxm").unwrap(),
                vortex,
                "cudzego nie ruszamy"
            );
            for _ in 0..2 {
                register(classes, "nxm", exe).unwrap();
            }
            assert_eq!(handler_in(classes, "nxm", exe), Handler::Us);
            unregister(classes, "nxm", exe).unwrap();
            assert_eq!(command(classes, "nxm").unwrap(), vortex);
        }
    }
}
