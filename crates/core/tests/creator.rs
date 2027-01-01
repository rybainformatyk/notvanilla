//! Rozpoznawanie typowych układów modów do Half-Life.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use modnet_core::creator::{self, Details, Draft, SkipReason};
use modnet_core::{Contents, Engine, Error, GameProfile, Package, Profiles, RelPath, Result};
use semver::Version;
use tempfile::TempDir;

fn profile() -> GameProfile {
    let profiles = Profiles::builtin().unwrap();
    profiles.get("half-life").unwrap().clone()
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn game() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Half-Life");
    for path in [
        "hl_linux",
        "valve/liblist.gam",
        "valve/titles.txt",
        "valve/dlls/hl.so",
        "valve/models/v_9mmhandgun.mdl",
        "valve/sound/weapons/shot.wav",
        "valve/sound/hgrunt/shot.wav",
        "valve/maps/c0a0.bsp",
    ] {
        write(&root.join(path), "oryginał");
    }
    (dir, root)
}

fn analyze(files: &[&str]) -> Result<Draft> {
    let (dir, root) = game();
    let source = dir.path().join("mod");
    for file in files {
        write(
            &source.join(file),
            "game \"Testowy Mod\"\nversion \"1.1\"\n",
        );
    }
    let mut contents = Contents::open(&source)?;
    creator::analyze(&mut contents, &profile(), &root, "nazwa-archiwum")
}

fn targets(draft: &Draft) -> BTreeMap<&str, &str> {
    let pairs = draft.files.iter();
    pairs
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect()
}

#[track_caller]
fn check(expected: &[(&str, &str)]) {
    let sources: Vec<&str> = expected.iter().map(|(from, _)| *from).collect();
    let draft = analyze(&sources).unwrap();
    assert_eq!(targets(&draft), expected.iter().copied().collect());
}

#[test]
fn places_common_layouts() {
    check(&[("valve/maps/a.bsp", "valve/maps/a.bsp")]);
    check(&[("Mapa v2/Half-Life/VALVE/maps/a.bsp", "valve/maps/a.bsp")]);
    check(&[
        ("Mapa/Maps/a.bsp", "valve/maps/a.bsp"),
        ("Mapa/Sound/models/x.wav", "valve/sound/models/x.wav"),
    ]);
    check(&[("valve_hd/models/a.mdl", "valve_hd/models/a.mdl")]);
}

#[test]
fn places_loose_files() {
    check(&[
        ("a.bsp", "valve/maps/a.bsp"),
        ("a.txt", "valve/maps/a.txt"),
        ("a.res", "valve/maps/a.res"),
        ("a.wad", "valve/a.wad"),
        ("V_9mmHandgun.mdl", "valve/models/v_9mmhandgun.mdl"),
        ("w_nowy.mdl", "valve/models/w_nowy.mdl"),
        ("robot/robot.mdl", "valve/models/player/robot/robot.mdl"),
        ("robot/robot.bmp", "valve/models/player/robot/robot.bmp"),
        ("niebo_up.tga", "valve/gfx/env/niebo_up.tga"),
        ("weapons/shot.wav", "valve/sound/weapons/shot.wav"),
    ]);
}

/// Układy znalezione w prawdziwych modach z GameBanana.
#[test]
fn places_layouts_seen_in_the_wild() {
    check(&[
        ("Tom/Tom2.mdl", "valve/models/Tom2.mdl"),
        ("Tom/player/tom/tom.mdl", "valve/models/player/tom/tom.mdl"),
    ]);
    check(&[("solo/Solo.mdl", "valve/models/player/solo/Solo.mdl")]);
    check(&[
        ("Mapa/gfx/niebo_bk.tga", "valve/gfx/env/niebo_bk.tga"),
        ("Mapa/gfx/logo.tga", "valve/gfx/logo.tga"),
        ("Mapa/sound/player/krok.wav", "valve/sound/player/krok.wav"),
    ]);
    let draft = analyze(&["a.bsp", "a.rmf", "gearbox_addon/models/a.mdl"]).unwrap();
    let reasons: Vec<SkipReason> = draft.skipped.iter().map(|(_, r)| *r).collect();
    assert_eq!(reasons, [SkipReason::Source, SkipReason::OtherGame]);
}

#[test]
fn hints_when_mod_may_be_invisible() {
    let (_dir, root) = game();
    write(&root.join("valve_hd/models/v_9mmhandgun.mdl"), "hd");
    let layout = profile().layout.unwrap();
    let notes = |path: &str| {
        let files = [path.to_owned().try_into().unwrap()];
        layout.visibility_notes(&files, &root).len()
    };
    assert_eq!(notes("valve/models/v_9mmhandgun.mdl"), 1);
    assert_eq!(notes("valve/models/v_357.mdl"), 0);
    assert_eq!(notes("valve_addon/models/v_357.mdl"), 1);
}

