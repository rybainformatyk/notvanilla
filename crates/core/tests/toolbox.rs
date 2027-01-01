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

const MERGED: &str = "mods/mod0000_NotVanilla/content/scripts/game/player.ws";
const VANILLA: &str = "content/content0/scripts/game/player.ws";

fn script(changes: &[(usize, &str)]) -> String {
    let line = |n: usize| {
        let changed = changes.iter().find(|(at, _)| *at == n);
        changed.map_or(format!("linia {n}"), |(_, text)| (*text).to_owned())
    };
    (0..20).map(|n| line(n) + "\r\n").collect()
}

fn script_mod(name: &str) -> String {
    format!("mods/{name}/content/scripts/game/player.ws")
}

#[test]
fn witcher_scripts_of_several_mods_are_merged() {
    let fx = Fixture::new("witcher3");
    write(&fx.game().join(VANILLA), &script(&[]));
    let mut engine = fx.engine();
    fx.install(
        &mut engine,
        "a",
        "",
        &[(&script_mod("modA"), &script(&[(2, "A")]))],
    );
    assert_eq!(fx.read(MERGED), "", "jeden mod nie potrzebuje łączenia");
    // Edytory zmieniają końce linii, a gra szuka plików bez względu na wielkość liter.
    let second = script(&[(9, "B")]).replace("\r\n", "  \n");
    fx.install(
        &mut engine,
        "b",
        "",
        &[("mods/modB/content/scripts/Game/Player.ws", &second)],
    );
    assert_eq!(fx.read(MERGED), script(&[(2, "A"), (9, "B")]));
    assert_eq!(engine.script_merges().merged, ["game/player.ws"]);

    // Mod dodany ręcznie też bierze udział, a ten w konflikcie zostaje pominięty i zgłoszony.
    write(&fx.game().join(script_mod("modC")), &script(&[(15, "C")]));
    write(&fx.game().join(script_mod("modD")), &script(&[(3, "D")]));
    engine.refresh().unwrap();
    assert_eq!(fx.read(MERGED), script(&[(2, "A"), (9, "B"), (15, "C")]));
    let conflicts = engine.script_merges().conflicts;
    assert_eq!(
        (conflicts[0].winner.as_str(), &conflicts[0].lost[..]),
        ("modA", &["modD".to_owned()][..])
    );
    let found = engine.diagnose(&[]).unwrap();
    assert!(
        found
            .iter()
            .any(|f| f.title.starts_with("Skrypty") && f.details[0].contains("modD"))
    );

    // Własna poprawka w połączonym pliku zostaje, dopóki mody są te same, a potem jest odkładana.
    write(&fx.game().join(MERGED), "poprawka");
    engine.refresh().unwrap();
    assert_eq!(fx.read(MERGED), "poprawka");
    engine.set_mod_enabled("b", false).unwrap();
    assert_eq!(fx.read(MERGED), script(&[(2, "A"), (15, "C")]));
    let saved = fs::read_dir(fx.game().join(".modnet/saved"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read_to_string(saved.path().join("game/player.ws")).unwrap(),
        "poprawka"
    );

    // Po aktualizacji gry łączymy od nowa.
    write(&fx.game().join(VANILLA), &script(&[(18, "nowa gra")]));
    engine.refresh().unwrap();
    assert!(
        !fx.read(MERGED).contains("nowa gra"),
        "stare mody cofają zmiany gry same"
    );

    engine.set_enabled(false).unwrap();
    assert!(!fx.game().join("mods/mod0000_NotVanilla").exists());
    assert!(!fx.game().join(".modnet/skrypty.json").exists());
}

#[test]
fn witcher_scripts_respect_the_order_from_the_game() {
    let fx = Fixture::new("witcher3");
    write(&fx.game().join(VANILLA), &script(&[]));
    let order = fx.dir.path().join("dokumenty/The Witcher 3/mods.settings");
    let listed = "[modB]\r\nEnabled=1\r\nPriority=1\r\n[modC]\r\nEnabled=0\r\nPriority=0\r\n";
    write(&order, listed);
    write(&fx.game().join(script_mod("modC")), &script(&[(15, "C")]));
    let mut engine = fx.engine();
    fx.install(
        &mut engine,
        "a",
        "",
        &[(&script_mod("modA"), &script(&[(2, "A"), (6, "x")]))],
    );
    fx.install(
        &mut engine,
        "b",
        "",
        &[(&script_mod("modB"), &script(&[(2, "B")]))],
    );
    // Mod B jest w grze ważniejszy, a C wyłączony, więc nie ma czego łączyć.
    let merges = engine.script_merges();
    assert_eq!(merges.conflicts[0].winner, "modB");
    assert!(merges.merged.is_empty());
    assert_eq!(fs::read_to_string(&order).unwrap(), listed);

    write(&fx.game().join(script_mod("modE")), &script(&[(15, "E")]));
    engine.refresh().unwrap();
    assert_eq!(fx.read(MERGED), script(&[(2, "B"), (15, "E")]));
    let ours = "[mod0000_NotVanilla]\r\nEnabled=1\r\nToken=0\r\nPriority=0\r\n";
    assert_eq!(
        fs::read_to_string(&order).unwrap(),
        format!("{listed}{ours}")
    );

    // Skrypt połączony programem Script Merger zostawiamy w spokoju.
    write(
        &fx.game().join(script_mod("mod0000_MergedFiles")),
        "ręcznie",
    );
    engine.refresh().unwrap();
    assert_eq!(fx.read(MERGED), "");
    assert_eq!(fs::read_to_string(&order).unwrap(), listed);
}

/// Prawdziwe skrypty gry; `MODNET_W3` wskazuje jej folder, z którego tylko czytamy.
#[test]
#[ignore = "wymaga zainstalowanej gry"]
fn merges_real_witcher_scripts() {
    let game = PathBuf::from(std::env::var_os("MODNET_W3").expect("MODNET_W3"));
    let fx = Fixture::new("witcher3");
    let mut engine = fx.engine();
    let names = [
        "game/player/r4Player.ws",
        "game/player/playerWitcher.ws",
        "game/actor.ws",
    ];
    let mut mods: [Vec<(String, String)>; 3] = Default::default();
    let mut wanted = Vec::new();
    for name in names {
        let scripts = "content/content0/scripts";
        let text = fs::read_to_string(game.join(scripts).join(name)).unwrap();
        write(&fx.game().join(scripts).join(name), &text);
        let lines: Vec<&str> = text.lines().collect();
        // Co setna linia dostaje dopisek, na zmianę od trzech modów.
        let edited = |which: &dyn Fn(usize) -> bool| -> String {
            let lines = lines.iter().enumerate().map(|(at, line)| {
                let extra = if at % 100 == 50 && which(at / 100) {
                    " // mod"
                } else {
                    ""
                };
                format!("{}{extra}\r\n", line.trim_end())
            });
            lines.collect()
        };
        wanted.push(edited(&|_| true));
        for (number, files) in mods.iter_mut().enumerate() {
            let path = format!("mods/mod{number}/content/scripts/{name}");
            files.push((path, edited(&|at| at % 3 == number)));
        }
    }
    for (number, files) in mods.iter().enumerate() {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let start = std::time::Instant::now();
        fx.install(&mut engine, &format!("m{number}"), "", &files);
        println!("mod {number}: {:?}", start.elapsed());
    }
    let merges = engine.script_merges();
    assert_eq!((merges.merged.len(), merges.conflicts.len()), (3, 0));
    for (name, wanted) in names.iter().zip(&wanted) {
        let merged = fx.read(&format!("mods/mod0000_NotVanilla/content/scripts/{name}"));
        assert!(merged == *wanted, "{name}");
        println!("{name}: linie {}", wanted.lines().count());
    }
}

const DLC_LIST: &str = "newmods/common/data/dlclist.xml";
const CAR: &str = "update/x64/dlcpacks/Auto/dlc.rpf";

#[test]
fn gta5_cars_are_added_to_the_list() {
    let fx = Fixture::new("gta5-legacy");
    for pack in ["patchday1ng", "mpheist", "mp2026_01", "pusty"] {
        write(
            &fx.game()
                .join(format!("update/x64/dlcpacks/{pack}/dlc.rpf")),
            "gra",
        );
    }
    fs::remove_file(fx.game().join("update/x64/dlcpacks/pusty/dlc.rpf")).unwrap();
    let mut engine = fx.engine();
    fx.install(&mut engine, "asi", "", &[("scripts/a.dll", "x")]);
    assert!(!fx.game().join("newmods").exists());
    fx.install(&mut engine, "auto", "", &[(CAR, "auto")]);
    let packs = |text: &str| -> Vec<String> {
        let items = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("<Item>dlcpacks:/"));
        items
            .map(|l| l.trim_end_matches("/</Item>").to_owned())
            .collect()
    };
    let list = fx.read(DLC_LIST);
    assert_eq!(
        packs(&list),
        ["mpheist", "patchday1ng", "mp2026_01", "Auto"]
    );
    assert_eq!(list.matches("platform:/dlcPacks/").count(), 10);
    assert!(
        list.trim_end()
            .ends_with("</Paths>\r\n</SMandatoryPacksData>")
    );

    // Aktualizacja gry przynosi nowy dodatek; bez niego na liście gra by się nie uruchomiła.
    write(
        &fx.game().join("update/x64/dlcpacks/mp2026_02/dlc.rpf"),
        "gra",
    );
    engine.refresh().unwrap();
    assert_eq!(packs(&fx.read(DLC_LIST)).len(), 5);

    // Podmiana dodatku gry nie zmienia listy, a po wyłączeniu modów wraca oryginalna.
    engine.set_mod_enabled("auto", false).unwrap();
    assert!(!fx.game().join("newmods").exists());
    assert!(!fx.game().join(".modnet/dodatki.json").exists());
    fx.install(
        &mut engine,
        "podmiana",
        "",
        &[("update/x64/dlcpacks/mpheist/dlc.rpf", "mod")],
    );
    assert!(!fx.game().join("newmods").exists());
}

