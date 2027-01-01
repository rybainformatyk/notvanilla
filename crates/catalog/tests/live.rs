//! Test na żywym serwisie i prawdziwej grze, uruchamiany ręcznie:
//!
//! `MODNET_LIVE_GAME=/kopia/Half-Life cargo test -p modnet-catalog --test live -- --ignored --nocapture`
//!
//! Instaluje wiele prawdziwych modów naraz i sprawdza, czy po ich usunięciu gra
//! wraca dokładnie do stanu wyjściowego. Używaj tylko na kopii gry.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use modnet_catalog::nexus::{FileLink, is_titled};
use modnet_catalog::{
    AddonSource, Catalog, Checksum, Entry, Error, GameBanana, GameRef, GitHub, Nexus, NexusService,
    Sort, install_addon,
};
use modnet_core::creator::{self, Details};
use modnet_core::places::Places;
use modnet_core::{Contents, Engine, GameProfile, InstallOptions, Profiles};

const MAX_SIZE: u64 = 12 * 1024 * 1024;

fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, u32)> {
    let mut files = BTreeMap::new();
    let mut queue = vec![root.to_path_buf()];
    while let Some(dir) = queue.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.ends_with(".modnet") {
                continue;
            }
            let mut hasher = DefaultHasher::new();
            if path.is_dir() {
                queue.push(path.clone());
            } else {
                fs::read(&path).unwrap().hash(&mut hasher);
            }
            #[cfg(unix)]
            let mode =
                std::os::unix::fs::PermissionsExt::mode(&entry.metadata().unwrap().permissions());
            #[cfg(not(unix))]
            let mode = 0;
            files.insert(path, (hasher.finish(), mode));
        }
    }
    files
}

fn add(
    catalog: &GameBanana,
    entry: &Entry,
    root: &Path,
    engine: &mut Engine,
) -> Result<String, String> {
    let profile = Profiles::builtin()
        .unwrap()
        .get("half-life")
        .unwrap()
        .clone();
    let files = catalog.files(entry).map_err(|e| e.to_string())?;
    let file = files
        .iter()
        .find(|f| f.size < MAX_SIZE)
        .ok_or("tylko duże pliki")?;
    let dir = tempfile::tempdir().unwrap();
    let path = catalog
        .download(file, dir.path(), &|_| true)
        .map_err(|e| e.to_string())?;
    let mut contents = Contents::open(&path).map_err(|e| format!("{}: {e}", file.name))?;
    let draft = creator::analyze(&mut contents, &profile, root, "mod")
        .map_err(|e| format!("{}: {e}", file.name))?;
    let details = Details {
        id: entry.id.clone(),
        name: entry.name.clone(),
        version: "1.0.0".parse().unwrap(),
        authors: Vec::new(),
    };
    let mut package =
        creator::assemble(contents, &draft, &details, &profile.id).map_err(|e| e.to_string())?;
    let options = InstallOptions {
        allow_overwrite: true,
    };
    engine
        .install(&mut package, options)
        .map_err(|e| format!("{}: {e}", file.name))?;
    Ok(format!("{} ({} plików)", file.name, draft.files.len()))
}

