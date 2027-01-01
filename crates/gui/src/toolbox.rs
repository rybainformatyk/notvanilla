//! Operacje zakładki Narzędzia, wykonywane poza wątkiem okna.

use std::path::{Path, PathBuf};
use std::process::Command;

use modnet_catalog::{Entry, nexus::ID_PREFIX};
use modnet_core::addon::is_addon;
use modnet_core::config::ConfigFile;
use modnet_core::diagnose::{Finding, system_crashes};
use modnet_core::disk::{DiskUsage, dir_size};
use modnet_core::hunt::Verdict;
use modnet_core::ini::Document;
use modnet_core::places::Places;
use modnet_core::saves::{Backup, Saves};
use modnet_core::state::State;
use modnet_core::{Engine, Error, RelPath, Result};
use modnet_net::{ModList, ModRef};

use crate::jobs::{Game, Outcome, Tools, UpdateSources, view};

/// Dane pokazywane w narzędziu, odczytane w tle.
pub enum Data {
    Findings(Vec<Finding>),
    Disk(Box<Usage>),
    Config(ConfigFile, Document),
    /// Foldery z zapisami i kopie; `None`, gdy nie wiemy, gdzie gra trzyma zapisy.
    Saves(Option<(Vec<PathBuf>, Vec<Backup>)>),
}

pub struct Usage {
    pub game: DiskUsage,
    pub thumbnails: u64,
    pub shared: u64,
    pub saves: u64,
}

fn changed(engine: &Engine, message: String, details: Vec<String>) -> Outcome {
    Outcome::Changed {
        view: view(engine),
        message,
        details,
    }
}

// ---- cofanie ----

pub fn restore(game: &Game, id: u64) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    let action = engine.history().into_iter().find(|p| p.id == id);
    engine.restore(id)?;
    let action = action.map(|point| point.action).unwrap_or_default();
    Ok(changed(&engine, format!("Cofnięto: {action}"), Vec::new()))
}

// ---- szukanie winnego ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuntStep {
    Start,
    Works,
    Broken,
    Stop,
}

pub fn hunt(game: &Game, step: HuntStep) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    let verdict = match step {
        HuntStep::Start => engine.start_hunt().map(|()| Verdict::Next)?,
        HuntStep::Works => engine.answer_hunt(true)?,
        HuntStep::Broken => engine.answer_hunt(false)?,
        HuntStep::Stop => {
            engine.stop_hunt()?;
            return Ok(changed(
                &engine,
                "Wszystkie mody wróciły.".into(),
                Vec::new(),
            ));
        }
    };
    Ok(match verdict {
        Verdict::Next => changed(
            &engine,
            "Włączono część modów. Uruchom grę i sprawdź, czy działa.".into(),
            Vec::new(),
        ),
        Verdict::Found(ids) => {
            let mods = &engine.state().mods;
            let names: Vec<&str> = ids
                .iter()
                .filter_map(|id| Some(mods.get(id)?.name.as_str()))
                .collect();
            let message = format!("Najpewniej winny jest: {}", names.join(", "));
            let details = vec![
                "Ten mod jest teraz wyłączony, a pozostałe znowu działają.".to_owned(),
                "Jeśli gra nadal się psuje, problem leży poza modami.".to_owned(),
            ];
            changed(&engine, message, details)
        }
    })
}

// ---- diagnoza ----

pub fn diagnose(game: &Game, tools: &Tools) -> Result<Outcome> {
    let crashes = if tools.system {
        system_crashes()
    } else {
        Vec::new()
    };
    let findings = Engine::open(&game.root, &game.profile)?.diagnose(&crashes)?;
    Ok(Outcome::Tool(Data::Findings(findings)))
}

pub fn accept_update(game: &Game) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    engine.accept_game()?;
    let message = "Zapamiętano, że mody działają z tą wersją gry.";
    Ok(changed(&engine, message.into(), Vec::new()))
}

// ---- ustawienia modów ----

