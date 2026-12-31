//! Message 0x3d02: a live frame's white balance, one step a message.

pub const AREAS: usize = 64;
pub const CELLS: usize = 256;

/// Red, green, blue and the second green of each cell.
pub type Sums = [[u32; CELLS]; 4];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    valid: u32,
    step: u8,
    _5: [u8; 7],
    light: u32,
    _10: u32,
    _14: u32,
    _18: u32,
    pub film: u32,
    _20: u16,
    _22: u16,
    _24: u32,
    correction: i16,
    gain: i16,
    pub feature: u32,
    _30: u32,
    width: u32,
    height: u32,
    full_width: u32,
    full_height: u32,
    _44: u32,
    cells: u16,
    _4a: [u16; 7],
    pub sums: u32,
    _5c: [u32; 2],
    green: u32,
    doubled: u32,
    _6c: u32,
    levels: [i16; 2],
    pub areas: u32,
    _78: u16,
    _7a: u16,
}

/// What stock's slot functions take. Words named by their place are not written here.
#[repr(C)]
pub struct Settings {
    kind: u32,
    light: u32,
    _84: u32,
    _88: u32,
    _8c: u32,
    _90: [u16; 2],
    _94: u32,
    _98: [u16; 3],
    _9e: u16,
    _a0: u32,
    _a4: u32,
    _a8: u16,
    level: i16,
    _ac: [u16; 5],
    _b6: u16,
    _b8: u32,
    _bc: u32,
    _c0: u32,
    _c4: [u32; 3],
    _d0: [u16; 2],
    _d4: u32,
    _d8: [u32; 3],
    sums: u32,
    film_level: i16,
    _ea: u16,
    _ec: [u32; 7],
    _108: [u32; 2],
    _110: u16,
    _112: [u16; 2],
    _116: [u16; 3],
    _11c: [u32; 14],
    _154: u32,
}

#[repr(C)]
pub struct State {
    pub request: Request,
    pub settings: Settings,
    _158: [u32; 879],
    light: u32,
    _f18: [u32; 14],
    outputs: [u16; 3],
    _f56: [u16; 29],
    pub callback: u32,
}

/// What the callback receives.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Answer { level: i16, outputs: [u16; 3], light: u32 }

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Request>() == 0x7c && offset_of!(Request, sums) == 0x58 && offset_of!(Request, areas) == 0x74);
    assert!(offset_of!(Settings, level) == 0xaa - 0x7c && offset_of!(Settings, sums) == 0xe4 - 0x7c && offset_of!(Settings, _110) == 0x110 - 0x7c);
    assert!(offset_of!(Settings, _154) == 0x154 - 0x7c && size_of::<Settings>() == 0x158 - 0x7c);
    assert!(offset_of!(State, light) == 0xf14 && offset_of!(State, outputs) == 0xf50 && offset_of!(State, callback) == 0xf90);
    assert!(size_of::<Answer>() == 12);
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step { Prepare, Classify, Settle }

/// Stock's configuration, tables and arithmetic, and its functions over the slots behind `Settings`.
pub trait Stock {
    fn key(&self, key: u32) -> u8;
    fn weight_class(&self, area: usize) -> u8;
    fn linear(&self, level: i16) -> u32;
    fn mean(&self, sum: u64, count: u32) -> i16;
    fn film_level(&self, film: u32) -> i16;
    fn cell_size(&self, cells: u32) -> u32;
    fn scaled(&self, sum: u32) -> u32;
    fn feature_gains(&self, feature: u32) -> [u8; 2];
    fn prepare_slots(&self);
    fn classify_slots(&self, light: u32);
    fn settle_slots(&self, light: u32, film_level: i16);
}

const EXPOSURE_WEIGHTS: u32 = 0x7c62;

impl State {
    pub fn step(&self) -> Option<Step> {
        match (self.request.valid, self.request.step) {
            (1, 1) => Some(Step::Prepare),
            (1, 2) => Some(Step::Classify),
            (1, 3) => Some(Step::Settle),
            _ => None,
        }
    }

    pub fn is_valid(&self) -> bool { self.request.valid == 1 }

    pub fn answer(&self) -> Answer { Answer { level: self.settings.level, outputs: self.outputs, light: self.light } }

    pub fn classify(&self, stock: &impl Stock) { stock.classify_slots(self.request.light); }

    pub fn settle(&self, stock: &impl Stock) { stock.settle_slots(self.request.light, self.settings.film_level); }

    pub fn prepare(&mut self, areas: &[i16; AREAS], sums: &mut Sums, stock: &impl Stock) {
        self.describe(areas, stock);
        stock.prepare_slots();
        self.balance(sums, stock);
    }

    fn describe(&mut self, areas: &[i16; AREAS], stock: &impl Stock) {
        let (mut sum, mut count) = (0u64, 0u32);
        for (area, level) in areas.iter().enumerate() {
            let weight = u32::from(stock.key(EXPOSURE_WEIGHTS + u32::from(stock.weight_class(area))));
            sum += u64::from(stock.linear(*level)) * u64::from(weight);
            count += weight;
        }
        let level = stock.mean(sum, count);
        let film_level = stock.film_level(self.request.film);
        let (request, settings) = (&self.request, &mut self.settings);
        settings.level = request.levels[0].wrapping_sub(request.levels[1]).wrapping_add(level).wrapping_sub(film_level);
        settings.film_level = film_level.wrapping_add(request.correction);
        (settings.kind, settings._88, settings._a0) = (0, 6, 2);
        (settings.light, settings._8c, settings._94, settings.sums) = (request.light, request._14, request._18, request.sums);
        settings._ec = [request.full_width, request.full_height, request._30, request._24, request.feature, 4, request._6c];
        (settings._a8, settings._ea) = (request._78, request._22);
        settings._90[0] = 0;
        settings._98 = [0; 3];
        settings._ac = [0; 5];
        settings._d0 = [0; 2];
        (settings._b8, settings._c0) = (0, 0);
        settings._d8 = [0; 3];
        settings._110 = 0;
        settings._116 = [0; 3];
        settings._154 = 0;
    }

    /// Brings the sums to the measured size of a cell and applies the feature's and the exposure's gains.
    fn balance(&self, sums: &mut Sums, stock: &impl Stock) {
        let request = &self.request;
        let full = stock.cell_size(request.full_width.wrapping_mul(request.full_height)) >> 2;
        let measured = stock.cell_size(request.width.wrapping_mul(request.height)) >> 2;
        let linear = (request.gain > 0).then(|| stock.linear(request.gain));
        let [red, blue] = stock.feature_gains(request.feature).map(u32::from);
        let doubled = u32::from(request.doubled == 1);
        let product = |value: u32, factor: u32| u64::from(value) * u64::from(factor);
        for (colour, (cells, gain)) in sums.iter_mut().zip([red, request.green, blue, request.green]).enumerate() {
            for cell in cells.iter_mut().take(usize::from(request.cells)) {
                let sum = if colour % 2 == 0 { stock.scaled(*cell) } else { *cell };
                let value = (product((product(sum, full) / u64::from(measured.max(1))) as u32, gain) >> 7) as u32;
                let value = value << doubled;
                *cell = linear.map_or(value, |linear| (product(value, linear) / 100) as u32);
            }
        }
    }
}