#[test]
fn recognizes_standalone_mod() {
    let files = [
        "Moj Mod/liblist.gam",
        "Moj Mod/dlls/mod.dll",
        "Moj Mod/config.cfg",
        "readme.txt",
    ];
    let draft = analyze(&files).unwrap();
    assert_eq!(
        targets(&draft)["Moj Mod/dlls/mod.dll"],
        "Moj Mod/dlls/mod.dll"
    );
    assert_eq!(draft.files.len(), 3);
    assert_eq!(draft.docs.len(), 1);
    assert_eq!(draft.standalone[0].as_str(), "Moj Mod");
    assert_eq!(draft.name.as_deref(), Some("Testowy Mod"));
    assert_eq!(draft.version, Some(Version::new(1, 1, 0)));
    assert!(draft.windows_only);

    let draft = analyze(&["liblist.gam", "dlls/mod.so", "dlls/mod.dll"]).unwrap();
    assert_eq!(targets(&draft)["dlls/mod.so"], "nazwa-archiwum/dlls/mod.so");
    assert!(!draft.windows_only);
}

#[test]
fn reports_everything_left_out() {
    let draft = analyze(&[
        "valve/maps/a.bsp",
        "instaluj.exe",
        "valve/liblist.gam",
        "valve/config.cfg",
        "cstrike/maps/de_x.bsp",
        "shot.wav",
        "opis.txt",
        "__MACOSX/valve/maps/a.bsp",
        "Thumbs.db",
    ])
    .unwrap();
    assert_eq!(draft.files.len(), 1);
    assert_eq!(draft.docs.len(), 1);
    let skipped: BTreeMap<&str, SkipReason> = draft
        .skipped
        .iter()
        .map(|(p, r)| (p.as_str(), *r))
        .collect();
    let expected = BTreeMap::from([
        ("instaluj.exe", SkipReason::Program),
        ("valve/liblist.gam", SkipReason::Protected),
        ("valve/config.cfg", SkipReason::PlayerData),
        ("cstrike/maps/de_x.bsp", SkipReason::OtherGame),
        ("shot.wav", SkipReason::Unknown),
    ]);
    assert_eq!(skipped, expected);
}

#[test]
fn refuses_variants_and_other_games() {
    assert!(matches!(
        analyze(&["A/v_9mmhandgun.mdl", "B/v_9mmhandgun.mdl"]),
        Err(Error::Variants { .. })
    ));
    assert!(matches!(
        analyze(&["materials/a.vmt", "maps/a.bsp"]),
        Err(Error::Package(_))
    ));
    let (dir, root) = game();
    let source = dir.path().join("mod");
    write(&source.join("v_9mmhandgun.mdl"), "A");
    write(&source.join("B/v_9mmhandgun.mdl"), "B");
    let mut contents = Contents::open(&source).unwrap();
    let variant = "B".to_owned().try_into().unwrap();
    contents.exclude_dir(&variant).unwrap();
    assert!(contents.exclude_dir(&variant).is_err());
    let draft = creator::analyze(&mut contents, &profile(), &root, "mod").unwrap();
    assert_eq!(draft.files.len(), 1);
    assert!(matches!(analyze(&["readme.txt"]), Err(Error::Package(_))));
}

#[test]
fn built_package_installs_and_uninstalls() {
    let (dir, root) = game();
    let source = dir.path().join("mod");
    for variant in ["A", "B"] {
        write(&source.join(variant).join("v_9mmhandgun.mdl"), variant);
    }
    write(&source.join("B/readme.txt"), "opis");
    let mut contents = Contents::open(&source)
        .unwrap()
        .into_subdir(&"B".to_owned().try_into().unwrap())
        .unwrap();
    let draft = creator::analyze(&mut contents, &profile(), &root, "mod").unwrap();
    let details = Details {
        id: "autor.pistolet".into(),
        name: "Pistolet \"Żółty\"".into(),
        version: Version::new(1, 0, 0),
        authors: vec!["Autor".into()],
    };
    let out = dir.path().join("paczka.zip");
    let mut package = creator::build(&mut contents, &draft, &details, "half-life", &out).unwrap();
    assert_eq!(package.manifest().name, details.name);
    assert!(
        creator::build(&mut contents, &draft, &details, "half-life", &out).is_err(),
        "nie wolno nadpisać istniejącej paczki"
    );

    let model = root.join("valve/models/v_9mmhandgun.mdl");
    let mut engine = Engine::open(&root, &profile()).unwrap();
    engine.install(&mut package, Default::default()).unwrap();
    assert_eq!(fs::read_to_string(&model).unwrap(), "B");
    engine.uninstall("autor.pistolet").unwrap();
    assert_eq!(fs::read_to_string(&model).unwrap(), "oryginał");
}

