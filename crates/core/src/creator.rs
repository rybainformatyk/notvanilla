//! Kreator: zamienia zwykły mod z internetu w paczkę z `mod.toml`.
//!
//! Zgaduje miejsce plików na podstawie układu gry z profilu (`Layout`). Plików, których
//! nie rozpozna, nie dołącza po cichu, tylko zwraca je na liście pominiętych.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::Path;

use semver::Version;
use tempfile::NamedTempFile;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::archive::{self, Img};
use crate::engine::{META_DIR, extension};
use crate::error::{Error, IoContext, Result};
use crate::manifest::{self, FileRule, Manifest};
use crate::package::{Contents, Package, zip_error};
use crate::profile::{Bindings, GameProfile, Layout};
use crate::relpath::RelPath;

const FILES_DIR: &str = "pliki";
const DOCS_DIR: &str = "dokumentacja";
const MAX_MARKER: u64 = 64 * 1024;

const PROGRAMS: [&str; 10] = [
    "exe", "bat", "cmd", "msi", "ps1", "vbs", "com", "lnk", "reg", "sh",
];
const DOCS: [&str; 14] = [
    "txt", "md", "pdf", "htm", "html", "nfo", "diz", "doc", "docx", "rtf", "url", "jpg", "jpeg",
    "png",
];
const DOC_NAMES: [&str; 5] = ["readme", "license", "licence", "changelog", "credits"];
/// Rozszerzenia używane też poza modami; same nie świadczą o tym, że archiwum to mod.
const GENERIC: [&str; 8] = ["cs", "vb", "js", "ini", "dll", "xml", "yaml", "bmp"];
/// Nazwy folderów, które nie mówią, co jest w środku; dwa mody miałyby taki sam folder.
const VAGUE: [&str; 12] = [
    "addon",
    "addons",
    "dlc",
    "dlcpack",
    "dlcpacks",
    "files",
    "install",
    "main",
    "mod",
    "singleplayer",
    "sp",
    "vehicle",
];
const SKY_SIDES: [&str; 6] = ["up", "dn", "lf", "rt", "ft", "bk"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Program,
    Protected,
    PlayerData,
    OtherGame,
    /// Plik źródłowy mapy lub modelu.
    Source,
    /// Część moda dla innej odmiany gry.
    OtherEdition,
    Unknown,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Program => "program lub skrypt systemowy",
            Self::Protected => "chroniony plik gry",
            Self::PlayerData => "ustawienia lub zapisy gracza",
            Self::OtherGame => "należy do gry, której tu nie ma",
            Self::Source => "plik źródłowy, zbędny w grze",
            Self::OtherEdition => "wersja dla innej odmiany gry",
            Self::Unknown => "nie wiem, gdzie go umieścić",
        })
    }
}

#[derive(Debug, Default)]
pub struct Draft {
    /// Pary: ścieżka w archiwum, miejsce w folderze gry.
    pub files: Vec<(RelPath, RelPath)>,
    pub docs: Vec<RelPath>,
    pub skipped: Vec<(RelPath, SkipReason)>,
    /// Foldery samodzielnych modów, uruchamianych przez `-game`.
    pub standalone: Vec<RelPath>,
    pub name: Option<String>,
    pub version: Option<Version>,
    /// Mod ma tylko biblioteki Windows, a gra jest natywna dla Linuksa.
    pub windows_only: bool,
}

impl Draft {
    pub fn warning(&self) -> Option<&'static str> {
        self.windows_only.then_some(
            "Mod ma tylko biblioteki Windows (.dll), a Twoja gra to wersja na Linuksa. \
             Nie zadziała, dopóki nie włączysz Protona we właściwościach gry w Steam.",
        )
    }
}

#[derive(Debug, Clone)]
pub struct Details {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub authors: Vec<String>,
}

enum Place {
    Game(RelPath),
    Docs,
    Skip(SkipReason),
}

