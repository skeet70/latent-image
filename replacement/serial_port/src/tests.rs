use crate::descriptor::{Port, Select};
use crate::port::{DmaKind, DmaStatus, Error, Interrupts, Mode, Pause, Platform, Refused, Register, Table, Word};
use std::collections::{BTreeMap, BTreeSet};

/// A word on the wire: the chip selects that were low, control, clock and the word.
type Frame = (Vec<(u8, u8)>, u32, u32, u32);

#[derive(Default)]
struct Bench {
    registers: BTreeMap<(usize, u32), u32>,
    low: BTreeSet<(u8, u8)>,
    frames: Vec<Frame>,
    acknowledged: Vec<u32>,
    held: BTreeSet<usize>,
    handles: u32,
    dma: BTreeSet<u32>,
    refuse_dma: Option<DmaKind>,
    busy_reads: u32,
}
impl Platform for Bench {
    fn mask(&mut self) -> Interrupts { Interrupts(0) }
    fn unmask(&mut self, _: Interrupts) {}
    fn read(&mut self, port: Port, register: Register) -> u32 {
        let value = self.registers.get(&(port.index(), register as u32)).copied().unwrap_or(0);
        if register == Register::Control && self.busy_reads > 0 {
            self.busy_reads -= 1;
            return value | 1;
        }
        value
    }
    fn write(&mut self, port: Port, register: Register, value: u32) {
        let at = |register: Register| self.registers.get(&(port.index(), register as u32)).copied().unwrap_or(0);
        match register {
            Register::Transmit => {
                let (control, clock) = (at(Register::Control), at(Register::Clock));
                assert_ne!(control & 0x80, 0, "sent while disabled");
                self.frames.push((self.low.iter().copied().collect(), control, clock, value));
            }
            Register::Fifo => self.acknowledged.push(value),
            _ => { self.registers.insert((port.index(), register as u32), value & !1); }
        }
    }
    fn drive(&mut self, select: Select, high: bool) {
        assert_eq!(self.busy_reads, 0, "select moved while a word was shifting");
        if high { self.low.remove(&(select.bank, select.bit)); } else { self.low.insert((select.bank, select.bit)); }
    }
    fn delay(&mut self, _: u8) {}
    fn pause(&mut self, _: Pause) {}
    fn acquire(&mut self, port: Port) -> Result<(), Refused> { if self.held.insert(port.index()) { Ok(()) } else { Err(Refused) } }
    fn acquire_missing_port(&mut self) {}
    fn release(&mut self, port: Port) -> Result<(), Refused> { if self.held.remove(&port.index()) { Ok(()) } else { Err(Refused) } }
    fn allocate(&mut self, port: Port, handles: &[Word; 4]) -> Result<(), Refused> {
        if handles[port.index()].get() != 0 { return Err(Refused); }
        self.handles += 1;
        handles[port.index()].set(self.handles);
        Ok(())
    }
    fn dma_open(&mut self, kind: DmaKind, channel: &Word) -> DmaStatus {
        if self.refuse_dma == Some(kind) { return DmaStatus(-20); }
        channel.set(0x100 + kind as u32);
        self.dma.insert(channel.get());
        DmaStatus::OK
    }
    fn dma_close(&mut self, channel: &Word) { assert!(self.dma.remove(&channel.get())); }
    fn dma_stop(&mut self, _: &Word) {}
}

#[test]
fn each_device_gets_its_word_in_its_format_with_only_its_select_low() {
    for (number, selects, control, clock) in [
        (0, vec![(12, 3)], 0xe0, 0x3_0004),
        (1, vec![(11, 3)], 0xe0, 6),
        (3, vec![], 0xf0, 2),
        (9, vec![(12, 3)], 0xe0, 6),
        (10, vec![(11, 2)], 0xc0, 0x30),
        (12, vec![], 0xd0, 6),
    ] {
        let (table, mut bench) = (Table::default(), Bench::default());
        let handle = table.open(&mut bench, number, Mode::Other).unwrap().handle;
        table.start(&mut bench, handle, 1).unwrap();
        table.send(&mut bench, handle, 0xa55a).unwrap();
        bench.busy_reads = 3;
        table.stop(&mut bench, handle).unwrap();
        table.close(&mut bench, handle).unwrap();
        assert_eq!(bench.frames, [(selects, control, clock, 0xa55a)], "descriptor {number}");
        assert!(bench.low.is_empty() && bench.held.is_empty(), "descriptor {number}");
    }
}

