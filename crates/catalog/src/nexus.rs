//! Serwis Nexus Mods.
//!
//! Przeglądanie działa bez konta. Pobieranie prosto z programu serwis pozwala tylko
//! kontom Premium z kluczem API; pozostali pobierają plik przyciskiem na stronie moda
//! (`Error::NeedsBrowser`), a program zabiera go z folderu pobranych. Przycisk „Mod Manager
//! Download” daje link `nxm://` z przepustką na jeden plik, która działa też bez Premium.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};

use serde_json::{Value, json};

use crate::http::{Http, check_host};
use crate::text::{self, clean};
use crate::{Catalog, Details, Entry, Error, GameRef, Page, RemoteFile, Requirement, Result, Sort};

pub const ID_PREFIX: &str = "nexus.";
const GRAPHQL: &str = "https://api.nexusmods.com/v2/graphql";
const REST: &str = "https://api.nexusmods.com/v1";
const SITE: &str = "https://www.nexusmods.com";
const PER_PAGE: u32 = 20;
const MAX_LINK: usize = 1000;
const FIELDS: &str = "modId name summary version author updatedAt pictureUrl thumbnailUrl \
                      endorsements downloads adultContent status modCategory { name } \
                      game { id domainName }";

/// Pobranie jednego pliku, przyznane przez stronę: klucz i termin ważności.
type Ticket = (String, String);

pub struct Nexus {
    http: Http,
    key: RwLock<Option<String>>,
    /// Przepustki z linków, według adresu pliku.
    tickets: Mutex<HashMap<String, Ticket>>,
}

/// Link `nxm://` z przycisku „Mod Manager Download”.
#[derive(Clone, PartialEq, Eq)]
pub struct FileLink {
    pub domain: String,
    number: String,
    file: String,
    ticket: Option<Ticket>,
}

impl fmt::Debug for FileLink {
    /// Przepustka jest tajna, więc nie trafia do komunikatów.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "nxm://{}/mods/{}/files/{}",
            self.domain, self.number, self.file
        )
    }
}

impl FileLink {
    pub fn parse(link: &str) -> Option<Self> {
        let link = link.trim();
        let scheme = link.get(..6)?;
        if link.len() > MAX_LINK || !scheme.eq_ignore_ascii_case("nxm://") {
            return None;
        }
        let (path, query) = link[6..].split_once('?').unwrap_or((&link[6..], ""));
        let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
        let [domain, "mods", number, "files", file] = parts[..] else {
            return None;
        };
        if !is_domain(domain) || !is_number(number) || !is_number(file) {
            return None;
        }
        let value = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_owned())
        };
        // Te znaki wrócą do adresu zapytania bez zmian.
        let safe = |c: u8| c.is_ascii_alphanumeric() || b"-_.~%+=/".contains(&c);
        let key = value("key").filter(|key| !key.is_empty() && key.bytes().all(safe));
        let expires = value("expires").filter(|time| is_number(time));
        Some(Self {
            domain: domain.to_lowercase(),
            number: number.to_owned(),
            file: file.to_owned(),
            ticket: key.zip(expires),
        })
    }
}

/// Katalog, w którym klucz API odblokowuje pobieranie prosto z programu.
pub trait NexusService: Catalog {
    fn set_key(&self, key: Option<String>);
    /// Sprawdza klucz w serwisie.
    fn account(&self, key: &str) -> Result<Account>;
    /// Mod i plik wskazany linkiem. Zapamiętuje przepustkę do jego pobrania.
    fn linked(&self, game: &GameRef, link: &FileLink) -> Result<(Entry, RemoteFile)>;
}

/// Właściciel klucza API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub premium: bool,
}

impl Nexus {
    pub fn new(key: Option<String>) -> Self {
        Self {
            http: Http::new("Nexus Mods"),
            key: RwLock::new(key),
            tickets: Mutex::default(),
        }
    }

    /// Wszystkie pliki moda, a z `old` także te, które autor już wycofał z listy.
    fn all_files(&self, place: &Place, old: bool) -> Result<Vec<RemoteFile>> {
        let text = "query ($mod: ID!, $game: ID!) { modFiles(modId: $mod, gameId: $game) { \
                    fileId name uri version sizeInBytes size category scannedV2 date \
                    description } }";
        let data = self.query(text, json!({"mod": place.number, "game": place.game}))?;
        Ok(parse_files(&data["modFiles"], place, old))
    }