/// Rozpoznaje układ moda. `fallback_dir` nazywa folder moda, którego pliki leżą luzem.
pub fn analyze(
    contents: &mut Contents,
    profile: &GameProfile,
    root: &Path,
    fallback_dir: &str,
) -> Result<Draft> {
    let layout = profile.layout.as_ref().ok_or_else(|| {
        Error::Profile(format!("kreator nie zna jeszcze układu gry {}", profile.id))
    })?;
    let paths: Vec<RelPath> = contents.paths().filter(|p| !is_junk(p)).cloned().collect();
    if let Some(path) = paths
        .iter()
        .find(|p| layout.reject_extensions.contains(&extension(p)))
    {
        return Err(Error::Package(format!(
            "plik {path} wskazuje na mod do innej gry niż {}",
            profile.name
        )));
    }

    let editions = layout.editions.as_ref();
    let foreign = |path: &str| editions.is_some_and(|e| e.is_foreign(path, root));
    if let Some(editions) = editions {
        // Część autorów podaje odmianę tylko w nazwie archiwum.
        let named = foreign(fallback_dir) && !paths.iter().any(|p| editions.is_named(p.as_str()));
        let dlls = || paths.iter().filter(|p| extension(p) == "dll");
        if named || (dlls().next().is_some() && dlls().all(|p| foreign(p.as_str()))) {
            let (own, other) = editions.names(root);
            return Err(Error::Package(format!(
                "ten mod jest do odmiany {} gry, a masz zainstalowaną {}; pobierz drugi plik moda",
                other.to_uppercase(),
                own.to_uppercase()
            )));
        }
    }

    let mut draft = Draft::default();
    let standalone = find_standalone(&paths, layout, fallback_dir)?;
    if let [(marker, _, _)] = standalone.as_slice() {
        let text = contents.read(marker, MAX_MARKER)?;
        let text = String::from_utf8_lossy(&text);
        draft.name = marker_value(&text, "game");
        draft.version = marker_value(&text, "version").and_then(|v| lenient_version(&v));
    }
    let existing = index_files(root, layout.base.as_ref());
    let inside = |p: &RelPath| layout.archive_extensions.contains(&extension(p));
    let archived = if paths.iter().any(inside) {
        index_archives(root, &existing)?
    } else {
        BTreeMap::new()
    };
    let placer = Placer {
        layout,
        bindings: profile.bindings.as_ref(),
        root,
        standalone: &standalone,
        fallback_dir,
        existing,
        archived,
        all: &paths,
    };

    let mut sources: BTreeMap<String, &RelPath> = BTreeMap::new();
    for path in &paths {
        let place = match placer.place(path) {
            Place::Game(_) if foreign(path.as_str()) => Place::Skip(SkipReason::OtherEdition),
            Place::Game(to) if profile.is_protected(&to) => Place::Skip(SkipReason::Protected),
            Place::Game(to) if layout.is_skipped(&to) => Place::Skip(SkipReason::PlayerData),
            place => place,
        };
        match place {
            Place::Game(to) => {
                if let Some(other) = sources.insert(to.key(), path) {
                    return Err(Error::Variants {
                        first: (*other).clone(),
                        second: path.clone(),
                        target: to,
                    });
                }
                draft.files.push((path.clone(), to));
            }
            Place::Docs => draft.docs.push(path.clone()),
            Place::Skip(reason) => draft.skipped.push((path.clone(), reason)),
        }
    }
    if draft.files.is_empty() {
        return Err(Error::Package(format!(
            "nie rozpoznano żadnych plików do gry {}",
            profile.name
        )));
    }
    let has = |ext: &str| draft.files.iter().any(|(_, to)| extension(to) == ext);
    draft.windows_only = has("dll") && !has("so") && profile.is_native_linux(root);
    let targets: Vec<RelPath> = draft.files.iter().map(|(_, to)| to.clone()).collect();
    draft.standalone = layout.standalone_dirs(&targets);
    Ok(draft)
}

/// Czy plik wygląda na mod do tej gry. Ostrożne, bo sprawdza przypadkowe archiwa użytkownika.
pub fn is_candidate(path: &Path, profile: &GameProfile, root: &Path) -> bool {
    let (Some(layout), Ok(mut contents)) = (&profile.layout, Contents::open(path)) else {
        return false;
    };
    if Package::is_package(&contents) {
        return Package::open(path).is_ok_and(|p| p.manifest().games.contains(&profile.id));
    }
    // Same foldery typu scripts/ ma wiele archiwów, więc wymagamy formatu tej gry.
    let typical = contents.paths().any(|p| {
        let ext = extension(p);
        let known = layout.extensions.contains_key(&ext)
            || layout.archive_extensions.contains(&ext)
            || layout
                .own_folder
                .as_ref()
                .is_some_and(|own| own.extensions.contains(&ext))
            || ext == "asi" && layout.root_extensions.contains(&ext);
        let mut packs = layout.mod_folders.iter().filter(|rule| rule.pack);
        (known && !GENERIC.contains(&ext.as_str()))
            || layout
                .overrides
                .as_ref()
                .is_some_and(|rule| rule.is_typical(p))
            || packs.any(|rule| rule.contains.key() == p.file_name().to_lowercase())
            || layout
                .mod_marker
                .as_ref()
                .is_some_and(|m| m.key() == p.file_name().to_lowercase())
    });
    typical
        && matches!(
            analyze(&mut contents, profile, root, "mod"),
            Ok(_) | Err(Error::Variants { .. })
        )
}

