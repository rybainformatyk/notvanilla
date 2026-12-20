//! Testy na sztucznym folderze gry: po odinstalowaniu ma być dokładnie to, co przed.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use modnet_core::engine::{Drift, META_DIR};
use modnet_core::{Engine, Error, GameProfile, InstallOptions, Package, Profiles, addon, steam};
use tempfile::TempDir;

const OVERWRITE: InstallOptions = InstallOptions {
    allow_overwrite: true,
};

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        write(&fixture.game().join("GTAIV.exe"), "exe");
        write(&fixture.game().join("common/data/handling.dat"), "oryginał");
        write(&fixture.game().join("Scripts/gracza.txt"), "plik gracza");
        fixture
    }

    fn game(&self) -> PathBuf {
        self.dir.path().join("gra")
    }

    fn engine(&self) -> Engine {
        Engine::open(&self.game(), &profile("gta4")).unwrap()
    }

    /// Tworzy paczkę, w której folder `f` trafia do głównego folderu gry.
    fn package(&self, id: &str, version: &str, extra: &str, files: &[(&str, &str)]) -> Package {
        let root = self.dir.path().join(format!("paczka-{id}-{version}"));
        for (path, content) in files {
            write(&root.join("f").join(path), content);
        }
        write(&root.join("mod.toml"), &manifest(id, version, extra));
        Package::open(&root).unwrap()
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.game().join(path)).unwrap()
    }
}

fn manifest(id: &str, version: &str, extra: &str) -> String {
    format!(
        "schema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\n\
         games = [\"gta4\"]\n{extra}\n[[files]]\nfrom = \"f\"\n"
    )
}