#[test]
fn gta5_list_made_by_the_player_is_only_extended() {
    let fx = Fixture::new("gta5-enhanced");
    let own = "<SMandatoryPacksData>\r\n\t<Paths>\r\n\t\t<Item>dlcpacks:\\moje\\</Item>\r\n\
               \t</Paths>\r\n</SMandatoryPacksData>\r\n";
    write(&fx.game().join(DLC_LIST), own);
    let mut engine = fx.engine();
    fx.install(&mut engine, "auto", "", &[(CAR, "auto")]);
    let entry = "\t\t<Item>dlcpacks:/Auto/</Item>\r\n\t</Paths>";
    let extended = own.replace("\t</Paths>", entry);
    assert_eq!(fx.read(DLC_LIST), extended);
    engine.refresh().unwrap();
    assert_eq!(fx.read(DLC_LIST), extended);
    engine.uninstall("auto").unwrap();
    assert_eq!(fx.read(DLC_LIST), own);
    assert!(!fx.game().join(".modnet/dodatki.json").exists());

    // Nasza lista poprawiona przez gracza też jest już jego, ale swój wpis z niej usuniemy.
    fs::remove_file(fx.game().join(DLC_LIST)).unwrap();
    fx.install(&mut engine, "auto", "", &[(CAR, "auto")]);
    let edited = fx
        .read(DLC_LIST)
        .replace("\t</Paths>", "\t\t<Item>dlcpacks:/x/</Item>\r\n\t</Paths>");
    write(&fx.game().join(DLC_LIST), &edited);
    engine.uninstall("auto").unwrap();
    let left = fx.read(DLC_LIST);
    assert!(left.contains("dlcpacks:/x/") && !left.contains("Auto"));
}

