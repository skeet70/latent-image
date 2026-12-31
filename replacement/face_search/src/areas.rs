//! The faces in the caller's coordinates.

use crate::choice::{Face, Faces, SHOWN, USED};
use crate::history::{History, Place};
use crate::hit::{Angle, Area, Hit};
use crate::settings::{Border, Settings};
use crate::{Pair, GRID, UNIT};

/// What the areas are for, by stock's numbers. The names of the first three are from the callers' use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Purpose {
    Focus,
    Exposure,
    Colour,
    /// In a part of the picture that is shown larger.
    Enlarged,
    /// In a part of the picture that is cut out.
    Cut,
    Fifth,
    Sixth,
    Seventh,
    Eighth,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rectangle {
    pub corner: Pair,
    pub extent: Pair,
}

#[derive(Clone, Copy, Debug)]
pub struct Query {
    /// Only a face inside it is given.
    pub visible: Rectangle,
    pub size: Pair,
    pub enlarged: Rectangle,
    pub cut_to: Pair,
}

/// The searched picture's size.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scale {
    size: Pair,
}

impl Scale {
    pub fn of(size: Pair) -> Self {
        Self { size }
    }

    /// A place on the grid, in 256ths of a pixel of the searched picture, then in 256ths of one of `size`.
    fn place(place: u32, axis: u16, grid: u16, size: u16) -> u32 {
        let last = u32::from(axis.wrapping_sub(1));
        let middle = i32::from(UNIT / 2) * i32::from(grid + 1);
        let pixel = (last << 8) / u32::from(grid);
        let away = (place as i32 - middle).wrapping_mul(pixel as i32) / i32::from(UNIT);
        ((last << 8 >> 1).wrapping_add(away as u32))
            .wrapping_mul(u32::from(size).wrapping_sub(1))
            .checked_div(last)
            .unwrap_or(0)
    }
}

/// The face the list begins with, as long as it is found again.
#[derive(Clone, Copy, Debug, Default)]
pub struct Main {
    place: Option<Place>,
    /// Pictures since it was last chosen anew.
    pictures: u16,
}

impl Main {
    pub fn picture(&mut self, settings: &Settings) {
        self.pictures = self.pictures.wrapping_add(1);
        self.place = self.place.map(|place| Place { age: place.age + 1, ..place }).filter(|place| usize::from(place.age) < crate::PICTURES);
        if settings.main_for == 0 || self.pictures == settings.main_for.into() {
            *self = Self::default();
        }
    }

    /// Where the face is now. A chain of links that ends before the newest picture gives none.
    fn now(place: Place, history: &History) -> Option<Place> {
        let mut at = place;
        let Some(mut later) = history.found(at).later else { return Some(place) };
        while later.age != at.age {
            at = Place { age: at.age - later.age, index: later.index };
            later = history.found(at).later?;
        }
        Some(Place { age: 0, index: later.index })
    }

    fn lead(&mut self, faces: &mut Faces, history: &History) {
        if self.pictures != 0 {
            let now = self.place.and_then(|place| Self::now(place, history));
            let faces = faces.as_mut_slice();
            if let Some(index) = faces.iter().position(|face| Some(face.place) == now) {
                faces[..=index].rotate_right(1);
            }
        }
        self.place = faces.as_slice().first().map(|face| face.place);
    }
}

/// Percent of a face's half edge without the block's own margin.
fn border(edge: u16, percent: u32) -> u16 {
    (percent * half(edge) / 100) as u16
}

fn half(edge: u16) -> u32 {
    u32::from(edge.saturating_sub(UNIT)) / 2
}

impl Purpose {
    pub fn new(code: u32) -> Option<Self> {
        const ALL: [Purpose; 9] =
            [Purpose::Focus, Purpose::Exposure, Purpose::Colour, Purpose::Enlarged, Purpose::Cut, Purpose::Fifth, Purpose::Sixth, Purpose::Seventh, Purpose::Eighth];
        ALL.get(code as usize).copied()
    }

    /// Left, top, right and bottom of the centre.
    fn borders(self, look: &Hit, percent: u8, settings: &Settings) -> [u16; 4] {
        let borders = &settings.borders;
        let edge = look.area.extent.x;
        let uniform = border(edge, percent.into());
        let of = |table: &Border, half: u32| table[look.side as usize][usize::from(look.angle.twelfths())].map(|percent| (u32::from(percent) * half / 100) as u16);
        match self {
            Self::Focus => of(&borders.focus, half(edge)),
            Self::Exposure => of(&borders.exposure, half(edge)),
            Self::Colour => of(&borders.colour, half(edge)),
            Self::Enlarged | Self::Cut => [uniform; 4],
            Self::Fifth => of(&borders.fifth, uniform.into()),
            Self::Sixth => of(&borders.sixth, uniform.into()),
            Self::Seventh => of(&borders.seventh, uniform.into()),
            Self::Eighth => of(&borders.eighth, uniform.into()),
        }
    }

    pub fn look(self) -> usize {
        if self == Self::Enlarged { SHOWN } else { USED }
    }

