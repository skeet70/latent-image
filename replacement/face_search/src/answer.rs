//! The list as the callers read it: a count, and 88 bytes for each face from byte 4.

use crate::areas::Purpose;
use crate::choice::{Face, Faces};
use crate::history::Link;
use crate::{Pair, HITS};

pub const BYTES: usize = 4 + HITS * FACE_BYTES;
const FACE_BYTES: usize = 0x58;
/// The number of the person's name.
const NAME: usize = 0x1e;
/// In place of an age, an index or a name.
const NONE: u8 = 0xff;

/// `answer` gets the count and that many faces. The rest stays as it is.
pub fn write(faces: &Faces, purpose: Purpose, answer: &mut [u8; BYTES]) {
    answer[0] = faces.as_slice().len() as u8;
    for (face, bytes) in faces.as_slice().iter().zip(answer[4..].chunks_exact_mut(FACE_BYTES)) {
        write_face(face, purpose, bytes);
    }
}

fn write_face(face: &Face, purpose: Purpose, bytes: &mut [u8]) {
    bytes.fill(0);
    let look = &face.looks[purpose.look()];
    let mut halves = |at: usize, values: &[u16]| {
        for (slot, value) in bytes[at..].chunks_exact_mut(2).zip(values) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    };
    let [centre, corner, extent] = [look.area.centre, look.area.corner, look.area.extent].map(|Pair { x, y }| [x, y]);
    halves(0x00, &centre);
    halves(0x04, &[look.share]);
    halves(0x06, &corner);
    halves(0x0a, &extent);
    halves(0x0e, &[look.score]);
    let [last, before] = face.steadied;
    for (index, link) in [Some(face.place), last, before].into_iter().enumerate() {
        halves(0x48 + 4 * index, &place(link));
    }
    bytes[NAME] = NONE;
    bytes[0x10..0x14].copy_from_slice(&[look.side as u8, look.angle.twelfths(), face.order, look.size.step()]);
}

fn place(link: Link) -> [u16; 2] {
    link.map_or([NONE.into(); 2], |place| [place.age.into(), place.index.into()])
}
