use crate::meeting::{arrive, meet, open, take_lamp, take_lamp_after_tick, Lamp, PeerMissing};
use crate::page::WAIT_BEGAN;
use crate::startup::layout::GuestAddress;
use crate::startup::{shared, CodeAddress, Machine, Phase, PhaseRoutine};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const START: u32 = 0xffff_ff00;
const SECOND: u32 = 187_500;
const KERNEL_SECOND: u32 = 3_000_000;

#[derive(Clone, Copy)]
enum SimTimer {
    BootFreeRunning,
    KernelPeriodic,
}

impl SimTimer {
    const fn counts_per_tick(self) -> u32 {
        match self {
            Self::BootFreeRunning => 1875,
            Self::KernelPeriodic => 30_000,
        }
    }
}
/// What stock writes at `0x43898` and `0x439c0` and waits for at `0xd38a8` and `0xd3974`.
const KEY: u32 = 0x8765_4321;
/// Stock's meeting words: `0x439c0`, `0x438b8` and, by core 1, `0xd3948`.
const RELEASED: GuestAddress = GuestAddress(0x400c_0808);
const OPEN: GuestAddress = GuestAddress(0x400c_080c);
const PEER_HERE: GuestAddress = GuestAddress(0x400c_0814);

/// Timer 0 moves by `pace` counts with each read.
struct Board {
    clock: Cell<u32>,
    origin: u32,
    mode: SimTimer,
    pace: u32,
    words: RefCell<BTreeMap<u32, u32>>,
    arrives: Option<u32>,
    peer_pauses: Cell<Option<u32>>,
    /// Core 1 holds the lamp until this count, its frame moving until `frame_ends`.
    held_until: Option<u32>,
    frame_ends: u32,
    half_bit: u32,
}

impl Board {
    fn new(arrives: Option<u32>) -> Self {
        Board { clock: Cell::new(START), origin: START, mode: SimTimer::BootFreeRunning, pace: 1_000, words: RefCell::new(BTreeMap::new()), arrives, peer_pauses: Cell::new(None), held_until: Some(0), frame_ends: 0, half_bit: 10 }
    }

    fn periodic() -> Self {
        let mut board = Self::new(None);
        board.clock.set(0);
        board.origin = 0;
        board.mode = SimTimer::KernelPeriodic;
        board
    }

    fn passed(&self) -> u32 {
        self.clock.get().wrapping_sub(self.origin)
    }

    fn word(&self, at: GuestAddress) -> u32 {
        self.words.borrow().get(&at.0).copied().unwrap_or(0)
    }
}

impl Machine for Board {
    fn load(&self, at: GuestAddress) -> u32 {
        if at == shared::TIMER_COUNT {
            self.clock.set(self.clock.get().wrapping_add(self.pace));
            return match self.mode {
                SimTimer::BootFreeRunning => self.clock.get(),
                SimTimer::KernelPeriodic => self.clock.get() % 30_000,
            };
        }
        if at == PEER_HERE && self.arrives.is_some_and(|arrival| self.passed() >= arrival) {
            return 1;
        }
        self.word(at)
    }
    fn store(&self, at: GuestAddress, value: u32) {
        self.words.borrow_mut().insert(at.0, value);
    }
    fn load_byte(&self, _: GuestAddress) -> u8 {
        unreachable!()
    }
    fn store_byte(&self, _: GuestAddress, _: u8) {
        unreachable!()
    }
    fn call(&self, _: CodeAddress, _: [u32; 3]) -> u32 {
        unreachable!()
    }
    fn call_with_record(&self, _: CodeAddress, _: u32, _: &[u32; 5]) -> u32 {
        unreachable!()
    }
    fn phase(&self, _: PhaseRoutine, _: Phase) -> u32 {
        unreachable!()
    }
    fn publish_interfaces(&self) {}
    fn barrier(&self) {}
    fn pause(&self) {
        if let Some(pauses) = self.peer_pauses.get() {
            assert!(pauses < 10_000, "peer did not accept the published release key");
            self.peer_pauses.set(Some(pauses + 1));
            if pauses == 0 {
                assert_eq!(meet(self), Ok(()));
            }
        }
    }
}

