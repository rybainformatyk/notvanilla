//! Cofanie zmian, szukanie winnego moda, ustawienia, diagnoza i lista wtyczek.

use std::fs;
use std::path::{Path, PathBuf};

use modnet_core::diagnose::{Crash, Fix};
use modnet_core::hunt::Verdict;
use modnet_core::places::Places;
use modnet_core::{Engine, GameProfile, InstallOptions, Package, Profiles, RelPath, addon};
use tempfile::TempDir;

const OVERWRITE: InstallOptions = InstallOptions {
    allow_overwrite: true,
};

struct Fixture {
    dir: TempDir,
    profile: GameProfile,
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn path(text: &str) -> RelPath {
    RelPath::parse(text).unwrap()
}

impl Fixture {
    fn new(game: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profiles::builtin().unwrap().get(game).unwrap().clone();
        write(&dir.path().join("gra").join(profile.exe[0].as_str()), "1");
        Self { dir, profile }
    }

    fn game(&self) -> PathBuf {
        self.dir.path().join("gra")
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.game().join(name)).unwrap_or_default()
    }

    fn engine(&self) -> Engine {
        let mut engine = Engine::open(&self.game(), &self.profile).unwrap();
        let place = |name: &str| Some(self.dir.path().join(name));
        // Testy nie mogą ruszyć prawdziwych folderów użytkownika.
        engine.set_places(Places {
            documents: place("dokumenty"),
            local: place("lokalne"),
            home: place("dom"),
        });
        engine
    }

    fn install(&self, engine: &mut Engine, id: &str, extra: &str, files: &[(&str, &str)]) {
        let source = self.dir.path().join(format!("mod-{id}"));
        let _ = fs::remove_dir_all(&source);
        for (name, content) in files {
            write(&source.join("f").join(name), content);
        }
        let game = &self.profile.id;
        let manifest = format!(
            "schema = 1\nid = \"{id}\"\nname = \"Mod {id}\"\nversion = \"1.0.0\"\n\
             games = [\"{game}\"]\n{extra}\n[[files]]\nfrom = \"f\"\n"
        );
        write(&source.join("mod.toml"), &manifest);
        let mut package = Package::open(&source).unwrap();
        engine.install(&mut package, OVERWRITE).unwrap();
    }
}

#[test]
fn every_change_can_be_undone() {
    let fx = Fixture::new("gta4");
    write(&fx.game().join("a.dat"), "oryginał");
    let mut engine = fx.engine();
    fx.install(
        &mut engine,
        "jeden",
        "",
        &[("a.dat", "1"), ("nowy/b.dat", "1")],
    );
    write(&fx.game().join("a.dat"), "1 po zmianie gracza");
    fx.install(&mut engine, "dwa", "", &[("a.dat", "2")]);
    engine.uninstall("jeden").unwrap();
    assert!(!fx.game().join("nowy").exists());

    let history = engine.history();
    let actions: Vec<&str> = history.iter().map(|p| p.action.as_str()).collect();
    let expected = [
        "Usunięcie: Mod jeden",
        "Instalacja: Mod dwa",
        "Instalacja: Mod jeden",
    ];
    assert_eq!(actions, expected);
    assert_eq!(history[0].enabled(), ["Mod dwa", "Mod jeden"]);

    // Stan sprzed instalacji drugiego moda, razem ze zmianami gracza.
    engine.restore(history[1].id).unwrap();
    assert_eq!(fx.read("a.dat"), "1 po zmianie gracza");
    assert_eq!(fx.read("nowy/b.dat"), "1");
    // Powrót też da się cofnąć.
    let last = engine.history()[0].id;
    engine.restore(last).unwrap();
    assert_eq!(fx.read("a.dat"), "2");
    // Najstarszy stan to gra bez modów.
    engine.restore(history[2].id).unwrap();
    assert_eq!(fx.read("a.dat"), "oryginał");
    assert!(engine.state().mods.is_empty() && !fx.game().join("nowy").exists());

    assert!(engine.disk_usage().history > 0);
    engine.clear_history();
    assert!(engine.history().is_empty());
    assert_eq!(engine.disk_usage().history, 0);
    assert!(engine.status().unwrap().is_empty());
}