fn profile(id: &str) -> GameProfile {
    Profiles::builtin().unwrap().get(id).unwrap().clone()
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Cała zawartość folderu gry (z pustymi folderami), bez danych programu.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if rel == Path::new(META_DIR) {
                continue;
            }
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn uninstall_restores_game_exactly() {
    let fx = Fixture::new();
    let before = snapshot(&fx.game());
    let mut package = fx.package(
        "m",
        "1.0.0",
        "",
        &[
            ("a.asi", "kod"),
            ("common/data/handling.dat", "mod"),
            ("nowy/gleboki/plik.txt", "x"),
        ],
    );
    let mut engine = fx.engine();
    let preview = engine.preview(&package).unwrap();
    assert_eq!(preview.code.len(), 1);
    assert_eq!(preview.replaces_original.len(), 1);
    assert!(preview.needs_loader);

    engine.install(&mut package, Default::default()).unwrap();
    assert_eq!(fx.read("common/data/handling.dat"), "mod");
    assert!(engine.status().unwrap().is_empty());

    assert!(engine.uninstall("m").unwrap().is_empty());
    assert_eq!(snapshot(&fx.game()), before);
    // Do tej chwili magazyn trzyma pliki moda, żeby usunięcie dało się cofnąć.
    engine.clear_history();
    let blobs = fs::read_dir(fx.game().join(META_DIR).join("store")).unwrap();
    assert_eq!(blobs.count(), 0, "magazyn powinien być posprzątany");
}

#[test]
fn layered_mods_uninstall_in_any_order() {
    let fx = Fixture::new();
    let file = "common/data/handling.dat";
    let mut a = fx.package("a", "1.0.0", "", &[(file, "A")]);
    let mut b = fx.package("b", "1.0.0", "", &[(file, "B")]);
    let mut engine = fx.engine();
    engine.install(&mut a, Default::default()).unwrap();
    assert!(matches!(
        engine.install(&mut b, Default::default()),
        Err(Error::Conflicts(c)) if c[0].mod_id == "a"
    ));
    assert_eq!(fx.read(file), "A");
    engine.install(&mut b, OVERWRITE).unwrap();
    assert_eq!(fx.read(file), "B");
    engine.uninstall("a").unwrap();
    assert_eq!(fx.read(file), "B");
    engine.uninstall("b").unwrap();
    assert_eq!(fx.read(file), "oryginał");
}

#[test]
fn path_case_follows_existing_folders() {
    let fx = Fixture::new();
    let mut engine = fx.engine();
    let mut a = fx.package("a", "1.0.0", "", &[("scripts/a.cs", "A"), ("Nowy/a", "A")]);
    let mut b = fx.package("b", "1.0.0", "", &[("SCRIPTS/A.CS", "B"), ("nowy/b", "B")]);
    engine.set_enabled(false).unwrap();
    engine.install(&mut a, Default::default()).unwrap();
    engine.install(&mut b, OVERWRITE).unwrap();
    engine.set_enabled(true).unwrap();
    assert_eq!(fx.read("Scripts/a.cs"), "B");
    assert_eq!(fx.read("Nowy/b"), "B");
    assert_eq!(
        snapshot(&fx.game())
            .keys()
            .filter(|p| p.to_string_lossy().to_lowercase() == "nowy")
            .count(),
        1
    );
}

#[test]
fn online_mode_restores_originals_and_accepts_game_update() {
    let fx = Fixture::new();
    let before = snapshot(&fx.game());
    let file = "common/data/handling.dat";
    let mut engine = fx.engine();
    let mut package = fx.package("m", "1.0.0", "", &[(file, "mod"), ("plugins/a.asi", "kod")]);
    engine.install(&mut package, Default::default()).unwrap();

    engine.set_enabled(false).unwrap();
    assert_eq!(snapshot(&fx.game()), before);
    assert!(engine.unmanaged_code().is_empty());

    write(&fx.game().join(file), "aktualizacja gry");
    engine.set_enabled(true).unwrap();
    assert_eq!(fx.read(file), "mod");
    engine.uninstall("m").unwrap();
    assert_eq!(fx.read(file), "aktualizacja gry");
}

#[test]
fn reports_code_not_managed_by_us() {
    let fx = Fixture::new();
    write(&fx.game().join("Scripts/obcy.dll"), "x");
    write(&fx.game().join("dinput8.dll"), "x");
    let found: Vec<String> = fx
        .engine()
        .unmanaged_code()
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(found, ["dinput8.dll", "scripts/obcy.dll"]);
}

#[test]
fn user_config_survives_update_toggle_and_is_saved_on_uninstall() {
    let fx = Fixture::new();
    let rule = "[[files]]\nfrom = \"ustawienia.ini\"\nconfig = true";
    let root = |v: &str| fx.dir.path().join(format!("paczka-m-{v}"));
    for v in ["1.0.0", "2.0.0"] {
        write(&root(v).join("ustawienia.ini"), &format!("domyślne {v}"));
    }
    let mut v1 = fx.package("m", "1.0.0", rule, &[("a.txt", "1"), ("stary.txt", "1")]);
    let mut v2 = fx.package("m", "2.0.0", rule, &[("a.txt", "2")]);
    let mut engine = fx.engine();
    engine.install(&mut v1, Default::default()).unwrap();
    write(&fx.game().join("ustawienia.ini"), "moje");
    write(&fx.game().join("a.txt"), "ręczna zmiana");

    engine.set_enabled(false).unwrap();
    assert!(!fx.game().join("ustawienia.ini").exists());
    engine.set_enabled(true).unwrap();
    assert_eq!(fx.read("ustawienia.ini"), "moje");

    let saved = engine.install(&mut v2, Default::default()).unwrap();
    assert_eq!(fx.read("ustawienia.ini"), "moje");
    assert_eq!(fx.read("a.txt"), "2");
    assert!(!fx.game().join("stary.txt").exists());
    assert_eq!(fs::read_to_string(&saved[0]).unwrap(), "ręczna zmiana");

    let saved = engine.uninstall("m").unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(fs::read_to_string(&saved[0]).unwrap(), "moje");
}

#[test]
fn repair_restores_missing_and_reverted_files() {
    let fx = Fixture::new();
    let file = "common/data/handling.dat";
    let mut engine = fx.engine();
    let mut package = fx.package("m", "1.0.0", "", &[(file, "mod"), ("a.txt", "a")]);
    engine.install(&mut package, Default::default()).unwrap();
    write(&fx.game().join(file), "oryginał");
    fs::remove_file(fx.game().join("a.txt")).unwrap();
    let drift: Vec<Drift> = engine.status().unwrap().iter().map(|d| d.drift).collect();
    assert_eq!(drift, [Drift::Missing, Drift::Reverted]);
    assert_eq!(engine.repair().unwrap(), 2);
    assert_eq!(fx.read(file), "mod");
    assert!(engine.status().unwrap().is_empty());
}

#[test]
fn dependencies_are_enforced() {
    let fx = Fixture::new();
    let mut engine = fx.engine();
    let requires = "requires = [{ id = \"baza\", version = \">=2\" }]";
    let mut base1 = fx.package("baza", "1.0.0", "", &[("b", "1")]);
    let mut base2 = fx.package("baza", "2.0.0", "", &[("b", "2")]);
    let mut addon = fx.package("dodatek", "1.0.0", requires, &[("d", "d")]);
    let mut rival = fx.package("rywal", "1.0.0", "conflicts = [\"baza\"]", &[("r", "r")]);

    engine.install(&mut base1, Default::default()).unwrap();
    assert!(matches!(
        engine.install(&mut addon, Default::default()),
        Err(Error::MissingDependencies(_))
    ));
    engine.install(&mut base2, Default::default()).unwrap();
    engine.install(&mut addon, Default::default()).unwrap();
    assert!(matches!(
        engine.uninstall("baza"),
        Err(Error::RequiredBy { .. })
    ));
    assert!(matches!(
        engine.install(&mut base1, Default::default()),
        Err(Error::RequiredBy { .. })
    ));
    assert!(matches!(
        engine.install(&mut rival, Default::default()),
        Err(Error::Incompatible(..))
    ));
}

#[test]
fn refuses_protected_files_and_wrong_game() {
    let fx = Fixture::new();
    let before = snapshot(&fx.game());
    let mut engine = fx.engine();
    for path in ["gtaiv.EXE", ".modnet/state.json", ".MODNET/x"] {
        let mut package = fx.package("zly", "1.0.0", "", &[(path, "x")]);
        assert!(matches!(
            engine.install(&mut package, Default::default()),
            Err(Error::Protected(_))
        ));
        fs::remove_dir_all(fx.dir.path().join("paczka-zly-1.0.0")).unwrap();
    }
    let package = fx.package("m", "1.0.0", "", &[("common", "plik zamiast folderu")]);
    assert!(matches!(engine.preview(&package), Err(Error::PathClash(_))));
    assert_eq!(snapshot(&fx.game()), before);

    write(&fx.dir.path().join("sa/gta_sa.exe"), "x");
    let other = Engine::open(&fx.dir.path().join("sa"), &profile("gtasa")).unwrap();
    assert!(matches!(
        other.preview(&package),
        Err(Error::WrongGame { .. })
    ));
}

#[test]
fn second_instance_is_locked_out() {
    let fx = Fixture::new();
    let _first = fx.engine();
    assert!(matches!(
        Engine::open(&fx.game(), &profile("gta4")),
        Err(Error::Locked)
    ));
}

fn zip_package(path: &Path, files: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, content) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn installs_zip_with_wrapper_folder() {
    let fx = Fixture::new();
    let path = fx.dir.path().join("mod.zip");
    let text = manifest("m", "1.0.0", "");
    zip_package(
        &path,
        &[("Mod v1/mod.toml", &text), ("Mod v1/f/a/b.txt", "zip")],
    );
    let mut package = Package::open(&path).unwrap();
    fx.engine()
        .install(&mut package, Default::default())
        .unwrap();
    assert_eq!(fx.read("a/b.txt"), "zip");
}

#[test]
fn rejects_zip_slip() {
    let fx = Fixture::new();
    let text = manifest("m", "1.0.0", "");
    for evil in [
        "../../poza.txt",
        "f/../../poza.txt",
        "/poza.txt",
        "C:\\poza.txt",
    ] {
        let path = fx.dir.path().join("zly.zip");
        zip_package(&path, &[("mod.toml", &text), ("f/a", "a"), (evil, "zło")]);
        assert!(Package::open(&path).is_err(), "powinno odrzucić {evil}");
    }
}

#[cfg(unix)]
#[test]
fn refuses_to_write_through_symlinks() {
    let fx = Fixture::new();
    let outside = fx.dir.path().join("poza");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, fx.game().join("plugins")).unwrap();
    let mut package = fx.package("m", "1.0.0", "", &[("plugins/a.asi", "x")]);
    assert!(matches!(
        fx.engine().install(&mut package, Default::default()),
        Err(Error::Symlink(_))
    ));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn failed_install_rolls_back_files_already_written() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let locked = fx.game().join("zablokowany");
    fs::create_dir(&locked).unwrap();
    let before = snapshot(&fx.game());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    if File::create(locked.join("proba")).is_ok() {
        return; // root ignoruje prawa dostępu, więc nie da się wywołać błędu
    }
    let mut package = fx.package(
        "m",
        "1.0.0",
        "",
        &[
            ("common/data/handling.dat", "mod"),
            ("a/b.txt", "x"),
            ("zablokowany/z.txt", "x"),
        ],
    );
    let mut engine = fx.engine();
    let result = engine.install(&mut package, Default::default());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(result, Err(Error::Io { .. })));
    assert!(engine.state().mods.is_empty());
    assert_eq!(snapshot(&fx.game()), before);
}

