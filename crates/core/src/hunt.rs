//! Szukanie moda, który psuje grę: w każdej próbie działa połowa podejrzanych.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::addon;
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::state::State;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hunt {
    /// Mody włączone przed szukaniem.
    before: BTreeSet<String>,
    pub suspects: BTreeSet<String>,
    /// Podejrzani włączeni w bieżącej próbie.
    pub testing: BTreeSet<String>,
    pub round: u32,
}

impl Hunt {
    /// Ile jeszcze prób zostało razem z bieżącą.
    pub fn rounds_left(&self) -> u32 {
        (self.suspects.len().max(1) as u32)
            .next_power_of_two()
            .ilog2()
    }
}

/// Wynik odpowiedzi na pytanie, czy gra działa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Trzeba sprawdzić kolejną połowę.
    Next,
    /// Te mody są winne i zostały wyłączone; resztę przywrócono.
    Found(Vec<String>),
}

/// Wszystko, co ma być włączone, i podejrzani wśród tego.
type Split = (BTreeSet<String>, BTreeSet<String>);

impl State {
    /// Mody z `wanted`, a z nimi wszystko, czego wymagają.
    pub(crate) fn with_requirements(&self, wanted: BTreeSet<String>) -> BTreeSet<String> {
        let mut all = wanted;
        let mut queue: Vec<String> = all.iter().cloned().collect();
        while let Some(id) = queue.pop() {
            for dep in self.mods.get(&id).iter().flat_map(|m| m.requires.keys()) {
                if self.mods.contains_key(dep) && all.insert(dep.clone()) {
                    queue.push(dep.clone());
                }
            }
        }
        all
    }

    /// Dzieli podejrzanych tak, żeby część działała, a część nie.
    fn split(&self, before: &BTreeSet<String>, suspects: &BTreeSet<String>) -> Option<Split> {
        let addons = before.iter().filter(|id| addon::is_addon(id));
        let addons: BTreeSet<String> = addons.cloned().collect();
        let list: Vec<&String> = suspects.iter().collect();
        let (first, second) = list.split_at(list.len() / 2);
        [first, second].into_iter().find_map(|half| {
            let half = half.iter().map(|id| (*id).clone());
            let enabled = self.with_requirements(addons.iter().cloned().chain(half).collect());
            let testing: BTreeSet<String> = suspects.intersection(&enabled).cloned().collect();
            let splits = !testing.is_empty() && testing.len() < suspects.len();
            splits.then_some((enabled, testing))
        })
    }
}

impl Engine {
    /// Zaczyna szukanie: podejrzane są wszystkie włączone mody poza dodatkami.
    pub fn start_hunt(&mut self) -> Result<()> {
        if !self.state.enabled {
            return Err(Error::Hunt("najpierw włącz mody"));
        }
        let before = self.state.enabled_mods();
        let suspects = before.iter().filter(|id| !addon::is_addon(id));
        let suspects: BTreeSet<String> = suspects.cloned().collect();
        if suspects.len() < 2 {
            return Err(Error::Hunt("potrzebne są co najmniej dwa włączone mody"));
        }
        let Some((enabled, testing)) = self.state.split(&before, &suspects) else {
            return Err(Error::Hunt("te mody wymagają siebie nawzajem"));
        };
        let hunt = Hunt {
            before,
            suspects,
            testing,
            round: 1,
        };
        self.apply_hunt(&enabled, Some(hunt), "Szukanie winnego moda")
    }

    /// Przyjmuje odpowiedź, czy gra działa w bieżącej próbie.
    pub fn answer_hunt(&mut self, works: bool) -> Result<Verdict> {
        let Some(mut hunt) = self.state.hunt.clone() else {
            return Err(Error::Hunt("szukanie już się skończyło"));
        };
        if works {
            hunt.suspects.retain(|id| !hunt.testing.contains(id));
        } else {
            hunt.suspects = std::mem::take(&mut hunt.testing);
        }
        // Mod mógł zostać w międzyczasie usunięty.
        hunt.suspects.retain(|id| self.state.mods.contains_key(id));
        if hunt.suspects.len() > 1
            && let Some((enabled, testing)) = self.state.split(&hunt.before, &hunt.suspects)
        {
            hunt.testing = testing;
            hunt.round += 1;
            self.apply_hunt(&enabled, Some(hunt), "Szukanie winnego moda")?;
            return Ok(Verdict::Next);
        }
        // Wyłączamy też mody, które bez winnego nie działają.
        let enabled: BTreeSet<String> = hunt
            .before
            .iter()
            .filter(|id| {
                let needed = BTreeSet::from([(*id).clone()]);
                let needed = self.state.with_requirements(needed);
                needed.is_disjoint(&hunt.suspects)
            })
            .cloned()
            .collect();
        self.apply_hunt(&enabled, None, "Wyłączenie znalezionego moda")?;
        Ok(Verdict::Found(hunt.suspects.into_iter().collect()))
    }

    /// Przerywa szukanie i włącza z powrotem to, co działało wcześniej.
    pub fn stop_hunt(&mut self) -> Result<()> {
        match self.state.hunt.clone() {
            Some(hunt) => self.apply_hunt(&hunt.before, None, "Przerwanie szukania winnego"),
            None => Ok(()),
        }
    }

    fn apply_hunt(
        &mut self,
        enabled: &BTreeSet<String>,
        hunt: Option<Hunt>,
        action: &str,
    ) -> Result<()> {
        self.absorb_changes(&self.state.files.keys().cloned().collect())?;
        let mut next = self.state.clone();
        for (id, entry) in &mut next.mods {
            entry.enabled = enabled.contains(id);
        }
        next.hunt = hunt;
        self.commit(next, action)
    }
}
