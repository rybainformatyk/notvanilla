//! Profile gier. Nową grę dodaje się plikiem TOML, bez zmian w kodzie.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::Deserialize;

use crate::bits;
use crate::engine::extension;
use crate::error::{Error, IoContext, Result};
use crate::manifest::{FileRule, is_valid_id};
use crate::places;
use crate::relpath::RelPath;

const BUILTIN: [&str; 28] = [
    include_str!("../profiles/gta3.toml"),
    include_str!("../profiles/gtavc.toml"),
    include_str!("../profiles/gtasa.toml"),
    include_str!("../profiles/gta4.toml"),
    include_str!("../profiles/gta5-legacy.toml"),
    include_str!("../profiles/gta5-enhanced.toml"),
    include_str!("../profiles/rdr2.toml"),
    include_str!("../profiles/cyberpunk2077.toml"),
    include_str!("../profiles/half-life.toml"),
    include_str!("../profiles/skyrim-se.toml"),
    include_str!("../profiles/fallout4.toml"),
    include_str!("../profiles/fallout-nv.toml"),
    include_str!("../profiles/starfield.toml"),
    include_str!("../profiles/stardew.toml"),
    include_str!("../profiles/witcher3.toml"),
    include_str!("../profiles/valheim.toml"),
    include_str!("../profiles/lethal-company.toml"),
    include_str!("../profiles/palworld.toml"),
    include_str!("../profiles/re2.toml"),
    include_str!("../profiles/re4.toml"),
    include_str!("../profiles/hogwarts-legacy.toml"),
    include_str!("../profiles/stalker2.toml"),
    include_str!("../profiles/mafia-toc.toml"),
    include_str!("../profiles/astroneer.toml"),
    include_str!("../profiles/schedule1.toml"),
    include_str!("../profiles/gothic2.toml"),
    include_str!("../profiles/nfs-unbound.toml"),
    include_str!("../profiles/tlou1.toml"),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub steam_app_id: Option<u32>,
    /// Numer gry w serwisie GameBanana, używany przez wyszukiwarkę modów.
    #[serde(default)]
    pub gamebanana_id: Option<u32>,
    /// Gra w serwisie Nexus Mods.
    #[serde(default)]
    pub nexus: Option<NexusGame>,
    /// Podfoldery instalacji, w których może leżeć właściwy folder gry.
    #[serde(default)]
    pub subdirs: Vec<RelPath>,
    /// Pliki, po których rozpoznajemy grę (wystarczy jeden).
    pub exe: Vec<RelPath>,
    /// Wzorce plików, których mod nie może ruszyć: `*` w nazwie, `**` na końcu.
    #[serde(default)]
    pub protected: Vec<String>,
    /// Biblioteki ładujące pliki ASI. Nie są częścią czystej gry.
    #[serde(default)]
    pub loaders: Vec<RelPath>,
    /// Dodatek, który instalujemy, gdy mod ma pliki ASI, a nie ma ich czym wczytać.
    #[serde(default)]
    pub loader_addon: Option<String>,
    /// Znane programy wymagane przez mody; instalujemy je sami, gdy są potrzebne.
    #[serde(default)]
    pub addons: Vec<Addon>,
    /// Biblioteki, po których poznajemy wymagania wtyczek ASI.
    #[serde(default)]
    pub imports: Vec<Import>,
    /// Foldery z kodem modów, sprawdzane po wyłączeniu modów.
    #[serde(default)]
    pub code_dirs: Vec<RelPath>,
    /// Foldery z zapisami gry, np. `{documents}/Gra/Zapisy`.
    #[serde(default)]
    pub saves: Vec<String>,
    /// Dodatkowe foldery z logami; główny folder gry sprawdzamy zawsze.
    #[serde(default)]
    pub log_dirs: Vec<String>,
    /// Programy uruchamiające grę z modami, jeśli są zainstalowane.
    #[serde(default)]
    pub launchers: Vec<RelPath>,
    /// Lista wtyczek, które gra ma wczytać.
    #[serde(default)]
    pub plugins: Option<PluginList>,
    /// Ustawienia gry, bez których mody się nie wczytają.
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Plik sterowania gry, do którego mody dopisują swoje klawisze.
    #[serde(default)]
    pub bindings: Option<Bindings>,
    /// Skrypty gry, które trzeba połączyć, gdy zmienia je kilka modów.
    #[serde(default)]
    pub scripts: Option<Scripts>,
    /// Lista dodatków, na której musi być każdy dodany samochód.
    #[serde(default)]
    pub dlclist: Option<DlcList>,
    /// Pliki gry potrzebne loaderowi pod inną nazwą.
    #[serde(default)]
    pub copies: Vec<CopyRule>,
    /// Pliki tworzone przez loader, zbędne bez modów.
    #[serde(default)]
    pub leftovers: Vec<Leftover>,
    /// Program, który łączy mody z grą przy jej uruchamianiu.
    #[serde(default)]
    pub frosty: Option<Frosty>,
    #[serde(default)]
    pub online_warning: Option<String>,
    /// Układ plików gry; bez niego kreator paczek nie działa.
    #[serde(default)]
    pub layout: Option<Layout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NexusGame {
    /// Nazwa gry w adresie strony.
    pub domain: String,
    pub id: u32,
}

/// Program, bez którego nie działają inne mody, np. RED4ext.
///
/// Pobieramy go wyłącznie od autora: z wydań na GitHubie albo przez jego stronę.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Addon {
    /// Identyfikator, pod którym dodatek jest widoczny na liście modów.
    pub id: String,
    pub name: String,
    /// Plik w grze świadczący o tym, że dodatek jest zainstalowany.
    pub file: RelPath,
    /// Charakterystyczny plik w archiwum; jego folder jest początkiem zawartości.
    pub marker: RelPath,
    /// Archiwum ZIP wewnątrz pobranego pliku, w którym jest właściwa zawartość.
    #[serde(default)]
    pub inner: Option<RelPath>,
    /// Co i gdzie rozpakować; brak oznacza wszystko do głównego folderu gry.
    #[serde(default)]
    pub files: Vec<FileRule>,
    /// Repozytorium `autor/nazwa` z wydaniami; brak oznacza pobieranie przez stronę.
    #[serde(default)]
    pub github: Option<String>,
    /// Wzorzec nazwy pliku w wydaniu, np. `red4ext-*.zip`.
    #[serde(default)]
    pub asset: String,
    /// Część nazwy, której szukany plik nie może mieć, np. `symbols`.
    #[serde(default)]
    pub asset_without: Option<String>,
    /// Sprawdzone wydanie na wypadek, gdyby GitHub nie odpowiadał.
    #[serde(default)]
    pub known: Option<KnownRelease>,
    pub page: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub requires: Vec<String>,
    /// Numer tego samego programu w serwisie Nexus Mods.
    #[serde(default)]
    pub nexus_mod: Option<u64>,
    /// Autor nie pozwala rozdawać kopii, więc pobieramy ją wyłącznie od niego.
    #[serde(default)]
    pub no_copies: bool,
    /// Pliki programów, z którymi ten dodatek nie może działać jednocześnie.
    #[serde(default)]
    pub conflicts: Vec<RelPath>,
}

