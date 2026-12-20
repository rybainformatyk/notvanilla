//! Klient publicznego API serwisu GameBanana.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::http::{Http, check_host};
use crate::text::{self, clean};
use crate::{Catalog, Checksum, Details, Entry, Error, GameRef, Page, RemoteFile, Result, Sort};

const API: &str = "https://gamebanana.com/apiv11";
const PER_PAGE: &str = "15";
const MAX_IMAGES: usize = 12;
const ID_PREFIX: &str = "gamebanana.";

#[derive(Debug, Clone)]
pub struct GameBanana {
    http: Http,
}

impl Default for GameBanana {
    fn default() -> Self {
        Self::new()
    }
}

impl GameBanana {
    pub fn new() -> Self {
        Self {
            http: Http::new("GameBanana"),
        }
    }

    fn json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.http.json(&format!("{API}/{path}"), query)
    }
}

impl Catalog for GameBanana {
    fn browse(&self, game: &GameRef, query: &str, sort: Sort, page: u32) -> Result<Page> {
        let adult = game.adult;
        let Some(game) = game.gamebanana else {
            return Ok(Page {
                is_last: true,
                ..Page::default()
            });
        };
        let (game, page) = (game.to_string(), page.max(1).to_string());
        let query = query.trim();
        let json = if query.is_empty() {
            let sort = match sort {
                Sort::Popular => "Generic_MostDownloaded",
                Sort::Newest => "Generic_Newest",
            };
            self.json(
                "Mod/Index",
                &[
                    ("_nPerpage", PER_PAGE),
                    ("_nPage", &page),
                    ("_aFilters[Generic_Game]", &game),
                    ("_sSort", sort),
                ],
            )?
        } else {
            self.json(
                "Util/Search/Results",
                &[
                    ("_sModelName", "Mod"),
                    ("_sOrder", "best_match"),
                    ("_idGameRow", &game),
                    ("_sSearchString", query),
                    ("_nPerpage", PER_PAGE),
                    ("_nPage", &page),
                ],
            )?
        };
        parse_page(&json, adult)
    }

    fn files(&self, entry: &Entry) -> Result<Vec<RemoteFile>> {
        parse_files(&self.json(&format!("Mod/{}/DownloadPage", number(entry)?), &[])?)
    }

    fn details(&self, entry: &Entry) -> Result<Details> {
        let json = self.json(&format!("Mod/{}/ProfilePage", number(entry)?), &[])?;
        Ok(parse_details(&json))
    }

    fn latest(&self, game: &GameRef, id: &str, origin: Option<&str>) -> Result<Option<Entry>> {
        let number: Option<u64> = id.strip_prefix(ID_PREFIX).and_then(|n| n.parse().ok());
        match number {
            // Mod z sieci mógłby udawać numer z GameBanana, więc decyduje też pochodzenie.
            Some(number) if origin.is_none() => {
                let json = self.json(&format!("Mod/{number}/ProfilePage"), &[])?;
                Ok(parse_entry(&json, game.adult))
            }
            _ => Ok(None),
        }
    }

    fn download(
        &self,
        file: &RemoteFile,
        dir: &Path,
        progress: &dyn Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        check_url(&file.url)?;
        self.http.download(&file.url, file, dir, progress)
    }

    fn image(&self, url: &str) -> Result<Vec<u8>> {
        check_url(url)?;
        self.http.image(url)
    }
}

/// Adresy z API muszą prowadzić do GameBanana, a nie gdziekolwiek indziej.
fn check_url(url: &str) -> Result<()> {
    check_host(url, &["gamebanana.com"])
}

fn parse_page(json: &Value, adult: bool) -> Result<Page> {
    let records = json["_aRecords"]
        .as_array()
        .ok_or_else(|| Error::Response("brak listy modów".into()))?;
    Ok(Page {
        entries: records
            .iter()
            .filter_map(|record| parse_entry(record, adult))
            .collect(),
        total: json["_aMetadata"]["_nRecordCount"].as_u64().unwrap_or(0),
        is_last: json["_aMetadata"]["_bIsComplete"].as_bool().unwrap_or(true),
    })
}