#[test]
fn undo_keeps_files_updated_by_the_game() {
    let fx = Fixture::new("gta4");
    write(&fx.game().join("a.dat"), "stara gra");
    let mut engine = fx.engine();
    fx.install(&mut engine, "m", "", &[("a.dat", "mod")]);
    engine.uninstall("m").unwrap();
    write(&fx.game().join("a.dat"), "nowa gra");
    let before = engine.history()[0].id;
    engine.restore(before).unwrap();
    assert_eq!(fx.read("a.dat"), "mod");
    engine.set_enabled(false).unwrap();
    assert_eq!(fx.read("a.dat"), "nowa gra");
}

#[test]
fn only_recent_changes_are_kept() {
    let fx = Fixture::new("gta4");
    let mut engine = fx.engine();
    fx.install(&mut engine, "m", "", &[("a.dat", "mod")]);
    for _ in 0..10 {
        engine.set_mod_enabled("m", false).unwrap();
        engine.set_mod_enabled("m", true).unwrap();
    }
    let history = engine.history();
    assert_eq!(history.len(), 12);
    assert_eq!(history[0].action, "Włączenie: Mod m");
    assert_eq!(history[0].id, 21);
}

#[test]
fn hunt_finds_the_broken_mod() {
    for guilty in ["a", "b", "c", "d", "e"] {
        let fx = Fixture::new("gta4");
        let mut engine = fx.engine();
        for id in ["a", "b", "c", "d", "e"] {
            // Mod „e” nie działa bez „a”.
            let extra = match id {
                "e" => "[[requires]]\nid = \"a\"\n",
                _ => "",
            };
            fx.install(&mut engine, id, extra, &[(&format!("{id}.dat"), "x")]);
        }
        engine.start_hunt().unwrap();
        let mut rounds = 0;
        let found = loop {
            rounds += 1;
            assert!(rounds < 6);
            let works = !fx.game().join(format!("{guilty}.dat")).exists();
            if let Verdict::Found(found) = engine.answer_hunt(works).unwrap() {
                break found;
            }
        };
        assert_eq!(found, [guilty]);
        let state = engine.state();
        assert!(state.hunt.is_none() && !state.mods[guilty].enabled);
        let off = state.mods.values().filter(|m| !m.enabled).count();
        assert_eq!(off, if guilty == "a" { 2 } else { 1 }, "{guilty}");
    }
}

#[test]
fn stopped_hunt_brings_mods_back() {
    let fx = Fixture::new("gta4");
    let mut engine = fx.engine();
    fx.install(&mut engine, "a", "", &[("a.dat", "x")]);
    assert!(engine.start_hunt().is_err(), "jeden mod to za mało");
    fx.install(&mut engine, "b", "", &[("b.dat", "x")]);
    fx.install(&mut engine, "c", "", &[("c.dat", "x")]);
    engine.set_mod_enabled("c", false).unwrap();
    engine.start_hunt().unwrap();
    drop(engine);
    let mut engine = fx.engine();
    assert!(
        engine.state().hunt.is_some(),
        "przetrwa zamknięcie programu"
    );
    engine.stop_hunt().unwrap();
    let mods = &engine.state().mods;
    let enabled = ["a", "b", "c"].map(|id| mods[id].enabled);
    assert_eq!(enabled, [true, true, false]);
}