/// Plik z listą wtyczek, np. `plugins.txt` w grach Bethesdy.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginList {
    pub file: String,
    /// Inne pliki z tą samą listą. Pliki z folderu gry tylko uzupełniamy, nigdy nie tworzymy.
    #[serde(default)]
    pub also: Vec<String>,
    /// Zapis włączonej wtyczki; `{}` to nazwa pliku.
    #[serde(default = "starred")]
    pub line: String,
    /// Folder gry, w którym leżą wtyczki.
    pub dir: RelPath,
    pub extensions: Vec<String>,
}

fn starred() -> String {
    "*{}".into()
}

impl PluginList {
    pub(crate) fn files(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.file).chain(&self.also)
    }

    pub(crate) fn entry(&self, name: &str) -> String {
        self.line.replace("{}", name)
    }
}

/// Wpis w pliku INI gry albo loadera, dodawany, gdy działa mod z plikami w `dir`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub file: String,
    pub dir: RelPath,
    /// Brak oznacza plik bez sekcji.
    #[serde(default)]
    pub section: Option<String>,
    pub key: String,
    pub value: String,
    /// Plik tworzy gra, więc bez niego nic nie zapisujemy.
    #[serde(default)]
    pub existing: bool,
}

impl Setting {
    pub(crate) fn entry(&self) -> String {
        format!("{}={}", self.key, self.value)
    }
}

