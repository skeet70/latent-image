use crate::adapter::Corner;
use crate::state::Settings;
use crate::stored::Change;
use crate::values::WhiteBalance;
use settings_table::{self as table, PropertyId, StoredCode};
use ui_drawing::{Label, Short};

/// What a shift of the colours belongs to. Each white balance and each corner of each adapter lens keeps its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shifted {
    WhiteBalance,
    Corner(Corner),
}

/// How far the colours are moved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ColorShift {
    red: i8,
    blue: i8,
}

impl ColorShift {
    pub const MOST: i8 = 9;

    pub fn read(of: Shifted, settings: &Settings, get: impl Fn(PropertyId) -> StoredCode) -> Self {
        // Stock counts down from the most.
        let steps = |property| i8::try_from(get(property).0).map_or(0, |code| (Self::MOST - code).clamp(-Self::MOST, Self::MOST));
        let [red, blue] = of.properties(settings);
        Self { red: steps(red), blue: steps(blue) }
    }
    pub fn changes(self, of: Shifted, settings: &Settings) -> [Change; 2] {
        let code = |steps: i8| StoredCode((Self::MOST - steps) as u16);
        let [red, blue] = of.properties(settings);
        [Change { property: red, code: code(self.red) }, Change { property: blue, code: code(self.blue) }]
    }
    pub fn moved(self, red: i8, blue: i8) -> Self {
        let step = |from: i8, by: i8| from.saturating_add(by).clamp(-Self::MOST, Self::MOST);
        Self { red: step(self.red, red), blue: step(self.blue, blue) }
    }
    pub(crate) const fn red(self) -> i8 {
        self.red
    }
    pub(crate) const fn blue(self) -> i8 {
        self.blue
    }
    pub(crate) fn words(self) -> Label {
        let signed = |text: Short, steps: i8| {
            let sign = match steps { 1.. => "+", 0 => "", _ => "-" };
            text.text(sign).number(steps.unsigned_abs().into())
        };
        signed(signed(Short::default().text("R "), self.red).text("  B "), self.blue).into()
    }
}

impl Shifted {
    const fn properties(self, settings: &Settings) -> [PropertyId; 2] {
        match self {
            Self::WhiteBalance => balance_shift(settings.white_balance),
            Self::Corner(corner) => settings.adapter.shading(corner),
        }
    }
}

const fn balance_shift(balance: WhiteBalance) -> [PropertyId; 2] {
    match balance {
        WhiteBalance::Auto => [table::wb_shift_auto_red::ID, table::wb_shift_auto_blue::ID],
        WhiteBalance::Custom => [table::wb_shift_custom_red::ID, table::wb_shift_custom_blue::ID],
        WhiteBalance::Fine => [table::wb_shift_fine_red::ID, table::wb_shift_fine_blue::ID],
        WhiteBalance::Shade => [table::wb_shift_shade_red::ID, table::wb_shift_shade_blue::ID],
        WhiteBalance::Fluorescent1 => [table::wb_shift_fluorescent_1_red::ID, table::wb_shift_fluorescent_1_blue::ID],
        WhiteBalance::Fluorescent2 => [table::wb_shift_fluorescent_2_red::ID, table::wb_shift_fluorescent_2_blue::ID],
        WhiteBalance::Fluorescent3 => [table::wb_shift_fluorescent_3_red::ID, table::wb_shift_fluorescent_3_blue::ID],
        WhiteBalance::Incandescent => [table::wb_shift_incandescent_red::ID, table::wb_shift_incandescent_blue::ID],
    }
}
