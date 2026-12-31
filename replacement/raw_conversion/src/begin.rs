//! Starts a conversion: the pool in its mode, the record, the development's context, and the order to the recording task.

use xm1_raw_file::{taken::Taken, Saved};
use xm1_record_pool::{KernelError, Machine, Mode, Pool, RecordSlot};

use crate::{frame::{self, Places, FRAME_BYTES}, picture::Unknown, Changes};

/// The recording task's module, as the development finds it.
const MODULE: u32 = 0x015b_0d80;
pub const CONTEXT: u32 = MODULE + 8;
/// The record's fixed place.
pub const RECORD: u32 = 0x0d95_de20;
/// The word that names the area with `0x17d0` bytes for each record slot.
const SLOT_AREA: u32 = 0x015b_73b8;
const SLOT_AREA_PLACE: u32 = 0x0daa_4220;

/// The kernel and the pool's lookups, which the development has already.
pub trait Station: Machine {
    fn write_back_cache(&mut self);
    fn lock(&mut self);
    fn unlock(&mut self);
    fn take_record_slot(&mut self) -> Result<RecordSlot, KernelError>;
    /// Takes the buffer that holds the raw frame, of the context's record.
    fn open_raw_frame(&mut self, context: u32) -> Result<(), KernelError>;
    fn store_record(&mut self, at: u32, record: &[u8; FRAME_BYTES]);
    fn post(&mut self, order: &Order);
}

/// What the recording task copies into the context. The two callbacks and the task's name are addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Order {
    context: u32,
    steps: u32,
    stepped: u32,
    action: u32,
    _10: [u32; 3],
    task: Task,
    _28: [u32; 6],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
struct Task {
    number: u32,
    name: u32,
    _8: u32,
}
const RECORDING_TASK: Task = Task { number: 12, name: 0x00e8_d0c0, _8: 6 };
/// The steps from a raw frame in memory to a JPEG in memory.
const CONVERSION_STEPS: u32 = 0x31;
const RUN_STEPS: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Callbacks {
    /// After each step.
    pub stepped: u32,
    /// Once, with 0 or the reason.
    pub finished: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    Unknown(Unknown),
    Kernel(KernelError),
}
impl From<KernelError> for Stopped {
    fn from(error: KernelError) -> Self {
        Self::Kernel(error)
    }
}

pub struct Conversion<'a> {
    pub saved: Saved<'a>,
    pub changes: Changes,
    pub taken: Taken,
    /// An Exif date.
    pub at: [u8; 20],
    pub places: Places,
    /// Where the finished JPEG's address, length and size go: 28 bytes.
    pub answer: u32,
    pub callbacks: Callbacks,
}

impl Conversion<'_> {
    /// The raw frame lies in memory already. `record` is room to lay the record out.
    pub fn begin(&self, station: &mut impl Station, record: &mut [u8; FRAME_BYTES]) -> Result<(), Stopped> {
        frame::lay_out(record, &self.saved, &self.changes, &self.taken, &self.at, &self.places).map_err(Stopped::Unknown)?;

        let mut pool = Pool(&mut *station);
        pool.set_up_records()?;
        pool.0.write_back_cache();
        pool.enter(Mode::CONVERSION, true)?;
        let slot = pool.0.take_record_slot()?;
        pool.0.lock();
        pool.enlist(slot);
        pool.0.unlock();

        frame::set_slot(record, slot);
        station.store_record(RECORD, record);
        for (at, value) in [
            (4, RECORD), (8, RECORD), (0x3c, RECORDING_TASK.number), (0x40, RECORDING_TASK.name), (0x44, RECORDING_TASK._8), (0x48, 0), (0x4c, 3), (0x50, 2), (0x54, 0), (0x58, 1),
            (0x41fc, frame::MODE), (0x4200, 1), (0x4568, 1), (0x4570, self.callbacks.finished), (0x4574, slot.0.into()), (0x4578, 0), (0x457c, 0), (0x4580, self.answer),
        ] {
            station.put_word(MODULE + at, value);
        }
        station.put_word(SLOT_AREA, SLOT_AREA_PLACE);
        station.open_raw_frame(CONTEXT)?;
        for (index, value) in [0, 0, 0, 4].into_iter().enumerate() {
            station.put_half(self.answer + 0x14 + 2 * index as u32, value);
        }
        station.post(&Order { context: CONTEXT, steps: CONVERSION_STEPS, stepped: self.callbacks.stepped, action: RUN_STEPS, _10: [0; 3], task: RECORDING_TASK, _28: [0; 6] });
        Ok(())
    }
}
