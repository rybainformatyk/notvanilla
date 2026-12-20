//! Edycja archiwów IMG: po cofnięciu zmian archiwum ma być identyczne co do bajtu.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use modnet_core::creator::{self, Details};
use modnet_core::engine::Drift;
use modnet_core::{Contents, Engine, Error, GameProfile, InstallOptions, Package, Profiles};
use tempfile::TempDir;

const BLOCK: usize = 2048;

fn profile(id: &str) -> GameProfile {
    Profiles::builtin().unwrap().get(id).unwrap().clone()
}

fn block(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes.resize(bytes.len().next_multiple_of(BLOCK), 0);
    bytes
}

fn old_entry(offset: usize, blocks: usize, name: &str) -> Vec<u8> {
    let mut raw = [offset as u32, blocks as u32]
        .map(u32::to_le_bytes)
        .concat();
    raw.extend(name.as_bytes());
    raw.resize(32, 0);
    raw
}

/// Archiwum wersji 2 (San Andreas) ze spisem wypełniającym prawie cały pierwszy blok.
fn img_v2(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut head = b"VER2".to_vec();
    head.extend((files.len() as u32).to_le_bytes());
    let mut data = Vec::new();
    let start = (8 + files.len() * 32).div_ceil(BLOCK);
    for (name, content) in files {
        let content = block(content);
        head.extend(old_entry(
            start + data.len() / BLOCK,
            content.len() / BLOCK,
            name,
        ));
        data.extend(content);
    }
    let mut bytes = block(&head);
    bytes.extend(data);
    bytes
}

/// Archiwum wersji 3 (GTA IV) z jawnym spisem.
fn img_v3(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut table, mut names, mut data) = (Vec::new(), Vec::new(), Vec::new());
    for (name, content) in files {
        let content_len = content.len();
        let content = block(content);
        table.extend((content_len as u32).to_le_bytes());
        table.extend(0u32.to_le_bytes());
        table.extend((1 + (data.len() / BLOCK) as u32).to_le_bytes());
        table.extend(((content.len() / BLOCK) as u16).to_le_bytes());
        table.extend(((content.len() - content_len) as u16).to_le_bytes());
        names.extend(name.as_bytes());
        names.push(0);
        data.extend(content);
    }
    table.extend(names);
    let mut head = [0xA94E_2A52, 3, files.len() as u32, table.len() as u32]
        .map(u32::to_le_bytes)
        .concat();
    head.extend([0x10, 0, 0xE9, 0]);
    head.extend(table);
    let mut bytes = block(&head);
    bytes.extend(data);
    bytes
}

/// Niezależny odczyt wpisu, żeby test nie polegał na sprawdzanym kodzie.
fn read_v2(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    assert_eq!(&bytes[..4], b"VER2");
    let count = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    read_old(&bytes[8..8 + count * 32], bytes, name)
}

fn read_old(dir: &[u8], img: &[u8], name: &str) -> Option<Vec<u8>> {
    dir.chunks(32).find_map(|raw| {
        let entry = raw[8..].split(|b| *b == 0).next().unwrap();
        let at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
        (entry == name.as_bytes()).then(|| img[at(0) * BLOCK..(at(0) + at(4)) * BLOCK].to_vec())
    })
}

struct Fixture {
    dir: TempDir,
    game: &'static str,
}

impl Fixture {
    fn new(game: &'static str, exe: &str) -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
            game,
        };
        fixture.write(exe, b"exe");
        fixture
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("gra")
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.root().join(path)).unwrap()
    }

    fn engine(&self) -> Engine {
        Engine::open(&self.root(), &profile(self.game)).unwrap()
    }

    fn package(&self, id: &str, files: &[(&str, &[u8])]) -> Package {
        let root = self.dir.path().join(format!("paczka-{id}"));
        for (path, content) in files {
            let path = root.join("f").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let manifest = format!(
            "schema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n\
             games = [\"{}\"]\n[[files]]\nfrom = \"f\"\n",
            self.game
        );
        fs::write(root.join("mod.toml"), manifest).unwrap();
        Package::open(&root).unwrap()
    }
}

