//! Keeps a face's frame from trembling.

use crate::choice::{Face, Faces};
use crate::history::{History, Place, Shown};
use crate::settings::Steadiness;
use crate::{Pair, UNIT};

/// Gives each face's look the mean extent, share, score and angle of the last `pictures`.
pub fn average(faces: &mut Faces, look: usize, history: &History, pictures: u8) {
    // As in stock, a face without a smallest hit takes that of the face before it, or the newest picture's first hit.
    let mut smallest = Place::default();
    for face in faces.as_mut_slice() {
        let shown = &mut face.looks[look];
        let own = shown.angle;
        let mut sum = Sum::default();
        sum.add(shown.share, shown.area.extent, shown.score, 0);
        let mut largest: Option<Place> = None;
        let mut least = None;
        let mut at = face.place;
        while let Some(earlier) = history.earlier(at).filter(|earlier| earlier.age < pictures) {
            at = earlier;
            let hit = history.found(at).hit;
            sum.add(hit.share, hit.area.extent, hit.score, own.turn_to(hit.angle));
            if largest.is_none_or(|place| history.found(place).hit.size < hit.size) {
                largest = Some(at);
            } else if least.is_none_or(|least| hit.size < least) {
                (smallest, least) = (at, Some(hit.size));
            }
        }
        if sum.count > 4 {
            for place in [largest.unwrap_or_default(), smallest] {
                let hit = history.found(place).hit;
                sum.remove(hit.share, hit.area.extent, hit.score, own.turn_to(hit.angle));
            }
        }
        let count = i32::from(sum.count);
        shown.share = (i32::from(sum.share) / count) as u16;
        let [x, y] = sum.extent.map(|sum| ((i32::from(sum) / count) as u16).wrapping_mul(UNIT));
        shown.area.extent = Pair { x, y };
        shown.score = (i32::from(sum.score) / count) as u16;
        let turned = i32::from(sum.turned);
        shown.angle = own.turned(((turned + if turned < 0 { -(count / 2) } else { count / 2 }) / count) as i8);
    }
}

/// Stock's widths: the sums wrap.
#[derive(Default)]
struct Sum {
    count: u8,
    share: i16,
    extent: [u16; 2],
    score: i16,
    turned: i8,
}

impl Sum {
    fn add(&mut self, share: u16, extent: Pair, score: u16, turned: i8) {
        self.count += 1;
        self.share = self.share.wrapping_add(share as i16);
        self.extent = [self.extent[0].wrapping_add(extent.x / UNIT), self.extent[1].wrapping_add(extent.y / UNIT)];
        self.score = self.score.wrapping_add(score as i16);
        self.turned = self.turned.wrapping_add(turned);
    }

    fn remove(&mut self, share: u16, extent: Pair, score: u16, turned: i8) {
        self.count -= 1;
        self.share = self.share.wrapping_sub(share as i16);
        self.extent = [self.extent[0].wrapping_sub(extent.x / UNIT), self.extent[1].wrapping_sub(extent.y / UNIT)];
        self.score = self.score.wrapping_sub(score as i16);
        self.turned = self.turned.wrapping_sub(turned);
    }
}

/// Moves each face's look only as far as its distance from where it stood asks for.
pub fn hold(faces: &mut Faces, look: usize, history: &mut History, steadiness: Steadiness) {
    for face in faces.as_mut_slice() {
        face.steadied = [None; 2];
        let before = history.earlier(face.place).map(|place| (place, history.found(place).shown[look])).filter(|(_, shown)| shown.extent != 0);
        if let Some((place, shown)) = before {
            steady(face, look, shown, steadiness);
            face.steadied = [Some(place), history.earlier(place)];
        }
        let area = face.looks[look].area;
        history.found_mut(face.place).shown[look] = Shown { centre: area.centre, extent: area.extent.x };
    }
}

fn steady(face: &mut Face, look: usize, before: Shown, steadiness: Steadiness) {
    let area = &mut face.looks[look].area;
    let mean = (u32::from(before.extent) + u32::from(area.extent.x)) / 2;
    let held = |now: u16, before: u16, zone: u8| step(now, before, mean, zone, steadiness);
    area.centre = Pair { x: held(area.centre.x, before.centre.x, steadiness.place), y: held(area.centre.y, before.centre.y, steadiness.place) };
    let extent = held(area.extent.x, before.extent, steadiness.extent);
    area.extent = Pair { x: extent, y: extent };
    area.corner = Pair { x: area.centre.x.saturating_sub(extent / 2), y: area.centre.y.saturating_sub(extent / 2) };
}

/// The zone is a part of the face: `mean / zone`. Inside `slope + divisor` parts the step shrinks to nothing.
fn step(now: u16, before: u16, mean: u32, zone: u8, Steadiness { slope, divisor, .. }: Steadiness) -> u16 {
    let part = mean / u32::from(zone).max(1);
    if zone == 0 || slope == 0 || divisor == 0 || part == 0 || now == before {
        return now;
    }
    let (slope, zone, distance) = (i32::from(slope), i32::from(zone), i32::from(now) - i32::from(before));
    let share = ((distance.abs() * slope / part as i32 - slope) / i32::from(divisor)).clamp(0, slope);
    if share > zone { now } else { before.wrapping_add((share * distance / zone) as u16) }
}