#[test]
fn settings_are_edited_in_place_and_can_be_undone() {
    let fx = Fixture::new("gta4");
    let mut engine = fx.engine();
    let files = [
        ("Trener.asi", "kod"),
        ("Trener/Klawisze.ini", "[Menu]\nOpen=F8\n"),
    ];
    fx.install(&mut engine, "t", "", &files);
    // Ten plik mod założył sam, już w grze.
    write(&fx.game().join("Trener.ini"), "Jezyk=en\n");
    write(&fx.game().join("obcy.ini"), "x=1\n");
    let found = engine.config_files();
    let names: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, ["Trener.ini", "Trener/Klawisze.ini"]);
    let keys = path("Trener/Klawisze.ini");
    let mut document = engine.read_config(&keys).unwrap();
    let line = document.entries()[0].line;
    document.set(line, "F10");
    engine.save_config(&keys, &document).unwrap();
    assert_eq!(fx.read("Trener/Klawisze.ini"), "[Menu]\nOpen=F10\n");
    assert!(engine.status().unwrap().is_empty());
    assert!(engine.read_config(&path("obcy.ini")).is_err());

    engine.set_mod_enabled("t", false).unwrap();
    engine.set_mod_enabled("t", true).unwrap();
    assert_eq!(fx.read("Trener/Klawisze.ini"), "[Menu]\nOpen=F10\n");
    let history = engine.history();
    let edit = history
        .iter()
        .find(|p| p.action == "Zmiana ustawień: Klawisze.ini");
    engine.restore(edit.unwrap().id).unwrap();
    assert_eq!(fx.read("Trener/Klawisze.ini"), "[Menu]\nOpen=F8\n");
}

#[test]
fn diagnosis_points_at_the_guilty_mod() {
    let fx = Fixture::new("gta4");
    let mut engine = fx.engine();
    fx.install(&mut engine, "zly", "", &[("Trener.asi", "kod")]);
    fx.install(&mut engine, "dobry", "", &[("Inny.asi", "kod")]);
    let titles = |engine: &Engine, crashes: &[Crash]| -> Vec<(String, Fix)> {
        let found = engine.diagnose(crashes).unwrap();
        found.into_iter().map(|f| (f.title, f.fix)).collect()
    };
    let missing = "Brakuje programów, których wymagają mody".to_owned();
    assert_eq!(titles(&engine, &[]), [(missing, Fix::Addons)]);

    write(
        &fx.game().join("asi.log"),
        "Loaded Inny.asi\nFailed to load TRENER.ASI: 193\n",
    );
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let crash = Crash {
        at: now.unwrap().as_secs(),
        program: "gtaiv.exe".into(),
        module: "trener.asi".into(),
        module_path: "D:\\Trener.asi".into(),
        code: "c0000005".into(),
    };
    let other = Crash {
        program: "inny.exe".into(),
        ..crash.clone()
    };
    let old = Crash {
        at: 1,
        module: "Inny.asi".into(),
        ..crash.clone()
    };
    let found = titles(&engine, &[crash, other, old]);
    let blamed = Fix::Disable("zly".into());
    assert!(found.contains(&("Grę zamyka mod Mod zly".into(), blamed.clone())));
    assert!(found.contains(&("Mod zly zgłasza błędy".into(), blamed)));
    assert!(found.iter().all(|(title, _)| !title.contains("dobry")));

    // Aktualizacja gry po instalacji modów.
    assert!(!engine.game_changed());
    write(&fx.game().join("GTAIV.exe"), "2");
    assert!(engine.game_changed());
    assert_eq!(engine.fragile_mods(), ["Mod dobry", "Mod zly"]);
    assert!(
        titles(&engine, &[])
            .iter()
            .any(|(_, fix)| *fix == Fix::AcceptUpdate)
    );
    engine.accept_game().unwrap();
    assert!(!engine.game_changed());
}

#[test]
fn plugins_are_listed_for_the_game() {
    let fx = Fixture::new("skyrim-se");
    let list = fx
        .dir
        .path()
        .join("lokalne/Skyrim Special Edition/plugins.txt");
    write(&list, "# lista\r\n*Reczna.esp\r\nMiecz.esp\r\n");
    let text = || fs::read_to_string(&list).unwrap();
    let mut engine = fx.engine();
    fx.install(
        &mut engine,
        "dom",
        "",
        &[("Data/Dom.esp", "x"), ("Data/Dom.bsa", "x")],
    );
    fx.install(&mut engine, "miecz", "", &[("Data/Miecz.esp", "x")]);
    assert_eq!(
        text(),
        "# lista\r\n*Reczna.esp\r\nMiecz.esp\r\n*Dom.esp\r\n"
    );
    assert_eq!(engine.inactive_plugins(), ["Miecz.esp"], "wyłączona w grze");
    engine.set_mod_enabled("dom", false).unwrap();
    assert!(!text().contains("Dom.esp"));
    engine.set_mod_enabled("dom", true).unwrap();
    engine.uninstall("miecz").unwrap();
    assert_eq!(text(), "# lista\r\n*Reczna.esp\r\n*Dom.esp\r\n");
}

