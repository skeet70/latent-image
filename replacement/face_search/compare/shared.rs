//! Sessions of the search, as both comparisons run them.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use stock_compare::{Random, Stock};
use xm1_face_search::areas::Purpose;
use xm1_face_search::Pair;

pub const BLOCK: u32 = 0xfff1_4000;
/// No device of the camera: the answers to completions.
pub const ANSWERS: u32 = 0xfff7_0000;
pub const COMPLETION: u32 = 0x03f0_0000;
pub const NOW: u32 = 0x03f0_0100;
pub const TIMER: u32 = 0x03f0_0104;
pub const HOLD: u32 = 0x0089_f7e8;
pub const CONFIGURATION: u32 = 0x41ac_d800;
pub const CONFIGURATION_BYTES: usize = 0x1_0000;
pub const SPACE: u32 = 0x03f0_1000;

/// Stock's state and the tables it changes.
pub const STATE: [(u32, usize); 6] =
    [(0x0106_5740, 0xaf0), (0x0106_f324, 4), (0x0106_f350, 8), (0x0106_f398, 4), (0x0107_1b40, 0x68), (0x014d_85f0, 0x5560)];
pub const COMMON: (u32, usize) = (0x4171_6304, 0x2e0);

thread_local! {
    static KEPT: OnceCell<Vec<Vec<u8>>> = const { OnceCell::new() };
    static CONFIGURED: OnceCell<Vec<u8>> = const { OnceCell::new() };
}

pub fn prepare(stock: &mut Stock) {
    for page in [BLOCK, ANSWERS] {
        stock.add_devices(page);
    }
    KEPT.with(|kept| {
        let _ = kept.set(STATE.iter().map(|&(address, count)| stock.bytes(address, count)).collect());
    });
    CONFIGURED.with(|configured| {
        let _ = configured.set(stock.bytes(CONFIGURATION & 0x3ff_ffff, CONFIGURATION_BYTES));
    });
    stock.log_calls(COMPLETION, ANSWERS);
    stock.write_words(0x0072_57a8, &[0xe59f_1008, 0xe591_1000, 0xe580_1000, 0xe12f_ff1e, NOW]);
    stock.write_words(0x0072_57e0, &[0xe59f_1010, 0xe591_1000, 0xe041_0000, 0xe080_0100, 0xe1a0_0080, 0xe12f_ff1e, NOW]);
    stock.write_words(0x0069_b328, &[0xe59f_0004, 0xe590_0000, 0xe12f_ff1e, TIMER]);
    // The critical section, the barrier, the classifiers, the clock, the interrupt, the timer's end, the names' lock, the queue.
    for call in [0x0072_35d8, 0x0072_36b0, 0x0004_2634, 0x006a_a838, 0x0073_aca4, 0x0064_99d0, 0x0064_9c4c, 0x0064_9ddc, 0x0064_e918, 0x0064_eb20, 0x0069_b7a4, 0x0072_4b68, 0x0072_4c00, 0x0072_503c] {
        stock.answer(call, 0);
    }
    stock.answer(0x0072_5214, 1);
}

/// Without the registers that hold 0 or the hits.
pub fn snapshot(registers: &BTreeMap<u16, u32>) -> Vec<u32> {
    registers.iter().filter(|(&at, &value)| value != 0 && !(0x600..0x700).contains(&at)).flat_map(|(&at, &value)| [at.into(), value]).collect()
}

pub const START: u16 = 0x004;

#[derive(Clone, Debug)]
pub enum Step {
    Start { classifiers: u32, front_only: bool },
    Picture { request: [u32; 5], size: Pair, origin: Pair, hits: Vec<[u32; 3]>, more: u32 },
    Cancelled { size: Pair },
    List { purpose: u32, query: [u16; 12] },
    Quiet,
    Held(u32),
    Later(u32),
    Reset,
    Close,
}

struct Face {
    x: i32,
    y: i32,
    size: u32,
    angle: u32,
    side: u32,
}

const HALF: [i32; 10] = [2048, 2690, 3313, 4160, 5338, 6646, 8384, 10635, 13312, 16832];

impl Face {
    fn new(random: &mut Random) -> Self {
        Self { x: random.below(35000) as i32, y: random.below(25000) as i32, size: random.below(10), angle: random.below(12), side: random.below(3) }
    }

