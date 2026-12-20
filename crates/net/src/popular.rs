//! Popularne loadery, które program udostępnia innym, choć sam ich nie potrzebuje.

use std::collections::BTreeSet;

use modnet_catalog::{AddonSource, Checksum, Error, Result};
use modnet_core::Profiles;
use modnet_core::profile::Addon;

use crate::mirror::Copy;
use crate::network::Network;

/// Początek identyfikatora plików udostępnianych w ten sposób.
const OWNER: &str = "popularny:";

/// Ten sam plik wydania bywa dodatkiem do kilku gier.
fn owner(addon: &Addon) -> String {
    let repo = addon.github.as_deref().unwrap_or_default();
    format!("{OWNER}{repo}/{}", addon.asset)
}

/// Dodatki, które wolno rozdawać: z wydaniami na GitHubie i z licencją, która na to pozwala.
pub fn popular_addons(profiles: &Profiles) -> Vec<Addon> {
    let mut known = BTreeSet::new();
    profiles
        .iter()
        .flat_map(|profile| &profile.addons)
        .filter(|addon| addon.github.is_some() && !addon.license.is_empty() && !addon.no_copies)
        .filter(|addon| known.insert(owner(addon)))
        .cloned()
        .collect()
}

impl Network {
    /// Pobiera najnowsze wydanie od autora i zaczyna je wysyłać innym.
    /// Plik, który już tu jest, nie pobiera się drugi raz, a starsze wydanie znika.
    pub fn share_addon(&self, source: &dyn AddonSource, addon: &Addon) -> Result<()> {
        let file = source.latest(addon)?.file;
        // Bez sumy od autora nikt nie mógłby sprawdzić kopii.
        let Some(checksum @ Checksum::Sha256(sum)) = &file.checksum else {
            return Err(Error::Response(format!(
                "{} nie ma sumy kontrolnej",
                addon.name
            )));
        };
        let torrents = self.torrents();
        let name = Copy::file(&sum.to_lowercase());
        let known = torrents.shared().into_iter().find(|s| s.file == name);
        let known = known.map(|shared| torrents.file(&shared));
        let temp = tempfile::tempdir()?;
        let path = match known.filter(|path| path.is_file()) {
            Some(path) => path,
            None => source.download(&file, temp.path(), &|_| self.may_share())?,
        };
        if !self.may_share() {
            return Err(Error::Cancelled);
        }
        let owner = owner(addon);
        self.share_copy(&file, checksum, &path, Some(&owner))?;
        for old in torrents.shared() {
            if old.mod_id == owner && old.file != name {
                torrents.forget(&old.info_hash)?;
            }
        }
        Ok(())
    }

    /// Kończy wysyłanie wszystkich popularnych loaderów i usuwa ich kopie z dysku.
    pub fn stop_sharing_addons(&self) -> Result<()> {
        for shared in self.torrents().shared() {
            if shared.mod_id.starts_with(OWNER) {
                self.torrents().forget(&shared.info_hash)?;
            }
        }
        Ok(())
    }

    fn may_share(&self) -> bool {
        let config = self.config();
        config.mirrors && config.sharing
    }
}