/// Foldery, którymi różnią się dwa kolidujące pliki; pominięcie jednego usuwa kolizję.
pub fn variant_dirs(first: &RelPath, second: &RelPath) -> Vec<RelPath> {
    let distinct =
        |path: &RelPath, other: &RelPath| path.parents().find(|dir| other.strip_dir(dir).is_none());
    distinct(first, second)
        .into_iter()
        .chain(distinct(second, first))
        .collect()
}

/// Proponowany identyfikator: `autor.nazwa` albo sama nazwa.
pub fn suggest_id(author: &str, name: &str) -> String {
    if author.trim().is_empty() {
        slug(name)
    } else {
        format!("{}.{}", slug(author), slug(name))
    }
}

/// Składa paczkę gotową do instalacji, bez zapisywania jej na dysku.
pub fn assemble(
    contents: Contents,
    draft: &Draft,
    details: &Details,
    game: &str,
) -> Result<Package> {
    let manifest = make_manifest(details, game)?;
    manifest.to_toml()?;
    let folder = RelPath::parse(FILES_DIR)?;
    let files = draft
        .files
        .iter()
        .map(|(from, to)| (from.clone(), folder.join(to)))
        .collect();
    Ok(Package::new(manifest, contents.remap(files)?))
}

fn make_manifest(details: &Details, game: &str) -> Result<Manifest> {
    Ok(Manifest {
        schema: manifest::SCHEMA,
        id: details.id.clone(),
        name: details.name.clone(),
        version: details.version.clone(),
        authors: details.authors.clone(),
        description: String::new(),
        license: None,
        homepage: None,
        games: vec![game.to_owned()],
        files: vec![FileRule {
            from: RelPath::parse(FILES_DIR)?,
            to: None,
            config: false,
            games: Vec::new(),
        }],
        requires: Vec::new(),
        conflicts: Vec::new(),
        external: Vec::new(),
    })
}

/// Zapisuje gotową paczkę ZIP i otwiera ją ponownie, żeby sprawdzić wynik.
pub fn build(
    contents: &mut Contents,
    draft: &Draft,
    details: &Details,
    game: &str,
    out: &Path,
) -> Result<Package> {
    let text = make_manifest(details, game)?.to_toml()?;

    let describe = || format!("zapis {}", out.display());
    let dir = match out.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let mut temp = NamedTempFile::new_in(dir).context(describe)?;
    let mut zip = ZipWriter::new(temp.as_file_mut());
    zip.start_file(manifest::FILE_NAME, SimpleFileOptions::default())
        .map_err(zip_error)?;
    zip.write_all(text.as_bytes()).context(describe)?;
    let files = draft.files.iter().map(|(from, to)| (from, FILES_DIR, to));
    let docs = draft.docs.iter().map(|path| (path, DOCS_DIR, path));
    for (from, folder, to) in files.chain(docs) {
        let large = contents.size(from)? >= u64::from(u32::MAX);
        let options = SimpleFileOptions::default().large_file(large);
        zip.start_file(format!("{folder}/{to}"), options)
            .map_err(zip_error)?;
        contents.copy_to(from, &mut zip)?;
    }
    zip.finish().map_err(zip_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .context(describe)?;
    }
    // Nie nadpisuje istniejącego pliku.
    temp.persist_noclobber(out)
        .map_err(|e| e.error)
        .context(describe)?;

    let package = Package::open(out)?;
    let packed = package.files_for(game)?.len();
    if packed != draft.files.len() {
        return Err(Error::Package(format!(
            "zapisano {packed} z {} plików",
            draft.files.len()
        )));
    }
    Ok(package)
}

