mod context;
mod record;
mod transition;

use context::{Context, Cpu};
use record::{Attempt, BYTES, CALLER, Completion, Dispatch, ENTRY_SP, Field, Finding, InvalidRecord, Outcome, Prefix, Record, Refusal, STACK_BASE, STACK_BYTES, TaskResult, decode};
use std::{cell::Cell, panic::{AssertUnwindSafe, catch_unwind}};
use transition::{Claim, observe};
use xm1_rtos_own_first::GuestAddress;

const DISPATCH: Dispatch = Dispatch { caller: CALLER, entry_sp: ENTRY_SP, args: [0xb308, 0xbeb4, 0x203, 1] };
const TOKEN: Attempt = Attempt::QUALIFICATION;

struct Stock {
    record: *const Record,
    replacements: &'static [(u32, u32)],
    cpsr: u32,
    core: u32,
    sp: u32,
    result: TaskResult,
    tick: [u32; 2],
    queried: usize,
    lose_return: bool,
    move_after_query: bool,
    move_during_capture: bool,
    panic_after_query: bool,
    running_reads: Cell<usize>,
}

impl Stock {
    fn new(record: &Record) -> Self {
        Self { record, replacements: &[], cpsr: 0x6000_0053, core: 0x4003, sp: 0x00a4_cc00,
            result: TaskResult(1), tick: [0, 0], queried: 0, lose_return: false, move_after_query: false,
            move_during_capture: false, panic_after_query: false, running_reads: Cell::new(0) }
    }
}

impl Cpu for Stock {
    fn status(&self) -> u32 {
        assert!(!(self.panic_after_query && self.queried != 0), "post-return capture interrupted");
        self.cpsr
    }
    fn core(&self) -> u32 { assert_eq!(self.cpsr & 0x1f, 0x13); self.core }
    fn stack_pointer(&self) -> u32 { self.sp }
    fn load(&self, address: GuestAddress) -> u32 {
        if let Some(&(_, raw)) = self.replacements.iter().find(|&&(candidate, _)| address.0 == candidate) { return raw; }
        match address.0 {
            0x0096_bd20 => 0x4004_dae0,
            0x0096_bd24 => 0x400d_daa0,
            0x4004_f0f8 => 0x0004_12bc,
            0x4004_dc4c => 0x0004_118c,
            0x400d_dc0c => 0x000d_118c,
            0x4005_45a4 => 0,
            0x4005_4760 => {
                let prior = self.running_reads.replace(self.running_reads.get() + 1);
                if (prior > 0 && self.move_during_capture) || (self.queried > 0 && self.move_after_query) { 0x4005_ff44 }
                else { 0x4005_ff0c }
            }
            0x4005_ff2c => 1,
            0x4005_ff14 => 0x4005_beac,
            0x4005_becc | 0x4005_bed0 => 1,
            0x4005_bec0 => STACK_BASE,
            0x4005_bebc => STACK_BYTES,
            0x400c_0800 => self.tick[usize::from(self.queried != 0)],
            _ => panic!("unadmitted stock address {address:?}"),
        }
    }
    fn current_task_query(&mut self) -> TaskResult {
        assert_eq!(decoded(unsafe { &*self.record }), Finding::Attempted(DISPATCH, self.expected_before(), TaskResult(1)));
        self.queried += 1;
        assert!(!self.lose_return, "retained service never returned to the reporter");
        self.result
    }
}

impl Stock {
    fn expected_before(&self) -> record::Sample {
        let mut before = record::Sample::EMPTY;
        for (field, raw) in [(Field::Cpsr, self.cpsr), (Field::Core, 0x4003), (Field::Root, 0x4004_dae0), (Field::Context, 0),
            (Field::Node, 0x4005_ff0c), (Field::Domain, 1), (Field::Backlink, 0x4005_beac), (Field::Slot, 1),
            (Field::Exists, 1), (Field::Stack, STACK_BASE), (Field::StackBytes, STACK_BYTES), (Field::Sp, self.sp),
            (Field::Tick, self.tick[0])] { before.insert(field, raw); }
        before.mark_coherent();
        before
    }
}

fn decoded(record: &Record) -> Finding {
    decode(&record.encode(), TOKEN).expect("valid endpoint bytes")
}

fn with_stock(configure: impl FnOnce(&mut Stock)) -> (Record, usize) {
    let mut record = Record::empty(TOKEN);
    let claim = Claim::fresh();
    let mut stock = Context(Stock::new(&record));
    stock.0.record = &raw mut record;
    configure(&mut stock.0);
    unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) };
    (record, stock.0.queried)
}