/// Pomija wpisy bez plików, a bez zgody `adult` także te z oznaczeniem treści dla dorosłych.
fn parse_entry(record: &Value, adult: bool) -> Option<Entry> {
    let flag = |key: &str| record[key].as_bool().unwrap_or(false);
    let has_files =
        flag("_bHasFiles") || record["_aFiles"].as_array().is_some_and(|f| !f.is_empty());
    let rated = flag("_bHasContentRatings");
    if !has_files || !(adult || !rated && record["_sInitialVisibility"].as_str() == Some("show")) {
        return None;
    }
    let text = |value: &Value| value.as_str().map(clean).filter(|t| !t.is_empty());
    let image = &record["_aPreviewMedia"]["_aImages"][0];
    let id = format!("{ID_PREFIX}{}", record["_idRow"].as_u64()?);
    let date = |key: &str| record[key].as_u64();
    Some(Entry {
        key: id.clone(),
        id,
        publisher: None,
        name: text(&record["_sName"])?,
        author: text(&record["_aSubmitter"]["_sName"]).unwrap_or_default(),
        category: text(&record["_aSubCategory"]["_sName"])
            .or_else(|| text(&record["_aRootCategory"]["_sName"]))
            .or_else(|| text(&record["_aCategory"]["_sName"]))
            .unwrap_or_default(),
        version: text(&record["_sVersion"]),
        likes: record["_nLikeCount"].as_u64().unwrap_or(0),
        page_url: text(&record["_sProfileUrl"])
            .filter(|url| check_url(url).is_ok())
            .unwrap_or_default(),
        thumbnail: image_url(image, &["_sFile530", "_sFile220", "_sFile"]),
        updated: date("_tsDateUpdated")
            .max(date("_tsDateModified"))
            .unwrap_or(0),
    })
}

fn number(entry: &Entry) -> Result<u64> {
    let number = entry.id.strip_prefix(ID_PREFIX);
    number
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| Error::Response(format!("nieznany numer moda {}", entry.id)))
}

fn image_url(image: &Value, sizes: &[&str]) -> Option<String> {
    let base = image["_sBaseUrl"].as_str()?;
    let file = sizes.iter().find_map(|size| image[*size].as_str())?;
    Some(format!("{base}/{file}")).filter(|url| check_url(url).is_ok())
}

fn parse_details(json: &Value) -> Details {
    let html = |key: &str| text::from_html(json[key].as_str().unwrap_or_default());
    let (short, long) = (html("_sDescription"), html("_sText"));
    let images = json["_aPreviewMedia"]["_aImages"].as_array();
    Details {
        description: if long.is_empty() { short } else { long },
        images: images
            .into_iter()
            .flatten()
            .filter_map(|image| image_url(image, &["_sFile800", "_sFile", "_sFile530"]))
            .take(MAX_IMAGES)
            .collect(),
        downloads: json["_nDownloadCount"].as_u64(),
        license: html("_sLicense"),
    }
}