    fn query(&self, query: &str, variables: Value) -> Result<Value> {
        let body = json!({"query": query, "variables": variables});
        let mut json = self.http.post_json(GRAPHQL, &body)?;
        if let Some(error) = json["errors"][0]["message"].as_str() {
            return Err(Error::Response(clean(error)));
        }
        Ok(json["data"].take())
    }

    /// Pyta o jeden mod; `fields` to pola z definicji `Mod`.
    fn one(&self, number: &str, game: &str, fields: &str) -> Result<Value> {
        let text = format!(
            "query ($mod: ID!, $game: ID!) {{ mod(modId: $mod, gameId: $game) {{ {fields} }} }}"
        );
        let mut data = self.query(&text, json!({"mod": number, "game": game}))?;
        Ok(data["mod"].take())
    }
}

impl NexusService for Nexus {
    fn set_key(&self, key: Option<String>) {
        *self.key.write().unwrap_or_else(PoisonError::into_inner) = key;
    }

    fn account(&self, key: &str) -> Result<Account> {
        let url = format!("{REST}/users/validate.json");
        match self.http.json_with_secret(&url, ("apikey", key))? {
            Ok(json) => Ok(Account {
                name: clean(json["name"].as_str().unwrap_or_default()),
                premium: json["is_premium"].as_bool().unwrap_or(false),
            }),
            Err(code) => Err(refused(code)),
        }
    }

    fn linked(&self, game: &GameRef, link: &FileLink) -> Result<(Entry, RemoteFile)> {
        let missing = || Error::Key("nie ma już pliku, do którego prowadzi ten link");
        let nexus = game.nexus.as_ref().filter(|n| n.domain == link.domain);
        let nexus = nexus.ok_or_else(missing)?;
        let found = self.one(&link.number, &nexus.id.to_string(), FIELDS)?;
        // Użytkownik sam otworzył stronę tego moda, więc filtr treści nie ma tu zastosowania.
        let entry = parse_entry(&found, true).ok_or_else(missing)?;
        let files = self.all_files(&Place::of(&entry)?, true)?;
        let wanted = format!("&file_id={}", link.file);
        let file = files.into_iter().find(|file| file.url.ends_with(&wanted));
        let file = file.ok_or_else(missing)?;
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        match &link.ticket {
            Some(ticket) => tickets.insert(file.url.clone(), ticket.clone()),
            None => tickets.remove(&file.url),
        };
        Ok((entry, file))
    }
}

/// Czy zamiast nazwy pliku mamy tytuł, numer moda i wersję, bez rozszerzenia (`file_name`).
pub fn is_titled(file: &RemoteFile) -> bool {
    let place = file
        .url
        .strip_prefix(SITE)
        .and_then(|rest| rest.split_once("/mods/"));
    let number = place.and_then(|(_, rest)| rest.split('?').next());
    number.is_some_and(|number| {
        is_number(number)
            && archive_kind(&file.name).is_none()
            && format!("{} ", file.name).contains(&format!(" {number} "))
    })
}

/// Plik dodatkowy dostaje własny identyfikator, żeby nie zastąpił głównego pliku moda.
pub fn separate_extra(entry: &mut Entry, file: &RemoteFile) {
    let id = file.url.rsplit_once("file_id=").map(|(_, id)| id);
    if let Some(id) = id.filter(|_| !file.is_main && entry.id.starts_with(ID_PREFIX)) {
        entry.id = format!("{}.plik{id}", entry.id);
        entry.name = format!("{}: {}", entry.name, file.name);
    }
}

impl Catalog for Nexus {
    fn browse(&self, game: &GameRef, query: &str, sort: Sort, page: u32) -> Result<Page> {
        let Some(nexus) = &game.nexus else {
            return Ok(Page {
                is_last: true,
                ..Page::default()
            });
        };
        let offset = (page.max(1) - 1) * PER_PAGE;
        let mut filter = json!({
            "gameDomainName": [{"value": nexus.domain, "op": "EQUALS"}],
        });
        if !game.adult {
            filter["adultContent"] = json!([{"value": false, "op": "EQUALS"}]);
        }
        let query = query.trim();
        if !query.is_empty() {
            filter["name"] = json!([{"value": query, "op": "WILDCARD"}]);
        }
        let order = match sort {
            // Wyniki wyszukiwania układamy od najbardziej lubianych.
            Sort::Newest if query.is_empty() => json!([{"createdAt": {"direction": "DESC"}}]),
            _ => json!([{"endorsements": {"direction": "DESC"}}]),
        };
        let text = format!(
            "query ($filter: ModsFilter, $sort: [ModsSort!], $count: Int, $offset: Int) {{ \
             mods(filter: $filter, sort: $sort, count: $count, offset: $offset) {{ \
             totalCount nodes {{ {FIELDS} }} }} }}"
        );
        let variables =
            json!({"filter": filter, "sort": order, "count": PER_PAGE, "offset": offset});
        parse_page(&self.query(&text, variables)?["mods"], offset, game.adult)
    }

