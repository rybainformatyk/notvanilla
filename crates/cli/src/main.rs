use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use modnet_catalog::{GitHub, install_addon};
use modnet_core::creator::{self, Details};
use modnet_core::profile::Addon;
use modnet_core::{
    Contents, Engine, GameProfile, InstallOptions, Package, Preview, Profiles, RelPath, steam,
};

/// Instalator modów do gier z pełnym cofaniem zmian.
#[derive(Parser)]
#[command(name = "nv", version)]
struct Cli {
    /// Folder z dodatkowymi profilami gier (*.toml)
    #[arg(long, global = true, env = "MODNET_PROFILES")]
    profiles: Option<PathBuf>,
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Target {
    /// Identyfikator gry, np. gta4
    #[arg(short, long, global = true)]
    game: Option<String>,
    /// Folder gry (domyślnie wykrywany przez Steam)
    #[arg(short, long, global = true)]
    path: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Pokaż obsługiwane i wykryte gry
    Games,
    /// Sprawdź paczkę bez instalowania
    Check { package: PathBuf },
    /// Zrób paczkę ze zwykłego moda z internetu (folder, ZIP, 7z lub RAR bez mod.toml)
    Create(CreateArgs),
    /// Zainstaluj albo zaktualizuj mod (folder lub archiwum z mod.toml)
    Install {
        package: PathBuf,
        /// Pozwól przykryć pliki innych modów
        #[arg(long)]
        overwrite: bool,
        /// Nie pytaj o potwierdzenie
        #[arg(short, long)]
        yes: bool,
        /// Tylko pokaż, co zostałoby zrobione
        #[arg(long)]
        dry_run: bool,
        /// Nie pobieraj brakujących dodatków, np. RED4ext
        #[arg(long)]
        no_addons: bool,
    },
    /// Zainstaluj lub zaktualizuj dodatek wymagany przez mody; bez nazwy pokaż listę
    Addon {
        id: Option<String>,
        /// Archiwum pobrane ze strony autora
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Odinstaluj mod
    Remove { id: String },
    /// Pokaż zainstalowane mody
    List,
    /// Sprawdź, czy pliki modów są na miejscu
    Status,
    /// Odtwórz brakujące pliki modów
    Repair,
    /// Wyłącz wszystkie mody i przywróć oryginalne pliki (przed grą online)
    Off {
        /// Wyłącz tylko ten mod
        id: Option<String>,
    },
    /// Włącz mody z powrotem
    On {
        /// Włącz tylko ten mod
        id: Option<String>,
    },
    /// Daj modowi pierwszeństwo przed innymi, które zmieniają te same pliki
    Raise { id: String },
    /// Zestawy modów przełączane jednym poleceniem
    Sets {
        #[command(subcommand)]
        action: Option<SetAction>,
    },
}

#[derive(Subcommand)]
enum SetAction {
    /// Zapamiętaj włączone teraz mody jako zestaw
    New { name: String },
    /// Włącz mody z zestawu, a pozostałe wyłącz
    Use { name: String },
    /// Zapisz w używanym zestawie włączone teraz mody
    Save,
    /// Zmień nazwę zestawu
    Rename { old: String, new: String },
    /// Usuń zestaw; mody zostają bez zmian
    Delete { name: String },
}

#[derive(Args)]
struct CreateArgs {
    source: PathBuf,
    /// Plik wynikowy (domyślnie ID-WERSJA.zip w bieżącym folderze)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Nazwa moda
    #[arg(long)]
    name: Option<String>,
    /// Autor moda
    #[arg(long)]
    author: Option<String>,
    /// Wersja moda, np. 1.2
    #[arg(long)]
    mod_version: Option<String>,
    /// Identyfikator moda, np. autor.nazwa
    #[arg(long)]
    id: Option<String>,
    /// Użyj tylko tego folderu z archiwum (np. jednego z wariantów)
    #[arg(long)]
    from: Option<String>,
    /// Pomiń folder z archiwum (można podać kilka razy)
    #[arg(long, value_name = "FOLDER")]
    exclude: Vec<String>,
    /// Nie zadawaj pytań, przyjmij wykryte wartości
    #[arg(short, long)]
    yes: bool,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Błąd: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let mut profiles = Profiles::builtin()?;
    if let Some(dir) = &cli.profiles {
        profiles.load_dir(dir)?;
    }
    match cli.command {
        Command::Games => list_games(&profiles),
        Command::Check { package } => check(&package, &profiles),
        Command::Create(args) => {
            let (profile, root) = select_game(&cli.target, &profiles)?;
            println!("Gra: {} ({})", profile.name, root.display());
            create(args, &profile, &root)
        }
        command => {
            let (profile, root) = select_game(&cli.target, &profiles)?;
            println!("Gra: {} ({})", profile.name, root.display());
            manage(command, &profile, &root)
        }
    }
}

fn manage(command: Command, profile: &GameProfile, root: &Path) -> Result<()> {
    // Samo zaglądanie nie powinno zakładać plików w folderze gry.
    let installs = matches!(command, Command::Install { .. } | Command::Addon { .. });
    if !installs && !Engine::is_managed(root) {
        bail!("w tej grze nie zainstalowano jeszcze żadnego moda przez NotVanilla");
    }
    let mut engine = Engine::open(root, profile)?;
    if engine.recovered() {
        println!("Poprzednia operacja została przerwana, więc wycofano jej zmiany.");
    }
    match command {
        Command::Install {
            package,
            overwrite,
            yes,
            dry_run,
            no_addons,
        } => {
            let mut package = Package::open(&package)?;
            engine.inspect(&mut package)?;
            let preview = engine.preview(&package)?;
            show_preview(&package, &preview, profile, root);
            if dry_run {
                return Ok(());
            }
            if !preview.conflicts.is_empty() && !overwrite {
                bail!("mod zmienia pliki innych modów; aby je przykryć, dodaj --overwrite");
            }
            if !yes && !confirm("Zainstalować?")? {
                bail!("anulowano");
            }
            if !no_addons {
                add_addons(&mut engine, profile, &preview.addons)?;
            }
            for id in engine.preview(&package)?.relies_on {
                package.require(&id);
            }
            let options = InstallOptions {
                allow_overwrite: overwrite,
            };
            let saved = engine.install(&mut package, options)?;
            show_saved(&saved);
            println!("Zainstalowano {}.", package.manifest().name);
            if !engine.state().enabled {
                println!("Mody są teraz wyłączone. Włączysz je poleceniem: nv on");
            }
            if let Some(warning) = &profile.online_warning {
                println!("Uwaga: {warning}");
            }
        }
        Command::Addon { id: None, .. } => show_addons(&engine, profile),
        Command::Addon { id: Some(id), file } => {
            let addon = profile
                .addon(&id)
                .with_context(|| format!("nie znam dodatku {id}; listę pokaże: nv addon"))?;
            if file.is_none() && addon.github.is_none() {
                bail!("{}", manual_hint(addon, profile));
            }
            add_addon(&mut engine, profile, addon, file.as_deref())?;
            let missing = engine.missing_for_installed();
            add_addons(&mut engine, profile, &missing)?;
        }
        Command::Sets { action } => manage_sets(&mut engine, action)?,
        Command::Remove { id } => {
            show_saved(&engine.uninstall(&id)?);
            println!("Odinstalowano {id}.");
        }
        Command::List => {
            let state = engine.state();
            println!(
                "Mody: {}",
                if state.enabled {
                    "włączone"
                } else {
                    "wyłączone"
                }
            );
            for (id, entry) in &state.mods {
                let note = if entry.enabled { "" } else { " (wyłączony)" };
                println!("  {id} {} - {}{note}", entry.version, entry.name);
            }
        }
        Command::Status => show_status(&engine)?,
        Command::Repair => println!("Naprawione pliki: {}", engine.repair()?),
        Command::Off { id: Some(id) } => {
            engine.set_mod_enabled(&id, false)?;
            println!("Wyłączono {id}. Pozostałe mody działają dalej.");
        }
        Command::On { id: Some(id) } => {
            engine.set_mod_enabled(&id, true)?;
            println!("Włączono {id}.");
            if !engine.state().enabled {
                println!("Wszystkie mody są teraz wyłączone. Włączysz je poleceniem: nv on");
            }
        }
        Command::Raise { id } => {
            engine.raise(&id)?;
            println!("Pierwszeństwo ma teraz {id}.");
        }
        Command::Off { id: None } => {
            engine.set_enabled(false)?;
            println!("Mody wyłączone, przywrócono oryginalne pliki.");
            let left = engine.unmanaged_code();
            if !left.is_empty() {
                println!("Uwaga: w folderze gry nadal jest kod spoza NotVanilla:");
                left.iter().for_each(|path| println!("  {path}"));
                println!("Przed grą online usuń go ręcznie.");
            }
        }
        Command::On { id: None } => {
            engine.set_enabled(true)?;
            println!("Mody włączone.");
        }
        Command::Games | Command::Check { .. } | Command::Create(_) => {
            unreachable!("obsłużone w run()")
        }
    }
    Ok(())
}

/// Instaluje brakujące dodatki albo włącza te, które są już w grze.
fn add_addons(engine: &mut Engine, profile: &GameProfile, missing: &[String]) -> Result<()> {
    let missing = missing.iter().filter_map(|id| profile.addon(id));
    for addon in missing {
        if engine.state().mods.contains_key(&addon.id) {
            engine.set_mod_enabled(&addon.id, true)?;
            println!("Włączono dodatek {}.", addon.name);
        } else if addon.github.is_some() {
            add_addon(engine, profile, addon, None)?;
        } else {
            bail!(
                "{}\nPotem powtórz instalację moda. Opcja --no-addons pomija dodatki.",
                manual_hint(addon, profile)
            );
        }
    }
    Ok(())
}

fn add_addon(
    engine: &mut Engine,
    profile: &GameProfile,
    addon: &Addon,
    file: Option<&Path>,
) -> Result<()> {
    if file.is_none() {
        println!("Pobieram dodatek {}...", addon.name);
    }
    let notes = install_addon(
        engine,
        profile,
        addon,
        file,
        Some(&GitHub::new()),
        &|_, _| true,
    )
    .with_context(|| format!("dodatek {}", addon.name))?;
    let version = &engine.state().mods[&addon.id].version;
    println!("Zainstalowano dodatek {} {version}.", addon.name);
    for note in notes {
        println!("Wskazówka: {note}");
    }
    Ok(())
}

fn manual_hint(addon: &Addon, profile: &GameProfile) -> String {
    format!(
        "dodatek {} można pobrać tylko ze strony autora: {}\n\
         Zainstaluj go poleceniem: nv --game {} addon {} --file POBRANE.zip",
        addon.name, addon.page, profile.id, addon.id
    )
}

fn show_addons(engine: &Engine, profile: &GameProfile) {
    if profile.addons.is_empty() {
        println!("Mody do tej gry nie potrzebują dodatków.");
    }
    for addon in &profile.addons {
        let state = match engine.state().mods.get(&addon.id) {
            Some(entry) => format!("zainstalowany {}", entry.version),
            None if addon.file.find_in(engine.root()).is_some() => {
                "w grze, spoza NotVanilla".into()
            }
            None => "brak".into(),
        };
        println!("  {:<28} {} ({state})", addon.id, addon.name);
    }
}

fn manage_sets(engine: &mut Engine, action: Option<SetAction>) -> Result<()> {
    match action {
        None => {
            let state = engine.state();
            if state.sets.is_empty() {
                println!("Nie masz zestawów. Utworzysz je poleceniem: nv sets new NAZWA");
            }
            for (name, mods) in &state.sets {
                let active = state.active_set.as_ref() == Some(name);
                let mark = if active { "*" } else { " " };
                let note = if active && state.active_set_changed() {
                    "; teraz włączone są inne, zapiszesz je przez: nv sets save"
                } else {
                    ""
                };
                println!("{mark} {name} (włączone mody: {}{note})", mods.len());
            }
        }
        Some(SetAction::New { name }) => {
            engine.create_set(&name)?;
            println!("Zapisano zestaw {}.", name.trim());
        }
        Some(SetAction::Use { name }) => {
            engine.use_set(&name)?;
            println!("Działa zestaw {name}.");
        }
        Some(SetAction::Save) => {
            engine.save_set()?;
            println!("Zapisano zmiany w zestawie.");
        }
        Some(SetAction::Rename { old, new }) => {
            engine.rename_set(&old, &new)?;
            println!("Zestaw nazywa się teraz {}.", new.trim());
        }
        Some(SetAction::Delete { name }) => {
            engine.delete_set(&name)?;
            println!("Usunięto zestaw {name}. Mody zostały bez zmian.");
        }
    }
    Ok(())
}

fn list_games(profiles: &Profiles) -> Result<()> {
    let found = steam::discover(profiles);
    for profile in profiles.iter() {
        println!("{:<16} {}", profile.id, profile.name);
        for game in found.iter().filter(|g| g.profile.id == profile.id) {
            println!("{:<16} -> {}", "", game.root.display());
        }
    }
    if found.is_empty() {
        println!("\nNie wykryto gier przez Steam. Wskaż folder gry opcją --path.");
    }
    Ok(())
}

fn check(path: &Path, profiles: &Profiles) -> Result<()> {
    let package = Package::open(path)?;
    let manifest = package.manifest();
    println!("{} {} ({})", manifest.name, manifest.version, manifest.id);
    for game in &manifest.games {
        let files = package.files_for(game)?;
        match profiles.get(game) {
            Some(profile) => {
                if let Some(file) = files.iter().find(|f| profile.is_protected(&f.to)) {
                    bail!("{game}: plik {} jest chroniony", file.to);
                }
                println!("  {game}: pliki {}", files.len());
            }
            None => println!("  {game}: nieznany profil gry"),
        }
    }
    println!("Paczka jest poprawna.");
    Ok(())
}

fn create(args: CreateArgs, profile: &GameProfile, root: &Path) -> Result<()> {
    let mut contents = Contents::open(&args.source)?;
    if contents.paths().any(|p| p.as_str() == "mod.toml") {
        bail!("to już jest paczka z mod.toml; użyj: nv install");
    }
    if let Some(dir) = &args.from {
        contents = contents.into_subdir(&RelPath::parse(dir)?)?;
    }
    for dir in &args.exclude {
        contents.exclude_dir(&RelPath::parse(dir)?)?;
    }
    let file_name = if args.source.is_dir() {
        args.source.file_name()
    } else {
        args.source.file_stem()
    };
    let label = file_name.map_or("mod".into(), |n| n.to_string_lossy().into_owned());
    let draft = creator::analyze(&mut contents, profile, root, &creator::slug(&label))?;

    println!("\nRozpoznane pliki: {}", draft.files.len());
    show_limited(
        draft
            .files
            .iter()
            .map(|(from, to)| format!("{from} -> {to}")),
    );
    if !draft.skipped.is_empty() {
        println!("Pominięte, nie trafią do paczki: {}", draft.skipped.len());
        show_limited(
            draft
                .skipped
                .iter()
                .map(|(path, reason)| format!("{path} ({reason})")),
        );
    }
    if let Some(warning) = draft.warning() {
        println!("Uwaga: {warning}");
    }
    println!();

    let interactive = !args.yes && io::stdin().is_terminal();
    let ask = |question: &str, given: Option<String>, default: String| match given {
        Some(value) => Ok(value),
        None if interactive => prompt(question, &default),
        None => Ok(default),
    };
    let name = ask("Nazwa", args.name, draft.name.clone().unwrap_or(label))?;
    let author = ask("Autor", args.author, String::new())?;
    let detected = draft
        .version
        .clone()
        .map_or("1.0.0".into(), |v| v.to_string());
    let version = ask("Wersja", args.mod_version, detected)?;
    let version = creator::lenient_version(&version)
        .with_context(|| format!("wersja {version:?} nie wygląda jak 1.2.3"))?;
    let author = author.trim();
    let default_id = creator::suggest_id(author, &name);
    let id = ask("Identyfikator", args.id, default_id)?;
    let out = args
        .out
        .unwrap_or_else(|| PathBuf::from(format!("{id}-{version}.zip")));
    let details = Details {
        id,
        name,
        version,
        authors: (!author.is_empty())
            .then(|| author.to_owned())
            .into_iter()
            .collect(),
    };
    creator::build(&mut contents, &draft, &details, &profile.id, &out)?;
    println!("Zapisano paczkę {}", out.display());
    println!(
        "Instalacja: nv --game {} install \"{}\"",
        profile.id,
        out.display()
    );
    Ok(())
}

/// Wypisuje najwyżej kilkanaście pozycji, żeby nie zalać terminala.
fn show_limited(lines: impl ExactSizeIterator<Item = String>) {
    const LIMIT: usize = 15;
    let rest = lines.len().saturating_sub(LIMIT);
    lines.take(LIMIT).for_each(|line| println!("  {line}"));
    if rest > 0 {
        println!("  ... i jeszcze {rest}");
    }
}

fn select_game(target: &Target, profiles: &Profiles) -> Result<(GameProfile, PathBuf)> {
    let wanted = match &target.game {
        Some(id) => Some(
            profiles
                .get(id)
                .with_context(|| format!("nie znam gry {id}; listę pokaże: nv games"))?,
        ),
        None => None,
    };
    let mut found: Vec<(GameProfile, PathBuf)> = match &target.path {
        Some(path) => profiles
            .iter()
            .filter_map(|p| Some((p.clone(), p.locate(path)?)))
            .collect(),
        None => steam::discover(profiles)
            .into_iter()
            .map(|g| (g.profile, g.root))
            .collect(),
    };
    if let Some(wanted) = wanted {
        found.retain(|(profile, _)| profile.id == wanted.id);
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 if target.path.is_some() => bail!("w podanym folderze nie ma obsługiwanej gry"),
        0 => bail!("nie znaleziono gry; wskaż jej folder opcją --path"),
        _ => {
            let options: Vec<String> = found
                .iter()
                .map(|(p, root)| format!("  --game {} --path \"{}\"", p.id, root.display()))
                .collect();
            bail!(
                "znaleziono kilka gier, wybierz jedną:\n{}",
                options.join("\n")
            )
        }
    }
}

fn show_preview(package: &Package, preview: &Preview, profile: &GameProfile, root: &Path) {
    let manifest = package.manifest();
    println!("\n{} {} ({})", manifest.name, manifest.version, manifest.id);
    if !manifest.authors.is_empty() {
        println!("Autorzy: {}", manifest.authors.join(", "));
    }
    if let Some(version) = &preview.updates_from {
        println!("Aktualizacja z wersji {version}");
    }
    println!("Pliki: {}", preview.files.len());
    let show = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            println!("{title}");
            lines.iter().for_each(|line| println!("  {line}"));
        }
    };
    show(
        "Podmieni oryginalne pliki gry (z kopią):",
        preview
            .replaces_original
            .iter()
            .map(|p| p.to_string())
            .collect(),
    );
    show(
        "Przykryje pliki innych modów:",
        preview
            .conflicts
            .iter()
            .map(|c| format!("{} (mod {})", c.path, c.mod_id))
            .collect(),
    );
    show(
        "UWAGA, kod z pełnym dostępem do komputera. Instaluj tylko od zaufanych autorów:",
        preview.code.iter().map(|p| p.to_string()).collect(),
    );
    let addons = preview.addons.iter().filter_map(|id| profile.addon(id));
    show(
        "Doinstaluje brakujące dodatki:",
        addons.map(|addon| addon.name.clone()).collect(),
    );
    for note in preview.notes(profile, root) {
        println!("Wskazówka: {note}");
    }
    println!();
}