#[test]
fn suggests_folders_to_skip() {
    let path = |p: &str| RelPath::parse(p).unwrap();
    let dirs = |a: &str, b: &str| -> Vec<String> {
        let dirs = creator::variant_dirs(&path(a), &path(b));
        dirs.into_iter().map(String::from).collect()
    };
    assert_eq!(dirs("m/A/x.mdl", "m/B/x.mdl"), ["m/A", "m/B"]);
    assert_eq!(dirs("m/x.mdl", "m/B/x.mdl"), ["m/B"]);
}

#[test]
fn assembled_package_installs_without_temporary_zip() {
    let (dir, root) = game();
    let source = dir.path().join("mod");
    write(&source.join("v_9mmhandgun.mdl"), "nowy");
    write(&source.join("readme.txt"), "opis");
    let mut contents = Contents::open(&source).unwrap();
    assert!(!Package::is_package(&contents));
    let draft = creator::analyze(&mut contents, &profile(), &root, "mod").unwrap();
    let details = Details {
        id: creator::suggest_id("Jan Żak", "Mój pistolet"),
        name: "Mój pistolet".into(),
        version: Version::new(1, 0, 0),
        authors: Vec::new(),
    };
    assert_eq!(details.id, "jan-zak.moj-pistolet");
    let mut package = creator::assemble(contents, &draft, &details, "half-life").unwrap();
    let mut engine = Engine::open(&root, &profile()).unwrap();
    engine.install(&mut package, Default::default()).unwrap();
    let model = root.join("valve/models/v_9mmhandgun.mdl");
    assert_eq!(fs::read_to_string(model).unwrap(), "nowy");
}

fn seven_zip(path: &Path, files: &[(&str, &str)]) {
    let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
    for (name, content) in files {
        let entry = sevenz_rust2::ArchiveEntry::new_file(name);
        writer
            .push_archive_entry(entry, Some(content.as_bytes()))
            .unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn installs_7z_and_recognizes_candidates() {
    let (dir, root) = game();
    let good = dir.path().join("mod.7z");
    seven_zip(
        &good,
        &[("Mod/v_9mmhandgun.mdl", "7z"), ("Mod/nowa.bsp", "mapa")],
    );
    assert!(creator::is_candidate(&good, &profile(), &root));
    let mut contents = Contents::open(&good).unwrap();
    let draft = creator::analyze(&mut contents, &profile(), &root, "mod").unwrap();
    let details = Details {
        id: "m".into(),
        name: "M".into(),
        version: Version::new(1, 0, 0),
        authors: Vec::new(),
    };
    let mut package = creator::assemble(contents, &draft, &details, "half-life").unwrap();
    let mut engine = Engine::open(&root, &profile()).unwrap();
    engine.install(&mut package, Default::default()).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("valve/maps/nowa.bsp")).unwrap(),
        "mapa"
    );

    let evil = dir.path().join("zly.7z");
    seven_zip(&evil, &[("../../poza.bsp", "zło")]);
    assert!(Contents::open(&evil).is_err());
    assert!(!creator::is_candidate(&evil, &profile(), &root));

    let other = dir.path().join("inne.7z");
    seven_zip(
        &other,
        &[("scripts/main.py", "print()"), ("readme.txt", "x")],
    );
    assert!(!creator::is_candidate(&other, &profile(), &root));
}

#[test]
fn rejects_damaged_rar() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("zly.rar");
    fs::write(&path, b"Rar!\x1a\x07\x01\x00smieci").unwrap();
    assert!(matches!(Contents::open(&path), Err(Error::Package(_))));
}

/// Układy modów do gier, których cała zawartość leży w głównym folderze.
fn place(game: &str, existing: &[&str], files: &[&str]) -> Result<Draft> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("gra");
    fs::create_dir(&root).unwrap();
    for file in existing {
        write(&root.join(file), "oryginał");
    }
    for file in files {
        write(&dir.path().join("mod").join(file), "x");
    }
    let profile = Profiles::builtin().unwrap().get(game).unwrap().clone();
    let mut contents = Contents::open(&dir.path().join("mod"))?;
    creator::analyze(&mut contents, &profile, &root, "nazwa")
}

#[track_caller]
fn check_game(game: &str, existing: &[&str], expected: &[(&str, &str)]) {
    let sources: Vec<&str> = expected.iter().map(|(from, _)| *from).collect();
    let draft = place(game, existing, &sources).unwrap();
    assert_eq!(
        targets(&draft),
        expected.iter().copied().collect(),
        "{game}"
    );
}