#[test]
fn plugin_lists_follow_the_format_of_the_game() {
    let fx = Fixture::new("fallout-nv");
    let list = fx.dir.path().join("lokalne/FalloutNV/plugins.txt");
    // Nazwa w starym kodowaniu nie jest poprawnym UTF-8 i musi przetrwać.
    fs::create_dir_all(list.parent().unwrap()).unwrap();
    fs::write(&list, b"FalloutNV.esm\r\nMi\xeacz.esp\r\n").unwrap();
    let mut engine = fx.engine();
    fx.install(&mut engine, "dom", "", &[("Data/Dom.esp", "x")]);
    let expected = b"FalloutNV.esm\r\nMi\xeacz.esp\r\nDom.esp\r\n";
    assert_eq!(fs::read(&list).unwrap(), expected);
    assert!(engine.inactive_plugins().is_empty());
    engine.uninstall("dom").unwrap();
    assert_eq!(fs::read(&list).unwrap(), &expected[..expected.len() - 9]);
}

#[test]
fn witcher_menus_are_added_to_both_lists() {
    let fx = Fixture::new("witcher3");
    let dir = "bin/config/r4game/user_config_matrix/pc";
    let menu = format!("{dir}/mapa.xml");
    let mut engine = fx.engine();
    // Starsza gra nie ma tych list, więc ich nie tworzymy.
    fx.install(&mut engine, "mapa", "", &[(&menu, "x")]);
    let lists = ["dx11", "dx12"].map(|dx| format!("{dir}/{dx}filelist.txt"));
    assert!(lists.iter().all(|list| !fx.game().join(list).exists()));
    assert!(engine.inactive_plugins().is_empty());
    engine.uninstall("mapa").unwrap();

    for list in &lists {
        write(&fx.game().join(list), "audio.xml;\r\n");
    }
    fx.install(&mut engine, "mapa", "", &[(&menu, "x")]);
    for list in &lists {
        assert_eq!(fx.read(list), "audio.xml;\r\nmapa.xml;\r\n");
    }
    engine.set_mod_enabled("mapa", false).unwrap();
    for list in &lists {
        assert_eq!(fx.read(list), "audio.xml;\r\n");
    }
}

#[test]
fn game_settings_needed_by_mods_are_set() {
    let fx = Fixture::new("starfield");
    let ini = fx
        .dir
        .path()
        .join("dokumenty/My Games/Starfield/StarfieldCustom.ini");
    let mine = "[Display]\r\nfGamma=1.1\r\n[archive]\r\nbinvalidateolderfiles = 0\r\n\r\n[Inne]\r\nbInvalidateOlderFiles=7\r\n";
    write(&ini, mine);
    let mut engine = fx.engine();
    fx.install(&mut engine, "poza", "", &[("inne/a.txt", "x")]);
    assert_eq!(fs::read_to_string(&ini).unwrap(), mine);
    fx.install(&mut engine, "dom", "", &[("Data/textures/a.dds", "x")]);
    let expected = "[Display]\r\nfGamma=1.1\r\n[archive]\r\nsResourceDataDirsFinal=\r\n\
                    bInvalidateOlderFiles=1\r\n\r\n[Inne]\r\nbInvalidateOlderFiles=7\r\n";
    assert_eq!(fs::read_to_string(&ini).unwrap(), expected);
    engine.set_mod_enabled("dom", false).unwrap();
    engine.set_mod_enabled("dom", true).unwrap();
    assert_eq!(fs::read_to_string(&ini).unwrap(), expected);

    // Plik, który tworzy sama gra, musi już istnieć.
    let fx = Fixture::new("fallout-nv");
    let mut engine = fx.engine();
    fx.install(&mut engine, "dom", "", &[("Data/textures/a.dds", "x")]);
    assert!(!fx.dir.path().join("dokumenty").exists());

    let fx = Fixture::new("re4");
    let mut engine = fx.engine();
    fx.install(&mut engine, "stroj", "", &[("natives/stm/a.tex", "x")]);
    assert_eq!(
        fx.read("re2_fw_config.txt"),
        "LooseFileLoader_Enabled=true\r\n"
    );
    engine.uninstall("stroj").unwrap();
    assert!(!fx.game().join("re2_fw_config.txt").exists());
}