/// Plik sterowania gry i to, po czym poznać pliki klawiszy w modach.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bindings {
    pub file: String,
    /// Folder gry z modami.
    pub dir: RelPath,
    /// Wzorce nazw plików z klawiszami, małymi literami; `*` to dowolny ciąg znaków.
    pub names: Vec<String>,
}

impl Bindings {
    /// Czy to nazwa pliku z klawiszami.
    pub(crate) fn matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.names
            .iter()
            .any(|pattern| matches_name(pattern, &name))
    }
}

/// Skrypty, z których gra wczytuje tylko wersję pierwszego moda.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scripts {
    /// Folder z oryginalnymi skryptami gry.
    pub base: RelPath,
    /// Folder z modami i początek nazwy tych, które gra wczytuje.
    pub dir: RelPath,
    pub prefix: String,
    /// Miejsce skryptów wewnątrz moda.
    pub inside: RelPath,
    /// Folder na połączone skrypty; alfabetycznie przed innymi modami.
    pub merged: RelPath,
    /// Foldery innych programów łączących skrypty; ich pliki mają pierwszeństwo.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Kolejność modów ustawiona w grze.
    pub order: String,
}

/// Lista dodatków, które wczytuje GTA V. Oryginał jest w zaszyfrowanym archiwum, więc
/// zamiast go zmieniać, podkładamy obok własny plik.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DlcList {
    /// Plik, który dodatek podstawia za listę z archiwum.
    pub file: RelPath,
    /// Foldery z dodatkami gry i modów.
    pub dirs: Vec<RelPath>,
    /// Plik, po którym poznajemy folder dodatku.
    pub pack: RelPath,
    /// Wpisy dodatków leżących w głównych archiwach gry.
    pub fixed: Vec<String>,
    /// Kolejność starszych dodatków Rockstar; nowsze mają w nazwie rok i numer.
    pub order: Vec<String>,
}

/// Kopia pliku gry istniejąca tak długo, jak działa mod z plikiem `when`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRule {
    pub from: RelPath,
    pub to: RelPath,
    pub when: RelPath,
}

/// Plik, który usuwamy, gdy nie działa żaden mod z folderu `when`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Leftover {
    pub file: RelPath,
    pub when: RelPath,
}

/// Frosty Mod Manager i miejsce, w którym trzyma listę modów.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frosty {
    pub exe: RelPath,
    /// Ustawienia Frosty wspólne dla wszystkich gier.
    pub file: String,
    /// Folder z modami do tej gry.
    pub dir: RelPath,
    /// Nazwa gry w ustawieniach Frosty.
    pub game: String,
    /// Zestaw modów, którym zarządzamy; bez spacji, bo Frosty ich nie przyjmuje.
    pub pack: String,
}

impl Frosty {
    /// Pliki modów w folderze Frosty, alfabetycznie.
    pub fn mods(&self, root: &Path) -> Vec<String> {
        let entries = self
            .dir
            .find_in(root)
            .and_then(|dir| fs::read_dir(dir).ok());
        let mut names: Vec<String> = entries
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.ends_with(".fbmod"))
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names
    }
}

