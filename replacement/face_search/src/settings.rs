//! The camera's configuration as the search reads it, once at the task's start.

use crate::block::Window;
use crate::{Pair, ANGLES, SIZES};

/// A place in the camera's configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Item(pub u16);

/// The classifiers in memory, one of three.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Classifiers {
    #[default]
    First,
    Second,
    Third,
}

pub const CLASSIFIERS: usize = 3;

/// When two hits are one face.
#[derive(Clone, Copy, Debug, Default)]
pub struct SameFace {
    pub sides: u8,
    pub angles: u8,
    pub sizes: u8,
    /// Percent of the mean half edge, squared.
    pub distance: u8,
}

/// How long a face has to be there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Patience {
    pub pictures: u8,
    pub hits: u8,
    pub milliseconds: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Weight {
    pub place: u32,
    pub size: u32,
}

/// The dead zone of an area, in percent of its extent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Steadiness {
    pub extent: u8,
    pub place: u8,
    pub slope: u8,
    pub divisor: u8,
}

/// After how many pictures the search changes, and how often it looks wider.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    pub size: u8,
    pub side: u8,
    pub angle: u8,
    pub every_size: u8,
    pub every_side: u8,
    pub every_angle: u8,
    /// Sizes from the smallest that are searched for the front alone.
    pub front_only: u8,
    /// How many sizes below the largest face the search stays; 255 looks for the largest alone.
    pub below: u8,
    /// The first size with a fixed window; 254 and 255 are a fixed window for all.
    pub follow: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Aim {
    pub settled: Pace,
    pub turned: Pace,
    pub idle: [u8; 4],
    pub narrow: bool,
    pub misses: u8,
    /// 255 never gives a face up.
    pub quiet: u8,
    pub sweep: u8,
    pub angles: u32,
    /// How far the faces may move, in the grid, while the window stays with them.
    pub still: u8,
    pub widen: u8,
    pub restart: u8,
    pub middle: u8,
    /// By side bits, the largest size and the size before.
    pub classes: [[[[u8; SIZES]; SIZES]; 8]; CLASSIFIERS],
    pub margin: [u16; SIZES],
    pub windows: [[Window; Window::KINDS]; SIZES],
    /// The last word of a search, by the classifiers.
    pub effort: [u32; CLASSIFIERS],
}

/// The border around a face for each use, in percent of its half edge: left, top, right and bottom, by side and angle.
pub type Border = [[[u8; 4]; ANGLES]; 3];

#[derive(Clone, Copy, Debug, Default)]
pub struct Borders {
    pub focus: Border,
    pub exposure: Border,
    pub colour: Border,
    pub fifth: Border,
    pub sixth: Border,
    pub seventh: Border,
    pub eighth: Border,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Average {
    #[default]
    Off,
    /// The areas for display.
    Shown,
    /// The areas for the camera's own use.
    Used,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    pub follow: bool,
    pub threshold: u8,
    pub extent: [u8; CLASSIFIERS],
    pub place_first: bool,
    pub keep_main: bool,
    /// The main face is chosen anew after so many pictures.
    pub main_for: u8,
    pub weight: Weight,
    pub same_face: SameFace,
    pub live: Patience,
    pub still: Patience,
    pub earlier_too: bool,
    /// Percent of the grid at each edge where an earlier hit does not count.
    pub edge: [u8; 2],
    pub average: Average,
    pub average_over: u8,
    pub shown: Steadiness,
    pub used: Steadiness,
    pub aim: Aim,
    pub borders: Borders,
}

impl Settings {
    const TENS: [u32; 7] = [1, 10, 100, 1_000, 10_000, 100_000, 1_000_000];

    /// In place: the tables are as large as the task's stack.
    pub fn read(&mut self, byte: &dyn Fn(Item) -> u8) {
        let item = |at: u16| byte(Item(at));
        let tens = |at: u16, most: u8| Self::TENS[usize::from(item(at).min(most))];
        self.follow = item(0xa020) != 0;
        self.threshold = item(0xa022);
        self.extent = [0xa025, 0xa436, 0xa437].map(item);
        self.place_first = item(0xa026) != 0;
        self.keep_main = item(0xa027) == 1;
        self.main_for = item(0xa028);
        self.weight = Weight { place: tens(0xa02f, 6).wrapping_mul(item(0xa02e).into()), size: tens(0xa031, 4).wrapping_mul(item(0xa030).into()) };
        self.same_face = SameFace { sides: item(0xa058), angles: item(0xa059), sizes: item(0xa05a), distance: item(0xa05b) };
        self.live = Patience { pictures: item(0xa05c), hits: item(0xa05e), milliseconds: u32::from(item(0xa067)) * 10 };
        self.still = Patience { pictures: item(0xa05d), hits: item(0xa05f), milliseconds: u32::from(item(0xa068)) * 10 };
        self.earlier_too = item(0xa060) != 0;
        self.edge = [0xa061, 0xa062].map(item).map(|percent| percent.min(40));
        self.average = match (item(0xa024), item(0xa065), item(0xa066)) {
            (1, ..) => Average::Shown,
            (_, 1, _) | (_, _, 1) => Average::Used,
            _ => Average::Off,
        };
        self.average_over = item(0xa063);
        self.shown = Steadiness { extent: item(0xa033), place: item(0xa034), slope: item(0xa035), divisor: item(0xa036) };
        self.used = Steadiness { extent: item(0xa037), place: item(0xa038), slope: item(0xa039), divisor: item(0xa03a) };
        self.aim.read(byte);
        let Borders { focus, exposure, colour, fifth, sixth, seventh, eighth } = &mut self.borders;
        for (slot, at) in [(focus, 0x7470), (exposure, 0xa4ae), (colour, 0xa780), (fifth, 0x889e), (sixth, 0xa560), (seventh, 0x1308), (eighth, 0x88b2)] {
            *slot = border(byte, at);
        }
    }
}

impl Aim {
    /// By the setting's value. The last four are one.
    const SWEEPS: [u32; 16] = [0, 0x803, 0x1c, 0x81f, 0x700, 0xf03, 0x71c, 0xf1f, 0xe0, 0x8e3, 0xfc, 0x8ff, 0x7e0, 0xfe3, 0x7fc, 0xfff];

