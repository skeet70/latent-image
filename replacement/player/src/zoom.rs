//! Which part of a photo a zoom step shows. The sizes of all steps are stock's, from `0x00eb88a0`.

use crate::{geometry::Part, Orientation, Refusal, Size};

/// The part's shape in the unturned photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartShape {
    ThreeToTwo,
    SixteenToNine,
    TwoToThree,
}

impl PartShape {
    const fn smallest(self) -> Size {
        match self {
            Self::ThreeToTwo => Size::new(768, 512),
            Self::SixteenToNine => Size::new(768, 432),
            Self::TwoToThree => Size::new(512, 768),
        }
    }

    const fn height(self, width: u16) -> u16 {
        let width = width as u32;
        let height = match self {
            Self::ThreeToTwo => width * 2 / 3,
            Self::SixteenToNine => width * 9 / 16,
            Self::TwoToThree => width * 3 / 2,
        };
        height as u16 & !1
    }

    /// One move across and one move down.
    const fn stride(self) -> (u16, u16) {
        match self {
            Self::ThreeToTwo => (64, 42),
            Self::SixteenToNine => (64, 36),
            Self::TwoToThree => (64, 96),
        }
    }
}

/// In hundredths.
const MAGNIFICATIONS: [u16; 24] =
    [110, 121, 133, 146, 161, 177, 195, 215, 237, 261, 287, 316, 348, 383, 421, 463, 509, 560, 616, 678, 746, 821, 903, 993];

/// A move as the user sees it on the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Right,
    Down,
    Left,
}

impl Direction {
    const fn in_photo(self, orientation: Orientation) -> Self {
        const CLOCKWISE: [Direction; 4] = [Direction::Up, Direction::Right, Direction::Down, Direction::Left];
        let back = match orientation {
            Orientation::Upright => 0,
            Orientation::Quarter => 3,
            Orientation::Half => 2,
            Orientation::ThreeQuarters => 1,
        };
        CLOCKWISE[(self as usize + back) % 4]
    }
}

/// A photo magnified by at least one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zoom {
    photo: Size,
    shape: PartShape,
    step: u8,
    centre: (u16, u16),
}

/// A loop, and no recursion here or in `closest`: the task has 4 KiB of stack.
fn part_size(photo: Size, shape: PartShape, step: u8) -> Option<Size> {
    let smallest = shape.smallest();
    let (mut before, mut last) = (step, None);
    for hundredths in MAGNIFICATIONS {
        let width = (u32::from(photo.width) * 100 / u32::from(hundredths)) as u16 & !15;
        let size = Size::new(width, shape.height(width));
        if size.height > photo.height {
            continue;
        }
        if last == Some(smallest) {
            return None;
        }
        let size = if width <= smallest.width { smallest } else { size };
        if before == 0 {
            return Some(size);
        }
        before -= 1;
        last = Some(size);
    }
    None
}

fn within(centre: u16, part: u16, whole: u16) -> u16 {
    centre.saturating_sub(part / 2).min(whole - part)
}

impl Zoom {
    /// A photo no larger than the smallest part has none.
    pub fn start(photo: Size, shape: PartShape, centre: Option<(u16, u16)>) -> Result<Self, Refusal> {
        let smallest = shape.smallest();
        if photo.width <= smallest.width || photo.height <= smallest.height {
            return Err(Refusal::Shape);
        }
        let centre = centre.unwrap_or((photo.width / 2, photo.height / 2));
        Ok(Self { photo, shape, step: 0, centre: (centre.0.min(photo.width), centre.1.min(photo.height)) })
    }

    pub fn closer(self) -> Self {
        let step = self.step + 1;
        if part_size(self.photo, self.shape, step).is_some() { Self { step, ..self } } else { self }
    }

    pub fn closest(mut self) -> Self {
        loop {
            let closer = self.closer();
            if closer == self {
                return self;
            }
            self = closer;
        }
    }

    /// `None` is the whole photo.
    pub fn farther(self) -> Option<Self> {
        Some(Self { step: self.step.checked_sub(1)?, ..self })
    }

    /// 1 for the first step; 0 stands for the whole photo.
    pub const fn level(self) -> u8 {
        self.step + 1
    }

    pub fn levels(self) -> u8 {
        self.closest().level()
    }

    /// The last one can be shorter than the others.
    pub fn moves_left(self, direction: Direction, orientation: Orientation) -> u8 {
        let Part { size, left, top } = self.part();
        let (across, down) = self.shape.stride();
        let moves = match direction.in_photo(orientation) {
            Direction::Up => top.div_ceil(down),
            Direction::Down => (self.photo.height - size.height - top).div_ceil(down),
            Direction::Left => left.div_ceil(across),
            Direction::Right => (self.photo.width - size.width - left).div_ceil(across),
        };
        moves.min(u8::MAX.into()) as u8
    }

    pub fn moved(self, direction: Direction, orientation: Orientation) -> Self {
        let Part { size, left, top } = self.part();
        let (across, down) = self.shape.stride();
        let (left, top) = match direction.in_photo(orientation) {
            Direction::Up => (left, top.saturating_sub(down)),
            Direction::Down => (left, (top + down).min(self.photo.height - size.height)),
            Direction::Left => (left.saturating_sub(across), top),
            Direction::Right => ((left + across).min(self.photo.width - size.width), top),
        };
        Self { centre: (left + size.width / 2, top + size.height / 2), ..self }
    }

    pub fn part(&self) -> Part {
        let size = part_size(self.photo, self.shape, self.step).unwrap_or(self.shape.smallest());
        Part {
            size,
            left: within(self.centre.0, size.width, self.photo.width) & !7,
            top: within(self.centre.1, size.height, self.photo.height),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stock's calls of `0x0121b258` and `0x0121b1bc` in an emulated zoom of a 4896x2760 photo.
    #[test]
    fn levels_and_moves_are_the_ones_stock_tells_the_interface() {
        let left = |zoom: Zoom| [Direction::Up, Direction::Down, Direction::Right, Direction::Left].map(|to| zoom.moves_left(to, Orientation::Upright));
        let first = Zoom::start(Size::new(4896, 2760), PartShape::ThreeToTwo, None).unwrap();
        assert_eq!((first.level(), first.levels(), left(first)), (1, 19, [1, 1, 7, 7]));
        let second = first.closer();
        assert_eq!((second.level(), left(second)), (2, [4, 4, 10, 10]));
        let right = second.moved(Direction::Right, Orientation::Upright);
        assert_eq!(left(right), [4, 4, 9, 11]);
        assert_eq!(left(right.moved(Direction::Down, Orientation::Upright)), [5, 3, 9, 11]);
    }
}