#[test]
#[ignore = "wymaga internetu i kopii gry"]
fn real_mods_install_and_uninstall_cleanly() {
    let root = PathBuf::from(std::env::var_os("MODNET_LIVE_GAME").expect("MODNET_LIVE_GAME"));
    let root = fs::canonicalize(root).unwrap();
    let profile = Profiles::builtin()
        .unwrap()
        .get("half-life")
        .unwrap()
        .clone();
    let before = snapshot(&root);
    let catalog = GameBanana::new();
    let game = GameRef {
        id: "half-life".into(),
        gamebanana: Some(34),
        nexus: None,
        adult: false,
    };
    let mut entries = Vec::new();
    for (query, sort) in [
        ("", Sort::Popular),
        ("", Sort::Newest),
        ("shotgun", Sort::Popular),
    ] {
        let page = catalog.browse(&game, query, sort, 1).unwrap();
        assert!(!page.entries.is_empty());
        entries.extend(page.entries);
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries.dedup_by(|a, b| a.id == b.id);

    let mut engine = Engine::open(&root, &profile).unwrap();
    let mut installed = Vec::new();
    for entry in &entries {
        match add(&catalog, entry, &root, &mut engine) {
            Ok(info) => {
                println!("OK   {} | {info}", entry.name);
                installed.push(entry.id.clone());
            }
            Err(error) => println!("---- {} | {error}", entry.name),
        }
    }
    println!("zainstalowane: {} z {}", installed.len(), entries.len());
    assert!(engine.status().unwrap().is_empty());
    assert_ne!(snapshot(&root), before);
    for id in &installed {
        engine.uninstall(id).unwrap();
    }
    assert!(
        snapshot(&root) == before,
        "gra różni się od stanu wyjściowego"
    );
    let images = entries.iter().filter_map(|e| e.thumbnail.as_deref());
    for url in images.take(3) {
        assert!(catalog.image(url).unwrap().len() > 100);
    }
}

/// Instaluje każdy dodatek z GitHuba do pustego folderu udającego grę.
#[test]
#[ignore = "wymaga internetu"]
fn every_github_addon_installs_and_uninstalls() {
    let source = GitHub::new();
    let profiles = Profiles::builtin().unwrap();
    for profile in profiles.iter() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(profile.exe[0].as_str());
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "exe").unwrap();
        let before = snapshot(dir.path());
        let mut engine = Engine::open(dir.path(), profile).unwrap();
        // Testy nie mogą ruszyć prawdziwych folderów użytkownika.
        engine.set_places(Places::default());
        let mut installed = Vec::new();
        for addon in profile.addons.iter().filter(|a| a.github.is_some()) {
            let release = source.latest(addon).unwrap();
            let notes = install_addon(&mut engine, profile, addon, None, Some(&source), &|_, _| {
                true
            })
            .unwrap_or_else(|e| panic!("{}: {}: {e}", profile.id, addon.id));
            assert!(
                addon.file.find_in(dir.path()).is_some(),
                "{}: {} nie ma {}",
                profile.id,
                addon.id,
                addon.file
            );
            if cfg!(windows) {
                assert!(notes.is_empty(), "{}: {notes:?}", addon.id);
            }
            let sum = match release.file.checksum {
                Some(Checksum::Sha256(_)) => "sha256",
                _ => "bez sumy",
            };
            println!("{} {} {} ({sum})", profile.id, addon.name, release.version);
            installed.push(addon.id.clone());
        }
        for id in installed.into_iter().rev() {
            engine.uninstall(&id).unwrap();
        }
        drop(engine);
        let _ = fs::remove_dir_all(dir.path().join(".modnet"));
        assert!(snapshot(dir.path()) == before, "{}", profile.id);
    }
}