/// Zamienia dowolny tekst w poprawny identyfikator.
pub fn slug(text: &str) -> String {
    let mut slug = String::new();
    for c in text.to_lowercase().chars() {
        let c = match c {
            'ą' => 'a',
            'ć' => 'c',
            'ę' => 'e',
            'ł' => 'l',
            'ń' => 'n',
            'ó' => 'o',
            'ś' => 's',
            'ź' | 'ż' => 'z',
            c if c.is_ascii_alphanumeric() || c == '_' => c,
            _ => '-',
        };
        if c != '-' || !(slug.is_empty() || slug.ends_with('-')) {
            slug.push(c);
        }
    }
    slug.truncate(50);
    let slug = slug.trim_matches(['-', '_']);
    if slug.is_empty() { "mod" } else { slug }.to_owned()
}

/// Rozumie też zapisy typu `v1` i `1.2`.
pub fn lenient_version(text: &str) -> Option<Version> {
    let text = text.trim().trim_start_matches(['v', 'V']);
    if let Ok(version) = Version::parse(text) {
        return Some(version);
    }
    let numbers: Vec<u64> = text
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    match numbers.as_slice() {
        [major] => Some(Version::new(*major, 0, 0)),
        [major, minor] => Some(Version::new(*major, *minor, 0)),
        // Także 1.02.3, czego semver nie przyjmuje z powodu zera.
        [major, minor, patch] => Some(Version::new(*major, *minor, *patch)),
        _ => None,
    }
}

/// Samodzielny mod: (plik znacznika, jego folder w archiwum, folder w grze).
type Standalone = (RelPath, Option<RelPath>, RelPath);

fn find_standalone(
    paths: &[RelPath],
    layout: &Layout,
    fallback_dir: &str,
) -> Result<Vec<Standalone>> {
    let Some(marker) = &layout.mod_marker else {
        return Ok(Vec::new());
    };
    let own: BTreeSet<String> = layout
        .base
        .iter()
        .chain(layout.overlays.iter().map(|o| &o.dir))
        .chain(&layout.foreign_dirs)
        .map(RelPath::key)
        .collect();
    let mut found = Vec::new();
    for path in paths {
        if path.file_name().to_lowercase() != marker.key() {
            continue;
        }
        let dir = path.parents().last();
        let target = match &dir {
            Some(dir) => RelPath::parse(dir.file_name())?,
            None => RelPath::parse(fallback_dir)?,
        };
        if !own.contains(&target.key()) {
            let target = match &layout.marker_dir {
                Some(folder) => folder.join(&target),
                None => target,
            };
            found.push((path.clone(), dir, target));
        }
    }
    Ok(found)
}

struct Placer<'a> {
    layout: &'a Layout,
    bindings: Option<&'a Bindings>,
    root: &'a Path,
    standalone: &'a [Standalone],
    fallback_dir: &'a str,
    /// Pliki gry według nazwy, do rozpoznawania luźnych podmian.
    existing: HashMap<String, Vec<RelPath>>,
    /// Nazwy plików w każdym archiwum IMG gry.
    archived: BTreeMap<RelPath, BTreeSet<String>>,
    all: &'a [RelPath],
}