pub fn read_config(game: &Game, file: ConfigFile) -> Result<Outcome> {
    let engine = Engine::open(&game.root, &game.profile)?;
    let document = engine.read_config(&file.path)?;
    Ok(Outcome::Tool(Data::Config(file, document)))
}

pub fn save_config(game: &Game, path: &RelPath, document: &Document) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    engine.save_config(path, document)?;
    let message = format!("Zapisano ustawienia: {}", path.file_name());
    Ok(changed(&engine, message, Vec::new()))
}

// ---- zapisy gry ----

pub fn saves(game: &Game, tools: &Tools) -> Option<Saves> {
    let dir = tools.saves.as_ref()?.join(&game.profile.id);
    let places = Places::system(&game.root, game.profile.steam_app_id);
    Saves::new(&game.profile, &game.root, &places, dir)
}

pub fn list_saves(game: &Game, tools: &Tools) -> Outcome {
    let saves = saves(game, tools);
    Outcome::Tool(Data::Saves(saves.map(|s| (s.folders(), s.list()))))
}

fn known_saves(game: &Game, tools: &Tools) -> Result<Saves> {
    let unknown = || Error::State("nie wiadomo, gdzie ta gra trzyma zapisy".into());
    saves(game, tools).ok_or_else(unknown)
}

pub fn backup_saves(game: &Game, tools: &Tools) -> Result<Outcome> {
    let made = known_saves(game, tools)?.backup()?;
    Ok(Outcome::Finished(if made.is_some() {
        "Zrobiono kopię zapisów gry.".into()
    } else {
        "Od ostatniej kopii zapisy się nie zmieniły.".into()
    }))
}

pub fn restore_saves(game: &Game, tools: &Tools, backup: &Backup) -> Result<Outcome> {
    let files = known_saves(game, tools)?.restore(backup)?;
    Ok(Outcome::Finished(format!(
        "Przywrócono zapisy gry, pliki: {files}"
    )))
}

// ---- dysk ----

/// Foldery programu, które można sprzątać.
#[derive(Debug, Clone, Default)]
pub struct Folders {
    pub thumbnails: Option<PathBuf>,
    pub shared: Option<PathBuf>,
}

