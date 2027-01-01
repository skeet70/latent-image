//! Moving a value through its choices, and what a new value does to the others.

use crate::state::*;
use crate::stored::{offered, Stored};
use crate::values::*;

/// `steps` choices on from `value`, ending at the first and the last.
fn stepped<T: Copy + PartialEq>(choices: impl Iterator<Item = T> + Clone, value: T, steps: i8) -> T {
    let last = choices.clone().count().saturating_sub(1);
    let from = choices.clone().position(|choice| choice == value).unwrap_or(0);
    choices.skip(from.saturating_add_signed(steps.into()).min(last)).next().unwrap_or(value)
}

fn choice<T: Stored>(value: T, steps: i8) -> T {
    stepped(offered(), value, steps)
}

impl Bank {
    pub fn stepped(&self, slot: BankSlot, steps: i8) -> BankSlot {
        stepped(self.slots(), slot, steps)
    }
}

impl BankAction {
    const ALL: [Self; 3] = [Self::Save, Self::MakeDefault, Self::Clear];

    /// `steps` on among what `slot` allows. An empty entry can only be filled.
    pub fn moved(self, bank: &Bank, slot: BankSlot, steps: i8) -> Self {
        stepped(Self::ALL.into_iter().filter(|action| *action == Self::Save || bank.is_filled(slot)), self, steps)
    }
}

impl IsoChoice {
    /// L100 to H25600, then AUTO.
    pub(crate) fn all() -> impl Iterator<Item = Self> + Clone {
        offered().map(Self::Fixed).chain(core::iter::once(Self::Auto))
    }
}

impl Editor {
    /// The editor of `tile` on the value in use. `None` where the value cannot be changed.
    pub fn open(settings: &Settings, tile: Tile) -> Option<Self> {
        if settings.locked(tile).is_some() {
            return None;
        }
        let exposure = match settings.shooting {
            Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => Some(exposure),
            Shooting::Automatic { .. } => None,
        };
        Some(match tile {
            Tile::Bank => match &settings.shooting { Shooting::Custom { bank, .. } => Self::Bank(bank.current()), _ => return None },
            Tile::WhiteBalance => Self::WhiteBalance(settings.white_balance),
            Tile::Focus => Self::Focus(settings.focus),
            Tile::Aperture => match exposure? {
                Exposure::AperturePriority { aperture, .. } | Exposure::Manual { aperture, .. } => Self::Aperture(aperture?),
                Exposure::Program { .. } | Exposure::ShutterPriority { .. } => return None,
            },
            Tile::Shutter => match exposure? {
                Exposure::ShutterPriority { shutter, .. } | Exposure::Manual { shutter, .. } => Self::Shutter(shutter),
                Exposure::Program { .. } | Exposure::AperturePriority { .. } => return None,
            },
            Tile::Exposure => match exposure? {
                Exposure::Program { compensation, .. } | Exposure::ShutterPriority { compensation, .. }
                | Exposure::AperturePriority { compensation, .. } => Self::Exposure(compensation),
                Exposure::Manual { .. } => return None,
            },
            Tile::Sensitivity => Self::Sensitivity(match settings.gain.sensitivity() {
                Sensitivity::Fixed(iso) => IsoChoice::Fixed(iso),
                Sensitivity::Auto { .. } => IsoChoice::Auto,
            }),
            Tile::Metering => Self::Metering(settings.metering),
            Tile::Drive => Self::Drive(settings.release.drive()),
            Tile::Flash => match settings.release { Release::Single { flash } => Self::Flash(flash.mode), Release::Bracket(_) => return None },
            Tile::DynamicRange => Self::DynamicRange(settings.gain.range()),
            Tile::Film => Self::Film(settings.film),
            Tile::Format => Self::Format(settings.format),
        })
    }
    pub fn moved(self, settings: &Settings, steps: i8) -> Self {
        match self {
            Self::Bank(slot) => match &settings.shooting { Shooting::Custom { bank, .. } => Self::Bank(bank.stepped(slot, steps)), _ => self },
            Self::WhiteBalance(value) => Self::WhiteBalance(choice(value, steps)),
            Self::Focus(value) => Self::Focus(choice(value, steps)),
            Self::Aperture(value) => Self::Aperture(choice(value, steps)),
            Self::Shutter(value) => Self::Shutter(choice(value, steps)),
            Self::Sensitivity(value) => Self::Sensitivity(stepped(IsoChoice::all(), value, steps)),
            Self::Exposure(value) => Self::Exposure(choice(value, steps)),
            Self::Metering(value) => Self::Metering(choice(value, steps)),
            Self::Drive(value) => Self::Drive(choice(value, steps)),
            Self::Flash(value) => Self::Flash(stepped(settings.flash_modes(), value, steps)),
            Self::DynamicRange(value) => Self::DynamicRange(choice(value, steps)),
            Self::Film(value) => Self::Film(choice(value, steps)),
            Self::Format(value) => Self::Format(stepped(value.siblings().into_iter(), value, steps)),
        }
    }
    /// Whether its choices are third stops, which the main dial moves by whole stops.
    pub const fn is_scale(self) -> bool {
        matches!(self, Self::Aperture(_) | Self::Shutter(_) | Self::Sensitivity(_) | Self::Exposure(_))
    }
}

/// What applying a value takes besides the value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Alone,
    /// The sensitivity is too low for the dynamic range in use, which drops to this one first.
    LowersRange(DynamicRange),
}

impl Settings {
    /// `Err` for a dynamic range above what the sensitivity allows.
    pub fn effect_of(&self, value: Editor) -> Result<Effect, RangeNeeds> {
        match value {
            Editor::DynamicRange(range) => Gain::new(self.gain.sensitivity(), range).map(|_| Effect::Alone),
            Editor::Sensitivity(IsoChoice::Fixed(iso)) => {
                let allowed = |range: &DynamicRange| Gain::new(Sensitivity::Fixed(iso), *range).is_ok();
                let range = self.gain.range();
                if allowed(&range) {
                    return Ok(Effect::Alone);
                }
                let lower = [DynamicRange::Dr200, DynamicRange::Dr100].into_iter().find(|lower| *lower != range && allowed(lower));
                Ok(Effect::LowersRange(lower.unwrap_or(DynamicRange::Dr100)))
            }
            _ => Ok(Effect::Alone),
        }
    }
}