type ModFiles = Vec<(&'static str, String)>;

/// Losowe sekwencje operacji porównywane z prostym modelem w pamięci.
#[test]
fn random_operations_match_model() {
    let paths = [
        "common/data/handling.dat",
        "a.txt",
        "x/y/b.txt",
        "x/c.txt",
        "Scripts/d.cs",
    ];
    for seed in 1..=25u64 {
        let fx = Fixture::new();
        let before = snapshot(&fx.game());
        let mut rng = seed;
        let mut random = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let mut packages: Vec<(String, ModFiles, Package)> = (0..4)
            .map(|i| {
                let id = format!("mod{i}");
                let files: ModFiles = paths
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| *n == i || random(2) == 0)
                    .map(|(_, p)| (*p, format!("{id}:{p}")))
                    .collect();
                let refs: Vec<(&str, &str)> = files.iter().map(|(p, c)| (*p, c.as_str())).collect();
                let package = fx.package(&id, "1.0.0", "", &refs);
                (id, files, package)
            })
            .collect();
        let mut order: Vec<usize> = Vec::new();
        let mut enabled = true;
        let mut engine = fx.engine();
        for _ in 0..30 {
            let pick = random(packages.len());
            match random(5) {
                0 => {
                    enabled = !enabled;
                    engine.set_enabled(enabled).unwrap();
                }
                1 => {
                    drop(engine);
                    engine = fx.engine();
                }
                _ if order.contains(&pick) => {
                    engine.uninstall(&packages[pick].0).unwrap();
                    order.retain(|i| *i != pick);
                }
                _ => {
                    engine.install(&mut packages[pick].2, OVERWRITE).unwrap();
                    order.push(pick);
                }
            }
            let mut expected = before.clone();
            for index in order.iter().filter(|_| enabled) {
                for (path, content) in &packages[*index].1 {
                    let path = Path::new(path);
                    for dir in path.ancestors().skip(1).filter(|d| *d != Path::new("")) {
                        expected.insert(dir.into(), None);
                    }
                    expected.insert(path.into(), Some(content.clone().into_bytes()));
                }
            }
            assert_eq!(snapshot(&fx.game()), expected, "ziarno {seed}");
        }
    }
}

