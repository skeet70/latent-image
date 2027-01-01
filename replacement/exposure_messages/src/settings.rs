//! Bytes of stock's configuration, and the curves they form.

/// A byte's number in the configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Setting(pub u32);

impl Setting {
    pub const fn plus(self, places: u32) -> Self { Self(self.0 + places) }
}

pub trait Settings {
    fn setting(&self, setting: Setting) -> u8;
    fn word(&self, setting: Setting) -> u16 { u16::from_le_bytes([self.setting(setting), self.setting(setting.plus(1))]) }
    fn signed(&self, setting: Setting) -> i32 { i32::from(self.setting(setting) as i8) }
    /// Tenths of a stop as hundredths.
    fn tenths(&self, setting: Setting) -> i32 { self.signed(setting) * 10 }
    fn unsigned_tenths(&self, setting: Setting) -> i32 { i32::from(self.setting(setting)) * 10 }
}

/// From `from.1` at `from.0` to `to.1` at `to.0`. Where the places lie the wrong way round, `from` counts.
pub fn ramp(place: i32, from: (i32, i32), to: (i32, i32)) -> i32 {
    if place <= from.0 { from.1 } else if place >= to.0 { to.1 } else { between(place, from, to) }
}

pub fn between(place: i32, from: (i32, i32), to: (i32, i32)) -> i32 {
    from.1.wrapping_add((to.1 - from.1).wrapping_mul(place - from.0).checked_div(to.0 - from.0).unwrap_or(0))
}

/// `N` points, whose places and values each lie at consecutive numbers.
#[derive(Clone, Copy, Debug)]
pub struct Curve<const N: usize> { pub places: Setting, pub values: Setting }

impl<const N: usize> Curve<N> {
    /// Between the first and the last point on the line between its neighbours, outside them the nearest one's value: `0xfa6e74`.
    #[inline(never)]
    pub fn at(self, place: u16, settings: &impl Settings) -> u16 {
        let place = i32::from(place);
        let read = |first: Setting, point: usize| i32::from(settings.setting(first.plus(point as u32)));
        let mut from = (read(self.places, 0), read(self.values, 0));
        if from.0 >= place { return from.1 as u16; }
        if read(self.places, N - 1) <= place { return read(self.values, N - 1) as u16; }
        for point in 1..N {
            let to = (read(self.places, point), read(self.values, point));
            if place <= to.0 { return between(place, from, to) as u16; }
            from = to;
        }
        0
    }
}