pub fn disk(game: &Game, tools: &Tools, folders: &Folders) -> Result<Outcome> {
    let size = |dir: Option<&Path>| dir.map_or(0, dir_size);
    let saves = tools.saves.as_ref().map(|dir| dir.join(&game.profile.id));
    Ok(Outcome::Tool(Data::Disk(Box::new(Usage {
        game: Engine::open(&game.root, &game.profile)?.disk_usage(),
        thumbnails: size(folders.thumbnails.as_deref()),
        shared: size(folders.shared.as_deref()),
        saves: size(saves.as_deref()),
    }))))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trash {
    History,
    Saved,
    Thumbnails,
}

pub fn clean(game: &Game, trash: Trash, folders: &Folders) -> Result<Outcome> {
    let mut engine = Engine::open(&game.root, &game.profile)?;
    match trash {
        Trash::History => engine.clear_history(),
        Trash::Saved => engine.clear_saved()?,
        Trash::Thumbnails => {
            if let Some(dir) = &folders.thumbnails
                && dir.is_dir()
            {
                // Miniatury to tylko kopie obrazów z internetu.
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
    Ok(changed(&engine, "Zwolniono miejsce.".into(), Vec::new()))
}

// ---- zestaw linkiem ----

/// Czy mod da się pobrać z internetu na innym komputerze.
fn is_online(id: &str, origin: Option<&String>) -> bool {
    origin.is_some() || id.starts_with("gamebanana.") || id.starts_with(ID_PREFIX)
}

/// Włączone mody do przekazania innym i nazwy tych, których nie ma w internecie.
pub fn shareable(game: &str, name: &str, state: &State) -> (ModList, Vec<String>) {
    let (mut mods, mut local) = (Vec::new(), Vec::new());
    let enabled = state.mods.iter().filter(|(_, entry)| entry.enabled);
    for (id, entry) in enabled.filter(|(id, _)| !is_addon(id)) {
        if is_online(id, entry.origin.as_ref()) {
            mods.push(ModRef {
                id: id.clone(),
                name: entry.name.clone(),
                version: Some(entry.version.to_string()),
                origin: entry.origin.clone(),
            });
        } else {
            local.push(entry.name.clone());
        }
    }
    let list = ModList {
        game: game.to_owned(),
        name: name.to_owned(),
        mods,
    };
    (list, local)
}

/// Co trzeba zrobić, żeby mieć mody z czyjegoś zestawu.
pub struct Plan {
    pub name: String,
    pub wanted: Vec<Entry>,
    pub installed: Vec<String>,
    /// Mody, których nie ma już w internecie albo nie udało się o nie zapytać.
    pub missing: Vec<String>,
}

pub fn plan(game: &Game, list: ModList, state: &State, sources: &UpdateSources) -> Plan {
    let mut plan = Plan {
        name: list.name,
        wanted: Vec::new(),
        installed: Vec::new(),
        missing: Vec::new(),
    };
    for entry in list.mods {
        if state.mods.contains_key(&entry.id) {
            plan.installed.push(entry.name);
            continue;
        }
        match sources.find(game, &entry.id, entry.origin.as_deref()) {
            Ok(Some(found)) => plan.wanted.push(found),
            Ok(None) => plan.missing.push(entry.name),
            Err(error) => plan.missing.push(format!("{}: {error}", entry.name)),
        }
    }
    plan
}

// ---- skróty ----

/// Zakłada na pulpicie skrót, który ustawia mody i uruchamia grę.
pub fn make_shortcut(game: &Game, mods: bool) -> std::result::Result<Outcome, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let label = if mods { "z modami" } else { "bez modów" };
    let name = format!("{} {label}", game.profile.name);
    create_shortcut(&program, game, mods, &name, None)?;
    Ok(Outcome::Finished(format!("Na pulpicie jest skrót: {name}")))
}

/// Argumenty, które rozumie `launch_from_args`.
fn arguments(game: &Game, mods: bool) -> [String; 6] {
    [
        "--play".into(),
        game.profile.id.clone(),
        "--mods".into(),
        if mods { "on" } else { "off" }.into(),
        "--path".into(),
        game.root.display().to_string(),
    ]
}

#[cfg(windows)]
fn create_shortcut(
    program: &Path,
    game: &Game,
    mods: bool,
    name: &str,
    dir: Option<&Path>,
) -> std::result::Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Dane idą przez zmienne środowiskowe, więc żaden znak w ścieżce nie stanie się poleceniem.
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        $dir = if ($env:MODNET_DIR) { $env:MODNET_DIR } \
        else { [Environment]::GetFolderPath('Desktop') }; \
        $file = Join-Path $dir ($env:MODNET_NAME + '.lnk'); \
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($file); \
        $link.TargetPath = $env:MODNET_PROGRAM; \
        $link.Arguments = $env:MODNET_ARGUMENTS; \
        $link.WorkingDirectory = Split-Path -Parent $env:MODNET_PROGRAM; \
        $link.IconLocation = $env:MODNET_ICON; \
        $link.Save()";
    let quoted = arguments(game, mods).map(|argument| {
        // Ukośnik przed cudzysłowem zamykającym znaczyłby co innego.
        format!("\"{}\"", argument.trim_end_matches('\\'))
    });
    let icon = game.profile.exe.iter().find_map(|e| e.find_in(&game.root));
    let icon = icon.unwrap_or_else(|| program.to_path_buf());
    let safe: String = name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\'))
        .collect();
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("MODNET_NAME", safe)
        .env("MODNET_PROGRAM", program)
        .env("MODNET_ARGUMENTS", quoted.join(" "))
        .env("MODNET_ICON", icon)
        .env_remove("MODNET_DIR")
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = dir {
        command.env("MODNET_DIR", dir);
    }
    let output = command.output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        let line = error.lines().next().unwrap_or_default();
        Err(format!("nie udało się założyć skrótu: {line}"))
    }
}

#[cfg(not(windows))]
fn create_shortcut(
    program: &Path,
    game: &Game,
    mods: bool,
    name: &str,
    dir: Option<&Path>,
) -> std::result::Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let desktop = || {
        let output = Command::new("xdg-user-dir").arg("DESKTOP").output().ok()?;
        let path = String::from_utf8(output.stdout).ok()?;
        Some(PathBuf::from(path.trim())).filter(|dir| dir.is_dir())
    };
    let dir = dir.map(Path::to_path_buf).or_else(desktop);
    let dir = dir.ok_or("nie znaleziono pulpitu")?;
    let quote = |text: &str| {
        let text = text.replace('\\', "\\\\\\\\").replace('"', "\\\\\"");
        let text = text.replace('$', "\\\\$").replace('`', "\\\\`");
        format!("\"{}\"", text.replace('%', "%%"))
    };
    let mut line = vec![quote(&program.display().to_string())];
    line.extend(arguments(game, mods).iter().map(|a| quote(a)));
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={}\nIcon=notvanilla\n",
        line.join(" ")
    );
    let file = dir.join(format!("{}.desktop", name.replace('/', " ")));
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&file, mode).map_err(|e| e.to_string())
}

