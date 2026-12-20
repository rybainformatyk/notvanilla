//! Wyszukiwanie gier w typowych folderach na dyskach (Epic, GOG, Rockstar, Wine itp.).

use std::fs;
use std::path::{Path, PathBuf};

use crate::profile::Profiles;
use crate::steam::Installation;

const MAX_DEPTH: usize = 6;
/// Górna granica na jeden folder startowy, żeby wielki dysk nie blokował szukania.
const MAX_DIRS: usize = 10_000;
const SKIPPED: [&str; 6] = [
    "windows",
    "node_modules",
    "$recycle.bin",
    "system volume information",
    "lost+found",
    ".git",
];

/// Przeszukuje podane foldery. Nie wchodzi w dowiązania ani w głąb znalezionych gier.
pub fn scan(starts: &[PathBuf], profiles: &Profiles) -> Vec<Installation> {
    let mut found: Vec<Installation> = Vec::new();
    for start in starts {
        let Ok(start) = dunce::canonicalize(start) else {
            continue;
        };
        let mut level = vec![start];
        let mut visited = 0;
        for _ in 0..=MAX_DEPTH {
            let mut next = Vec::new();
            for dir in level {
                visited += 1;
                if visited > MAX_DIRS {
                    break;
                }
                let (names, subdirs) = list(&dir);
                let before = found.len();
                for profile in profiles.iter() {
                    // Tanie sprawdzenie nazw, zanim zajrzymy głębiej.
                    let is_game = profile.exe.iter().any(|exe| {
                        let key = exe.key();
                        let first = key.split('/').next().unwrap_or_default();
                        names.iter().any(|n| n == first)
                            && exe.find_in(&dir).is_some_and(|p| p.is_file())
                    });
                    if is_game && !found.iter().any(|g| g.root == dir) {
                        found.push(Installation {
                            profile: profile.clone(),
                            root: dir.clone(),
                        });
                    }
                }
                if found.len() == before {
                    next.extend(subdirs);
                }
            }
            level = next;
        }
    }
    found
}

/// Nazwy małymi literami oraz podfoldery warte odwiedzenia.
fn list(dir: &Path) -> (Vec<String>, Vec<PathBuf>) {
    let mut names = Vec::new();
    let mut subdirs = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return (names, subdirs);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        // file_type nie podąża za dowiązaniami, więc symlink nie jest tu folderem.
        if entry.file_type().is_ok_and(|t| t.is_dir()) && !SKIPPED.contains(&name.as_str()) {
            subdirs.push(entry.path());
        }
        names.push(name);
    }
    (names, subdirs)
}

/// Miejsca, w których zwykle leżą gry.
#[cfg(not(windows))]
pub fn usual_places() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = ["/media", "/run/media", "/mnt"].map(PathBuf::from).into();
    if let Some(home) = std::env::home_dir() {
        let inside = [
            "Games",
            "games",
            "Gry",
            "gry",
            "GOG Games",
            ".wine/drive_c",
            ".local/share/bottles/bottles",
            ".var/app/com.usebottles.bottles/data/bottles/bottles",
        ];
        places.extend(inside.iter().map(|dir| home.join(dir)));
    }
    places
}

#[cfg(windows)]
pub fn usual_places() -> Vec<PathBuf> {
    let inside = [
        "Program Files",
        "Program Files (x86)",
        "Games",
        "Gry",
        "GOG Games",
        "Epic Games",
        "Rockstar Games",
        "SteamLibrary",
    ];
    ('C'..='Z')
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .filter(|drive| drive.is_dir())
        .flat_map(|drive| inside.map(|dir| drive.join(dir)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_games_in_nested_folders_once() {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "Rockstar Games/GTA V/GTA5.exe",
            "a/b/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe",
            "Half-Life/hl.exe",
            "Half-Life/kopia/hl.exe",
            "windows/GTAIV.exe",
            "inne/plik.txt",
        ] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let starts = [dir.path().to_path_buf(), dir.path().join("a")];
        let found = scan(&starts, &Profiles::builtin().unwrap());
        let mut ids: Vec<&str> = found.iter().map(|g| g.profile.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["cyberpunk2077", "gta5-legacy", "half-life"]);
        // Ścieżki widzi użytkownik, więc na Windows nie mogą mieć przedrostka `\\?\`.
        assert!(
            found
                .iter()
                .all(|g| !g.root.to_string_lossy().starts_with(r"\\?\"))
        );
    }
}