const OVERWRITE: InstallOptions = InstallOptions {
    allow_overwrite: true,
};

/// 63 wpisy zajmują blok niemal w całości, więc dodanie kolejnych wypycha pierwsze dane.
fn many_files() -> Vec<(String, Vec<u8>)> {
    (0..63)
        .map(|i| (format!("plik{i}.dff"), vec![i as u8 + 1; 100 + i * 40]))
        .collect()
}

#[test]
fn edits_san_andreas_archive_and_restores_it_exactly() {
    let fixture = Fixture::new("gtasa", "gta_sa.exe");
    let files = many_files();
    let original = img_v2(&files);
    fixture.write("models/gta3.img", &original);

    let big = vec![9u8; 5000];
    let mut first = fixture.package(
        "pierwszy",
        &[
            ("models/gta3.img/PLIK5.dff", b"nowy plik5"),
            ("models/gta3.img/auto.dff", &big),
            ("models/gta3.img/auto.txd", b"tekstura"),
        ],
    );
    let mut second = fixture.package("drugi", &[("models/GTA3.IMG/auto.dff", b"inne auto")]);

    let mut engine = fixture.engine();
    let preview = engine.preview(&first).unwrap();
    let replaced: Vec<&str> = preview
        .replaces_original
        .iter()
        .map(|p| p.as_str())
        .collect();
    assert_eq!(replaced, ["models/gta3.img/PLIK5.dff"]);

    engine
        .install(&mut first, InstallOptions::default())
        .unwrap();
    let check = |auto: &[u8]| {
        let bytes = fixture.read("models/gta3.img");
        assert!(read_v2(&bytes, "auto.dff").unwrap() == block(auto));
        assert_eq!(read_v2(&bytes, "plik5.dff").unwrap(), block(b"nowy plik5"));
        for (name, content) in files.iter().filter(|(name, _)| name != "plik5.dff") {
            assert_eq!(read_v2(&bytes, name).unwrap(), block(content), "{name}");
        }
    };
    check(&big);
    assert!(engine.status().unwrap().is_empty());

    let error = engine.install(&mut second, InstallOptions::default());
    assert!(matches!(error, Err(Error::Conflicts(_))), "{error:?}");
    engine.install(&mut second, OVERWRITE).unwrap();
    check(b"inne auto");
    engine.raise("pierwszy").unwrap();
    check(&big);

    engine.set_enabled(false).unwrap();
    assert!(fixture.read("models/gta3.img") == original);
    engine.set_enabled(true).unwrap();
    check(&big);

    drop(engine);
    let mut engine = fixture.engine();
    assert!(!engine.recovered());
    engine.uninstall("pierwszy").unwrap();
    engine.uninstall("drugi").unwrap();
    assert!(fixture.read("models/gta3.img") == original);
    assert!(engine.state().archives.is_empty());
}

#[test]
fn edits_archive_with_separate_directory() {
    let fixture = Fixture::new("gta3", "gta3.exe");
    let (a, b) = (block(b"pierwszy"), block(&[7; 3000]));
    let dir = [old_entry(0, 1, "a.dff"), old_entry(1, 2, "b.txd")].concat();
    let img = [a.clone(), b].concat();
    fixture.write("models/gta3.img", &img);
    fixture.write("models/gta3.dir", &dir);

    let mut package = fixture.package(
        "m",
        &[
            ("models/gta3.img/b.txd", b"nowe"),
            ("models/gta3.img/c.dff", b"dodane"),
        ],
    );
    let mut engine = fixture.engine();
    engine
        .install(&mut package, InstallOptions::default())
        .unwrap();
    let (new_dir, new_img) = (
        fixture.read("models/gta3.dir"),
        fixture.read("models/gta3.img"),
    );
    let inside = |name| read_old(&new_dir, &new_img, name).unwrap();
    assert_eq!(inside("a.dff"), a);
    assert_eq!(inside("b.txd"), block(b"nowe"));
    assert_eq!(inside("c.dff"), block(b"dodane"));

    engine.uninstall("m").unwrap();
    assert!(fixture.read("models/gta3.img") == img);
    assert!(fixture.read("models/gta3.dir") == dir);
}