#[test]
fn warns_about_programs_that_exclude_each_other() {
    let fx = Fixture::new("gta5-legacy");
    let mut engine = fx.engine();
    fx.install(
        &mut engine,
        "dodatek.rageopenv",
        "",
        &[("RageOpenV.asi", "x")],
    );
    let warned = |engine: &Engine| {
        let found = engine.diagnose(&[]).unwrap();
        found
            .iter()
            .any(|f| f.title == "RageOpenV nie działa razem z OpenIV.asi")
    };
    assert!(!warned(&engine));
    write(&fx.game().join("OpenIV.asi"), "x");
    assert!(warned(&engine));
}

#[test]
fn last_of_us_mods_leave_the_game_archives_alone() {
    let fx = Fixture::new("tlou1");
    let archive = fx.game().join("build/pc/main/bin.psarc");
    write(&archive, "oryginał");
    let mut engine = fx.engine();
    let file = "Mods/Loose Files/a/bin/dc1/a.bin";
    // Cudza biblioteka o tej samej nazwie nie zastępuje loadera modów.
    fx.install(&mut engine, "menu", "", &[("winmm.dll", "menu")]);
    fx.install(&mut engine, "a", "", &[(file, "1")]);
    assert_eq!(
        engine.missing_for_installed(),
        ["dodatek.endure-and-survive"]
    );
    engine.uninstall("menu").unwrap();

    let source = fx.dir.path().join("loader");
    let folder = "Mods/Endure and Survive - Universal Mod Loader";
    write(&source.join("endure_and_survive.asi"), "loader");
    write(&source.join("winmm.dll"), "asi");
    write(
        &source.join(folder).join("Ultimate ASI Loader licence.txt"),
        "MIT",
    );
    let loader = fx.profile.addon("dodatek.endure-and-survive").unwrap();
    assert!(!loader.matches_asset("Endure.and.Survive.-.Universal.Mod.Loader.v2.0.0.Part.II.zip"));
    let version = addon::version_of("v2.0.0");
    let mut package = addon::package(&source, loader, version, &fx.profile, &fx.game()).unwrap();
    engine.install(&mut package, OVERWRITE).unwrap();
    assert!(engine.missing_for_installed().is_empty());
    assert_eq!(fx.read("winmm.dll"), "asi");

    engine.set_enabled(false).unwrap();
    assert!(!fx.game().join("winmm.dll").exists());
    assert!(!fx.game().join(file).exists());
    assert_eq!(fs::read_to_string(&archive).unwrap(), "oryginał");
}