    fn step(&mut self, random: &mut Random, restless: u32) {
        let mut near = |value: i32, by: u32| value + random.below(2 * by + 1) as i32 - by as i32;
        self.x = near(self.x, restless);
        self.y = near(self.y, restless);
        if near(0, 6) == 3 {
            self.size = near(self.size as i32, 1).clamp(0, 9) as u32;
        }
        if near(0, 6) == 3 {
            self.angle = near(self.angle as i32, 2).rem_euclid(12) as u32;
        }
        if near(0, 20) == 3 {
            self.side = near(self.side as i32, 1).clamp(0, 2) as u32;
        }
    }

    /// Scores differ, so that no two faces are equal in every key.
    fn words(&self, score: u32) -> [u32; 3] {
        let edge = 2 * HALF[self.size as usize];
        [self.size | self.angle << 8 | self.side << 12 | score << 16, self.x.clamp(0, 408 * 128 - edge) as u32, self.y.clamp(0, 305 * 128 - edge) as u32]
    }
}

pub const SIZES: [Pair; 3] = [Pair { x: 640, y: 480 }, Pair { x: 640, y: 240 }, Pair { x: 416, y: 312 }];

pub fn steps(random: &mut Random, still: bool) -> Vec<Step> {
    let mut steps = vec![Step::Held(random.below(6))];
    let mut score = 0;
    for _ in 0..1 + random.below(2) {
        steps.push(Step::Start { classifiers: random.below(3), front_only: random.one_in(4) });
        let size = random.pick(&SIZES);
        let crowd = if random.one_in(4) { 12 } else { 5 };
        let mut faces: Vec<Face> = (0..random.below(crowd)).map(|_| Face::new(random)).collect();
        let restless = random.pick(&[0, 40, 300, 3000]);
        // The main face is chosen in a list: without one its chain of hits grows.
        let unlisted = random.pick(&[0, 0, 1, 3, 8]);
        let mut nobody = 0;
        for _ in 0..random.within(5, 60) {
            steps.push(Step::Later(random.pick(&[1, 3, 10, 80])));
            if random.one_in(12) {
                faces = (0..random.below(crowd)).map(|_| Face::new(random)).collect();
            }
            nobody = if random.one_in(15) { random.below(12) } else { nobody.max(1) - 1 };
            let mut hits: Vec<[u32; 3]> = Vec::new();
            for face in &mut faces {
                face.step(random, restless);
                if nobody == 0 && !random.one_in(5) {
                    score = (score + 1) % 60;
                    hits.push(face.words(score * 40 + random.below(40)));
                }
            }
            while nobody == 0 && (random.one_in(3) || random.one_in(30) && hits.len() < 14) {
                score = (score + 1) % 60;
                hits.push(Face::new(random).words(score * 40 + random.below(40)));
            }
            let size = if random.one_in(25) { random.pick(&SIZES) } else { size };
            let request = [u32::from(still), u32::from(!random.one_in(4)), 0x4210_0000 + random.below(0x100) * 0x40, random.below(0x1000), random.below(32)];
            steps.push(Step::Picture { request, size, origin: Pair { x: random.below(2) as u16, y: 0 }, hits, more: random.below(8) << 5 });
            // The shown areas, in 16ths of the grid.
            if random.below(10) < unlisted {
                continue;
            }
            steps.push(Step::List { purpose: Purpose::Enlarged as u32, query: [0, 0, 3264, 2440, 3264, 2440, 0, 0, 3264, 2440, 1, 1] });
            for _ in 0..random.below(3) {
                steps.push(Step::List { purpose: random.below(9), query: query(random) });
            }
            match random.below(40) {
                0 => steps.push(Step::Quiet),
                1 => steps.push(Step::Held(random.below(6))),
                2 => steps.push(Step::Reset),
                3 => steps.push(Step::Cancelled { size }),
                _ => {}
            }
        }
        steps.push(Step::Close);
    }
    steps
}

fn query(random: &mut Random) -> [u16; 12] {
    let mut within = |low, high| random.within(low, high) as u16;
    let size = [within(320, 6000), within(240, 4000)];
    let part = [within(0, 200), within(0, 100), within(100, 4000), within(80, 3000)];
    let visible = if within(0, 3) == 0 { part } else { [0, 0, size[0], size[1]] };
    let enlarged = [within(0, 300), within(0, 200), within(100, 2000), within(80, 1500)];
    let [x, y, width, height] = visible;
    let [left, top, wide, high] = enlarged;
    [x, y, width, height, size[0], size[1], left, top, wide, high, within(320, 6000), within(240, 4000)]
}