#[test]
fn places_mods_for_other_games() {
    let cet = "bin/x64/plugins/cyber_engine_tweaks/mods/radioExt/a.mp3";
    check_game(
        "cyberpunk2077",
        &[],
        &[
            (
                "MXRadio/archive/pc/mod/MXRadio.archive",
                "archive/pc/mod/MXRadio.archive",
            ),
            ("oczy.archive", "archive/pc/mod/oczy.archive"),
            ("oczy.xl", "archive/pc/mod/oczy.xl"),
            ("skrypt.reds", "r6/scripts/skrypt.reds"),
            (&format!("MXRadio/{cet}"), cet),
        ],
    );
    check_game(
        "gta4",
        &["common/data/handling.dat", "pc/data/timecyc.dat"],
        &[
            ("ScriptHook.dll", "ScriptHook.dll"),
            ("mod.asi", "mod.asi"),
            ("kawa.cs", "scripts/kawa.cs"),
            ("Mod/handling.dat", "common/data/handling.dat"),
            ("Mod/pc/textures/a.wtd", "pc/textures/a.wtd"),
        ],
    );
    // Wtyczka szuka swoich plików w folderze o swojej nazwie.
    check_game(
        "gta4",
        &["Trener.ini"],
        &[
            ("v2/Trener.asi", "Trener.asi"),
            ("v2/Trener/Trener.ini", "Trener/Trener.ini"),
            ("v2/Trener/Trener.log", "Trener/Trener.log"),
            ("v2/Trener/Lists/auta.txt", "Trener/Lists/auta.txt"),
            ("v2/Trener/Themes/Red.ini", "Trener/Themes/Red.ini"),
            ("v2/scripts/B.asi", "scripts/B.asi"),
            ("v2/scripts/B/b.ini", "scripts/B/b.ini"),
            ("v2/luzem/x.ini", "x.ini"),
        ],
    );
    check_game(
        "rdr2",
        &[],
        &[
            ("Ara/install.xml", "lml/Ara/install.xml"),
            ("Ara/stream/a.ytd", "lml/Ara/stream/a.ytd"),
            ("lml/Koń/install.xml", "lml/Koń/install.xml"),
        ],
    );
    check_game(
        "rdr2",
        &[],
        &[("firma.asi", "firma.asi"), ("firma.ini", "firma.ini")],
    );
    check_game(
        "gtavc",
        &["data/handling.cfg"],
        &[
            ("sabre/sabretur.dff", "modloader/nazwa/sabretur.dff"),
            ("sabre/handling.cfg", "data/handling.cfg"),
            ("kod.cs", "cleo/kod.cs"),
        ],
    );
    check_game("gta5-legacy", &[], &[("bin/Trainer.asi", "Trainer.asi")]);
}