#[test]
fn discovers_games_in_steam_library() {
    let dir = tempfile::tempdir().unwrap();
    let (steam, library) = (
        dir.path().join("steam"),
        dir.path().join("druga biblioteka"),
    );
    write(
        &steam.join("steamapps/libraryfolders.vdf"),
        &format!(
            "\"libraryfolders\"\n{{\n\"0\"\n{{\n\"path\" \"{}\"\n}}\n}}",
            library.display().to_string().replace('\\', "\\\\")
        ),
    );
    write(
        &library.join("steamapps/appmanifest_12210.acf"),
        "\"AppState\"\n{\n\"installdir\"\t\t\"Grand Theft Auto IV\"\n}",
    );
    let game = library.join("steamapps/common/Grand Theft Auto IV/GTAIV");
    write(&game.join("GTAIV.exe"), "exe");
    let found = steam::discover_in(&[steam], &Profiles::builtin().unwrap());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].profile.id, "gta4");
    assert_eq!(found[0].root, dunce::canonicalize(game).unwrap());
}

#[cfg(unix)]
#[test]
fn replaced_files_keep_their_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    let path = fx.game().join("common/data/handling.dat");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    let mut package = fx.package("m", "1.0.0", "", &[("common/data/handling.dat", "mod")]);
    let mut engine = fx.engine();
    engine.install(&mut package, Default::default()).unwrap();
    assert_eq!(mode(), 0o755);
    engine.uninstall("m").unwrap();
    assert_eq!(mode(), 0o755);
}