#[test]
fn loose_files_go_to_the_archive_that_has_them() {
    let fixture = Fixture::new("gta4", "GTAIV.exe");
    let main = img_v3(&[("taxi.wft", b"taxi"), ("taxi.wtd", b"lakier")]);
    let episode = img_v3(&[("taxi.wft", b"taxi z dodatku")]);
    fixture.write("pc/models/cdimages/vehicles.img", &main);
    fixture.write("TLAD/pc/models/cdimages/vehicles.img", &episode);

    let pack = fixture.dir.path().join("pobrane");
    fs::create_dir_all(pack.join("Auto")).unwrap();
    let mut resource = 0x0543_5352u32.to_le_bytes().to_vec();
    resource.extend(110u32.to_le_bytes());
    resource.extend(0xC004_1234u32.to_le_bytes());
    resource.extend([5; 3000]);
    fs::write(pack.join("Auto/Taxi.wft"), &resource).unwrap();
    fs::write(pack.join("Auto/taxi.wtd"), "nowy lakier").unwrap();
    fs::write(pack.join("Auto/obcy.wft"), "x").unwrap();

    let mut contents = Contents::open(&pack).unwrap();
    let draft = creator::analyze(&mut contents, &profile("gta4"), &fixture.root(), "auto").unwrap();
    let targets: Vec<&str> = draft.files.iter().map(|(_, to)| to.as_str()).collect();
    assert_eq!(
        targets,
        [
            "pc/models/cdimages/vehicles.img/Taxi.wft",
            "pc/models/cdimages/vehicles.img/taxi.wtd"
        ]
    );
    assert_eq!(
        draft.skipped.len(),
        1,
        "nieznany model nie ma swojego miejsca"
    );
    let details = Details {
        id: "taxi".into(),
        name: "Taxi".into(),
        version: "1.0.0".parse().unwrap(),
        authors: Vec::new(),
    };
    let mut package = creator::assemble(contents, &draft, &details, "gta4").unwrap();
    let mut engine = fixture.engine();
    engine
        .install(&mut package, InstallOptions::default())
        .unwrap();

    let bytes = fixture.read("pc/models/cdimages/vehicles.img");
    let entry = &bytes[20..36];
    let word = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap());
    assert_eq!(
        (word(0), word(4)),
        (0xC004_1234, 110),
        "flagi i rodzaj zasobu"
    );
    let start = word(8) as usize * BLOCK;
    assert_eq!(&bytes[start..start + resource.len()], resource);
    assert_eq!(u16::from_le_bytes([entry[12], entry[13]]), 2);
    let padding = u16::from_le_bytes([entry[14], entry[15]]);
    assert_eq!(padding, 0x2000 | (2 * BLOCK - resource.len()) as u16);
    assert!(fixture.read("TLAD/pc/models/cdimages/vehicles.img") == episode);

    engine.uninstall("taxi").unwrap();
    assert!(fixture.read("pc/models/cdimages/vehicles.img") == main);
}