#[test]
fn places_mods_for_games_with_loaders() {
    check_game(
        "stardew",
        &["Content/Data/a.xnb"],
        &[
            ("[CP] Farma/manifest.json", "Mods/[CP] Farma/manifest.json"),
            ("[CP] Farma/assets/a.png", "Mods/[CP] Farma/assets/a.png"),
            ("Mods/Kod/manifest.json", "Mods/Kod/manifest.json"),
            ("Mods/Kod/Kod.dll", "Mods/Kod/Kod.dll"),
        ],
    );
    let menu = "bin/config/r4game/user_config_matrix/pc/mapa.xml";
    check_game(
        "witcher3",
        &[],
        &[
            (
                "modMapa/content/blob0.bundle",
                "mods/modMapa/content/blob0.bundle",
            ),
            (
                "v2/mods/modB/content/scripts/a.ws",
                "mods/modB/content/scripts/a.ws",
            ),
            (
                "dlcKoń/content/metadata.store",
                "dlc/dlcKoń/content/metadata.store",
            ),
            (menu, menu),
        ],
    );
    // Wtyczka szuka swoich danych obok siebie, więc cały folder zostaje razem.
    check_game(
        "valheim",
        &[],
        &[
            ("Budowa/Budowa.dll", "BepInEx/plugins/nazwa/Budowa.dll"),
            ("Budowa/modele/dom", "BepInEx/plugins/nazwa/modele/dom"),
            ("plugins/Inna/Inna.dll", "BepInEx/plugins/Inna/Inna.dll"),
            ("BepInEx/config/a.cfg", "BepInEx/config/a.cfg"),
        ],
    );
    check_game(
        "lethal-company",
        &[],
        &[
            ("Potwor.dll", "BepInEx/plugins/nazwa/Potwor.dll"),
            ("potwor.bundle", "BepInEx/plugins/nazwa/potwor.bundle"),
        ],
    );
    let warianty = place("valheim", &[], &["Serwer/A.dll", "Klient/A.dll"]);
    assert!(matches!(warianty, Err(Error::Variants { .. })));
    check_game(
        "palworld",
        &[],
        &[
            (
                "Mapa/Scripts/main.lua",
                "Pal/Binaries/Win64/ue4ss/Mods/Mapa/Scripts/main.lua",
            ),
            (
                "Mapa/enabled.txt",
                "Pal/Binaries/Win64/ue4ss/Mods/Mapa/enabled.txt",
            ),
            ("LogicMods/B.pak", "Pal/Content/Paks/LogicMods/B.pak"),
            ("Skin/C.pak", "Pal/Content/Paks/~mods/C.pak"),
        ],
    );
    check_game(
        "re4",
        &[],
        &[
            ("Strój/natives/stm/a.tex", "natives/stm/a.tex"),
            (
                "Strój/reframework/autorun/b.lua",
                "reframework/autorun/b.lua",
            ),
            ("c.lua", "reframework/autorun/c.lua"),
        ],
    );
    for (game, project) in [
        ("hogwarts-legacy", "Phoenix"),
        ("stalker2", "Stalker2"),
        ("mafia-toc", "MafiaTheOldCountry"),
    ] {
        let mods = format!("{project}/Content/Paks/~mods");
        check_game(
            game,
            &[],
            &[
                ("a/A_P.pak", &format!("{mods}/A_P.pak")),
                ("~mods/b/B_P.utoc", &format!("{mods}/b/B_P.utoc")),
                (&format!("{mods}/C_P.ucas"), &format!("{mods}/C_P.ucas")),
            ],
        );
    }
    check_game(
        "starfield",
        &[],
        &[
            ("a.esm", "Data/a.esm"),
            ("M/SFSE/Plugins/b.dll", "Data/sfse/Plugins/b.dll"),
        ],
    );
    check_game("fallout-nv", &[], &[("x/a.esp", "Data/a.esp")]);
    let lua = "Astro/Binaries/Win64/ue4ss/Mods/TerrainToolMod";
    check_game(
        "astroneer",
        &[],
        &[
            (
                "000-AmpleStorage-1.0.0_P.pak",
                "Astro/Content/Paks/LogicMods/000-AmpleStorage-1.0.0_P.pak",
            ),
            (
                "TerrainToolMod/Scripts/main.lua",
                &format!("{lua}/Scripts/main.lua"),
            ),
            (
                "TerrainToolMod/Scripts/lib/utils.lua",
                &format!("{lua}/Scripts/lib/utils.lua"),
            ),
        ],
    );
    check_game(
        "gothic2",
        &[],
        &[
            ("UAWR 6.5/UAWR_BIG.vdf", "Data/UAWR_BIG.vdf"),
            ("Data/AB_2023_en.vdf", "Data/AB_2023_en.vdf"),
            ("System/AB_Translation.lbr", "System/AB_Translation.lbr"),
            ("Remaster.mod", "Data/ModVDF/Remaster.mod"),
            ("GD3D11-v17/ddraw.dll", "System/ddraw.dll"),
            (
                "GD3D11-v17/GD3D11/shaders/a.hlsl",
                "System/GD3D11/shaders/a.hlsl",
            ),
        ],
    );
    let frosty = "FrostyModManager/Mods/NeedForSpeedUnbound";
    check_game(
        "nfs-unbound",
        &[],
        &[
            ("BetterCash/2XCash.fbmod", &format!("{frosty}/2XCash.fbmod")),
            ("nfsunbound.key", "FrostyModManager/nfsunbound.key"),
        ],
    );
    let cas = "Data/Win32/a/cas_189.cas";
    assert!(
        place("nfs-unbound", &[], &[cas]).is_err(),
        "pliki gry są chronione"
    );
    check_game(
        "schedule1",
        &["GameAssembly.dll"],
        &[
            ("Backpack.dll", "Mods/Backpack.dll"),
            ("mods/BetterStacks.dll", "Mods/BetterStacks.dll"),
            ("App/Mods/App.dll", "Mods/App.dll"),
            ("UserData/App/config.json", "UserData/App/config.json"),
        ],
    );
}