impl Placer<'_> {
    fn place(&self, path: &RelPath) -> Place {
        let ext = extension(path);
        if PROGRAMS.contains(&ext.as_str()) {
            return Place::Skip(SkipReason::Program);
        }
        for (_, dir, target) in self.standalone {
            let tail = match dir {
                Some(dir) => path.strip_dir(dir),
                None => Some(path.clone()),
            };
            if let Some(tail) = tail {
                return Place::Game(target.join(&tail));
            }
        }
        if self.layout.source_extensions.contains(&ext) {
            return Place::Skip(SkipReason::Source);
        }
        let is_doc = DOCS.contains(&ext.as_str());
        let name = path.file_name().to_lowercase();
        if is_doc && DOC_NAMES.iter().any(|doc| name.starts_with(doc)) {
            return Place::Docs;
        }
        if let Some(target) = self.mod_folder(path) {
            return Place::Game(target);
        }
        if let Some(place) = self.by_folder(path) {
            return place;
        }
        if let Some(target) = self.overridden(path, &ext) {
            return Place::Game(target);
        }
        if let Some(target) = self.loose_bindings(path) {
            return Place::Game(target);
        }
        if let Some(target) = self.beside_own(path) {
            return Place::Game(target);
        }
        if let Some(target) = self.beside_plugin(path) {
            // Podmiany plików gry trafiają na swoje miejsce, ale ustawienia należą do wtyczki.
            let own = is_doc || self.layout.root_extensions.contains(&ext);
            let replaced = || {
                self.replaced_file(path)
                    .or_else(|| self.archived_file(path))
            };
            return Place::Game((!own).then(replaced).flatten().unwrap_or(target));
        }
        // Opis mapy o tej samej nazwie co mapa (nazwa.txt) należy do gry.
        if ext == "txt"
            && let Some(maps) = self.layout.extensions.get("bsp")
            && self.sibling(path, "bsp")
        {
            return self.put(maps, path);
        }
        if is_doc {
            return Place::Docs;
        }
        self.loose(path, &ext)
            .unwrap_or(Place::Skip(SkipReason::Unknown))
    }

    /// Plik z folderu o nazwie wtyczki ASI leżącego obok niej: `Nazwa.asi` i `Nazwa/…`.
    /// Wtyczka szuka go właśnie tam, więc układ folderu musi zostać bez zmian.
    fn beside_plugin(&self, path: &RelPath) -> Option<RelPath> {
        let dirs: Vec<RelPath> = path.parents().collect();
        dirs.iter().find_map(|dir| {
            let plugin = format!("{}.asi", dir.key());
            let plugin = self.all.iter().find(|p| p.key() == plugin)?;
            let Place::Game(target) = self.place(plugin) else {
                return None;
            };
            let inside = RelPath::parse(dir.file_name())
                .ok()?
                .join(&path.strip_dir(dir)?);
            Some(match target.parents().last() {
                Some(parent) => parent.join(&inside),
                None => inside,
            })
        })
    }

    /// Plik z klawiszami leżący poza folderem moda. Trafia do niego, bo stamtąd dopisujemy
    /// klawisze do ustawień gry. Gdy jest kilka wersji, wybór zostaje graczowi.
    fn loose_bindings(&self, path: &RelPath) -> Option<RelPath> {
        let rule = self.bindings?;
        let is_loose = |p: &&RelPath| rule.matches(p.file_name()) && self.mod_folder(p).is_none();
        let mut loose = self.all.iter().filter(is_loose);
        if loose.next()? != path || loose.next().is_some() {
            return None;
        }
        let depth = rule.dir.as_str().split('/').count() + 1;
        let folder = self.all.iter().find_map(|other| {
            let target = self.mod_folder(other)?;
            target.strip_dir(&rule.dir)?;
            target.parents().nth(depth - 1)
        })?;
        Some(folder.join(&RelPath::parse(path.file_name()).ok()?))
    }

    /// Plik z folderu całego moda, np. `modNazwa/content/…` albo `Nazwa/Scripts/main.lua`.
    fn mod_folder(&self, path: &RelPath) -> Option<RelPath> {
        self.layout.mod_folders.iter().find_map(|rule| {
            let wanted = rule.contains.key();
            if rule.pack && extension(path) != extension(&rule.contains) {
                return None;
            }
            let inside = |dir: Option<&RelPath>| {
                self.all.iter().any(|other| {
                    let tail = match dir {
                        Some(dir) => other.strip_dir(dir),
                        None => Some(other.clone()),
                    };
                    tail.is_some_and(|tail| {
                        let rest = tail.key();
                        let rest = rest.strip_prefix(&wanted);
                        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    })
                })
            };
            for dir in path.parents() {
                let name = RelPath::parse(dir.file_name()).ok()?;
                if name.key().starts_with(&rule.prefix) && inside(Some(&dir)) {
                    let name = if rule.pack && is_vague(&name) {
                        RelPath::parse(self.fallback_dir).ok()?
                    } else {
                        name
                    };
                    return Some(rule.dir.join(&name).join(&path.strip_dir(&dir)?));
                }
            }
            let is_deep = rule.pack && path.parents().next().is_some();
            if !rule.prefix.is_empty() || !inside(None) || is_deep {
                return None;
            }
            let name = RelPath::parse(self.fallback_dir).ok()?;
            Some(rule.dir.join(&name).join(path))
        })
    }

    /// Podmiana danych gry: do folderu moda, z którego nakłada ją loader, albo wprost do gry,
    /// jeśli loader tego rodzaju plików nie obsługuje.
    fn overridden(&self, path: &RelPath, ext: &str) -> Option<RelPath> {
        let rule = self.layout.overrides.as_ref()?;
        let located = rule.locate(path);
        if rule.direct.iter().any(|known| known == ext) {
            // Archiwa z głównego folderu danych są ogromne; loader dołącza zamiast nich nowe.
            let nested = |tail: &RelPath| tail.parents().next().is_some();
            let base = format!("{}/", rule.base.key());
            let replaced = || {
                let found = self.replaced_file(path)?;
                let tail = RelPath::parse(found.key().strip_prefix(&base)?).ok()?;
                nested(&tail).then_some(found)
            };
            return located
                .filter(nested)
                .map(|tail| rule.base.join(&tail))
                .or_else(replaced)
                .or_else(|| {
                    let name = RelPath::parse(path.file_name()).ok()?;
                    Some(rule.mounted.get(ext)?.join(&name))
                });
        }
        let tail = located.or_else(|| {
            let name = RelPath::parse(path.file_name()).ok()?;
            Some(rule.extensions.get(ext)?.join(&name))
        })?;
        let folder = RelPath::parse(self.fallback_dir).ok()?;
        Some(rule.dir.join(&folder).join(&tail))
    }

    /// Plik leżący razem z wtyczką gry, która szuka swoich danych obok siebie.
    /// Wszystkie trafiają do jednego folderu, żeby warianty moda było widać jako kolizję.
    fn beside_own(&self, path: &RelPath) -> Option<RelPath> {
        let own = self.layout.own_folder.as_ref().filter(|own| own.whole)?;
        let plugins = self.all.iter().filter(|other| {
            own.extensions.contains(&extension(other)) && self.by_folder(other).is_none()
        });
        let shallowest = plugins
            .map(|plugin| plugin.parents().last())
            .filter(|dir| dir.as_ref().is_none_or(|dir| path.strip_dir(dir).is_some()))
            .min_by_key(|dir| dir.as_ref().map_or(0, |dir| dir.as_str().len()))?;
        let tail = match &shallowest {
            Some(dir) => path.strip_dir(dir)?,
            None => path.clone(),
        };
        let folder = RelPath::parse(self.fallback_dir).ok()?;
        Some(own.dir.join(&folder).join(&tail))
    }

    /// Szuka w ścieżce folderu, który znamy ze struktury gry.
    fn by_folder(&self, path: &RelPath) -> Option<Place> {
        let layout = self.layout;
        let dirs: Vec<RelPath> = path.parents().collect();
        let locate = |known: &RelPath| {
            let dir = dirs
                .iter()
                .find(|d| d.file_name().to_lowercase() == known.key())?;
            path.strip_dir(dir)
        };
        let overlays = layout.overlays.iter().map(|o| &o.dir);
        for known in layout.base.iter().chain(overlays) {
            if let Some(tail) = locate(known) {
                return Some(Place::Game(known.join(&tail)));
            }
        }
        for known in &layout.foreign_dirs {
            if let Some(tail) = locate(known) {
                return Some(match known.find_in(self.root) {
                    Some(_) => Place::Game(known.join(&tail)),
                    None => Place::Skip(SkipReason::OtherGame),
                });
            }
        }
        // Liczy się folder położony najpłycej: sound/models/x.wav to dźwięk.
        let content = dirs.iter().find_map(|dir| {
            let name = dir.file_name().to_lowercase();
            let elsewhere = layout
                .folders
                .iter()
                .find(|(d, _)| d.to_lowercase() == name);
            if let Some((_, target)) = elsewhere {
                return Some(target.join(&path.strip_dir(dir)?));
            }
            let known = layout.content_dirs.iter().find(|d| d.key() == name)?;
            let known = match &layout.base {
                Some(base) => base.join(known),
                None => known.clone(),
            };
            Some(known.join(&path.strip_dir(dir)?))
        });
        if let Some(target) = content {
            return Some(match &layout.skybox {
                Some(sky) if self.is_misplaced_sky(&target, sky) => self.put(sky, path),
                _ => Place::Game(target),
            });
        }
        // Folder player/nazwa/ bez nadrzędnego models/.
        let players = layout.player_models.as_ref()?;
        let name = RelPath::parse(players.file_name()).ok()?;
        let tail = locate(&name)?;
        tail.parents().next()?;
        Some(Place::Game(players.join(&tail)))
    }

    /// Tekstura nieba położona folder za wysoko (np. w gfx/ zamiast gfx/env/).
    fn is_misplaced_sky(&self, target: &RelPath, sky: &RelPath) -> bool {
        is_sky(target)
            && target.parents().last().map(|d| d.key()) == sky.parents().last().map(|d| d.key())
            && target.find_in(self.root).is_none()
    }

    /// Plik bez znanego folderu: podmiana istniejącego albo miejsce według typu.
    fn loose(&self, path: &RelPath, ext: &str) -> Option<Place> {
        if let Some(existing) = self.replaced_file(path) {
            return Some(Place::Game(existing));
        }
        if let Some(inside) = self.archived_file(path) {
            return Some(Place::Game(inside));
        }
        let stem = stem(path);
        if let Some(players) = &self.layout.player_models {
            // Model gracza to para nazwa.mdl + nazwa.bmp.
            let pair = match ext {
                "mdl" => {
                    let parent = path.parents().last();
                    self.sibling(path, "bmp")
                        || parent.is_some_and(|d| d.file_name().to_lowercase() == stem)
                }
                "bmp" => self.sibling(path, "mdl"),
                _ => false,
            };
            if pair {
                let dir = RelPath::parse(&stem).ok()?;
                return Some(self.put(&players.join(&dir), path));
            }
        }
        if let Some(sky) = &self.layout.skybox
            && is_sky(path)
        {
            return Some(self.put(sky, path));
        }
        if let Some(dir) = self.layout.extensions.get(ext) {
            return Some(self.put(dir, path));
        }
        if let Some(own) = &self.layout.own_folder
            && own.extensions.iter().any(|known| known == ext)
        {
            let folder = RelPath::parse(self.fallback_dir).ok()?;
            return Some(self.put(&own.dir.join(&folder), path));
        }
        if self.layout.root_extensions.iter().any(|known| known == ext) {
            return RelPath::parse(path.file_name()).ok().map(Place::Game);
        }
        None
    }

    /// Plik gry o tej samej nazwie; przy kilku decydują foldery nadrzędne.
    fn replaced_file(&self, path: &RelPath) -> Option<RelPath> {
        let mut candidates: Vec<&RelPath> = self
            .existing
            .get(&path.file_name().to_lowercase())?
            .iter()
            .collect();
        let wanted = path.key();
        let mut depth = 2;
        while candidates.len() > 1 {
            let suffix: Vec<&str> = wanted.rsplit('/').take(depth).collect();
            if suffix.len() < depth {
                return None;
            }
            candidates.retain(|c| c.key().rsplit('/').take(depth).eq(suffix.iter().copied()));
            depth += 1;
        }
        candidates.first().map(|c| (*c).clone())
    }

    /// Miejsce w archiwum IMG: wskazane folderem (np. `vehicles.img/`) albo nazwą pliku,
    /// który już tam jest. Dodatki do gry powtarzają nazwy, więc wygrywa główna gra.
    fn archived_file(&self, path: &RelPath) -> Option<RelPath> {
        if !self.layout.archive_extensions.contains(&extension(path)) {
            return None;
        }
        let name = path.file_name().to_lowercase();
        let folder = path.parents().last().map(|d| d.file_name().to_lowercase());
        let named: Vec<&RelPath> = self
            .archived
            .keys()
            .filter(|a| Some(a.file_name().to_lowercase()) == folder)
            .collect();
        let candidates = if named.is_empty() {
            self.archived
                .iter()
                .filter(|(_, names)| names.contains(&name))
                .map(|(archive, _)| archive)
                .collect()
        } else {
            named
        };
        let depth = |a: &RelPath| a.parents().count();
        let shallowest = candidates.iter().map(|a| depth(a)).min()?;
        let mut best = candidates.iter().filter(|a| depth(a) == shallowest);
        match (best.next(), best.next()) {
            (Some(archive), None) => Some(archive.join(&RelPath::parse(path.file_name()).ok()?)),
            _ => None,
        }
    }

    /// Czy w tym samym folderze archiwum jest plik o tej nazwie, a innym rozszerzeniu.
    fn sibling(&self, path: &RelPath, ext: &str) -> bool {
        let key = path.key();
        let Some((base, _)) = key.rsplit_once('.') else {
            return false;
        };
        let wanted = format!("{base}.{ext}");
        self.all.iter().any(|p| p.key() == wanted)
    }

    fn put(&self, dir: &RelPath, path: &RelPath) -> Place {
        match RelPath::parse(path.file_name()) {
            Ok(name) => Place::Game(dir.join(&name)),
            Err(_) => Place::Skip(SkipReason::Unknown),
        }
    }
}