#[test]
fn linux_libraries_count_as_code() {
    let fx = Fixture::new();
    let package = fx.package(
        "m",
        "1.0.0",
        "",
        &[("a.so", "x"), ("b.so.6", "x"), ("c.txt", "x")],
    );
    assert_eq!(fx.engine().preview(&package).unwrap().code.len(), 2);
}

#[test]
fn preview_alone_leaves_no_trace() {
    let fx = Fixture::new();
    let package = fx.package("m", "1.0.0", "", &[("a.txt", "x")]);
    fx.engine().preview(&package).unwrap();
    assert!(!fx.game().join(META_DIR).exists());
}

#[test]
fn single_mod_can_be_switched_off() {
    let fixture = Fixture::new();
    let before = snapshot(&fixture.game());
    let file = "common/data/handling.dat";
    let mut a = fixture.package("a", "1.0.0", "", &[(file, "A"), ("a.txt", "A")]);
    let mut b = fixture.package("b", "1.0.0", "", &[(file, "B")]);
    let mut engine = fixture.engine();
    engine.install(&mut a, InstallOptions::default()).unwrap();
    engine.install(&mut b, OVERWRITE).unwrap();
    assert_eq!(fixture.read(file), "B");

    engine.set_mod_enabled("b", false).unwrap();
    assert_eq!(fixture.read(file), "A");
    engine.set_mod_enabled("a", false).unwrap();
    assert_eq!(fixture.read(file), "oryginał");
    assert!(!fixture.game().join("a.txt").exists());
    assert!(engine.status().unwrap().is_empty());

    // Aktualizacja gry w czasie wyłączenia staje się nowym oryginałem.
    write(&fixture.game().join(file), "nowa gra");
    engine.set_mod_enabled("a", true).unwrap();
    assert_eq!(fixture.read(file), "A");
    engine.set_enabled(false).unwrap();
    assert_eq!(fixture.read(file), "nowa gra");
    engine.set_enabled(true).unwrap();
    assert_eq!(
        fixture.read(file),
        "A",
        "wyłączony mod b nie wraca razem z innymi"
    );

    // Aktualizacja wyłączonego moda go nie włącza.
    let mut newer = fixture.package("b", "2.0.0", "", &[(file, "B2")]);
    engine.install(&mut newer, OVERWRITE).unwrap();
    assert_eq!(fixture.read(file), "A");
    engine.set_mod_enabled("b", true).unwrap();
    assert_eq!(fixture.read(file), "B2");

    engine.uninstall("b").unwrap();
    engine.uninstall("a").unwrap();
    write(&fixture.game().join(file), "oryginał");
    drop(engine);
    assert_eq!(snapshot(&fixture.game()), before);
}