fn show_saved(saved: &[PathBuf]) {
    if saved.is_empty() {
        return;
    }
    println!("Te pliki zmieniły się po instalacji moda, więc zachowano ich kopie:");
    saved
        .iter()
        .for_each(|path| println!("  {}", path.display()));
    println!("Jeśli zmieniła je aktualizacja gry, zweryfikuj pliki gry w Steam.");
}

fn show_status(engine: &Engine) -> Result<()> {
    let drifted = engine.status()?;
    for file in &drifted {
        println!("  {}: {}", file.drift, file.path);
    }
    if drifted.is_empty() {
        println!("Wszystkie pliki są na miejscu.");
    }
    let unmanaged = engine.unmanaged_code();
    if !unmanaged.is_empty() {
        println!("Kod modów spoza NotVanilla:");
        unmanaged.iter().for_each(|path| println!("  {path}"));
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("brak terminala do potwierdzenia; użyj --yes");
    }
    print!("{question} [t/N] ");
    io::stdout().flush()?;
    Ok(matches!(
        read_answer()?.to_lowercase().as_str(),
        "t" | "tak"
    ))
}

fn prompt(question: &str, default: &str) -> Result<String> {
    print!("{question} [{default}]: ");
    io::stdout().flush()?;
    let answer = read_answer()?;
    Ok(if answer.is_empty() {
        default.to_owned()
    } else {
        answer
    })
}

fn read_answer() -> Result<String> {
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}