    fn details(&self, entry: &Entry) -> Result<Details> {
        let place = Place::of(entry)?;
        let fields = "description summary pictureUrl downloads";
        Ok(parse_details(&self.one(
            &place.number,
            &place.game,
            fields,
        )?))
    }

    fn latest(&self, game: &GameRef, id: &str, origin: Option<&str>) -> Result<Option<Entry>> {
        let number: Option<u64> = id.strip_prefix(ID_PREFIX).and_then(|n| n.parse().ok());
        let (Some(number), Some(nexus), None) = (number, &game.nexus, origin) else {
            return Ok(None);
        };
        let found = self.one(&number.to_string(), &nexus.id.to_string(), FIELDS)?;
        Ok(parse_entry(&found, game.adult))
    }

    fn files(&self, entry: &Entry) -> Result<Vec<RemoteFile>> {
        self.all_files(&Place::of(entry)?, false)
    }

    fn requirements(&self, entry: &Entry) -> Result<Vec<Requirement>> {
        let place = Place::of(entry)?;
        let fields =
            "modRequirements { nexusRequirements { nodes { modId modName gameId notes } } }";
        let found = self.one(&place.number, &place.game, fields)?;
        let nodes = &found["modRequirements"]["nexusRequirements"]["nodes"];
        Ok(parse_requirements(nodes, &place))
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        let browser = || Error::NeedsBrowser(file.url.clone());
        let key = self.key.read().unwrap_or_else(PoisonError::into_inner);
        let key = key.clone().ok_or_else(browser)?;
        let mut api = api_address(&file.url).ok_or_else(|| Error::Url(clean(&file.url)))?;
        // Przepustka działa raz i krótko, więc nie zostaje na następne pobranie.
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        let ticket = tickets.remove(&file.url);
        drop(tickets);
        if let Some((pass, expires)) = &ticket {
            api = format!("{api}?key={pass}&expires={expires}");
        }
        let links = match self.http.json_with_secret(&api, ("apikey", &key))? {
            Ok(links) => links,
            Err(400 | 403 | 410) if ticket.is_some() => {
                return Err(Error::Key(
                    "link wygasł albo jest z innego konta niż klucz API; kliknij przycisk na \
                     stronie jeszcze raz",
                ));
            }
            // Konto bez Premium: zostaje przycisk na stronie.
            Err(403) => return Err(browser()),
            Err(code) => return Err(refused(code)),
        };
        let link = links[0]["URI"]
            .as_str()
            .ok_or_else(|| Error::Response("brak adresu pliku".into()))?;
        let link = link.replace(' ', "%20");
        check_host(&link, &["nexusmods.com", "nexus-cdn.com"])?;
        self.http
            .download(&link, &with_kind(file, &link), dir, progress)
    }

    fn image(&self, url: &str) -> Result<Vec<u8>> {
        check_host(url, &["nexusmods.com"])?;
        self.http.image(url)
    }
}

/// Położenie moda w serwisie, zapisane w kluczu wpisu.
struct Place {
    domain: String,
    game: String,
    number: String,
}

impl Place {
    fn of(entry: &Entry) -> Result<Self> {
        let parts: Vec<&str> = entry.key.split(':').collect();
        match parts.as_slice() {
            ["nexus", domain, game, number] => Ok(Self {
                domain: (*domain).to_owned(),
                game: (*game).to_owned(),
                number: (*number).to_owned(),
            }),
            _ => Err(Error::Response(format!("nieznany mod {}", entry.key))),
        }
    }
}

fn refused(code: u16) -> Error {
    match code {
        401 => Error::Key("serwis nie rozpoznał klucza API; sprawdź go w ustawieniach"),
        429 => Error::Key("wykorzystano limit zapytań; spróbuj ponownie za godzinę"),
        _ => Error::Network {
            host: "Nexus Mods".into(),
            cause: format!("serwer zwrócił błąd {code}"),
        },
    }
}