#[test]
fn raised_mod_covers_others() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine();
    for id in ["a", "b"] {
        let mut package = fixture.package(id, "1.0.0", "", &[("x.txt", id)]);
        engine.install(&mut package, OVERWRITE).unwrap();
    }
    assert_eq!(fixture.read("x.txt"), "b");
    // Zmiana gracza zostaje przy modzie, do którego należała.
    write(&fixture.game().join("x.txt"), "b gracza");
    engine.raise("a").unwrap();
    assert_eq!(fixture.read("x.txt"), "a");
    engine.raise("b").unwrap();
    assert_eq!(fixture.read("x.txt"), "b gracza");
}

#[test]
fn switching_respects_dependencies() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine();
    let mut base = fixture.package("baza", "1.0.0", "", &[("a.txt", "x")]);
    let requires = "requires = [{ id = \"baza\" }]";
    let mut addon = fixture.package("dodatek", "1.0.0", requires, &[("b.txt", "x")]);
    engine
        .install(&mut base, InstallOptions::default())
        .unwrap();
    engine
        .install(&mut addon, InstallOptions::default())
        .unwrap();
    assert!(matches!(
        engine.set_mod_enabled("baza", false),
        Err(Error::RequiredBy { .. })
    ));
    engine.set_mod_enabled("dodatek", false).unwrap();
    engine.set_mod_enabled("baza", false).unwrap();
    assert!(matches!(
        engine.set_mod_enabled("dodatek", true),
        Err(Error::MissingDependencies(_))
    ));
}

#[test]
fn sets_switch_mods_in_one_step() {
    let fixture = Fixture::new();
    let path = "common/data/handling.dat";
    let mut base = fixture.package("baza", "1.0.0", "", &[("baza.txt", "baza")]);
    let mut auto = fixture.package(
        "auto",
        "1.0.0",
        "requires = [{ id = \"baza\" }]",
        &[(path, "auto")],
    );
    let mut engine = fixture.engine();
    engine.install(&mut base, OVERWRITE).unwrap();
    engine.install(&mut auto, OVERWRITE).unwrap();

    engine.create_set("Pełny").unwrap();
    assert!(!engine.state().active_set_changed());
    engine.set_mod_enabled("auto", false).unwrap();
    // Przełączenie moda nie psuje zapisanego zestawu.
    assert!(engine.state().active_set_changed());
    engine.create_set("Online").unwrap();
    engine.set_mod_enabled("baza", false).unwrap();
    engine.save_set().unwrap();
    assert!(!engine.state().active_set_changed());
    assert!(matches!(
        engine.create_set(" online "),
        Err(Error::SetName(_))
    ));
    assert!(matches!(engine.create_set("  "), Err(Error::SetName(_))));
    assert_eq!(fixture.read(path), "oryginał");

    engine.use_set("Pełny").unwrap();
    assert_eq!(fixture.read(path), "auto");
    assert_eq!(fixture.read("baza.txt"), "baza");

    // Zestaw włącza mody także po trybie online i przeżywa ponowne uruchomienie.
    engine.set_enabled(false).unwrap();
    drop(engine);
    let mut engine = fixture.engine();
    engine.use_set("Online").unwrap();
    assert_eq!(fixture.read(path), "oryginał");
    assert!(!fixture.game().join("baza.txt").exists());
    assert_eq!(engine.state().active_set.as_deref(), Some("Online"));

    // Nowy mod trafia tylko do używanego zestawu, a usunięty znika ze wszystkich.
    let mut extra = fixture.package("extra", "1.0.0", "", &[("extra.txt", "x")]);
    engine.install(&mut extra, OVERWRITE).unwrap();
    engine.use_set("Pełny").unwrap();
    assert!(!fixture.game().join("extra.txt").exists());
    engine.uninstall("auto").unwrap();
    let sets = &engine.state().sets;
    assert_eq!(sets["Pełny"].iter().collect::<Vec<_>>(), ["baza"]);
    assert_eq!(sets["Online"].iter().collect::<Vec<_>>(), ["extra"]);

    engine.rename_set("Pełny", "Wszystko").unwrap();
    assert_eq!(engine.state().active_set.as_deref(), Some("Wszystko"));
    engine.delete_set("Wszystko").unwrap();
    assert_eq!(engine.state().active_set, None);
    assert_eq!(fixture.read("baza.txt"), "baza");
    assert!(matches!(
        engine.use_set("Wszystko"),
        Err(Error::NoSuchSet(_))
    ));
}