/// Nazwa ogólna albo z napisami dla ludzi, np. `Add-On` i `BMW (v2)`.
fn is_vague(name: &RelPath) -> bool {
    let key = name.key();
    let letters: String = key.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    VAGUE.contains(&letters.as_str()) || !key.chars().all(safe)
}

fn is_sky(path: &RelPath) -> bool {
    let stem = stem(path);
    matches!(extension(path).as_str(), "tga" | "bmp")
        && SKY_SIDES.iter().any(|side| stem.ends_with(side))
}

fn stem(path: &RelPath) -> String {
    let name = path.file_name().to_lowercase();
    name.rsplit_once('.')
        .map_or(name.clone(), |(stem, _)| stem.to_owned())
}

/// Śmieci dokładane przez systemy operacyjne.
fn is_junk(path: &RelPath) -> bool {
    let key = path.key();
    key.split('/').any(|part| part == "__macosx")
        || matches!(
            path.file_name().to_lowercase().as_str(),
            "thumbs.db" | "desktop.ini" | ".ds_store"
        )
}

fn index_files(root: &Path, base: Option<&RelPath>) -> HashMap<String, Vec<RelPath>> {
    let mut index: HashMap<String, Vec<RelPath>> = HashMap::new();
    let mut queue = vec![base.cloned()];
    while let Some(dir) = queue.pop() {
        let path = dir.as_ref().map_or(root.to_path_buf(), |d| d.to_path(root));
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|n| RelPath::parse(n).ok()) else {
                continue;
            };
            // Kopie oryginałów nie są plikami, które mod mógłby podmienić.
            if dir.is_none() && name.key() == META_DIR {
                continue;
            }
            let path = dir.as_ref().map_or(name.clone(), |d| d.join(&name));
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => queue.push(Some(path)),
                Ok(kind) if kind.is_file() => index.entry(name.key()).or_default().push(path),
                _ => {}
            }
        }
    }
    index
}

