//! Zestawy modów do przekazania innym i oceny, czy mod działa.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use modnet_catalog::text::{clean, paragraphs};
use modnet_catalog::{Error, Result};
use modnet_core::manifest::is_valid_id;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::event::{DELETE_KIND, Event, from_hex};
use crate::network::{Network, describe, now};

/// Dane programu według NIP-78; nowszy wpis o tym samym `d` zastępuje starszy.
pub const DATA_KIND: u32 = 30078;
/// Początek linku z zestawem modów.
pub const LINK: &str = "notvanilla://zestaw/";
/// Początek z czasów, gdy program nazywał się inaczej; takie linki nadal działają.
const OLD_LINK: &str = "modnet://zestaw/";
const MAX_MODS: usize = 200;
const MAX_LINK: usize = 64 * 1024;
const LIMIT: u32 = 500;
/// Czas ostatniego wpisu wysłanego w tym uruchomieniu.
static LAST_ENTRY: Mutex<u64> = Mutex::new(0);

/// Mod na liście: skąd go wziąć, a nie sam plik.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRef {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Klucz wydawcy moda z sieci NotVanilla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Zestaw modów do jednej gry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModList {
    pub game: String,
    pub name: String,
    pub mods: Vec<ModRef>,
}

impl ModList {
    /// Porządkuje dane od obcej osoby; `None`, gdy nie da się ich użyć.
    fn checked(mut self) -> Option<Self> {
        self.name = clean(&self.name);
        let mut known = BTreeSet::new();
        self.mods.retain_mut(|entry| {
            entry.name = clean(&entry.name);
            entry.version = entry.version.as_deref().map(clean);
            let is_key = |key: &String| from_hex(key).is_some_and(|bytes| bytes.len() == 32);
            is_valid_id(&entry.id)
                && !entry.name.is_empty()
                && entry.origin.as_ref().is_none_or(is_key)
                && known.insert(entry.id.clone())
        });
        let size = 1..=MAX_MODS;
        (is_valid_id(&self.game) && !self.name.is_empty() && size.contains(&self.mods.len()))
            .then_some(self)
    }

    pub fn to_link(&self) -> String {
        let data = serde_json::to_vec(self).unwrap_or_default();
        format!("{LINK}{}", URL_SAFE_NO_PAD.encode(data))
    }

    /// Odczytuje link; pomija odstępy, które dodają komunikatory.
    pub fn from_link(text: &str) -> Option<Self> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let data = text
            .strip_prefix(LINK)
            .or_else(|| text.strip_prefix(OLD_LINK))
            .filter(|d| d.len() <= MAX_LINK)?;
        let data = URL_SAFE_NO_PAD
            .decode(data.trim_end_matches(['/', '=']))
            .ok()?;
        serde_json::from_slice::<Self>(&data).ok()?.checked()
    }
}

/// Zestaw ogłoszony w sieci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub event_id: String,
    pub publisher: String,
    pub created_at: u64,
    pub description: String,
    pub list: ModList,
}

#[derive(Serialize, Deserialize)]
struct PackContent {
    #[serde(default)]
    description: String,
    #[serde(flatten)]
    list: ModList,
}

impl Pack {
    fn from_event(event: &Event, game: &str) -> Option<Self> {
        if event.kind != DATA_KIND || !identifier(event).starts_with(&pack_tag(game)) {
            return None;
        }
        let content: PackContent = serde_json::from_str(&event.content).ok()?;
        let list = content.list.checked().filter(|list| list.game == game)?;
        event.is_authentic().then(|| Self {
            event_id: event.id.clone(),
            publisher: event.pubkey.clone(),
            created_at: event.created_at,
            description: paragraphs(&content.description),
            list,
        })
    }
}

/// Ile osób napisało, że mod działa, a ile, że nie.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Votes {
    pub works: usize,
    pub broken: usize,
    /// To samo, ale tylko od osób z taką samą wersją gry.
    pub works_here: usize,
    pub broken_here: usize,
    pub mine: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct Vote {
    works: bool,
    /// Skrót programu gry; mówi tylko, która to wersja.
    #[serde(default)]
    build: String,
}

fn pack_tag(game: &str) -> String {
    format!("modnet-paczka-{game}")
}

fn vote_tag(game: &str, id: &str) -> String {
    format!("modnet-ocena-{game}-{id}")
}

fn identifier(event: &Event) -> &str {
    let tag = event.tag("d").and_then(|tag| tag.first());
    tag.map_or("", String::as_str)
}

impl Network {
    fn send_data(&self, identifier: String, tag: String, content: String) -> Result<String> {
        let tags = vec![
            vec!["d".to_owned(), identifier],
            vec!["t".to_owned(), tag],
            vec!["t".to_owned(), "modnet".to_owned()],
        ];
        // O tym, który wpis zastępuje który, decyduje czas, więc musi rosnąć.
        let mut last = LAST_ENTRY.lock().unwrap_or_else(PoisonError::into_inner);
        let at = now().max(*last + 1);
        *last = at;
        drop(last);
        let event = Event::sign(&self.identity()?, at, DATA_KIND, tags, content);
        let (accepted, refused) = self.announce(&event);
        if accepted.is_empty() {
            return Err(Error::Publish(format!(
                "żaden przekaźnik nie przyjął wpisu ({})",
                describe(&refused)
            )));
        }
        Ok(event.id)
    }

    /// Ogłasza zestaw modów. Ta sama nazwa zastępuje poprzednią wersję zestawu.
    pub fn publish_pack(&self, list: &ModList, description: &str) -> Result<String> {
        let Some(list) = list.clone().checked() else {
            return Err(Error::Publish(
                "zestaw musi mieć nazwę i co najmniej jeden mod z internetu".into(),
            ));
        };
        let tag = pack_tag(&list.game);
        let identifier = format!("{tag}-{}", list.name.to_lowercase());
        let content = PackContent {
            description: description.trim().to_owned(),
            list,
        };
        let content = serde_json::to_string(&content).unwrap_or_default();
        self.send_data(identifier, tag, content)
    }