#[test]
fn places_mods_for_the_last_of_us() {
    let own = "Mods/Loose Files/nazwa";
    // Układy z prawdziwych archiwów: z całą ścieżką, bez niej i zupełnie luzem.
    check_game(
        "tlou1",
        &["build/pc/main/bin.psarc", "build/pc/main/pak68.txt"],
        &[
            (
                "Kurtka/bin/dc1/ai/buddy-params.bin",
                &format!("{own}/bin/dc1/ai/buddy-params.bin"),
            ),
            ("Kurtka/pak68.txt", &format!("{own}/pak68.txt")),
            (
                "The Last of Us Part I/build/pc/main/actor97/joel-legs.pak",
                &format!("{own}/actor97/joel-legs.pak"),
            ),
            (
                "build/main/actor97/joel-torso.pak",
                &format!("{own}/actor97/joel-torso.pak"),
            ),
            (
                "Luzem/t1x-flashlight.pak",
                &format!("{own}/actor97/t1x-flashlight.pak"),
            ),
            (
                "mod_data/text2/fre.common",
                &format!("{own}/text2/fre.common"),
            ),
            (
                "Napisy/BUILD/PC/MAIN/fonts/files.json",
                &format!("{own}/fonts/files.json"),
            ),
        ],
    );
    // Filmów i nagrań loader nie nakłada, a własne archiwa dołącza z folderu Mods.
    let movie = "build/pc/main/movie1/tlou-main-titles.bk2";
    let speech = "build/pc/main/speech1/english.psarc";
    check_game(
        "tlou1",
        &[movie, speech, "build/pc/main/core.psarc"],
        &[
            ("HBO Intro/tlou-main-titles.bk2", movie),
            ("Tajski/english.psarc", speech),
            (
                "The Last of Us Part I/build/pc/main/movie1/ps-studios-intro.bk2",
                "build/pc/main/movie1/ps-studios-intro.bk2",
            ),
            ("Characters Patch.psarc", "Mods/Characters Patch.psarc"),
            ("core.psarc", "Mods/core.psarc"),
        ],
    );
    // Podmiana innego moda nie jest plikiem gry, na który trafia następny mod.
    check_game(
        "tlou1",
        &["Mods/Loose Files/inny/actor97/joel-legs.pak"],
        &[("joel-legs.pak", &format!("{own}/actor97/joel-legs.pak"))],
    );
    check_game(
        "tlou1",
        &[],
        &[
            ("Akane v1.3/Akane.asi", "Mods/nazwa/Akane.asi"),
            ("Akane v1.3/AkaneCore.dll", "Mods/nazwa/AkaneCore.dll"),
            ("mods/bez-limitu.psarc", "Mods/bez-limitu.psarc"),
        ],
    );
    check_game(
        "tlou1",
        &[],
        &[
            (
                "Mods/Shiv Master/shiv_master.dll",
                "Mods/Shiv Master/shiv_master.dll",
            ),
            ("dxgi.dll", "dxgi.dll"),
            ("dxvk.conf", "dxvk.conf"),
        ],
    );
    let draft = place("tlou1", &[], &["modinfo.ini", "tlou-i.exe", "a.pak"]).unwrap();
    assert_eq!(draft.files.len(), 1);
    assert_eq!(draft.skipped.len(), 2);
    let saves = [
        "savedata/SAVEFILE0A/USR-DATA",
        "savedata/SAVEFILE0A/params.json",
    ];
    assert!(place("tlou1", &[], &saves).is_err(), "zapisy to nie mod");
    let variants = place("tlou1", &[], &["Czerwony/a.pak", "Czarny/a.pak"]);
    assert!(matches!(variants, Err(Error::Variants { .. })));
}

#[test]
fn picks_files_for_the_installed_edition() {
    let both = [
        "Mods/S1API.Mono.MelonLoader.dll",
        "Mods/S1API.Il2Cpp.MelonLoader.dll",
        "Plugins/S1APILoader.dll",
    ];
    let il2cpp: &[&str] = &["GameAssembly.dll"];
    for (existing, skipped) in [(il2cpp, both[0]), (&[], both[1])] {
        let draft = place("schedule1", existing, &both).unwrap();
        assert_eq!(draft.files.len(), 2);
        assert_eq!(draft.skipped.len(), 1);
        assert_eq!(draft.skipped[0].0.as_str(), skipped);
        assert_eq!(draft.skipped[0].1, SkipReason::OtherEdition);
    }
    // Te same nazwy w folderach obu odmian nie są już kolizją.
    let draft = place("schedule1", il2cpp, &["Mono/A.dll", "IL2CPP/A.dll"]).unwrap();
    assert_eq!(draft.files[0].0.as_str(), "IL2CPP/A.dll");
    for file in ["MoreGunsMono.dll", "Mod_MONO/Mod.dll"] {
        let error = place("schedule1", il2cpp, &[file]).unwrap_err().to_string();
        assert!(error.contains("odmiany MONO"), "{error}");
        assert!(place("schedule1", &[], &[file]).is_ok());
    }
    assert!(place("schedule1", il2cpp, &["Monopoly.dll"]).is_ok());
}