pub fn words(bytes: &[u8]) -> Vec<u32> {
    let used = 4 + usize::from(bytes[0]) * 0x58;
    bytes[..used].chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

pub fn configured() -> Vec<u8> {
    CONFIGURED.with(|configured| configured.get().unwrap().clone())
}

/// Other settings than the camera's, within what the code allows.
pub fn other_settings(random: &mut Random) -> Vec<u8> {
    let mut configuration = configured();
    let choices: [(usize, &[u8]); 64] = [
        (0xa020, &[0, 1, 2]), (0xa024, &[0, 1]), (0xa026, &[0, 1]), (0xa027, &[0, 1]), (0xa028, &[0, 3, 10]), (0xa02f, &[0, 3, 5, 9]), (0xa030, &[0, 7]),
        (0xa031, &[0, 1, 5]), (0xa033, &[0, 6, 12]), (0xa034, &[0, 8, 16]), (0xa035, &[4, 12, 30]), (0xa036, &[1, 2, 5]), (0xa05b, &[20, 50, 100]),
        (0xa05c, &[1, 3, 9]), (0xa05d, &[1, 5]), (0xa05e, &[1, 3]), (0xa060, &[0, 1]), (0xa061, &[0, 0, 10, 60]), (0xa062, &[0, 0, 10, 60]), (0xa063, &[1, 4, 10]), (0xa065, &[0, 1]),
        (0xa067, &[5, 200]), (0xa075, &[0, 3]), (0xa076, &[1, 3, 255]), (0xa07b, &[0, 2]), (0xa07c, &[0, 1]), (0xa07e, &[8, 255]), (0xa081, &[3, 9, 254, 255]),
        (0xa08e, &[3, 254, 255]), (0xa08c, &[2, 255]), (0xa08b, &[0, 2]), (0xa082, &[1, 5, 60]), (0xa083, &[1, 20]), (0xa084, &[1, 40]), (0xa085, &[0, 1, 3]),
        (0xa022, &[0, 5, 31]), (0xa025, &[0, 50, 100, 200]), (0xa02e, &[0, 1, 200]), (0xa037, &[0, 6, 12]), (0xa038, &[0, 8, 16]), (0xa039, &[4, 12, 30]),
        (0xa03a, &[1, 2, 5]), (0xa058, &[0, 1, 2]), (0xa059, &[0, 1, 6]), (0xa05a, &[0, 1, 9]), (0xa05f, &[1, 3]), (0xa066, &[0, 1]), (0xa068, &[5, 200]),
        (0xa070, &[1, 4]), (0xa071, &[1, 4]), (0xa072, &[0, 1, 4]), (0xa073, &[1, 4]), (0xa074, &[0, 1, 4]), (0xa077, &[0, 1, 4]), (0xa078, &[0, 1, 3]),
        (0xa079, &[0, 1, 3]), (0xa07a, &[0, 1, 3]), (0xa07d, &[0, 1, 4]), (0xa07f, &[0, 1, 5]), (0xa080, &[0, 3, 7, 12, 15]), (0xa086, &[1, 4]), (0xa087, &[1, 4]),
        (0xa089, &[1, 4]), (0xa0fb, &[0, 40, 255]),
    ];
    for (at, values) in choices {
        if random.one_in(2) {
            configuration[at] = random.pick(values);
        }
    }
    if random.one_in(5) {
        for at in [0xa024, 0xa065, 0xa066] {
            configuration[at] = 0;
        }
    }
    for at in 0xa093..0xa097 {
        if random.one_in(4) {
            configuration[at] = random.below(256) as u8;
        }
    }
    // The borders of the seven uses, the classes and the last words of a search.
    for (from, count) in [(0x7470, 20), (0xa4ae, 20), (0xa780, 20), (0x889e, 20), (0xa560, 20), (0x1308, 20), (0x88b2, 20), (0xa08f, 4), (0xa40a, 4), (0xa40f, 4)] {
        if random.one_in(4) {
            configuration[from..from + count].fill_with(|| random.below(256) as u8);
        }
    }
    for (from, count) in [(0xa140, 500), (0xa340, 100), (0xa3a5, 100)] {
        if random.one_in(4) {
            configuration[from..from + count].fill_with(|| random.below(20) as u8);
        }
    }
    configuration
}

/// Before a session: no trace of the one before it.
pub fn renew(stock: &Stock, configuration: &[u8]) {
    KEPT.with(|kept| {
        for (&(address, _), bytes) in STATE.iter().zip(kept.get().unwrap()) {
            stock.write(address, bytes);
        }
    });
    stock.write(COMMON.0, &vec![0; COMMON.1]);
    stock.write(0x014d_85f0, &vec![0; 0x5560]);
    stock.write(CONFIGURATION, configuration);
}