#[test]
fn observes_one_retained_result_and_keeps_raw_ticks() {
    for ticks in [[17, 17], [u32::MAX, 0]] {
        let (record, count) = with_stock(|stock| stock.tick = ticks);
        assert_eq!(count, 1);
        let Finding::Completed(call, before, after, TaskResult(1), TaskResult(1), returned_tick, Outcome::Returned) = decoded(&record) else {
            panic!("valid call and return did not qualify");
        };
        assert_eq!(call, DISPATCH);
        assert_eq!([before.raw(Field::Tick), Some(returned_tick), after.raw(Field::Tick)], [Some(ticks[0]), Some(ticks[1]), Some(ticks[1])]);
    }
}

#[test]
fn refuses_noisy_early_entries_without_taking_the_one_shot() {
    let mut record = Record::empty(TOKEN);
    let claim = Claim::fresh();
    let mut stock = Context(Stock::new(&record));
    stock.0.record = &raw mut record;
    for (dispatch, cpsr, core, replacements) in [
        (Dispatch { caller: CALLER + 4, ..DISPATCH }, 0x6000_0053, 0x4003, &[][..]),
        (Dispatch { entry_sp: ENTRY_SP - 8, ..DISPATCH }, 0x6000_0053, 0x4003, &[][..]),
        (DISPATCH, 0x6000_0010, 0x4003, &[][..]),
        (DISPATCH, 0x6000_00d3, 0x4003, &[][..]),
        (DISPATCH, 0x6000_0053, 0x4001, &[][..]),
        (DISPATCH, 0x6000_0053, 0x4003, &[(0x4005_45a4, 1)][..]),
    ] {
        stock.0.cpsr = cpsr;
        stock.0.core = core;
        stock.0.replacements = replacements;
        unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, dispatch) };
        assert_eq!(decoded(&record), Finding::Absent);
    }
    stock.0.cpsr = 0x6000_0153;
    stock.0.replacements = &[];
    unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) };
    let original = record.encode();
    assert_eq!(stock.0.queried, 1);
    stock.0.result = TaskResult(99);
    unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) };
    assert_eq!(stock.0.queried, 1);
    assert_eq!(record.encode(), original);
}

#[test]
fn refuses_inconsistent_roots_context_nodes_descriptors_and_stack_without_query() {
    let cases: &[(&[(u32, u32)], Refusal)] = &[
        (&[(0x0096_bd20, 0x400d_daa0)], Refusal::Root),
        (&[(0x4004_dc4c, 0xdead_badc)], Refusal::Root),
        (&[(0x4005_4760, 0x4005_ff44)], Refusal::Node),
        (&[(0x4005_4760, 0x4005_ff10)], Refusal::Node),
        (&[(0x4005_ff2c, 2)], Refusal::Domain),
        (&[(0x4005_ff14, 0xdead_badc)], Refusal::Descriptor),
        (&[(0x4005_becc, 2)], Refusal::Descriptor),
        (&[(0x4005_bed0, 0)], Refusal::Descriptor),
        (&[(0x4005_bebc, 0)], Refusal::Stack),
        (&[(0x4005_bec0, 0x4040_89f0)], Refusal::Stack),
    ];
    for &(replacements, expected) in cases {
        let (record, count) = with_stock(|stock| stock.replacements = replacements);
        assert_eq!(count, 0);
        let Finding::Refused(reason, call, sample, prediction) = decoded(&record) else { panic!("expected refusal {expected:?}"); };
        assert_eq!((reason, call), (expected, DISPATCH));
        assert_eq!(prediction, TaskResult(0));
        if expected == Refusal::Node {
            assert_eq!(sample.raw(Field::Node), Some(replacements[0].1));
            assert_eq!(sample.raw(Field::Backlink), None);
        }
    }
    let (record, count) = with_stock(|stock| stock.move_during_capture = true);
    assert_eq!(count, 0);
    assert!(matches!(decoded(&record), Finding::Refused(Refusal::Changed, ..)));
}