#[test]
fn rejects_saves_and_misfiled_mods() {
    assert!(matches!(
        place("gtasa", &[], &["GTASAsf1.b"]),
        Err(Error::Package(_))
    ));
    assert!(matches!(
        place("gta4", &[], &["most.vmf", "a.ini"]),
        Err(Error::Package(_))
    ));
    let draft = place(
        "gta5-legacy",
        &[],
        &["x64a.rpf", "update/update.rpf", "a.asi"],
    )
    .unwrap();
    assert_eq!(draft.files.len(), 1, "archiwa gry są chronione");
}

#[test]
fn reports_missing_frameworks() {
    let dir = tempfile::tempdir().unwrap();
    let profiles = Profiles::builtin().unwrap();
    let layout = profiles
        .get("cyberpunk2077")
        .unwrap()
        .layout
        .clone()
        .unwrap();
    // REDmod jest w sklepie, więc zostaje uwaga; redscript instaluje się sam.
    let files = [RelPath::parse("mods/a/info.json").unwrap()];
    assert_eq!(layout.framework_notes(&files, dir.path()).len(), 1);
    write(&dir.path().join("tools/redmod/bin/redMod.exe"), "x");
    assert!(layout.framework_notes(&files, dir.path()).is_empty());
    let files = [RelPath::parse("r6/scripts/a.reds").unwrap()];
    assert!(layout.framework_notes(&files, dir.path()).is_empty());
}

#[test]
fn lists_addons_in_installation_order() {
    let profiles = Profiles::builtin().unwrap();
    let ids = |game: &str, file: &str, wanted: &[String]| -> Vec<String> {
        let profile = profiles.get(game).unwrap();
        let files = [RelPath::parse(file).unwrap()];
        let found = profile.addons_for(&files, wanted, Path::new("nie ma"));
        found.iter().map(|addon| addon.id.clone()).collect()
    };
    assert_eq!(
        ids("cyberpunk2077", "archive/pc/mod/a.xl", &[]),
        ["dodatek.red4ext", "dodatek.redscript", "dodatek.archivexl"]
    );
    assert_eq!(
        ids("cyberpunk2077", "a.txt", &["dodatek.cet".to_owned()]),
        ["dodatek.cet"]
    );
    assert!(ids("cyberpunk2077", "archive/pc/mod/a.archive", &[]).is_empty());
    assert_eq!(ids("gta4", "a.asi", &[]), ["dodatek.asi-loader"]);
    assert_eq!(
        ids("astroneer", "Astro/Content/Paks/LogicMods/a.pak", &[]),
        ["dodatek.ue4ss", "dodatek.autointegrator"]
    );
    assert_eq!(
        ids("schedule1", "Mods/a.dll", &["dodatek.s1api".to_owned()]),
        ["dodatek.melonloader", "dodatek.s1api"]
    );
    for file in [
        "Mods/Loose Files/a/pak68.txt",
        "Mods/a.psarc",
        "Mods/a/a.asi",
    ] {
        assert_eq!(ids("tlou1", file, &[]), ["dodatek.endure-and-survive"]);
    }
    assert_eq!(
        ids("tlou1", "Mods/a/a.menupage", &[]),
        ["dodatek.endure-and-survive", "dodatek.mod-menu-framework"]
    );
    // Podmieniony film działa bez loadera.
    assert!(ids("tlou1", "build/pc/main/movie1/a.bk2", &[]).is_empty());
    assert_eq!(
        ids("nfs-unbound", "FrostyModManager/Mods/a.fbmod", &[]),
        ["dodatek.frosty", "dodatek.frosty-klucz"]
    );
}

#[test]
fn recognizes_add_on_cars_and_loose_key_files() {
    let packs = "update/x64/dlcpacks";
    for game in ["gta5-legacy", "gta5-enhanced"] {
        for (from, folder) in [
            ("m5/dlc.rpf", "m5"),
            ("dlcpacks/m5/dlc.rpf", "m5"),
            ("BMW/update/x64/dlcpacks/m5/dlc.rpf", "m5"),
            // Takie foldery powtarzają się w wielu modach.
            ("Add-On/dlc.rpf", "nazwa"),
            ("BMW M5 (v2)/dlc.rpf", "nazwa"),
            ("dlc.rpf", "nazwa"),
        ] {
            let draft = place(game, &[], &[from, "readme.txt"]).unwrap();
            let target = format!("{packs}/{folder}/dlc.rpf");
            assert_eq!(draft.files.len(), 1, "{from}");
            assert_eq!(draft.files[0].1.as_str(), target, "{from}");
        }
    }
    // Wersja z podmianą zostaje pominięta, a dalsze części dodatku idą razem z nim.
    let files = ["Add-On/dlc.rpf", "Add-On/dlc1.rpf", "Replace/m5.yft"];
    let draft = place("gta5-legacy", &[], &files).unwrap();
    assert_eq!((draft.files.len(), draft.skipped.len()), (2, 1));

    let keys = "Ustawienia/input.settings";
    let draft = place("witcher3", &[], &["modA/content/a.ws", keys]).unwrap();
    let target = |(_, to): &(RelPath, RelPath)| to.as_str() == "mods/modA/input.settings";
    assert!(draft.files.iter().any(target));
    let more = ["modA/content/a.ws", keys, "QWERTZ/input.settings.txt"];
    let draft = place("witcher3", &[], &more).unwrap();
    assert_eq!(draft.files.len(), 1, "z kilku wersji wybiera gracz");
}