#[test]
#[ignore = "wymaga internetu"]
fn nexus_can_be_browsed_without_account() {
    let profiles = Profiles::builtin().unwrap();
    let nexus = Nexus::new(None);
    for profile in profiles.iter() {
        let game = GameRef {
            id: profile.id.clone(),
            gamebanana: None,
            nexus: profile.nexus.clone(),
            adult: false,
        };
        let page = nexus.browse(&game, "", Sort::Popular, 1).unwrap();
        assert!(!page.entries.is_empty(), "{}", profile.id);
        let newest = nexus.browse(&game, "", Sort::Newest, 1).unwrap();
        assert!(!newest.entries.is_empty(), "{}", profile.id);
        let entry = &page.entries[0];
        let details = nexus.details(entry).unwrap();
        let files = nexus.files(entry).unwrap();
        let needs = nexus.requirements(entry).unwrap();
        println!(
            "{}: {} modów; {} {:?}, pliki {}, wymaga {:?}, opis {} zn.",
            profile.id,
            page.total,
            entry.name,
            entry.version,
            files.len(),
            needs.iter().map(|r| &r.name).collect::<Vec<_>>(),
            details.description.len()
        );
        let same = nexus.latest(&game, &entry.id, None).unwrap().unwrap();
        assert_eq!(same.key, entry.key);
        let picture = page.entries.iter().find_map(|e| e.thumbnail.as_deref());
        assert!(nexus.image(picture.unwrap()).unwrap().len() > 100);
        if let Some(file) = files.first() {
            let dir = tempfile::tempdir().unwrap();
            let result = nexus.download(file, dir.path(), &|_| true);
            assert!(matches!(result, Err(Error::NeedsBrowser(_))));
        }
    }
    let cyberpunk = profiles.get("cyberpunk2077").unwrap();
    let game = GameRef {
        id: cyberpunk.id.clone(),
        gamebanana: None,
        nexus: cyberpunk.nexus.clone(),
        adult: false,
    };
    let found = nexus
        .browse(&game, "virtual car", Sort::Popular, 1)
        .unwrap();
    assert!(found.entries[0].name.contains("Virtual Car"));
    // Numery dodatków w profilu muszą prowadzić do tych samych programów.
    for addon in cyberpunk.addons.iter() {
        let id = format!("nexus.{}", addon.nexus_mod.unwrap());
        let entry = nexus.latest(&game, &id, None).unwrap().unwrap();
        println!("{} = {}", addon.name, entry.name);
    }
    let error = nexus.account("zly-klucz").unwrap_err();
    assert!(matches!(error, Error::Key(_)), "{error}");
}

/// Pokazuje, gdzie trafiają pliki popularnych modów, i sprawdza, że instalacja jest odwracalna.
#[test]
#[ignore = "wymaga internetu"]
fn real_mods_are_recognized() {
    let catalog = GameBanana::new();
    let profiles = Profiles::builtin().unwrap();
    for profile in profiles.iter() {
        let only = std::env::var("MODNET_LIVE_IDS").unwrap_or_default();
        if profile.gamebanana_id.is_none() || !only.split(',').any(|id| id == profile.id) {
            continue;
        }
        let game = GameRef {
            id: profile.id.clone(),
            gamebanana: profile.gamebanana_id,
            nexus: None,
            adult: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(profile.exe[0].as_str());
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "exe").unwrap();
        let before = snapshot(dir.path());
        let mut engine = Engine::open(dir.path(), profile).unwrap();
        engine.set_places(Places::default());
        let entries = catalog.browse(&game, "", Sort::Popular, 1).unwrap().entries;
        for entry in &entries {
            let result = recognize(&catalog, entry, profile, dir.path(), &mut engine);
            println!(
                "{} | {} | {}",
                profile.id,
                entry.name,
                result.unwrap_or_else(|e| e)
            );
        }
        for id in engine.state().mods.keys().cloned().collect::<Vec<_>>() {
            engine.uninstall(&id).unwrap();
        }
        drop(engine);
        let _ = fs::remove_dir_all(dir.path().join(".modnet"));
        assert!(snapshot(dir.path()) == before, "{}", profile.id);
    }
}

