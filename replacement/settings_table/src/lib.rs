//! The table of 0.1's settings, generated from `settings.json`. `SettingsTable.hs` describes its fields.
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PropertyId(pub u16);

/// The property service's stored code of an ordinary setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StoredCode(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codes {
    /// Rising.
    Listed(&'static [StoredCode]),
    /// Both ends are allowed.
    Range(StoredCode, StoredCode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub id: PropertyId,
    pub codes: Codes,
    /// Stock's default. `None` where stock takes it from the body's adjustment data.
    pub default: Option<StoredCode>,
    /// C's record holds the property too.
    pub in_custom_record: bool,
    /// Stock does not reset it at every start.
    pub kept: bool,
    /// The number by which stock's commit `0xd4fc74` and its table of rows know the setting. `None` where a dial sets it.
    pub commit: Option<PropertyId>,
    /// The properties a commit of this one can set as well.
    pub companions: &'static [PropertyId],
}

impl Setting {
    pub fn allows(&self, code: StoredCode) -> bool {
        match self.codes {
            Codes::Listed(codes) => codes.contains(&code),
            Codes::Range(first, last) => (first..=last).contains(&code),
        }
    }
}

/// Rising by property.
pub struct Table<const N: usize>([Setting; N]);

impl<const N: usize> Table<N> {
    /// `settings` rises by property.
    pub const fn new(settings: [Setting; N]) -> Self {
        Self(settings)
    }

    pub const fn len(&self) -> usize {
        N
    }

    pub fn get(&self, id: PropertyId) -> Option<&Setting> {
        self.0.binary_search_by_key(&id, |setting| setting.id).ok().map(|at| &self.0[at])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Setting> {
        self.0.iter()
    }
}

include!(env!("XM1_SETTINGS_TABLE"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_found_and_allows_its_default() {
        for setting in SETTINGS.iter() {
            assert_eq!(SETTINGS.get(setting.id), Some(setting));
            assert!(setting.default.is_none_or(|code| setting.allows(code)), "{:?}", setting.id);
        }
    }

    #[test]
    fn a_code_is_allowed_only_inside_its_list_or_range() {
        let film = SETTINGS.get(film_simulation::ID).unwrap();
        assert!(film.allows(film_simulation::VELVIA) && !film.allows(StoredCode(2)));
        let shutter = SETTINGS.get(shutter_manual::ID).unwrap();
        assert_eq!([0, 1, 52, 53].map(|code| shutter.allows(StoredCode(code))), [false, true, true, false]);
        assert_eq!(SETTINGS.get(PropertyId(0x283)), None);
    }
}
