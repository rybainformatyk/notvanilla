//! Lista modów programu Frosty Mod Manager, który łączy mody z grami na silniku Frostbite.

use std::fs;

use serde_json::{Map, Value, json};

use crate::engine::Engine;
use crate::error::{IoContext, Result};
use crate::store;

/// Nie ruszamy ustawień Frosty, których nie rozumiemy.
fn object<'a>(parent: &'a mut Map<String, Value>, key: &str) -> Option<&'a mut Map<String, Value>> {
    let value = parent.entry(key).or_insert_with(|| json!({}));
    value.as_object_mut()
}

impl Engine {
    /// Wpisuje do zestawu Frosty mody leżące w jego folderze, a usuwa te, których już nie ma.
    /// Kolejność i wyłączenia ustawione we Frosty zostają, tak samo inne gry i zestawy.
    pub(crate) fn sync_frosty(&self) -> Result<()> {
        // Frosty działa tylko w Windows; ścieżka z Linuksa nic by mu nie powiedziała.
        let Some(rule) = self.profile.frosty.as_ref().filter(|_| cfg!(windows)) else {
            return Ok(());
        };
        let Some(path) = self.places.resolve(&rule.file, &self.root) else {
            return Ok(());
        };
        let exists = path.is_file();
        let mods = rule.mods(&self.root);
        if mods.is_empty() && !exists {
            return Ok(());
        }
        let mut config = if exists {
            let text =
                fs::read_to_string(&path).context(|| format!("odczyt {}", path.display()))?;
            match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
                Ok(Value::Object(config)) => config,
                _ => return Ok(()),
            }
        } else {
            // Nowsza wersja głównego Frosty nie obsługuje tej gry, więc nie ma o czym przypominać.
            let options = json!({"Games": {}, "GlobalOptions": {"UpdateCheck": false}});
            options.as_object().cloned().unwrap_or_default()
        };
        let before = config.clone();

        let Some(games) = object(&mut config, "Games") else {
            return Ok(());
        };
        if mods.is_empty() && !games.contains_key(&rule.game) {
            return Ok(());
        }
        let Some(game) = object(games, &rule.game) else {
            return Ok(());
        };
        if !mods.is_empty() {
            game.insert("GamePath".into(), json!(self.root.display().to_string()));
        }
        let Some(packs) = object(game, "Packs") else {
            return Ok(());
        };
        let old = packs.get(&rule.pack).and_then(Value::as_str).unwrap_or("");
        let mut entries: Vec<(String, bool)> = old
            .split('|')
            .filter_map(|entry| entry.split_once(':'))
            .map(|(name, on)| (name.to_owned(), !on.eq_ignore_ascii_case("false")))
            .filter(|(name, _)| mods.contains(name))
            .collect();
        for name in mods {
            if !entries.iter().any(|(known, _)| *known == name) {
                entries.push((name, true));
            }
        }
        if entries.is_empty() {
            packs.remove(&rule.pack);
        } else {
            let text: Vec<String> = entries
                .iter()
                .map(|(name, on)| format!("{name}:{}", if *on { "True" } else { "False" }))
                .collect();
            packs.insert(rule.pack.clone(), json!(text.join("|")));
        }
        if config == before {
            return Ok(());
        }
        let dir = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(dir).context(|| format!("tworzenie {}", dir.display()))?;
        let bytes = serde_json::to_vec_pretty(&config).unwrap_or_default();
        store::write_atomic(dir, &path, &bytes)
    }
}