impl Lamp for Board {
    fn claim(&self) -> bool {
        self.held_until.is_some_and(|end| self.passed() >= end)
    }
    fn peer_frame_step(&self) -> u32 {
        self.passed().min(self.frame_ends) / (self.half_bit * self.mode.counts_per_tick())
    }
    fn half_bit(&self) -> u32 {
        self.half_bit
    }
}

#[test]
fn core_1_goes_on_once_both_are_there() {
    for arrives in [0, SECOND, 9 * SECOND] {
        let board = Board::new(Some(arrives));
        open(&board);
        assert_eq!((board.word(OPEN), board.word(shared::CORE1_RELEASE), board.word(RELEASED)), (KEY, 1, 0));
        assert_eq!(meet(&board), Ok(()));
        assert_eq!((board.word(RELEASED), board.word(OPEN)), (KEY, 0));
    }
}

#[test]
fn the_peer_announces_arrival_but_waits_for_the_primary_release_key() {
    let board = Board::new(None);
    open(&board);
    board.store(RELEASED, 1);
    board.peer_pauses.set(Some(0));

    arrive(&board);

    assert_eq!(board.word(PEER_HERE), 1);
    assert_eq!(board.word(RELEASED), KEY);
    assert_eq!(board.word(OPEN), 0);
}

#[test]
fn peer_at_the_deadline_is_released_but_a_later_peer_is_not() {
    let mut board = Board::new(None);
    let deadline = board.pace + 10 * SECOND;
    board.arrives = Some(deadline);
    open(&board);
    assert_eq!(meet(&board), Ok(()));
    assert_eq!(board.word(RELEASED), KEY);

    let mut board = Board::new(None);
    board.arrives = Some(deadline + 1);
    open(&board);
    assert_eq!(meet(&board), Err(PeerMissing));
    board.load(shared::TIMER_COUNT);
    assert_eq!(board.load(PEER_HERE), 1);
    assert_eq!(board.word(RELEASED), 0);
}

#[test]
fn a_missing_core_1_ends_the_wait_at_ten_seconds_and_is_never_let_go() {
    let board = Board::new(None);
    open(&board);
    assert_eq!(meet(&board), Err(PeerMissing));
    let waited = board.clock.get().wrapping_sub(board.word(WAIT_BEGAN));
    assert!((10 * SECOND..10 * SECOND + 10_000).contains(&waited), "{waited}");
    assert_eq!(board.word(RELEASED), 0);
}

#[test]
fn a_stopped_timer_ends_both_waits() {
    let mut board = Board::new(None);
    (board.pace, board.held_until) = (0, None);
    open(&board);
    assert_eq!(meet(&board), Err(PeerMissing));
    take_lamp(&board);
}

#[test]
fn a_wild_half_bit_does_not_hold_core_0_for_longer_than_forty_seconds() {
    let mut board = Board::new(None);
    (board.half_bit, board.held_until, board.frame_ends) = (u32::MAX / 2000, None, 0);
    take_lamp(&board);
    assert!((40 * SECOND..41 * SECOND).contains(&board.passed()));
}

#[test]
fn a_moving_fault_frame_keeps_the_lamp_and_a_still_one_does_not() {
    for half_bit in [10, 300] {
        let mut board = Board::new(None);
        let end = 160 * SECOND;
        (board.half_bit, board.held_until, board.frame_ends) = (half_bit, Some(end), u32::MAX);
        take_lamp(&board);
        assert!(board.passed() >= end, "half-bit {half_bit}");

        let mut board = Board::new(None);
        (board.half_bit, board.held_until, board.frame_ends) = (half_bit, None, 5 * SECOND);
        take_lamp(&board);
        assert!(board.passed() < 20 * SECOND, "half-bit {half_bit}");
    }
}

#[test]
fn a_periodic_kernel_timer_preserves_the_lamp_wait_across_wraps() {
    let mut board = Board::periodic();
    (board.held_until, board.frame_ends) = (Some(10 * 30_000), u32::MAX);
    take_lamp_after_tick(&board);
    assert!((10 * 30_000..11 * 30_000).contains(&board.passed()));

    let mut board = Board::periodic();
    (board.held_until, board.frame_ends) = (None, 0);
    take_lamp_after_tick(&board);
    assert!((2 * KERNEL_SECOND..2 * KERNEL_SECOND + 2 * 30_000).contains(&board.passed()));
}
