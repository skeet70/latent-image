//! Which hits count as faces, and their order.

use core::cmp::Reverse;

use crate::history::{distance_squared, Found, History, Link, Place, MIDDLE};
use crate::hit::Hit;
use crate::settings::{Patience, Settings};
use crate::{GRID, HITS, UNIT};

/// A face for the caller.
#[derive(Clone, Copy, Debug, Default)]
pub struct Face {
    /// For the camera's own use, and for display.
    pub looks: [Hit; 2],
    pub place: Place,
    /// The two hits before it that steadied its place. With no steadying at all stock names the first hit of the newest picture.
    pub steadied: [Link; 2],
    pub order: u8,
}

/// `Face::looks`.
pub const USED: usize = 0;
pub const SHOWN: usize = 1;

/// As many as stock looks at before it takes the first ten.
const CANDIDATES: usize = 16;

#[derive(Clone, Copy, Debug, Default)]
pub struct Faces {
    count: u8,
    faces: [Face; HITS],
}

impl Faces {
    pub fn as_slice(&self) -> &[Face] {
        &self.faces[..usize::from(self.count)]
    }

    pub fn as_mut_slice(&mut self) -> &mut [Face] {
        &mut self.faces[..usize::from(self.count)]
    }

    pub fn push(&mut self, face: Face) {
        if let Some(slot) = self.faces.get_mut(usize::from(self.count)) {
            *slot = face;
            self.count += 1;
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    fn take(&mut self, history: &History, place: Place) {
        let hit = history.found(place).hit;
        self.push(Face { looks: [hit; 2], place, steadied: [Some(Place::default()); 2], ..Face::default() });
    }

    /// The faces of the last picture. `together` counts a hit only if it was there before.
    pub fn choose(&mut self, history: &History, still: bool, together: bool, score: u8, elapsed: impl Fn(u32) -> u32, settings: &Settings) {
        self.clear();
        if settings.follow && together {
            let mut candidates = Candidates { count: 0, places: [Place::default(); CANDIDATES] };
            candidates.gather(history, if still { settings.still } else { settings.live }, score, elapsed, settings);
            for &place in candidates.best(history, settings) {
                self.take(history, place);
            }
        } else {
            for index in 0..history.picture(0).found().len() as u8 {
                self.take(history, Place { age: 0, index });
            }
        }
        self.sort(settings);
        for (order, face) in self.as_mut_slice().iter_mut().enumerate() {
            face.order = order as u8;
        }
    }

    pub fn sort(&mut self, settings: &Settings) {
        let weight = settings.weight;
        sort_by_key(self.as_mut_slice(), |face| {
            let look = face.looks[SHOWN];
            let far = distance_squared(look.grid(), MIDDLE);
            let size = look.size;
            let attraction = weight.size.wrapping_mul(size.half_in_grid().into()).wrapping_add(weight.place / far.max(1));
            let smaller = u32::from(9 - size.step());
            let order = if settings.place_first { (far, smaller) } else { (smaller, far) };
            (Reverse(attraction), order, Reverse(look.score))
        });
    }
}

/// For the few faces of a picture. The library's sort takes 5 KB for each type.
fn sort_by_key<T: Copy, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
    for sorted in 1..items.len() {
        for at in (1..=sorted).rev() {
            if key(&items[at]) >= key(&items[at - 1]) {
                break;
            }
            items.swap(at, at - 1);
        }
    }
}

struct Candidates {
    count: usize,
    places: [Place; CANDIDATES],
}

impl Candidates {
    fn gather(&mut self, history: &History, patience: Patience, score: u8, elapsed: impl Fn(u32) -> u32, settings: &Settings) {
        let mut pictures = patience.pictures.min(history.taken);
        for age in (1..pictures).rev() {
            if elapsed(history.picture(age).taken) > patience.milliseconds {
                pictures = age;
            }
        }
        let pictures = pictures.max(1);
        let enough = patience.hits.min(history.taken).min(pictures);
        for age in 0..if settings.earlier_too { pictures } else { 1 } {
            for (index, found) in history.picture(age).found().iter().enumerate() {
                let place = Place { age, index: index as u8 };
                let counts = if age == 0 {
                    // A hit that was not there often enough still counts if it is good.
                    run(history, place, pictures) >= enough || found.hit.score >= u16::from(score)
                } else {
                    run(history, place, pictures) >= enough && found.later.is_none() && inside(found, settings.edge)
                };
                if counts && self.count < CANDIDATES {
                    self.places[self.count] = place;
                    self.count += 1;
                }
            }
        }
    }

    fn best(&mut self, history: &History, settings: &Settings) -> &[Place] {
        let places = &mut self.places[..self.count];
        if places.len() > HITS {
            sort_by_key(places, |&place| {
                let hit = history.found(place).hit;
                let far = distance_squared(hit.grid(), MIDDLE);
                let smaller = u32::from(9 - hit.size.step());
                (place.age, if settings.place_first { (far, smaller) } else { (smaller, far) }, Reverse(hit.score))
            });
        }
        &places[..places.len().min(HITS)]
    }
}

/// In how many pictures the face was there, back to the oldest that counts.
fn run(history: &History, place: Place, pictures: u8) -> u8 {
    let mut hits = 1;
    let mut at = place;
    while let Some(earlier) = history.earlier(at).filter(|earlier| earlier.age < pictures) {
        hits += 1;
        at = earlier;
    }
    hits
}

/// An earlier hit near the edge has left the picture.
fn inside(found: &Found, edge: [u8; 2]) -> bool {
    let area = found.hit.area;
    let clear = |corner: u16, extent: u16, grid: u16, percent: u8| {
        let margin = grid / 2 * u16::from(percent) / 100;
        margin * UNIT <= corner && u32::from(corner) + u32::from(extent) <= u32::from(grid - margin) * u32::from(UNIT)
    };
    edge == [0, 0] || clear(area.corner.x, area.extent.x, GRID.x, edge[0]) && clear(area.corner.y, area.extent.y, GRID.y, edge[1])
}