fn recognize(
    catalog: &GameBanana,
    entry: &Entry,
    profile: &GameProfile,
    root: &Path,
    engine: &mut Engine,
) -> Result<String, String> {
    let files = catalog.files(entry).map_err(|e| e.to_string())?;
    let file = files
        .iter()
        .find(|f| f.size < MAX_SIZE)
        .ok_or("-- tylko duże pliki")?;
    let dir = tempfile::tempdir().unwrap();
    let path = catalog
        .download(file, dir.path(), &|_| true)
        .map_err(|e| format!("-- {e}"))?;
    let mut contents = Contents::open(&path).map_err(|e| format!("-- {}: {e}", file.name))?;
    let names: Vec<String> = contents.paths().take(6).map(|p| p.to_string()).collect();
    let draft = creator::analyze(&mut contents, profile, root, "mod")
        .map_err(|e| format!("-- {}: {e} {names:?}", file.name))?;
    let details = Details {
        id: entry.id.clone(),
        name: entry.name.clone(),
        version: "1.0.0".parse().unwrap(),
        authors: Vec::new(),
    };
    let placed: Vec<String> = draft
        .files
        .iter()
        .take(3)
        .map(|(from, to)| format!("{from} => {to}"))
        .collect();
    let (count, skipped) = (draft.files.len(), draft.skipped.len());
    let mut package =
        creator::assemble(contents, &draft, &details, &profile.id).map_err(|e| e.to_string())?;
    let addons = engine.preview(&package).map_err(|e| e.to_string())?.addons;
    let options = InstallOptions {
        allow_overwrite: true,
    };
    engine
        .install(&mut package, options)
        .map_err(|e| format!("-- {e}"))?;
    Ok(format!(
        "OK {count} plików, pominięte {skipped}, {addons:?} {placed:?}"
    ))
}

#[test]
#[ignore = "wymaga internetu"]
fn steam_has_covers_of_supported_games() {
    let covers = modnet_catalog::SteamCovers::new();
    for profile in modnet_core::Profiles::builtin().unwrap().iter() {
        let bytes = covers.cover(profile.steam_app_id.unwrap()).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "{}", profile.name);
    }
}

#[test]
#[ignore = "wymaga internetu"]
fn adult_mods_need_consent() {
    let profiles = modnet_core::Profiles::builtin().unwrap();
    let profile = profiles.get("witcher3").unwrap();
    let game = |adult| GameRef {
        id: profile.id.clone(),
        gamebanana: Some(8694),
        nexus: profile.nexus.clone(),
        adult,
    };
    let nexus = modnet_catalog::Nexus::new(None);
    let total = |adult| {
        nexus
            .browse(&game(adult), "", Sort::Popular, 1)
            .unwrap()
            .total
    };
    assert!(total(true) > total(false));
    let service = modnet_catalog::GameBanana::new();
    let count = |adult| -> usize {
        let page = |page| {
            service
                .browse(&game(adult), "", Sort::Popular, page)
                .unwrap()
        };
        (1..=6).map(|number| page(number).entries.len()).sum()
    };
    assert!(count(true) > count(false));
}

#[test]
#[ignore = "wymaga internetu"]
fn file_link_leads_to_the_right_file() {
    let profiles = Profiles::builtin().unwrap();
    let profile = profiles.get("witcher3").unwrap();
    let game = GameRef {
        id: profile.id.clone(),
        gamebanana: None,
        nexus: profile.nexus.clone(),
        adult: false,
    };
    let nexus = Nexus::new(None);
    let entry = nexus
        .browse(&game, "", Sort::Newest, 1)
        .unwrap()
        .entries
        .remove(0);
    let file = nexus.files(&entry).unwrap().remove(0);
    println!("{}: {}", entry.name, file.name);
    assert!(is_titled(&file) || file.name.contains('.'), "{}", file.name);
    let (page, id) = file.url.rsplit_once("?tab=files&file_id=").unwrap();
    let path = page.strip_prefix("https://www.nexusmods.com/").unwrap();
    let link = format!("nxm://{path}/files/{id}?key=abc&expires=1&user_id=1");
    let link = FileLink::parse(&link).unwrap();
    assert_eq!(nexus.linked(&game, &link).unwrap(), (entry, file.clone()));
    // Zmyślona przepustka i brak klucza: serwis nie może dać pliku.
    let result = nexus.download(&file, Path::new("."), &|_| true);
    assert!(matches!(result, Err(Error::NeedsBrowser(_))));
}