fn parse_files(json: &Value) -> Result<Vec<RemoteFile>> {
    if json["_bIsTrashed"] == true || json["_bIsWithheld"] == true {
        return Err(Error::Response("mod został usunięty z serwisu".into()));
    }
    let Some(files) = json["_aFiles"].as_array() else {
        return Ok(Vec::new());
    };
    let parse = |file: &Value| {
        Some(RemoteFile {
            name: clean(file["_sFile"].as_str()?),
            size: file["_nFilesize"].as_u64()?,
            description: clean(file["_sDescription"].as_str().unwrap_or_default()),
            url: file["_sDownloadUrl"].as_str()?.to_owned(),
            checksum: Some(Checksum::Md5(file["_sMd5Checksum"].as_str()?.to_owned())),
            is_main: false,
            scanned: Some(file["_sAvResult"] == "clean" && file["_sAnalysisResult"] == "ok"),
        })
    };
    Ok(files.iter().filter_map(parse).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record() -> Value {
        json!({
            "_idRow": 7, "_sName": " Mod\u{1b}[2J ", "_bHasFiles": true,
            "_bHasContentRatings": false, "_sInitialVisibility": "show",
            "_sProfileUrl": "https://gamebanana.com/mods/7",
            "_aPreviewMedia": {"_aImages": [{
                "_sBaseUrl": "https://images.gamebanana.com/img/ss/mods",
                "_sFile": "a.jpg", "_sFile220": "220-90_a.jpg",
                "_sFile530": "530-90_a.jpg"
            }]},
            "_aSubmitter": {"_sName": "Autor"}, "_aSubCategory": [],
            "_aRootCategory": {"_sName": "Skins"}, "_sVersion": "", "_nLikeCount": 3
        })
    }

    #[test]
    fn parses_records_and_hides_adult_content() {
        let mut adult = record();
        adult["_bHasContentRatings"] = json!(true);
        let mut hidden = record();
        hidden["_sInitialVisibility"] = json!("hide");
        let mut bare = record();
        bare["_aPreviewMedia"] = json!([]);
        let json = json!({
            "_aMetadata": {"_nRecordCount": 4, "_bIsComplete": false},
            "_aRecords": [record(), adult, hidden, bare]
        });
        assert_eq!(parse_page(&json, true).unwrap().entries.len(), 4);
        let page = parse_page(&json, false).unwrap();
        assert_eq!(page.entries.len(), 2);
        let entry = &page.entries[0];
        assert_eq!(entry.name, "Mod [2J");
        assert_eq!(entry.category, "Skins");
        assert_eq!(entry.version, None);
        assert_eq!(
            entry.thumbnail.as_deref(),
            Some("https://images.gamebanana.com/img/ss/mods/530-90_a.jpg")
        );
        assert_eq!(page.entries[1].thumbnail, None);
        assert!(parse_page(&json!({"_sErrorCode": "X"}), false).is_err());
    }

    #[test]
    fn accepts_only_gamebanana_addresses() {
        for good in [
            "https://gamebanana.com/dl/1",
            "https://files.gamebanana.com/a",
        ] {
            assert!(check_url(good).is_ok(), "{good}");
        }
        for bad in [
            "http://gamebanana.com/dl/1",
            "https://gamebanana.com.zly.pl/dl/1",
            "https://zlygamebanana.com/dl/1",
            "https://gamebanana.com@zly.pl/",
            "https://zly.pl/?.gamebanana.com",
            "https://x@y.gamebanana.com/",
            "file:///etc/passwd",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_details_and_gallery() {
        let mut page = record();
        page["_sText"] = json!("<p>Opis &amp; <b>więcej</b></p><script>x()</script>");
        page["_nDownloadCount"] = json!(12);
        let details = parse_details(&page);
        assert_eq!(details.description, "Opis & więcej");
        assert_eq!(details.downloads, Some(12));
        assert_eq!(
            details.images,
            ["https://images.gamebanana.com/img/ss/mods/a.jpg"]
        );
    }

    #[test]
    fn unscanned_files_are_marked() {
        let file = |result: &str| {
            json!({"_sFile": "a.zip", "_nFilesize": 5, "_sDownloadUrl": "https://gamebanana.com/dl/1",
                   "_sMd5Checksum": "AB", "_sAvResult": result, "_sAnalysisResult": "ok"})
        };
        let files = parse_files(&json!({"_aFiles": [file("clean"), file("infected")]})).unwrap();
        assert_eq!(files[0].scanned, Some(true));
        assert_eq!(files[1].scanned, Some(false));
        assert!(parse_files(&json!({"_bIsTrashed": true})).is_err());
    }
}