#[test]
fn a_reopened_port_drops_the_last_devices_format() {
    let (table, mut bench) = (Table::default(), Bench::default());
    for number in [0, 1] {
        let handle = table.open(&mut bench, number, Mode::Other).unwrap().handle;
        table.start(&mut bench, handle, 0).unwrap();
        table.send(&mut bench, handle, 1).unwrap();
        table.stop(&mut bench, handle).unwrap();
        table.close(&mut bench, handle).unwrap();
    }
    assert_eq!(bench.frames[1], (vec![(11, 3)], 0xe0, 6, 1));
}

#[test]
fn a_reply_is_read_with_its_flags_and_levels() {
    let (table, mut bench) = (Table::default(), Bench::default());
    let handle = table.open(&mut bench, 9, Mode::One).unwrap().handle;
    for (register, value) in [(Register::Fifo, 0x1200), (Register::TransmitLevel, 0x25), (Register::ReceiveLevel, 0x3f), (Register::Interrupts, 1 << 26), (Register::Receive, 0x1_0032)] {
        bench.registers.insert((1, register as u32), value);
    }
    assert_eq!(table.status(&mut bench, handle), Ok([0, 1, 1, 5, 0x1f, 0, 1]));
    assert_eq!(table.receive(&mut bench, handle), Ok(0x32));
    table.start(&mut bench, handle, 0).unwrap();
    table.send(&mut bench, handle, 0).unwrap();
    assert_eq!(bench.frames[0].1, 0xa0);
}

#[test]
fn a_send_acknowledges_only_the_known_flags() {
    let (table, mut bench) = (Table::default(), Bench::default());
    let handle = table.open(&mut bench, 10, Mode::Other).unwrap().handle;
    table.start(&mut bench, handle, 0).unwrap();
    bench.registers.insert((0, Register::Fifo as u32), 0x8000_4300);
    table.send(&mut bench, handle, 0x23).unwrap();
    assert_eq!(bench.acknowledged.last(), Some(&0x8000_3311));
}

#[test]
fn misuse_answers_with_stocks_status_and_sends_nothing() {
    let (table, mut bench) = (Table::default(), Bench::default());
    assert_eq!(table.open(&mut bench, 14, Mode::Other), Err(Error::Argument));
    assert_eq!(table.open(&mut bench, 2, Mode::Other), Err(Error::Kernel));
    assert_eq!(table.send(&mut bench, 0, 1), Err(Error::Handle));
    let handle = table.open(&mut bench, 1, Mode::Other).unwrap().handle;
    assert_eq!(table.stop(&mut bench, handle), Err(Error::NotStarted));
    table.start(&mut bench, handle, 0).unwrap();
    assert_eq!(table.start(&mut bench, handle, 0), Err(Error::NotOpen));
    table.close(&mut bench, handle).unwrap();
    assert_eq!(table.send(&mut bench, handle, 1), Err(Error::Handle));
    assert_eq!(table.close(&mut bench, handle), Err(Error::Handle));
    assert!(bench.frames.is_empty());
}

#[test]
fn a_refused_dma_channel_leaves_the_port_open_and_leaks_no_channel() {
    for kind in [DmaKind::Transmit, DmaKind::Receive] {
        let (table, mut bench) = (Table::default(), Bench { refuse_dma: Some(kind), ..Bench::default() });
        let opened = table.open(&mut bench, 13, Mode::Other).unwrap();
        assert_eq!(opened.dma, DmaStatus(-20));
        assert!(bench.dma.is_empty());
        assert_ne!(opened.handle, 0);
    }
}

#[test]
fn closing_a_dma_port_gives_both_channels_back() {
    let (table, mut bench) = (Table::default(), Bench::default());
    let handle = table.open(&mut bench, 13, Mode::Other).unwrap().handle;
    assert_eq!(bench.dma.len(), 2);
    table.close(&mut bench, handle).unwrap();
    assert!(bench.dma.is_empty());
}