#[test]
fn smapi_is_unpacked_from_the_inner_archive() {
    let fx = Fixture::new("stardew");
    write(&fx.game().join("Stardew Valley.deps.json"), "v1");
    let smapi = fx.profile.addon("dodatek.smapi").unwrap().clone();
    let inner = [
        "StardewModdingAPI.exe",
        "StardewModdingAPI.dll",
        "StardewModdingAPI.runtimeconfig.json",
        "steam_appid.txt",
        "smapi-internal/a.dll",
        "Mods/ConsoleCommands/manifest.json",
    ];
    let mut bytes = std::io::Cursor::new(Vec::new());
    zip_into(&mut bytes, &inner.map(|name| (name, b"x".as_slice())));
    let outer = fx.dir.path().join("SMAPI.zip");
    let name = "SMAPI 4/internal/windows/install.dat";
    zip_into(
        fs::File::create(&outer).unwrap(),
        &[("SMAPI 4/install.bat", b"x"), (name, bytes.get_ref())],
    );
    assert!(addon::is_inside(&outer, &smapi, Some(64)));

    let version = addon::version_of("4.5.2");
    let mut package = addon::package(&outer, &smapi, version, &fx.profile, &fx.game()).unwrap();
    let mut engine = fx.engine();
    engine.install(&mut package, OVERWRITE).unwrap();
    for file in inner {
        assert_eq!(fx.read(file), "x", "{file}");
    }
    let copy = "StardewModdingAPI.deps.json";
    assert_eq!(fx.read(copy), "v1");
    // Po aktualizacji gry naprawa odświeża kopię.
    write(&fx.game().join("Stardew Valley.deps.json"), "v2");
    engine.repair().unwrap();
    assert_eq!(fx.read(copy), "v2");
    engine.uninstall("dodatek.smapi").unwrap();
    assert!(!fx.game().join(copy).exists());
}

fn zip_into<W: std::io::Write + std::io::Seek>(target: W, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(target);
    for (name, content) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut zip, content).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn witcher_keys_are_added_and_taken_back() {
    let fx = Fixture::new("witcher3");
    let keys = "mods/modMCME/MCME.input.settings";
    let mod_file = "\u{feff}[SCMMenuBase]\r\nIK_W=(Action=SCMUp)\r\nIK_Up=(Action=SCMUp)\r\n\r\n\
                    [Exploration]\r\nIK_Z=(Action=OpenMCMMenu)\r\nIK_X=(Action=Jump)\r\n\
                    IK_Pad_RightThumb=(Action=OpenMCMMenu,State=Duration,IdleTime=0.8)\r\n\
                    Version=1\r\n";
    let input = fx.dir.path().join("dokumenty/The Witcher 3/input.settings");
    let text = || fs::read_to_string(&input).unwrap();
    let mut engine = fx.engine();
    // Bez pliku gry niczego nie tworzymy.
    fx.install(&mut engine, "mcme", "", &[(keys, mod_file)]);
    assert!(!input.exists());

    let vanilla = "[Death]\r\n\r\n[Exploration]\r\nIK_Space=(Action=Jump)\r\n\
                   IK_Z=(Action=CameraLock)\r\n\r\n[TutorialPopup]\r\n\r\n";
    write(&input, vanilla);
    engine.sync_bindings().unwrap();
    let modded = text();
    assert_eq!(
        modded,
        "[Death]\r\n\r\n[Exploration]\r\nIK_Space=(Action=Jump)\r\nIK_Z=(Action=CameraLock)\r\n\
         IK_Z=(Action=OpenMCMMenu)\r\n\
         IK_Pad_RightThumb=(Action=OpenMCMMenu,State=Duration,IdleTime=0.8)\r\n\r\n\
         [TutorialPopup]\r\n\r\n[SCMMenuBase]\r\nIK_W=(Action=SCMUp)\r\nIK_Up=(Action=SCMUp)\r\n"
    );
    engine.sync_bindings().unwrap();
    assert_eq!(text(), modded, "powtórka niczego nie zmienia");

    // Klawisz wybrany przez gracza zostaje, a po wyłączeniu moda sterowanie wraca do oryginału.
    let custom = modded.replace("IK_Z=(Action=OpenMCMMenu)", "IK_F9=(Action=OpenMCMMenu)");
    write(&input, &custom);
    engine.sync_bindings().unwrap();
    assert_eq!(text(), custom);
    engine.set_enabled(false).unwrap();
    assert_eq!(text(), vanilla);
    engine.set_enabled(true).unwrap();
    assert_eq!(text(), modded);

    // Gra mogła zapisać ustawienia bez klawiszy moda.
    write(&input, vanilla);
    engine.sync_bindings().unwrap();
    assert_eq!(text(), modded);
    engine.uninstall("mcme").unwrap();
    assert_eq!(text(), vanilla);
    assert!(!fx.game().join(".modnet/klawisze.json").exists());
}