/// Biblioteka, po której poznajemy, że wtyczka ASI wymaga dodatku.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub library: String,
    pub addon: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownRelease {
    pub tag: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

impl Addon {
    /// Programy obecne w grze, z którymi ten dodatek się wyklucza.
    pub(crate) fn rivals(&self, root: &Path) -> impl Iterator<Item = &RelPath> {
        let present = move |path: &&RelPath| path.find_in(root).is_some();
        self.conflicts.iter().filter(present)
    }

    pub fn matches_asset(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let unwanted = self.asset_without.as_deref();
        matches_name(&self.asset.to_lowercase(), &name)
            && !unwanted.is_some_and(|part| name.contains(&part.to_lowercase()))
    }
}

/// Wskazówki, jak rozłożyć pliki zwykłego moda (bez `mod.toml`) w folderze gry.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// Główny folder zawartości gry; brak oznacza główny folder gry.
    #[serde(default)]
    pub base: Option<RelPath>,
    /// Foldery zawartości, które gra nakłada na `base`.
    #[serde(default)]
    pub overlays: Vec<Overlay>,
    /// Plik, po którym poznajemy samodzielny mod we własnym folderze.
    #[serde(default)]
    pub mod_marker: Option<RelPath>,
    /// Folder na samodzielne mody, np. `lml`; brak oznacza główny folder gry.
    #[serde(default)]
    pub marker_dir: Option<RelPath>,
    /// Podfoldery `base`, po których rozpoznajemy strukturę archiwum.
    pub content_dirs: Vec<RelPath>,
    /// Foldery spotykane w archiwach bez reszty ścieżki: nazwa i miejsce w grze.
    #[serde(default)]
    pub folders: BTreeMap<String, RelPath>,
    /// Foldery całych modów rozpoznawane po zawartości.
    #[serde(default)]
    pub mod_folders: Vec<ModFolder>,
    #[serde(default)]
    pub foreign_dirs: Vec<RelPath>,
    /// Wzorce plików docelowych, których kreator nie dołącza.
    #[serde(default)]
    pub skip: Vec<String>,
    /// Rozszerzenia świadczące o tym, że mod jest do innej gry.
    #[serde(default)]
    pub reject_extensions: Vec<String>,
    /// Pliki źródłowe, których gra nie używa.
    #[serde(default)]
    pub source_extensions: Vec<String>,
    #[serde(default)]
    pub player_models: Option<RelPath>,
    #[serde(default)]
    pub skybox: Option<RelPath>,
    /// Folder docelowy dla luźnych plików o danym rozszerzeniu.
    #[serde(default)]
    pub extensions: BTreeMap<String, RelPath>,
    /// Rozszerzenia luźnych plików, które leżą w głównym folderze gry.
    #[serde(default)]
    pub root_extensions: Vec<String>,
    /// Miejsce, w którym każdy mod ma własny podfolder.
    #[serde(default)]
    pub own_folder: Option<OwnFolder>,
    /// Pliki danych gry, które loader nakłada z osobnego folderu.
    #[serde(default)]
    pub overrides: Option<Overrides>,
    /// Rodzaje plików, które leżą wewnątrz archiwów IMG gry i można je tam podmieniać.
    #[serde(default)]
    pub archive_extensions: Vec<String>,
    /// Programy, bez których gra nie wczyta modów danego rodzaju.
    #[serde(default)]
    pub frameworks: Vec<Framework>,
    /// Odmiany gry, do których mody nie są zamienne.
    #[serde(default)]
    pub editions: Option<Editions>,
}

/// Dwie odmiany gry rozpoznawane po jednym pliku, np. IL2CPP i Mono.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Editions {
    pub file: RelPath,
    /// Nazwa odmiany z tym plikiem, małymi literami.
    pub present: String,
    pub absent: String,
}

impl Editions {
    /// Odmiana zainstalowana i ta druga.
    pub fn names(&self, root: &Path) -> (&str, &str) {
        if self.file.find_in(root).is_some() {
            (&self.present, &self.absent)
        } else {
            (&self.absent, &self.present)
        }
    }

    /// Czy ścieżka wymienia którąś z odmian.
    pub fn is_named(&self, path: &str) -> bool {
        names_edition(path, &self.present) || names_edition(path, &self.absent)
    }

    /// Czy ścieżka w archiwum wskazuje tylko na tę drugą odmianę.
    pub fn is_foreign(&self, path: &str, root: &Path) -> bool {
        let (own, foreign) = self.names(root);
        names_edition(path, foreign) && !names_edition(path, own)
    }
}