/// Spisy archiwów IMG gry.
fn index_archives(
    root: &Path,
    existing: &HashMap<String, Vec<RelPath>>,
) -> Result<BTreeMap<RelPath, BTreeSet<String>>> {
    let mut index = BTreeMap::new();
    for path in existing.values().flatten() {
        if extension(path) == archive::EXTENSION {
            let names = Img::open(&path.to_path(root))?.names(root)?;
            let names = names.iter().map(|n| n.to_lowercase()).collect();
            index.insert(path.clone(), names);
        }
    }
    Ok(index)
}

/// Wartość z pliku `liblist.gam`, np. `game "Nazwa"`.
fn marker_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once(char::is_whitespace)?;
        if !name.trim_matches('"').eq_ignore_ascii_case(key) {
            return None;
        }
        let value = value.trim().strip_prefix('"')?.split('"').next()?.trim();
        let clean: String = value.chars().filter(|c| !c.is_control()).collect();
        (!clean.is_empty()).then_some(clean)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_valid_ids_and_versions() {
        assert_eq!(slug("  Żółta Łódź!! (v2) "), "zolta-lodz-v2");
        assert_eq!(slug("???"), "mod");
        assert_eq!(lenient_version("v1.2"), Some(Version::new(1, 2, 0)));
        assert_eq!(lenient_version("1.02.3"), Some(Version::new(1, 2, 3)));
        assert_eq!(lenient_version("beta"), None);
    }

    #[test]
    fn reads_liblist_values() {
        let text = "// game \"nie\"\ngame\t\"Mój mod\" // x\r\nversion \"1.1\"\r\n";
        assert_eq!(marker_value(text, "game").as_deref(), Some("Mój mod"));
        assert_eq!(marker_value(text, "version").as_deref(), Some("1.1"));
        assert_eq!(marker_value(text, "url"), None);
    }
}