#[test]
fn distinguishes_wrong_return_and_changed_context_from_missing_return() {
    for raw in [0, 2] {
        let (record, count) = with_stock(|stock| stock.result = TaskResult(raw));
        assert_eq!(count, 1);
        assert!(matches!(decoded(&record), Finding::Completed(_, _, _, TaskResult(1), TaskResult(result), _, Outcome::Mismatched) if result == raw));
    }
    let (record, _) = with_stock(|stock| stock.move_after_query = true);
    assert!(matches!(decoded(&record), Finding::Completed(.., Outcome::RecheckFailed)));
    let mut record = Record::empty(TOKEN);
    let claim = Claim::fresh();
    let mut stock = Context(Stock::new(&record));
    stock.0.record = &raw mut record;
    stock.0.lose_return = true;
    assert!(catch_unwind(AssertUnwindSafe(|| unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) })).is_err());
    assert_eq!(stock.0.queried, 1);
    let present = record.encode();
    assert!(matches!(decoded(&record), Finding::Attempted(..)));
    unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) };
    assert_eq!(record.encode(), present);
    let mut record = Record::empty(TOKEN);
    let claim = Claim::fresh();
    let mut stock = Context(Stock::new(&record));
    stock.0.record = &raw mut record;
    stock.0.panic_after_query = true;
    assert!(catch_unwind(AssertUnwindSafe(|| unsafe { observe(&mut stock, &claim, &raw mut record, TOKEN, DISPATCH) })).is_err());
    assert!(matches!(decoded(&record), Finding::Returned(_, _, TaskResult(1), TaskResult(1), 0)));
}

#[test]
fn refuses_partial_publications_corruption_and_cross_attempt_replay() {
    let (record, _) = with_stock(|_| {});
    let bytes = record.encode();
    assert_eq!(decode(&bytes, Attempt([1, 2, 3, 4])), Err(InvalidRecord::Identity));
    assert_eq!(decode(&bytes[..BYTES - 1], TOKEN), Err(InvalidRecord::Extent));
    let mut extra = bytes.to_vec();
    extra.push(0);
    assert_eq!(decode(&extra, TOKEN), Err(InvalidRecord::Extent));
    for index in 32..BYTES {
        let mut corrupt = bytes;
        corrupt[index] ^= 0x10;
        assert_eq!(decode(&corrupt, TOKEN), Err(InvalidRecord::Torn));
    }
    let empty = Record::empty(TOKEN).encode();
    for published in (36..BYTES).step_by(4) {
        let mut torn = empty;
        torn[..published].copy_from_slice(&bytes[..published]);
        let finding = decode(&torn, TOKEN);
        assert!(!matches!(finding, Ok(Finding::Completed(..))));
        assert!(finding == Err(InvalidRecord::Torn)
            || matches!(finding, Ok(Finding::Attempted(..) | Finding::Returned(..))));
    }
    let (other, _) = with_stock(|stock| stock.tick = [20, 25]);
    let mut spliced = bytes;
    spliced[128..].copy_from_slice(&other.encode()[128..]);
    assert_eq!(decode(&spliced, TOKEN), Err(InvalidRecord::Torn));
}

#[test]
fn refuses_correctly_sealed_impossible_shapes() {
    let prefix = Prefix { dispatch: DISPATCH, sample: record::Sample::EMPTY, prediction: TaskResult(0) };
    let mut mode = Record::empty(TOKEN);
    unsafe { Record::prefix(&raw mut mode, TOKEN, &prefix, Some(Refusal::Mode)) };
    assert_eq!(decode(&mode.encode(), TOKEN), Err(InvalidRecord::InvalidPrefix));

    let holder = Record::empty(TOKEN);
    let stock = Stock::new(&holder);
    let prefix = Prefix { dispatch: DISPATCH, sample: stock.expected_before(), prediction: TaskResult(1) };
    let mut prediction = Record::empty(TOKEN);
    unsafe { Record::prefix(&raw mut prediction, TOKEN, &prefix, Some(Refusal::Prediction)) };
    assert_eq!(decode(&prediction.encode(), TOKEN), Err(InvalidRecord::InvalidPrefix));
    let mismatched = Prefix { prediction: TaskResult(7), ..prefix };
    let mut refusal = Record::empty(TOKEN);
    unsafe { Record::prefix(&raw mut refusal, TOKEN, &mismatched, Some(Refusal::Prediction)) };
    assert!(matches!(decoded(&refusal), Finding::Refused(Refusal::Prediction, _, _, TaskResult(7))));
    let prefix = Prefix { dispatch: DISPATCH, sample: stock.expected_before(), prediction: TaskResult(1) };

    let mut completion = Record::empty(TOKEN);
    let prefix_seal = unsafe { Record::prefix(&raw mut completion, TOKEN, &prefix, None) };
    let return_seal = unsafe { Record::returned(&raw mut completion, prefix_seal, TaskResult(1), 0) };
    unsafe { Record::complete(&raw mut completion, prefix_seal, return_seal,
        &Completion { sample: record::Sample::EMPTY, outcome: Outcome::RecheckFailed }) };
    assert_eq!(decode(&completion.encode(), TOKEN), Err(InvalidRecord::InvalidCompletion));
}