    /// `None` if the face is not wholly in the visible part.
    fn area(self, look: &Hit, query: &Query, scale: Scale, percent: u8, settings: &Settings) -> Option<Area> {
        let centre = look.area.centre;
        let around = u32::from(border(look.area.extent.x, percent.into()));
        let inside = |centre: u16, grid: u16, size: u16, axis: u16, first: u16, extent: u16| {
            let low = u32::from(centre).checked_sub(around)?;
            let high = u32::from(centre) + around;
            if high > u32::from(grid) * u32::from(UNIT) {
                return None;
            }
            let [low, high] = [low, high].map(|place| Scale::place(place, axis, grid, size) >> 8);
            (low >= first.into() && high <= u32::from(first).wrapping_add(extent.into()).wrapping_sub(1)).then_some(())
        };
        inside(centre.x, GRID.x, query.size.x, scale.size.x, query.visible.corner.x, query.visible.extent.x)?;
        inside(centre.y, GRID.y, query.size.y, scale.size.y, query.visible.corner.y, query.visible.extent.y)?;
        let [left, top, right, bottom] = self.borders(look, percent, settings);
        Some(Area {
            centre,
            corner: Pair { x: centre.x.wrapping_sub(left), y: centre.y.wrapping_sub(top) },
            extent: Pair { x: left.wrapping_add(right), y: top.wrapping_add(bottom) },
        })
    }

    /// In pixels of `query.size`, or of the part's own.
    fn convert(self, area: Area, query: &Query) -> Area {
        let scaled = |place: u16, size: u16, grid: u16| ((u32::from(place) * u32::from(size) / u32::from(grid) & 0x7f_ffff) >> 7) as u16;
        let to = |place: Pair| Pair { x: scaled(place.x, query.size.x, GRID.x), y: scaled(place.y, query.size.y, GRID.y) };
        let [centre, corner] = [to(area.centre), to(area.corner)];
        let part = match self {
            Self::Enlarged => (query.enlarged, query.size),
            Self::Cut => (query.visible, query.cut_to),
            _ => {
                let kept = |now: u16, extent: u16, before: u16| (u32::from(now) * u32::from(extent)).checked_div(before.into()).unwrap_or(0) as u16;
                let extent = Pair { x: kept(centre.x, area.extent.x, area.centre.x), y: kept(centre.y, area.extent.y, area.centre.y) };
                return Area { centre, corner, extent };
            }
        };
        in_part(centre, corner, part.0, part.1)
    }
}

/// From the whole picture to a part of it, shown in `size`. An area past the right or lower edge is moved in, as a square.
fn in_part(centre: Pair, corner: Pair, part: Rectangle, size: Pair) -> Area {
    let place = |place: u16, first: u16, extent: u16, size: u16| {
        let away = u32::from(place).wrapping_sub(first.into()).wrapping_mul(size.into()).wrapping_mul(UNIT.into());
        away.checked_div(extent.into()).unwrap_or(0).wrapping_add(64) >> 7
    };
    let edge = |at: u16, first: u16, extent: u16, size: u16| if at < first { 0 } else { place(at, first, extent, size) as u16 };
    let centre = Pair {
        x: place(centre.x, part.corner.x, part.extent.x, size.x) as u16,
        y: place(centre.y, part.corner.y, part.extent.y, size.y) as u16,
    };
    let mut corner = Pair { x: edge(corner.x, part.corner.x, part.extent.x, size.x), y: edge(corner.y, part.corner.y, part.extent.y, size.y) };
    let last = |centre: u16, corner: u16| centre.wrapping_mul(2).wrapping_sub(corner);
    let moved = |centre: u16, size: u16| size.wrapping_sub(1).wrapping_add(centre.wrapping_add(1).wrapping_sub(size).wrapping_mul(2));
    let right = last(centre.x, corner.x);
    if i32::from(size.x) - 1 < right.into() {
        corner = Pair { x: moved(centre.x, size.x), y: right.wrapping_add(corner.y).wrapping_add(1).wrapping_sub(size.x) };
    }
    let lower = last(centre.y, corner.y);
    if i32::from(size.y) - 1 < lower.into() {
        corner = Pair { x: lower.wrapping_add(corner.x).wrapping_add(1).wrapping_sub(size.y), y: moved(centre.y, size.y) };
    }
    let extent = |centre: u16, corner: u16| centre.wrapping_sub(corner).wrapping_mul(2).wrapping_add(1);
    Area { centre, corner, extent: Pair { x: extent(centre.x, corner.x), y: extent(centre.y, corner.y) } }
}

/// The faces for `purpose`, the main one first. The second value is the angle of the first.
pub fn list(purpose: Purpose, query: &Query, faces: &Faces, scale: Scale, main: &mut Main, history: &History, percent: u8, settings: &Settings) -> (Faces, Option<Angle>) {
    let mut listed = Faces::default();
    for &face in faces.as_slice() {
        let areas = [USED, SHOWN].map(|look| purpose.area(&face.looks[look], query, scale, percent, settings));
        if let [Some(used), Some(shown)] = areas {
            let mut face: Face = face;
            face.looks[USED].area = used;
            face.looks[SHOWN].area = shown;
            listed.push(face);
        }
    }
    listed.sort(settings);
    if settings.keep_main {
        main.lead(&mut listed, history);
    }
    let first = listed.as_slice().first().map(|face| face.looks[SHOWN].angle);
    for face in listed.as_mut_slice() {
        let look = &mut face.looks[purpose.look()];
        look.area = purpose.convert(look.area, query);
    }
    (listed, first)
}
