use crate::registers::{Device, Register};
use image_blocks::{Error, at_most, field, flag, with};

/// One of the six planes a delivered frame is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plane(u8);
/// The device has not taken the plane's last setting yet.
const PENDING: u32 = 1 << 16;
const POINTS: usize = 4;
const LAST_COORDINATE: u32 = 0x3fff;
impl Plane {
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < 6 { Some(Self(number as u8)) } else { None } }
    pub(crate) const fn index(self) -> usize { self.0 as usize }
    const fn register(self, first: u16) -> Register { Register::repeated(first, 0x14, self.0 as usize) }
    const fn control(self) -> Register { self.register(0x0c4) }
    const fn point(self, index: usize) -> Register { self.register(0x0c8 + 4 * index as u16) }

    /// Bit 31 of the plane's control.
    pub fn bit31(self, device: &mut impl Device) -> u32 { device.read(self.control()) >> 31 }
    /// The plane's control, once the device has taken the last setting.
    pub(crate) fn settled(self, device: &mut impl Device) -> Result<Control, Error> {
        let control = device.read(self.control());
        if control & PENDING != 0 { Err(Error::Busy) } else { Ok(Control(control)) }
    }
    /// Hands the plane's setting to the device.
    pub(crate) fn submit(self, device: &mut impl Device) -> Result<(), Error> {
        let Control(control) = self.settled(device)?;
        device.write(self.control(), control | PENDING);
        Ok(())
    }
    pub(crate) fn stop(self, device: &mut impl Device, access: Access) {
        device.write(self.control(), 3);
        device.write(self.control(), access.0);
    }
}

/// A plane's control without a pending setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Control(u32);

/// The two low bits of a plane's control, 1 to 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Access(u32);
impl Access {
    pub(crate) const fn new(word: u32) -> Option<Self> { if matches!(word, 1..=3) { Some(Self(word)) } else { None } }
}

/// `pending` and `access` are what a reading gives; a request's are not looked at.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct PlaneWords { pending: u32, access: u32, bit31: u32, choice: u32, bit10: u32, bit8: u32, bit9: u32, starts: [u16; POINTS], ends: [u16; POINTS] }
/// The switches between `bit10` and `bit9`, by their place in the control register.
const SWITCHES: [u32; 3] = [10, 8, 9];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area { bit31: bool, choice: u32, switches: [bool; 3], points: [u32; POINTS] }
impl Area {
    pub(crate) fn parse(words: &PlaneWords) -> Result<Self, Error> {
        let mut points = [0; POINTS];
        for (point, (start, end)) in points.iter_mut().zip(words.starts.into_iter().zip(words.ends)) {
            let coordinate = |word: u16| at_most(word.into(), LAST_COORDINATE).ok_or(Error::Argument);
            *point = coordinate(start)? << 16 | coordinate(end)?;
        }
        (|| Some(Self { bit31: flag(words.bit31)?, choice: at_most(words.choice, 3)?, switches: [flag(words.bit10)?, flag(words.bit8)?, flag(words.bit9)?], points }))().ok_or(Error::Argument)
    }
    /// The plane stays without access until `Plane::submit`.
    pub(crate) fn write(self, device: &mut impl Device, plane: Plane, Control(control): Control) {
        let chosen = with(with(control, 31, 1, self.bit31.into()), 14, 2, self.choice);
        let switched = SWITCHES.iter().zip(self.switches).fold(chosen, |register, (shift, on)| with(register, *shift, 1, on.into()));
        device.write(plane.control(), switched | 3);
        for (index, point) in self.points.into_iter().enumerate() { device.write(plane.point(index), point); }
    }
}
impl PlaneWords {
    /// `access` keeps its word while the control holds none.
    pub(crate) fn read(&mut self, device: &mut impl Device, plane: Plane) {
        let control = device.read(plane.control());
        self.pending = u32::from(control & PENDING != 0);
        if let Some(access) = Access::new(field(control, 0, 2)) { self.access = access.0; }
        self.bit31 = field(control, 31, 1);
        self.choice = field(control, 14, 2);
        for (word, shift) in [&mut self.bit10, &mut self.bit8, &mut self.bit9].into_iter().zip(SWITCHES) { *word = field(control, shift, 1); }
        for (index, (start, end)) in self.starts.iter_mut().zip(&mut self.ends).enumerate() {
            let point = device.read(plane.point(index));
            (*start, *end) = (field(point, 16, 14) as u16, field(point, 0, 14) as u16);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Update { bit16: bool, bit8: bool, choice: u32 }
impl Update {
    pub(crate) fn parse(words: &[u32; 3]) -> Result<Self, Error> {
        (|| Some(Self { bit16: flag(words[0])?, bit8: flag(words[1])?, choice: at_most(words[2], 3)? }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        device.write(Register::PLANE_UPDATE, u32::from(self.bit16) << 16 | u32::from(self.bit8) << 8 | self.choice);
    }
}