/// Początek programu Windows: 32- lub 64-bitowego, zwykłego albo .NET.
fn program(bits: u8, managed: bool) -> Vec<u8> {
    let mut bytes = vec![0; 6000];
    let (machine, directories) = match bits {
        32 => (0x014c_u16, 0x80 + 24 + 96),
        _ => (0x8664, 0x80 + 24 + 112),
    };
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c] = 0x80;
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    bytes[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
    bytes[directories + 14 * 8] = managed.into();
    bytes
}

#[test]
fn loader_must_match_the_game() {
    let fixture = Fixture::new();
    fs::write(fixture.game().join("GTAIV.exe"), program(32, false)).unwrap();
    let before = snapshot(&fixture.game());
    let profile = profile("gta4");
    assert_eq!(profile.bits(&fixture.game()), Some(32));
    let addon = profile.addon("dodatek.asi-loader").unwrap();
    let archive = |bits: u8| {
        let path = fixture.dir.path().join(format!("loader-{bits}.zip"));
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("dinput8.dll", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&program(bits, false)).unwrap();
        zip.finish().unwrap();
        path
    };
    let (wrong, right) = (archive(64), archive(32));
    assert!(!addon::is_inside(&wrong, addon, Some(32)));
    assert!(addon::is_inside(&right, addon, Some(32)));
    assert!(addon::is_inside(&wrong, addon, None));

    let mut engine = fixture.engine();
    let package = |path: &Path| {
        let version = addon::version_of("v10");
        addon::package(path, addon, version, &profile, &fixture.game()).unwrap()
    };
    let options = InstallOptions::default();
    let refused = engine.install(&mut package(&wrong), options);
    assert!(matches!(
        refused,
        Err(Error::Bits {
            found: 64,
            game: 32,
            ..
        })
    ));
    assert!(snapshot(&fixture.game()) == before);

    // Zły loader, który już jest w grze, nie liczy się jako zainstalowany.
    let script = fixture.package("skrypt", "1.0.0", "", &[("a.asi", "kod")]);
    fs::write(fixture.game().join("dinput8.dll"), program(64, false)).unwrap();
    let missing = engine.preview(&script).unwrap().addons;
    assert_eq!(missing, ["dodatek.asi-loader"]);
    engine.install(&mut package(&right), options).unwrap();
    assert!(engine.preview(&script).unwrap().addons.is_empty());

    // Biblioteka .NET bez wskazanej architektury pasuje do każdej gry.
    fs::write(fixture.game().join("GTAIV.exe"), program(64, false)).unwrap();
    let root = fixture.dir.path().join("net");
    write(&root.join("mod.toml"), &manifest("net", "1.0.0", ""));
    fs::create_dir(root.join("f")).unwrap();
    fs::write(root.join("f/net.asi"), program(32, true)).unwrap();
    let mut net = Package::open(&root).unwrap();
    engine.install(&mut net, options).unwrap();
}