    /// Zestawy innych graczy, od najnowszych.
    pub fn packs(&self, game: &str) -> Result<Vec<Pack>> {
        let filter = json!({"kinds": [DATA_KIND], "#t": [pack_tag(game)], "limit": LIMIT});
        let blocked = self.config().blocked;
        let mut newest: BTreeMap<(String, String), Pack> = BTreeMap::new();
        for event in self.ask(&[filter])? {
            let Some(pack) = Pack::from_event(&event, game) else {
                continue;
            };
            let key = (pack.publisher.clone(), identifier(&event).to_owned());
            let newer = newest
                .get(&key)
                .is_none_or(|old| old.created_at < pack.created_at);
            if newer && !blocked.contains(&pack.publisher) {
                newest.insert(key, pack);
            }
        }
        let mut packs: Vec<Pack> = newest.into_values().collect();
        let ids: Vec<&str> = packs.iter().map(|pack| pack.event_id.as_str()).collect();
        let deleted = self.deleted(&ids);
        packs.retain(|p| !deleted.contains(&(p.publisher.clone(), p.event_id.clone())));
        packs.sort_by_key(|pack| std::cmp::Reverse(pack.created_at));
        Ok(packs)
    }

    /// Wycofuje własny zestaw.
    pub fn remove_pack(&self, pack: &Pack) -> Result<()> {
        let tags = vec![
            vec!["e".to_owned(), pack.event_id.clone()],
            vec!["k".to_owned(), DATA_KIND.to_string()],
        ];
        let event = Event::sign(&self.identity()?, now(), DELETE_KIND, tags, String::new());
        let (accepted, refused) = self.announce(&event);
        if accepted.is_empty() {
            return Err(Error::Publish(format!(
                "żaden przekaźnik nie przyjął prośby o usunięcie ({})",
                describe(&refused)
            )));
        }
        Ok(())
    }

    /// Publikuje ocenę moda. Kolejna zastępuje poprzednią.
    pub fn vote(&self, game: &str, id: &str, build: Option<&str>, works: bool) -> Result<()> {
        let tag = vote_tag(game, id);
        let vote = Vote {
            works,
            build: build.unwrap_or_default().to_owned(),
        };
        let content = serde_json::to_string(&vote).unwrap_or_default();
        self.send_data(tag.clone(), tag, content).map(drop)
    }

    pub fn votes(&self, game: &str, id: &str, build: Option<&str>) -> Result<Votes> {
        let tag = vote_tag(game, id);
        let filter: Value = json!({"kinds": [DATA_KIND], "#t": [tag], "limit": LIMIT});
        let mine = self.identity()?.public_key();
        let blocked = self.config().blocked;
        let mut newest: BTreeMap<String, (u64, Vote)> = BTreeMap::new();
        for event in self.ask(&[filter])? {
            if event.kind != DATA_KIND || identifier(&event) != tag || !event.is_authentic() {
                continue;
            }
            let Ok(vote) = serde_json::from_str::<Vote>(&event.content) else {
                continue;
            };
            let newer = newest
                .get(&event.pubkey)
                .is_none_or(|(at, _)| *at <= event.created_at);
            if newer && !blocked.contains(&event.pubkey) {
                newest.insert(event.pubkey, (event.created_at, vote));
            }
        }
        let mut votes = Votes::default();
        for (author, (_, vote)) in newest {
            let here = build.is_some_and(|build| build == vote.build);
            let (all, same) = if vote.works {
                (&mut votes.works, &mut votes.works_here)
            } else {
                (&mut votes.broken, &mut votes.broken_here)
            };
            *all += 1;
            *same += usize::from(here);
            if author == mine {
                votes.mine = Some(vote.works);
            }
        }
        Ok(votes)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> ModList {
        ModList {
            game: "gta4".into(),
            name: "Zestaw żółty".into(),
            mods: vec![
                ModRef {
                    id: "gamebanana.12".into(),
                    name: "Auta".into(),
                    version: Some("1.0.0".into()),
                    origin: None,
                },
                ModRef {
                    id: "autor.mod".into(),
                    name: "Z sieci".into(),
                    version: None,
                    origin: Some("ab".repeat(32)),
                },
            ],
        }
    }

    #[test]
    fn link_survives_messengers_and_rejects_junk() {
        let list = sample();
        let link = list.to_link();
        assert_eq!(ModList::from_link(&link), Some(list.clone()));
        let old = link.replace(LINK, OLD_LINK);
        assert_eq!(ModList::from_link(&old), Some(list.clone()));
        let broken = format!(" {}\n{} ", &link[..40], &link[40..]);
        assert_eq!(ModList::from_link(&broken), Some(list.clone()));
        for bad in ["", LINK, "notvanilla://zestaw/!!", "https://x.pl"] {
            assert_eq!(ModList::from_link(bad), None, "{bad}");
        }
        let mut evil = list.clone();
        evil.mods[0].id = "../../x".into();
        evil.mods[1].origin = Some("krótki".into());
        assert_eq!(ModList::from_link(&evil.to_link()), None);
        let mut doubled = list.clone();
        doubled.mods.push(list.mods[0].clone());
        doubled.mods[0].name = "Auta\u{202e}\n".into();
        let read = ModList::from_link(&doubled.to_link()).unwrap();
        assert_eq!(read.mods.len(), 2);
        assert_eq!(read.mods[0].name, "Auta");
    }
}