/// Z adresu strony pliku robi adres, pod którym API podaje link do pobrania.
fn api_address(page: &str) -> Option<String> {
    let rest = page.strip_prefix(SITE)?.strip_prefix('/')?;
    let (path, query) = rest.split_once('?')?;
    let [domain, "mods", number] = path.split('/').collect::<Vec<_>>()[..] else {
        return None;
    };
    let file = query.split('&').find_map(|p| p.strip_prefix("file_id="))?;
    (is_domain(domain) && is_number(number) && is_number(file))
        .then(|| format!("{REST}/games/{domain}/mods/{number}/files/{file}/download_link.json"))
}

fn is_number(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_domain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn parse_page(json: &Value, offset: u32, adult: bool) -> Result<Page> {
    let nodes = json["nodes"]
        .as_array()
        .ok_or_else(|| Error::Response("brak listy modów".into()))?;
    let total = json["totalCount"].as_u64().unwrap_or(0);
    Ok(Page {
        entries: nodes
            .iter()
            .filter_map(|node| parse_entry(node, adult))
            .collect(),
        total,
        is_last: nodes.is_empty() || u64::from(offset) + nodes.len() as u64 >= total,
    })
}

fn parse_entry(node: &Value, adult: bool) -> Option<Entry> {
    if (node["adultContent"] == true && !adult) || node["status"] != "published" {
        return None;
    }
    let text = |value: &Value| value.as_str().map(clean).filter(|t| !t.is_empty());
    let number = node["modId"].as_u64()?;
    let game = node["game"]["id"].as_u64()?;
    let domain = text(&node["game"]["domainName"]).filter(|d| is_domain(d))?;
    Some(Entry {
        key: format!("nexus:{domain}:{game}:{number}"),
        id: format!("{ID_PREFIX}{number}"),
        publisher: None,
        name: text(&node["name"])?,
        author: text(&node["author"]).unwrap_or_default(),
        category: text(&node["modCategory"]["name"]).unwrap_or_default(),
        version: text(&node["version"]),
        likes: node["endorsements"].as_u64().unwrap_or(0),
        page_url: format!("{SITE}/{domain}/mods/{number}"),
        thumbnail: [&node["thumbnailUrl"], &node["pictureUrl"]]
            .into_iter()
            .find_map(image_url),
        updated: node["updatedAt"]
            .as_str()
            .and_then(text::timestamp)
            .unwrap_or(0),
    })
}

fn image_url(value: &Value) -> Option<String> {
    let url = value.as_str()?;
    check_host(url, &["nexusmods.com"]).ok()?;
    Some(url.to_owned())
}

fn parse_details(json: &Value) -> Details {
    let description = text::from_bbcode(json["description"].as_str().unwrap_or_default());
    let summary = text::from_html(json["summary"].as_str().unwrap_or_default());
    Details {
        description: if description.is_empty() {
            summary
        } else {
            description
        },
        images: image_url(&json["pictureUrl"]).into_iter().collect(),
        downloads: json["downloads"].as_u64(),
        license: String::new(),
    }
}

fn parse_files(json: &Value, place: &Place, old: bool) -> Vec<RemoteFile> {
    let mut files: Vec<(bool, u64, RemoteFile)> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let category = file["category"].as_str()?;
            let current = matches!(category, "MAIN" | "UPDATE" | "OPTIONAL" | "MISCELLANEOUS");
            if !current && !old {
                return None;
            }
            let is_main = category == "MAIN";
            // Starsze wpisy nie mają dokładnego rozmiaru, tylko zaokrąglony do kilobajtów.
            let exact = file["sizeInBytes"].as_str().and_then(|s| s.parse().ok());
            let size = exact.or_else(|| Some((file["size"].as_u64()? + 1) * 1024))?;
            let title = clean(file["name"].as_str().unwrap_or_default());
            let version = clean(file["version"].as_str().unwrap_or_default());
            let about = text::from_html(file["description"].as_str().unwrap_or_default());
            let scanned = match file["scannedV2"].as_str() {
                Some("VERIFIED" | "INTERNALLY_VERIFIED" | "MANUALLY_VERIFIED") => Some(true),
                Some("QUARANTINED" | "MOD_DOES_NOT_EXIST" | "FILE_NOT_FOUND") => Some(false),
                _ => None,
            };
            let found = RemoteFile {
                name: file_name(
                    &clean(file["uri"].as_str()?),
                    &title,
                    &place.number,
                    &version,
                ),
                size,
                description: format!("{title} {version}. {about}").trim().to_owned(),
                url: format!(
                    "{SITE}/{}/mods/{}?tab=files&file_id={}",
                    place.domain,
                    place.number,
                    file["fileId"].as_u64()?
                ),
                checksum: None,
                scanned,
                is_main,
            };
            Some((is_main, file["date"].as_u64().unwrap_or(0), found))
        })
        .collect();
    files.sort_by_key(|(main, date, _)| std::cmp::Reverse((*main, *date)));
    files.into_iter().map(|(_, _, file)| file).collect()
}