#[test]
fn openiv_replaces_the_addon_for_the_mods_folder() {
    let dir = tempfile::tempdir().unwrap();
    let profiles = Profiles::builtin().unwrap();
    let profile = profiles.get("gta5-legacy").unwrap();
    let ids = |file: &str| -> Vec<String> {
        let files = [RelPath::parse(file).unwrap()];
        let found = profile.addons_for(&files, &[], dir.path());
        found.iter().map(|addon| addon.id.clone()).collect()
    };
    let needed = ["dodatek.asi-loader", "dodatek.rageopenv"];
    assert_eq!(ids("mods/update/update.rpf"), needed);
    write(&dir.path().join("OpenIV.asi"), "x");
    assert!(ids("mods/update/update.rpf").is_empty());
    assert_eq!(ids("update/x64/dlcpacks/a/dlc.rpf"), needed);
}

#[test]
fn recognizes_downloaded_mods_for_the_last_of_us() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("gra");
    fs::create_dir(&root).unwrap();
    let profiles = Profiles::builtin().unwrap();
    let profile = profiles.get("tlou1").unwrap();
    for (number, (file, expected)) in [
        ("Mod/bin/dc1/a.bin", true),
        ("build/pc/main/text2/eng.common", true),
        ("skin.pak", true),
        ("patch.psarc", true),
        ("strona/fonts/a.otf", false),
        ("savedata/SAVEFILE0A/USR-DATA", false),
    ]
    .into_iter()
    .enumerate()
    {
        let archive = dir.path().join(format!("{number}.7z"));
        seven_zip(&archive, &[(file, "x")]);
        assert_eq!(
            creator::is_candidate(&archive, profile, &root),
            expected,
            "{file}"
        );
    }
}

/// Najmniejszy program Windows z numerem wersji w zasobach.
fn program_with_version([major, minor, patch, build]: [u16; 4]) -> Vec<u8> {
    let mut bytes = vec![0; 0x500];
    let mut put = |at: usize, data: &[u8]| bytes[at..at + data.len()].copy_from_slice(data);
    put(0, b"MZ");
    put(0x3c, &[0x80]);
    put(0x80, b"PE\0\0");
    put(0x84, &0x8664_u16.to_le_bytes());
    put(0x86, &2_u16.to_le_bytes());
    put(0x94, &240_u16.to_le_bytes());
    let sections = 0x80 + 24 + 240;
    put(sections, b".text");
    put(sections + 40, b".rsrc");
    put(sections + 40 + 16, &0x100_u32.to_le_bytes());
    put(sections + 40 + 20, &0x400_u32.to_le_bytes());
    put(0x420, &[0xbd, 0x04, 0xef, 0xfe, 0, 0, 1, 0]);
    for (number, part) in [minor, major, build, patch].into_iter().enumerate() {
        put(0x428 + number * 2, &part.to_le_bytes());
    }
    bytes
}

#[test]
fn warns_when_the_game_is_too_old_for_the_loader() {
    let dir = tempfile::tempdir().unwrap();
    let profiles = Profiles::builtin().unwrap();
    let layout = profiles.get("tlou1").unwrap().layout.clone().unwrap();
    let notes = |file: &str| {
        let files = [RelPath::parse(file).unwrap()];
        layout.framework_notes(&files, dir.path()).len()
    };
    let (loose, archive) = ("Mods/Loose Files/a/actor97/a.pak", "Mods/a.psarc");
    let exe = dir.path().join("tlou-i.exe");
    fs::write(&exe, program_with_version([1, 0, 1, 0])).unwrap();
    assert_eq!((notes(loose), notes(archive)), (1, 1));
    assert_eq!(notes("Mods/a/a.asi"), 0, "wtyczki nie potrzebują archiwów");
    assert_eq!(notes("build/pc/main/movie1/a.bk2"), 0);
    for version in [[1, 1, 5, 0], [1, 10, 0, 0]] {
        fs::write(&exe, program_with_version(version)).unwrap();
        assert_eq!((notes(loose), notes(archive)), (0, 0), "{version:?}");
    }
    // Nieznana wersja to nie powód do ostrzeżenia.
    fs::write(&exe, "x").unwrap();
    assert_eq!(notes(loose), 0);
}