/// Czy tekst wymienia odmianę. „Mono” w „Monopoly” to zwykłe słowo.
fn names_edition(text: &str, name: &str) -> bool {
    let text = text.to_lowercase();
    text.match_indices(name).any(|(at, _)| {
        let next = text[at + name.len()..].chars().next();
        next.is_none_or(|c| !c.is_alphabetic())
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnFolder {
    pub dir: RelPath,
    pub extensions: Vec<String>,
    /// Razem z takim plikiem przenosi cały jego folder, bez zmiany układu.
    #[serde(default)]
    pub whole: bool,
}

/// Podmiany danych gry bez ruszania jej plików: każdy mod ma swój folder w `dir`,
/// ułożony tak samo jak `base`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    pub base: RelPath,
    pub dir: RelPath,
    /// Foldery z `base`, po których poznajemy mod bez reszty ścieżki.
    pub dirs: Vec<RelPath>,
    /// Pliki leżące wprost w `base`.
    #[serde(default)]
    pub files: Vec<RelPath>,
    /// Folder w `base` dla luźnych plików o danym rozszerzeniu.
    #[serde(default)]
    pub extensions: BTreeMap<String, RelPath>,
    /// Rozszerzenia, których loader nie nakłada; te pliki trafiają wprost do `base`.
    #[serde(default)]
    pub direct: Vec<String>,
    /// Archiwa, które loader dołącza do gry w całości: rozszerzenie i folder.
    #[serde(default)]
    pub mounted: BTreeMap<String, RelPath>,
}

impl Overrides {
    /// Miejsce pliku wewnątrz `base`, jeśli wynika z jego folderu lub nazwy.
    pub(crate) fn locate(&self, path: &RelPath) -> Option<RelPath> {
        below(path, &self.base)
            .or_else(|| {
                let mut dirs = self.dirs.iter();
                dirs.find_map(|dir| Some(dir.join(&below(path, dir)?)))
            })
            .or_else(|| self.named(path))
    }

    fn named(&self, path: &RelPath) -> Option<RelPath> {
        let name = path.file_name().to_lowercase();
        self.files.iter().find(|file| file.key() == name).cloned()
    }

    /// Czy plik wskazuje właśnie na tę grę. Foldery typu `fonts` ma wiele archiwów.
    pub(crate) fn is_typical(&self, path: &RelPath) -> bool {
        let ext = extension(path);
        let mut dirs = self.dirs.iter().filter(|dir| dir.as_str().contains('/'));
        self.extensions.contains_key(&ext)
            || self.mounted.contains_key(&ext)
            || below(path, &self.base).is_some()
            || dirs.any(|dir| below(path, dir).is_some())
            || self.named(path).is_some()
    }
}

/// Część ścieżki za folderem `known`, gdziekolwiek w niej leży.
fn below(path: &RelPath, known: &RelPath) -> Option<RelPath> {
    let (known, inner) = (known.key(), format!("/{}", known.key()));
    let mut dirs = path.parents();
    let dir = dirs.find(|dir| dir.key() == known || dir.key().ends_with(&inner))?;
    path.strip_dir(&dir)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModFolder {
    /// Początek nazwy folderu, małymi literami; pusty pasuje do każdej.
    #[serde(default)]
    pub prefix: String,
    /// Plik lub folder, który musi być w środku.
    pub contains: RelPath,
    pub dir: RelPath,
    /// Folder to jeden dodatek: bierzemy z niego tylko pliki takie jak `contains`,
    /// a nazwę, która nic nie mówi, zastępujemy nazwą moda.
    #[serde(default)]
    pub pack: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameVersion {
    /// Program gry, z którego odczytujemy numer.
    pub exe: RelPath,
    pub version: Version,
}

impl GameVersion {
    /// Czy zainstalowana gra jest starsza. Nieznana wersja się nie liczy.
    fn is_newer_than_game(&self, root: &Path) -> bool {
        let exe = self.exe.find_in(root);
        exe.and_then(|exe| bits::version_of(&exe))
            .is_some_and(|installed| installed < self.version)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Framework {
    /// Folder modów, które tego wymagają; brak oznacza dowolny.
    #[serde(default)]
    pub dir: Option<RelPath>,
    /// Ogranicza regułę do plików z tym rozszerzeniem.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Dodatek, który to załatwia; wtedy instalujemy go zamiast pokazywać wskazówkę.
    #[serde(default)]
    pub addon: Option<String>,
    /// Programy, które robią to samo; gdy któryś jest w grze, dodatek nie jest potrzebny.
    #[serde(default)]
    pub instead: Vec<RelPath>,
    /// Wskazówka dotyczy tylko gry starszej niż podana wersja.
    #[serde(default)]
    pub before: Option<GameVersion>,
    /// Plik świadczący o instalacji; brak oznacza, że wskazówka pokazuje się zawsze.
    #[serde(default)]
    pub file: Option<RelPath>,
    pub note: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overlay {
    pub dir: RelPath,
    /// Podpowiedź, gdy ten folder zasłania pliki moda.
    #[serde(default)]
    pub shadow_note: Option<String>,
    /// Podpowiedź, gdy mod instaluje się do tego folderu.
    #[serde(default)]
    pub use_note: Option<String>,
}

impl Layout {
    /// Powody, dla których poprawnie zainstalowany mod może być niewidoczny w grze.
    pub fn visibility_notes(&self, files: &[RelPath], root: &Path) -> Vec<&str> {
        let mut notes = Vec::new();
        for overlay in &self.overlays {
            if let Some(note) = &overlay.use_note
                && files.iter().any(|f| f.strip_dir(&overlay.dir).is_some())
            {
                notes.push(note.as_str());
            }
            if let (Some(note), Some(base)) = (&overlay.shadow_note, &self.base)
                && files
                    .iter()
                    .filter_map(|f| f.strip_dir(base))
                    .any(|tail| overlay.dir.join(&tail).find_in(root).is_some())
            {
                notes.push(note.as_str());
            }
        }
        notes
    }

    /// Programy, których wymagają te pliki, niezależnie od tego, czy już są.
    fn frameworks_for(&self, files: &[RelPath]) -> impl Iterator<Item = &Framework> {
        let files: Vec<(String, String)> = files.iter().map(|f| (f.key(), extension(f))).collect();
        self.frameworks.iter().filter(move |framework| {
            let dir = framework.dir.as_ref().map(|d| format!("{}/", d.key()));
            files.iter().any(|(file, ext)| {
                dir.as_ref().is_none_or(|dir| file.starts_with(dir))
                    && (framework.extensions.is_empty() || framework.extensions.contains(ext))
            })
        })
    }

    /// Wskazówki o brakujących programach, których nie umiemy zainstalować sami.
    pub fn framework_notes(&self, files: &[RelPath], root: &Path) -> Vec<&str> {
        self.frameworks_for(files)
            .filter(|f| f.addon.is_none())
            .filter(|f| f.before.as_ref().is_none_or(|b| b.is_newer_than_game(root)))
            .filter(|f| {
                f.file.as_ref().is_none_or(|file| {
                    file.find_in(root).is_none() && files.iter().all(|f| f.key() != file.key())
                })
            })
            .map(|f| f.note.as_str())
            .collect()
    }

    pub fn is_skipped(&self, path: &RelPath) -> bool {
        let key = path.key();
        self.skip
            .iter()
            .any(|pattern| matches_pattern(&pattern.to_lowercase(), &key))
    }

    /// Foldery samodzielnych modów wśród instalowanych plików.
    pub fn standalone_dirs(&self, files: &[RelPath]) -> Vec<RelPath> {
        // Mody z własnego folderu wczytuje loader, więc nie uruchamia się ich osobno.
        let (Some(marker), None) = (&self.mod_marker, &self.marker_dir) else {
            return Vec::new();
        };
        files
            .iter()
            .filter(|f| f.file_name().eq_ignore_ascii_case(marker.as_str()))
            .filter_map(|f| f.parents().last())
            .filter(|dir| {
                self.base
                    .as_ref()
                    .is_none_or(|base| dir.key() != base.key())
            })
            .collect()
    }
}

impl GameProfile {
    pub fn parse(text: &str) -> Result<Self> {
        let profile: Self = toml::from_str(text).map_err(|e| Error::Profile(e.to_string()))?;
        if !is_valid_id(&profile.id) {
            return Err(Error::Profile(format!(
                "zły identyfikator {:?}",
                profile.id
            )));
        }
        if profile.exe.is_empty() {
            return Err(Error::Profile(format!("{}: pusta lista exe", profile.id)));
        }
        let folders = profile.saves.iter().chain(&profile.log_dirs);
        let lists = profile.plugins.iter().flat_map(PluginList::files);
        let settings = profile.settings.iter().map(|setting| &setting.file);
        let bindings = profile.bindings.iter().map(|rule| &rule.file);
        let frosty = profile.frosty.iter().map(|rule| &rule.file);
        let scripts = profile.scripts.iter().map(|rule| &rule.order);
        for folder in folders
            .chain(lists)
            .chain(settings)
            .chain(bindings)
            .chain(frosty)
            .chain(scripts)
        {
            let root = places::ROOTS.iter().find_map(|r| folder.strip_prefix(r));
            if root.is_none_or(|rest| RelPath::parse(rest).is_err()) {
                let id = &profile.id;
                return Err(Error::Profile(format!("{id}: zły folder {folder:?}")));
            }
        }
        profile.check_addons()?;
        Ok(profile)
    }

    fn check_addons(&self) -> Result<()> {
        let fail = |message: String| Err(Error::Profile(format!("{}: {message}", self.id)));
        for addon in &self.addons {
            if !is_valid_id(&addon.id) {
                return fail(format!("zły identyfikator dodatku {:?}", addon.id));
            }
            if !addon.page.starts_with("https://") {
                return fail(format!("{}: strona musi mieć adres https", addon.id));
            }
            if addon.github.is_some() == addon.asset.is_empty() {
                return fail(format!("{}: github i asset występują razem", addon.id));
            }
        }
        for addon in &self.addons {
            if let Some(known) = &addon.known
                && !addon.matches_asset(&known.file)
            {
                return fail(format!("{}: znany plik nie pasuje do wzorca", addon.id));
            }
        }
        let frameworks = self.layout.iter().flat_map(|l| &l.frameworks);
        let used = frameworks
            .filter_map(|f| f.addon.as_ref())
            .chain(&self.loader_addon)
            .chain(self.imports.iter().map(|import| &import.addon))
            .chain(self.addons.iter().flat_map(|a| &a.requires));
        for id in used {
            if self.addon(id).is_none() {
                return fail(format!("nieznany dodatek {id}"));
            }
        }
        Ok(())
    }

    pub fn addon(&self, id: &str) -> Option<&Addon> {
        self.addons.iter().find(|addon| addon.id == id)
    }

    /// Dodatki potrzebne tym plikom razem z ich własnymi wymaganiami, w kolejności instalacji.
    /// `wanted` to dodatki wymagane z innego powodu, np. według opisu moda.
    pub fn addons_for(&self, files: &[RelPath], wanted: &[String], root: &Path) -> Vec<&Addon> {
        let frameworks = self.layout.iter().flat_map(|l| l.frameworks_for(files));
        let frameworks = frameworks.filter(|f| f.instead.iter().all(|p| p.find_in(root).is_none()));
        let asi = files.iter().any(|f| extension(f) == "asi");
        let ids = self
            .loader_addon
            .iter()
            .filter(|_| asi)
            .chain(frameworks.filter_map(|f| f.addon.as_ref()))
            .chain(wanted);
        let mut found = Vec::new();
        for id in ids {
            self.collect_addon(id, &mut Vec::new(), &mut found);
        }
        found
    }

    /// Dodatki, z których bibliotek korzysta wtyczka o tej treści.
    pub(crate) fn imports_of(&self, code: &[u8]) -> impl Iterator<Item = &String> {
        self.imports.iter().filter_map(|import| {
            // Nazwa importowanej biblioteki kończy się w pliku bajtem zerowym.
            let name = [import.library.as_bytes(), b"\0"].concat();
            let found = code.windows(name.len()).enumerate().any(|(at, part)| {
                part.eq_ignore_ascii_case(&name)
                    && (at == 0 || !code[at - 1].is_ascii_alphanumeric())
            });
            found.then_some(&import.addon)
        })
    }

    fn collect_addon<'a>(&'a self, id: &str, path: &mut Vec<String>, found: &mut Vec<&'a Addon>) {
        let Some(addon) = self.addon(id) else {
            return;
        };
        // Błędny profil mógłby mieć dodatki wymagające siebie nawzajem.
        if path.iter().any(|p| p == id) || found.iter().any(|a| a.id == id) {
            return;
        }
        path.push(id.to_owned());
        for dep in &addon.requires {
            self.collect_addon(dep, path, found);
        }
        path.pop();
        found.push(addon);
    }

    /// Zwraca właściwy folder gry, jeśli `install_dir` zawiera tę grę.
    pub fn locate(&self, install_dir: &Path) -> Option<PathBuf> {
        let subdirs = self.subdirs.iter().filter_map(|d| d.find_in(install_dir));
        [install_dir.to_path_buf()]
            .into_iter()
            .chain(subdirs)
            .find(|root| {
                self.exe
                    .iter()
                    .any(|exe| exe.find_in(root).is_some_and(|p| p.is_file()))
            })
    }

    /// Ilu bitowa jest gra; `None`, gdy nie da się tego ustalić.
    pub fn bits(&self, root: &Path) -> Option<u8> {
        let mut found = self
            .exe
            .iter()
            .filter_map(|exe| bits::of_file(&exe.find_in(root)?));
        let first = found.next()?;
        found.all(|other| other == first).then_some(first)
    }

    /// Czy gra wczytuje ten plik sama, więc musi on mieć tyle samo bitów co ona.
    pub(crate) fn is_loaded_by_game(&self, path: &RelPath) -> bool {
        let key = path.key();
        extension(path) == "asi"
            || self.loaders.iter().any(|loader| loader.key() == key)
            || extension(path) == "dll" && self.addons.iter().any(|a| a.file.key() == key)
    }

    /// Czy to natywna gra na Linuksa, która nie wczyta bibliotek DLL.
    pub fn is_native_linux(&self, root: &Path) -> bool {
        let present = |windows: bool| {
            self.exe
                .iter()
                .any(|exe| exe.key().ends_with(".exe") == windows && exe.find_in(root).is_some())
        };
        present(false) && !present(true)
    }

    pub fn is_protected(&self, path: &RelPath) -> bool {
        let key = path.key();
        self.exe.iter().any(|exe| exe.key() == key)
            || self
                .protected
                .iter()
                .any(|pattern| matches_pattern(&pattern.to_lowercase(), &key))
    }
}

fn matches_pattern(pattern: &str, path: &str) -> bool {
    let mut pattern_parts = pattern.split('/');
    let mut path_parts = path.split('/');
    loop {
        match (pattern_parts.next(), path_parts.next()) {
            (Some("**"), Some(_)) => return true,
            (Some(p), Some(name)) if matches_name(p, name) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Dopasowanie pojedynczej nazwy, gdzie `*` to dowolny ciąg znaków.
fn matches_name(pattern: &str, name: &str) -> bool {
    let Some((head, tail)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(rest) = name.strip_prefix(head) else {
        return false;
    };
    rest.char_indices()
        .map(|(i, _)| i)
        .chain([rest.len()])
        .any(|i| matches_name(tail, &rest[i..]))
}

#[derive(Debug, Clone)]
pub struct Profiles(BTreeMap<String, GameProfile>);

impl Profiles {
    pub fn builtin() -> Result<Self> {
        let mut profiles = BTreeMap::new();
        for text in BUILTIN {
            let profile = GameProfile::parse(text)?;
            profiles.insert(profile.id.clone(), profile);
        }
        Ok(Self(profiles))
    }

    /// Wczytuje dodatkowe profile; ten sam identyfikator zastępuje wbudowany.
    pub fn load_dir(&mut self, dir: &Path) -> Result<()> {
        let entries = fs::read_dir(dir).context(|| format!("odczyt {}", dir.display()))?;
        for entry in entries {
            let path = entry
                .context(|| format!("odczyt {}", dir.display()))?
                .path();
            if path.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            let text =
                fs::read_to_string(&path).context(|| format!("odczyt {}", path.display()))?;
            let profile = GameProfile::parse(&text)?;
            self.0.insert(profile.id.clone(), profile);
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&GameProfile> {
        self.0.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &GameProfile> {
        self.0.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_profiles_are_valid_and_distinct() {
        assert_eq!(Profiles::builtin().unwrap().iter().count(), BUILTIN.len());
    }

    #[test]
    fn protects_game_archives_but_not_mods_folder() {
        let profiles = Profiles::builtin().unwrap();
        let gta5 = profiles.get("gta5-legacy").unwrap();
        let protected = |p: &str| gta5.is_protected(&RelPath::parse(p).unwrap());
        assert!(protected("gta5.EXE"));
        assert!(protected("x64a.rpf"));
        assert!(protected("update/update.rpf"));
        assert!(protected("BattlEye/a/b.dll"));
        assert!(!protected("mods/update/update.rpf"));
        assert!(!protected("scripts/mod.dll"));
        assert!(!protected("update/x64/dlcpacks/auto/dlc.rpf"));
    }

    #[test]
    fn edition_is_a_whole_word() {
        for (text, found) in [
            ("MoreGunsMono.dll", true),
            ("Backpack (Melon - MONO)/a.dll", true),
            ("Monopoly.dll", false),
            ("a.dll", false),
        ] {
            assert_eq!(names_edition(text, "mono"), found, "{text}");
        }
    }

    #[test]
    fn wildcard_matching() {
        assert!(matches_pattern("x64*.rpf", "x64a.rpf"));
        assert!(matches_pattern("*", "cokolwiek"));
        assert!(!matches_pattern("*.rpf", "mods/a.rpf"));
        assert!(!matches_pattern("a/**", "a"));
    }
}