/// Końcówka nazwy archiwum, np. `zip`.
fn archive_kind(name: &str) -> Option<&str> {
    let (_, kind) = name.rsplit_once('.')?;
    let known = ["zip", "7z", "rar"];
    known
        .iter()
        .any(|k| kind.eq_ignore_ascii_case(k))
        .then_some(kind)
}

/// Nowsze wpisy mają zamiast nazwy pliku położenie na serwerze. Przeglądarka zapisuje taki plik
/// jako tytuł, numer moda i wersję z datą, więc tak samo zaczynamy nazwę.
fn file_name(uri: &str, title: &str, number: &str, version: &str) -> String {
    if uri.contains('/') && archive_kind(uri).is_none() {
        format!("{title} {number} {version}").trim().to_owned()
    } else {
        uri.to_owned()
    }
}

/// Uzupełnia nazwę o rozszerzenie z adresu pobierania, bo po nim poznajemy rodzaj archiwum.
fn with_kind(file: &RemoteFile, link: &str) -> RemoteFile {
    let mut file = file.clone();
    let path = link.split(['?', '#']).next().unwrap_or_default();
    if archive_kind(&file.name).is_none()
        && let Some(kind) = archive_kind(path)
    {
        file.name = format!("{}.{kind}", file.name);
    }
    file
}

