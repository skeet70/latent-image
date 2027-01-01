//! The hits of the last ten pictures, and which of them are one face.

use crate::aim::Seen;
use crate::hit::{Hit, Size};
use crate::settings::{SameFace, Settings};
use crate::{Pair, GRID, HITS, PICTURES};

/// A hit by how many pictures ago it was, and its place in that picture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Place {
    pub age: u8,
    pub index: u8,
}

/// The same face in another picture. `age` counts pictures from the one the link is in.
pub type Link = Option<Place>;

/// Where a steadied area stood.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Shown {
    pub centre: Pair,
    pub extent: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Found {
    pub hit: Hit,
    pub earlier: Link,
    pub later: Link,
    pub shown: [Shown; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Picture {
    count: u8,
    found: [Found; HITS],
    /// In the kernel's ticks.
    pub taken: u32,
    pub seen: Seen,
}

impl Picture {
    const LONG_AGO: u32 = 10_000;

    /// All but `seen`.
    fn clear(&mut self, now: u32) {
        self.count = 0;
        self.found.fill(Found::default());
        self.taken = now.wrapping_sub(Self::LONG_AGO);
    }

    pub fn found(&self) -> &[Found] {
        &self.found[..usize::from(self.count)]
    }
}

#[derive(Debug, Default)]
pub struct History {
    pictures: [Picture; PICTURES],
    /// How many of `pictures` have been taken since the last reset.
    pub taken: u8,
}

impl History {
    pub fn begin(&mut self, now: u32) {
        for picture in &mut self.pictures {
            picture.clear(now);
            picture.seen = Seen::default();
        }
        self.taken = 0;
    }

    /// Forgets the hits. As in stock, the next picture is still compared with what the last one had in common.
    pub fn reset(&mut self, now: u32) {
        for picture in &mut self.pictures {
            picture.clear(now);
        }
        self.taken = 0;
    }

    pub fn picture(&self, age: u8) -> &Picture {
        &self.pictures[usize::from(age)]
    }

    pub fn found(&self, place: Place) -> &Found {
        &self.pictures[usize::from(place.age)].found[usize::from(place.index)]
    }

    pub fn found_mut(&mut self, place: Place) -> &mut Found {
        &mut self.pictures[usize::from(place.age)].found[usize::from(place.index)]
    }

    /// The next hit of the same face, further back. The last picture has no link out of the history.
    pub fn earlier(&self, place: Place) -> Option<Place> {
        let link = self.found(place).earlier?;
        Some(Place { age: place.age + link.age, index: link.index })
    }

    pub fn add(&mut self, hits: impl Iterator<Item = Hit>, now: u32, settings: &Settings) {
        self.pictures.copy_within(..PICTURES - 1, 1);
        self.pictures[0].clear(now);
        for (age, picture) in self.pictures.iter_mut().enumerate().skip(1) {
            for found in &mut picture.found {
                found.earlier = found.earlier.filter(|link| age + usize::from(link.age) != PICTURES);
            }
        }
        let picture = &mut self.pictures[0];
        for (slot, hit) in picture.found.iter_mut().zip(hits) {
            slot.hit = hit;
            picture.count += 1;
        }
        picture.taken = now;
        self.taken = (self.taken + 1).min(PICTURES as u8);
        for index in 0..self.pictures[0].count {
            self.follow(index, &settings.same_face);
        }
        self.pictures[0].seen = Seen::of(self.pictures[0].found(), settings);
    }

    /// Links a new hit to the hits before it. As in stock, a nearer hit found later leaves the link of the one before it.
    fn follow(&mut self, index: u8, same: &SameFace) {
        for age in 1..self.taken {
            let mut nearest = u32::MAX;
            for old in 0..self.pictures[usize::from(age)].count {
                let new = self.pictures[0].found[usize::from(index)].hit;
                let Found { hit, later, .. } = *self.found(Place { age, index: old });
                if later.is_some() || !new.side.within(hit.side, same.sides) || !new.angle.within(hit.angle, same.angles) || new.size.step().abs_diff(hit.size.step()) > same.sizes {
                    continue;
                }
                let distance = distance_squared(new.grid(), hit.grid());
                if distance >= nearest {
                    continue;
                }
                nearest = distance;
                if distance < reach(new.size, hit.size, same.distance) {
                    self.pictures[0].found[usize::from(index)].earlier = Some(Place { age, index: old });
                    self.found_mut(Place { age, index: old }).later = Some(Place { age, index });
                }
            }
        }
    }
}

fn reach(one: Size, other: Size, percent: u8) -> u32 {
    let mean = (u32::from(one.half_in_grid()) + u32::from(other.half_in_grid())) / 2;
    u32::from(percent) * mean * mean / 100
}

pub fn distance_squared(one: Pair, other: Pair) -> u32 {
    let square = |a: u16, b: u16| u32::from(a.abs_diff(b)) * u32::from(a.abs_diff(b));
    square(one.x, other.x) + square(one.y, other.y)
}

pub const MIDDLE: Pair = Pair { x: GRID.x / 2, y: GRID.y / 2 };