/// Uruchomienie ze skrótu: ustawia mody i włącza grę bez otwierania okna.
/// `None`, gdy program ma się otworzyć normalnie.
///
/// Skrót zawsze zaczyna się od `--play`. W innym miejscu to słowo mogłoby pochodzić z linku
/// na stronie internetowej, a wtedy obcy wybierałby program do uruchomienia.
pub fn launch_from_args(
    profiles: &modnet_core::Profiles,
    arguments: &[String],
) -> Option<std::result::Result<(), String>> {
    let value = |name: &str| {
        let at = arguments.iter().position(|a| a == name)?;
        arguments.get(at + 1)
    };
    if arguments.first()? != "--play" {
        return None;
    }
    let id = value("--play")?;
    Some((|| {
        let profile = profiles.get(id).ok_or("nieznana gra w skrócie")?;
        let root = PathBuf::from(value("--path").ok_or("w skrócie brakuje folderu gry")?);
        let mods = value("--mods").map(String::as_str) != Some("off");
        let game = Game {
            profile: profile.clone(),
            root,
            manual: true,
        };
        if Engine::is_managed(&game.root) {
            let mut engine = Engine::open(&game.root, &game.profile).map_err(|e| e.to_string())?;
            engine.set_enabled(mods).map_err(|e| e.to_string())?;
        }
        game.launch()
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use modnet_core::Profiles;

    #[test]
    fn shortcut_keeps_odd_names_and_starts_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Gra; $(calc) 'x'");
        std::fs::create_dir_all(&root).unwrap();
        let game = Game {
            profile: Profiles::builtin().unwrap().get("gta4").unwrap().clone(),
            root: root.clone(),
            manual: true,
        };
        let program = std::env::current_exe().unwrap();
        create_shortcut(&program, &game, false, "Gra: bez modów", Some(dir.path())).unwrap();
        let name = if cfg!(windows) {
            "Gra bez modów.lnk"
        } else {
            "Gra: bez modów.desktop"
        };
        let bytes = std::fs::read(dir.path().join(name)).unwrap();
        if cfg!(windows) {
            // Skrót przechowuje teksty w UTF-16.
            let wide: Vec<u8> = format!("--path\" \"{}\"", root.display())
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert!(bytes.windows(wide.len()).any(|part| part == wide));
        }

        let profiles = Profiles::builtin().unwrap();
        assert!(launch_from_args(&profiles, &[]).is_none());
        let launch = arguments(&game, true);
        let link = ["--link".to_owned(), "nxm://x".to_owned()];
        assert!(launch_from_args(&profiles, &[&link[..], &launch[..]].concat()).is_none());
        let error = launch_from_args(&profiles, &launch).unwrap().unwrap_err();
        assert_eq!(error, "nie znaleziono pliku gry");
    }
}