fn parse_requirements(nodes: &Value, place: &Place) -> Vec<Requirement> {
    let number = |value: &Value| {
        let text = value.as_str().and_then(|s| s.parse().ok());
        text.or_else(|| value.as_u64())
    };
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let game = number(&node["gameId"]).map(|id| id.to_string());
            let notes = node["notes"].as_str().unwrap_or_default().to_lowercase();
            // Autorzy wpisują tu też mody tylko polecane.
            if game.as_ref() != Some(&place.game) || notes.contains("optional") {
                return None;
            }
            Some(Requirement {
                number: number(&node["modId"])?,
                name: clean(node["modName"].as_str()?),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> Value {
        json!({"modId": 4454, "name": "Dealer", "version": "3.0.2", "author": "A",
               "updatedAt": "2026-12-06T13:34:09Z", "endorsements": 3, "adultContent": false,
               "status": "published", "modCategory": {"name": "Gameplay"},
               "pictureUrl": "https://zly.pl/a.png",
               "thumbnailUrl": "https://staticdelivery.nexusmods.com/t.png",
               "game": {"domainName": "cyberpunk2077", "id": 3333}})
    }

    fn place() -> Place {
        Place::of(&parse_entry(&node(), false).unwrap()).unwrap()
    }

    #[test]
    fn reads_entries_and_hides_adult_content() {
        let mut adult = node();
        adult["adultContent"] = json!(true);
        let mut hidden = node();
        hidden["status"] = json!("hidden");
        let json = json!({"totalCount": 30, "nodes": [node(), adult, hidden]});
        assert_eq!(parse_page(&json, 20, true).unwrap().entries.len(), 2);
        let page = parse_page(&json, 20, false).unwrap();
        assert!(!page.is_last);
        let [entry] = page.entries.as_slice() else {
            panic!("{:?}", page.entries);
        };
        assert_eq!(entry.id, "nexus.4454");
        assert_eq!(entry.key, "nexus:cyberpunk2077:3333:4454");
        assert!(entry.updated > 0);
        assert_eq!(
            entry.thumbnail.as_deref(),
            Some("https://staticdelivery.nexusmods.com/t.png")
        );
        assert!(parse_page(&json!({}), 0, false).is_err());
    }

    #[test]
    fn lists_current_files_with_main_first() {
        let file = |id: u64, category: &str, scan: &str| {
            json!({"fileId": id, "name": "Plik", "uri": format!("plik-{id}.zip"), "version": "1",
                   "sizeInBytes": "10", "size": 1, "category": category, "scannedV2": scan,
                   "date": id, "description": ""})
        };
        let json = json!([
            file(1, "ARCHIVED", "VERIFIED"),
            file(2, "OPTIONAL", "QUARANTINED"),
            file(3, "MAIN", "VERIFIED"),
            file(4, "OLD_VERSION", "VERIFIED"),
        ]);
        let files = parse_files(&json, &place(), false);
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["plik-3.zip", "plik-2.zip"]);
        assert!(files[0].is_main && files[0].size == 10);
        assert_eq!(files[1].scanned, Some(false));
        assert_eq!(parse_files(&json, &place(), true).len(), 4);
        assert_eq!(
            api_address(&files[0].url).unwrap(),
            "https://api.nexusmods.com/v1/games/cyberpunk2077/mods/4454/files/3/download_link.json"
        );
    }

    #[test]
    fn names_files_without_a_name() {
        let json = json!([{"fileId": 75050, "name": "Multi Companion Mod Remastered",
            "uri": "1c/82/bd/1c82bdf4-0c25-43a7-9414-bb5623bc3006", "version": "3",
            "sizeInBytes": "926764", "size": 905, "category": "MAIN"}]);
        let file = parse_files(&json, &place(), false).remove(0);
        assert_eq!(file.name, "Multi Companion Mod Remastered 4454 3");
        assert!(is_titled(&file));
        let named = with_kind(&file, "https://cf.nexus-cdn.com/1/2/Mod%203.1.7z?md5=a.zip");
        assert_eq!(named.name, "Multi Companion Mod Remastered 4454 3.7z");
        assert_eq!(with_kind(&named, "https://x/y.zip").name, named.name);
        for name in ["Program-4454-3.exe", "Mod 4454 3.zip", "Mod 44541 3"] {
            let other = RemoteFile {
                name: name.into(),
                ..file.clone()
            };
            assert!(!is_titled(&other), "{name}");
        }
    }

    #[test]
    fn builds_api_addresses_only_from_proper_pages() {
        for bad in [
            "https://www.nexusmods.com.zly.pl/a/mods/1?file_id=2",
            "https://www.nexusmods.com/a/../mods/1?file_id=2",
            "https://www.nexusmods.com/a/mods/1x?file_id=2",
            "https://www.nexusmods.com/a/mods/1?tab=files",
        ] {
            assert_eq!(api_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn skips_optional_requirements() {
        let nodes = json!([
            {"modId": "2380", "modName": "RED4ext", "gameId": "3333", "notes": "Required"},
            {"modId": "1", "modName": "Dodatek", "gameId": "3333", "notes": "Optional"},
            {"modId": "2", "modName": "Inna gra", "gameId": "110", "notes": null},
        ]);
        let found = parse_requirements(&nodes, &place());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].number, found[0].name.as_str()), (2380, "RED4ext"));
    }

    #[test]
    fn without_key_download_needs_browser() {
        let file = json!([{"fileId": 3, "name": "P", "uri": "p.zip", "version": "1",
                           "sizeInBytes": "10", "category": "MAIN"}]);
        let file = parse_files(&file, &place(), false).remove(0);
        let result = Nexus::new(None).download(&file, Path::new("."), &|_| true);
        assert!(matches!(result, Err(Error::NeedsBrowser(url)) if url == file.url));
    }

    #[test]
    fn reads_only_proper_file_links() {
        let link = "nxm://Witcher3/mods/13144/files/75050?key=Ab-_1&expires=1790000000&user_id=7";
        let read = FileLink::parse(link).unwrap();
        assert_eq!(read.domain, "witcher3");
        assert_eq!(read.ticket, Some(("Ab-_1".into(), "1790000000".into())));
        assert_eq!(format!("{read:?}"), "nxm://witcher3/mods/13144/files/75050");
        // Konta Premium dostają link bez przepustki.
        let bare = FileLink::parse("nxm://witcher3/mods/13144/files/75050").unwrap();
        assert_eq!(bare.ticket, None);
        for bad in [
            "",
            "nxm",
            "https://witcher3/mods/1/files/2",
            "nxm://witcher3/mods/1",
            "nxm://witcher3/mods/../files/2",
            "nxm://a/b/mods/1/files/2",
            "nxm://witcher3/collections/abc/revisions/1",
            "nxm://wit cher/mods/1/files/2",
            "żółć://x",
        ] {
            assert_eq!(FileLink::parse(bad), None, "{bad}");
        }
        for odd in [
            "key=a b&expires=1",
            "key=a&expires=x",
            "key=&expires=1",
            "key=a#b&expires=1",
        ] {
            let link = format!("nxm://witcher3/mods/1/files/2?{odd}");
            assert_eq!(FileLink::parse(&link).unwrap().ticket, None, "{odd}");
        }
    }
}