#[test]
fn survives_steam_verification_and_game_updates() {
    let fixture = Fixture::new("gtasa", "gta_sa.exe");
    let original = img_v2(&many_files());
    let path = "models/gta3.img";
    fixture.write(path, &original);
    let mut package = fixture.package("m", &[("models/gta3.img/plik1.dff", b"mod")]);
    let mut engine = fixture.engine();
    engine
        .install(&mut package, InstallOptions::default())
        .unwrap();
    let modded = fixture.read(path);

    // Steam przywrócił oryginał: naprawa dokłada mod z powrotem.
    fixture.write(path, &original);
    assert_eq!(engine.status().unwrap()[0].drift, Drift::Reverted);
    assert_eq!(engine.repair().unwrap(), 1);
    assert!(fixture.read(path) == modded);

    // Inny program dopisał coś do archiwum z modem: nie zgadujemy, co jest oryginałem.
    let mut foreign = modded.clone();
    foreign.extend(block(b"obce"));
    fixture.write(path, &foreign);
    assert_eq!(engine.status().unwrap()[0].drift, Drift::Modified);
    let error = engine.uninstall("m");
    assert!(matches!(error, Err(Error::ArchiveChanged(_))), "{error:?}");
    assert!(fixture.read(path) == foreign);
    assert!(engine.state().mods.contains_key("m"));

    // Aktualizacja gry: nowe archiwum staje się oryginałem.
    let mut files = many_files();
    files.push(("nowosc.dff".into(), vec![3; 10]));
    let updated = img_v2(&files);
    fixture.write(path, &updated);
    engine.repair().unwrap();
    assert_eq!(
        read_v2(&fixture.read(path), "plik1.dff").unwrap(),
        block(b"mod")
    );
    engine.uninstall("m").unwrap();
    assert!(fixture.read(path) == updated);
}

#[test]
fn broken_archives_are_refused_without_changes() {
    let cases: [(&str, Vec<u8>); 4] = [
        ("puste", Vec::new()),
        ("za duży spis", [b"VER2".as_slice(), &[0xFF; 60]].concat()),
        ("ucięte", img_v2(&many_files())[..1000].to_vec()),
        ("obce dane", vec![0xAB; 5000]),
    ];
    for (label, bytes) in cases {
        let fixture = Fixture::new("gta4", "GTAIV.exe");
        fixture.write("pc/a.img", &bytes);
        let mut package = fixture.package("m", &[("pc/a.img/x.wft", b"x")]);
        let mut engine = fixture.engine();
        let error = engine.install(&mut package, InstallOptions::default());
        assert!(
            matches!(error, Err(Error::Archive(_))),
            "{label}: {error:?}"
        );
        assert!(fixture.read("pc/a.img") == bytes, "{label}");
    }
}

/// Kopie prawdziwych archiwów GTA IV; folder wskazuje `MODNET_GTA4_IMGS`.
#[test]
#[ignore = "wymaga plików z gry"]
fn real_gta4_archives() {
    let source = PathBuf::from(std::env::var_os("MODNET_GTA4_IMGS").unwrap());
    let fixture = Fixture::new("gta4", "GTAIV.exe");
    let mut originals = BTreeMap::new();
    let mut targets = Vec::new();
    for entry in fs::read_dir(&source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        fs::copy(&path, fixture.root().join(&name)).unwrap();
        if Path::new(&name).extension().is_some_and(|e| e == "img") {
            targets.push((format!("{name}/nowy_plik.wtd"), b"nowa tekstura".to_vec()));
            originals.insert(name, fs::read(&path).unwrap());
        }
    }
    let files: Vec<(&str, &[u8])> = targets
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()))
        .collect();
    let mut package = fixture.package("m", &files);
    let mut engine = fixture.engine();
    engine
        .install(&mut package, InstallOptions::default())
        .unwrap();
    for (name, original) in &originals {
        assert!(fixture.read(name) != *original, "{name} bez zmian");
    }
    drop(engine);
    // Druga gra dostaje zmienione archiwa: ich nowy spis musi się poprawnie odczytać.
    let copy = Fixture::new("gta4", "GTAIV.exe");
    for entry in fs::read_dir(fixture.root()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::copy(&path, copy.root().join(path.file_name().unwrap())).unwrap();
        }
    }
    let preview = copy.engine().preview(&package).unwrap();
    assert_eq!(preview.replaces_original.len(), originals.len());

    let mut engine = fixture.engine();
    assert!(engine.status().unwrap().is_empty());
    engine.uninstall("m").unwrap();
    for (name, original) in &originals {
        assert!(fixture.read(name) == *original, "{name} nie wrócił");
    }
}
