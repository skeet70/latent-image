//! The records of stock's pictures under [`super::picture_order`].

use super::picture_order::{advance, Condition, Event, Mark, Picture, Place, Source, Tables};
use super::shared::{Address32, ByteOffset};

unsafe extern "C" {
    fn xm1_pipeline_order_state(picture: u32) -> Address32;
    fn xm1_pipeline_order_set_conditions(picture: u32);
    fn xm1_pipeline_order_start(picture: u32, event: u32);
}

const RECORDS: Address32 = Address32(0x0159_65f0);
const RECORD_BYTES: u32 = 464;
const CONDITIONS: ByteOffset = ByteOffset(0x304);
const EXPECTED: ByteOffset = ByteOffset(0x30c);
const REACHED: ByteOffset = ByteOffset(0x328);
const WAITING: ByteOffset = ByteOffset(0x344);
const EVENT_WORDS: u32 = 7;

const STATE_STEP: ByteOffset = ByteOffset(0x27cc);
const DROPPED: u32 = 2;

const TABLES: Tables = Tables { kinds: Place(0x00e8_a850), features: Place(0x00e8_a5bc), classes: Place(0x00e8_c918) };

struct Memory;

impl Source for Memory {
    fn word(&self, at: Place) -> u32 {
        unsafe { Address32(at.0).word() }
    }
}

struct Record {
    index: u32,
    record: Address32,
    state: Address32,
}

impl Record {
    fn slot(&self, set: ByteOffset, member: u32) -> (Address32, u32) {
        (self.record.offset(set).offset(ByteOffset(member / 32 * 4)), 1 << (member % 32))
    }
    fn has(&self, set: ByteOffset, member: u32) -> bool {
        let (word, bit) = self.slot(set, member);
        unsafe { word.word() & bit != 0 }
    }
    fn put(&mut self, set: ByteOffset, member: u32, present: bool) {
        let (word, bit) = self.slot(set, member);
        unsafe { word.write_word(if present { word.word() | bit } else { word.word() & !bit }) };
    }
    fn clear(&mut self, set: ByteOffset) {
        for index in 0..EVENT_WORDS {
            unsafe { self.record.offset(set).offset(ByteOffset(index * 4)).write_word(0) };
        }
    }
}

fn set_of(mark: Mark) -> ByteOffset {
    match mark {
        Mark::Expected => EXPECTED,
        Mark::Waiting => WAITING,
    }
}

impl Picture for Record {
    fn holds(&self, condition: Condition) -> bool {
        self.has(CONDITIONS, condition.0)
    }
    fn reached(&self, event: Event) -> bool {
        self.has(REACHED, event.0)
    }
    fn lost(&self, _: Event) -> bool {
        false
    }
    fn dropped(&self) -> bool {
        unsafe { self.state.offset(STATE_STEP).word() == DROPPED }
    }
    fn mark(&mut self, mark: Mark, event: Event) {
        self.put(set_of(mark), event.0, true);
    }
    fn unmark(&mut self, mark: Mark, event: Event) {
        self.put(set_of(mark), event.0, false);
    }
    fn pass_over(&mut self, event: Event) {
        self.put(REACHED, event.0, true);
        self.put(WAITING, event.0, false);
    }
    fn lose(&mut self, _: Event) {}
    fn start(&mut self, event: Event) {
        unsafe { xm1_pipeline_order_start(self.index, event.0) };
    }
}

/// `0xe85378`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_pipeline_image_order_picture(index: u32) {
    let state = unsafe { xm1_pipeline_order_state(index) };
    unsafe { xm1_pipeline_order_set_conditions(index) };
    let mut record = Record { index, record: RECORDS.offset(ByteOffset(index.wrapping_mul(RECORD_BYTES))), state };
    record.clear(EXPECTED);
    record.clear(WAITING);
    advance(&Memory, TABLES, &mut record);
}