    fn read(&mut self, byte: &dyn Fn(Item) -> u8) {
        /// By classifiers and side bits. 0 is a table without a class.
        const CLASSES: [[u16; 8]; CLASSIFIERS] = [
            [0, 0xa140, 0xa1a4, 0xa208, 0xa1a4, 0xa208, 0xa26c, 0xa2d0],
            [0, 0xa340, 0xa340, 0xa340, 0xa340, 0xa340, 0xa340, 0xa340],
            [0, 0xa3a5, 0xa3a5, 0xa3a5, 0xa3a5, 0xa3a5, 0xa3a5, 0xa3a5],
        ];
        let item = |at: u16| byte(Item(at));
        let wide = |high: [u16; 4]| u32::from_be_bytes(high.map(item));
        self.settled = Pace {
            size: item(0xa070), side: item(0xa071), every_side: item(0xa072), angle: item(0xa073), every_angle: item(0xa074),
            front_only: item(0xa075), below: item(0xa076), every_size: item(0xa077), follow: item(0xa081),
        };
        self.turned = Pace {
            size: item(0xa086), side: item(0xa087), every_side: item(0xa088), angle: item(0xa089), every_angle: item(0xa08a),
            front_only: item(0xa08b), below: item(0xa08c), every_size: item(0xa08d), follow: item(0xa08e),
        };
        self.idle = [0xa078, 0xa079, 0xa07a, 0xa07b].map(item);
        self.narrow = item(0xa07c) != 0;
        self.misses = item(0xa07d);
        self.quiet = item(0xa07e);
        self.sweep = item(0xa07f);
        self.angles = Self::SWEEPS[usize::from(item(0xa080) & 0xf)];
        self.still = item(0xa082);
        self.widen = item(0xa083);
        self.restart = item(0xa084);
        self.middle = item(0xa085);
        for (table, &at) in self.classes.iter_mut().flatten().zip(CLASSES.as_flattened()) {
            for (slot, offset) in table.as_flattened_mut().iter_mut().zip(0..) {
                *slot = if at == 0 { 0 } else { item(at + offset) };
            }
        }
        self.margin = [item(0xa0fe).into(), item(0xa0fd).into(), item(0xa0fc).into(), item(0xa0fb).into(), 0x96, 0xc0, 0xf0, 0x12f, 0x180, 0x1e6];
        Window::read(&mut self.windows, byte);
        self.effort = [[0xa091, 0xa092, 0xa08f, 0xa090], [0xa40c, 0xa40d, 0xa40a, 0xa40b], [0xa411, 0xa412, 0xa40f, 0xa410]].map(wide);
    }
}

/// The configuration holds a border for three angles of a side. The others are those turned by quarters.
fn border(byte: &dyn Fn(Item) -> u8, at: u16) -> Border {
    // The first of the five groups has no fourth byte; its third counts twice.
    let given = |index: u16| byte(Item(at + if index < 3 { index } else { index - 1 }));
    [[[2, 0, 3, 1], [6, 4, 7, 5], [5, 7, 4, 6]], [[10, 8, 11, 9], [14, 12, 15, 13], [17, 18, 16, 19]], [[11, 8, 10, 9], [19, 16, 18, 17], [13, 15, 12, 14]]].map(|side: [[u16; 4]; 3]| {
        let mut turned = [[0; 4]; ANGLES];
        for (slot, first) in turned.iter_mut().zip(side) {
            *slot = first.map(given);
        }
        for angle in 3..ANGLES {
            let before = turned[angle - 3];
            turned[angle] = [before[3], before[0], before[1], before[2]];
        }
        turned
    })
}

pub(crate) fn pair(byte: &dyn Fn(Item) -> u8, at: u16) -> Pair {
    Pair::from_word(u32::from_le_bytes([0, 1, 2, 3].map(|offset| byte(Item(at + offset)))))
}