#[test]
fn integrated_mods_disappear_with_the_mods() {
    let fx = Fixture::new("astroneer");
    let mut engine = fx.engine();
    let dir = "Astro/Content/Paks/LogicMods";
    let file = format!("{dir}/000-Mod-1.0.0_P.pak");
    let joined = fx.game().join(dir).join("999-AstroModIntegrator_P.pak");
    fx.install(&mut engine, "a", "", &[(file.as_str(), "1")]);
    write(&joined, "złączone");
    fx.install(&mut engine, "b", "", &[("Astro/b.txt", "1")]);
    assert!(
        joined.exists(),
        "działa jeszcze mod, który z niego korzysta"
    );
    engine.set_enabled(false).unwrap();
    assert!(!joined.exists());
}

#[test]
#[cfg(windows)]
fn frosty_gets_the_list_of_mods() {
    let fx = Fixture::new("nfs-unbound");
    let config = fx.dir.path().join("lokalne/Frosty/manager_config.json");
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap()
    };
    let pack = || read()["Games"]["NeedForSpeedUnbound"]["Packs"]["NotVanilla"].clone();
    let name = |file: &str| format!("FrostyModManager/Mods/NeedForSpeedUnbound/{file}");
    let mut engine = fx.engine();
    fx.install(&mut engine, "inny", "", &[("a.txt", "1")]);
    assert!(!config.exists(), "bez modów do Frosty nie ruszamy ustawień");

    fx.install(&mut engine, "b", "", &[(name("B.fbmod").as_str(), "1")]);
    fx.install(&mut engine, "a", "", &[(name("a.fbmod").as_str(), "1")]);
    assert_eq!(pack(), "B.fbmod:True|a.fbmod:True");
    let path = read()["Games"]["NeedForSpeedUnbound"]["GamePath"].clone();
    assert_eq!(Path::new(path.as_str().unwrap()), engine.root());

    // Gracz ma też inną grę, własny zestaw i wyłączył jeden mod we Frosty.
    let mut own = read();
    own["Games"]["bf4"] =
        serde_json::json!({"GamePath": "C:\\bf4", "Packs": {"Default": "x.fbmod:True"}});
    own["Games"]["NeedForSpeedUnbound"]["Packs"]["NotVanilla"] =
        "a.fbmod:False|B.fbmod:True".into();
    own["Games"]["NeedForSpeedUnbound"]["Packs"]["Moje"] = "B.fbmod:True".into();
    write(&config, &own.to_string());
    fx.install(&mut engine, "c", "", &[(name("c.fbmod").as_str(), "1")]);
    assert_eq!(pack(), "a.fbmod:False|B.fbmod:True|c.fbmod:True");
    engine.set_enabled(false).unwrap();
    let mut expected = own.clone();
    let packs = &mut expected["Games"]["NeedForSpeedUnbound"]["Packs"];
    packs.as_object_mut().unwrap().remove("NotVanilla");
    assert_eq!(read(), expected);

    // Uszkodzonych ustawień nie nadpisujemy.
    write(&config, "{zepsute");
    engine.set_enabled(true).unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), "{zepsute");
}