#[test]
fn plugin_code_reveals_needed_addons() {
    let fixture = Fixture::new();
    let profile = profile("gta4");
    let mut engine = fixture.engine();
    let both = ["dodatek.asi-loader", "dodatek.scripthook"];
    let mut trainer = fixture.package(
        "trener",
        "1.0.0",
        "",
        &[("trener.asi", "kod\0SCRIPTHOOK.dll\0")],
    );
    engine.inspect(&mut trainer).unwrap();
    assert_eq!(engine.preview(&trainer).unwrap().addons, both);
    // Podobna nazwa to nie ta biblioteka.
    let mut other = fixture.package("inny", "1.0.0", "", &[("b.asi", "MyScriptHook.dll\0")]);
    engine.inspect(&mut other).unwrap();
    assert_eq!(engine.preview(&other).unwrap().addons, both[..1]);

    // Mod zainstalowany bez dodatków, np. starszą wersją programu, też je zgłasza.
    engine.install(&mut trainer, OVERWRITE).unwrap();
    assert_eq!(engine.missing_for_installed(), both);
    for id in both {
        let addon = profile.addon(id).unwrap();
        let archive = fixture.dir.path().join(id);
        write(&archive.join(addon.marker.as_str()), "x");
        for rule in &addon.files {
            write(&archive.join(rule.from.as_str()), "x");
        }
        let version = addon::version_of("v1");
        let mut package =
            addon::package(&archive, addon, version, &profile, &fixture.game()).unwrap();
        engine.install(&mut package, OVERWRITE).unwrap();
    }
    assert!(engine.missing_for_installed().is_empty());
    engine.set_mod_enabled(both[1], false).unwrap();
    assert_eq!(engine.missing_for_installed(), both[1..]);
    engine.set_mod_enabled("trener", false).unwrap();
    assert!(engine.missing_for_installed().is_empty());
}

#[test]
fn addon_is_installed_once_and_protected_by_the_mod() {
    let fixture = Fixture::new();
    let before = snapshot(&fixture.game());
    let profile = profile("gta4");
    let mut engine = fixture.engine();
    let mut script = fixture.package("skrypt", "1.0.0", "", &[("a.asi", "kod")]);
    let preview = engine.preview(&script).unwrap();
    assert_eq!(preview.addons, ["dodatek.asi-loader"]);

    let addon = profile.addon("dodatek.asi-loader").unwrap();
    let archive = fixture.dir.path().join("pobrane/Folder w archiwum");
    write(&archive.join(addon.marker.as_str()), "loader");
    write(&archive.join("readme.txt"), "x");
    assert!(addon::is_inside(&archive, addon, None));
    assert!(!addon::is_inside(&fixture.game(), addon, None));
    let version = addon::version_of("v10.1.4");
    let mut loader = addon::package(&archive, addon, version, &profile, &fixture.game()).unwrap();
    engine
        .install(&mut loader, InstallOptions::default())
        .unwrap();

    let preview = engine.preview(&script).unwrap();
    assert!(preview.addons.is_empty());
    assert_eq!(preview.relies_on, ["dodatek.asi-loader"]);
    script.require("dodatek.asi-loader");
    engine
        .install(&mut script, InstallOptions::default())
        .unwrap();
    assert!(matches!(
        engine.uninstall("dodatek.asi-loader"),
        Err(Error::RequiredBy { .. })
    ));
    engine.uninstall("skrypt").unwrap();

    // Wyłączony dodatek nie działa, więc mod znowu go potrzebuje.
    engine.set_mod_enabled("dodatek.asi-loader", false).unwrap();
    let mut script = fixture.package("drugi", "1.0.0", "", &[("b.asi", "kod")]);
    assert_eq!(
        engine.preview(&script).unwrap().addons,
        ["dodatek.asi-loader"]
    );
    script.require("dodatek.asi-loader");
    assert!(engine.install(&mut script, OVERWRITE).is_err());

    engine.uninstall("dodatek.asi-loader").unwrap();
    drop(engine);
    assert!(snapshot(&fixture.game()) == before);
}
