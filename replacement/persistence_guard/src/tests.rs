use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Ram {
    words: BTreeMap<u32, u32>,
    bytes: BTreeMap<u32, u8>,
    writes: Vec<(u32, u32)>,
}

impl Memory for Ram {
    fn read(&self, address: u32) -> u32 {
        *self.words.get(&address).unwrap_or_else(|| panic!("unexpected read of {address:#x}"))
    }

    fn write(&mut self, address: u32, value: u32) {
        self.writes.push((address, value));
        self.words.insert(address, value);
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        self.writes.push((address, u32::from(value)));
        self.bytes.insert(address, value);
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Event {
    Enter { site: u16, target: u32, lr: u32 },
    Refused { site: u16, op: u8, kind: u8, layer: u8, offset: u32, length: u32 },
    Untrusted { site: u16, command: u32, detail: u32 },
    Admitted { site: u16, target: u32, lr: u32 },
    Masked { site: u16, target: u32, local: u32 },
}

#[derive(Default)]
struct Records(Vec<Event>);

impl Sink for Records {
    fn persist_refused_from(&mut self, site: u16, return_address: u32, target: u32, op: u8, record_kind: u8, layer: u8, offset: u32, length: u32) {
        self.0.push(Event::Enter { site, target, lr: return_address });
        self.0.push(Event::Refused { site, op, kind: record_kind, layer, offset, length });
    }

    fn admitted(&mut self, site: u16, return_address: u32, target: u32) {
        self.0.push(Event::Admitted { site, target, lr: return_address });
    }

    fn storage_untrusted(&mut self, site: u16, command: u32, detail: u32) {
        self.0.push(Event::Untrusted { site, command, detail });
    }

    fn masked(&mut self, site: u16, target: u32, local: u32) {
        self.0.push(Event::Masked { site, target, local });
    }
}

const LR: u32 = 0x006f_129c;

fn frame(args: [u32; 4]) -> Frame {
    Frame { args, lr: LR, stack: 0x4000_1000 }
}

fn run(guard: Guard, args: [u32; 4], ram: &mut Ram) -> (i32, Vec<Event>) {
    let mut records = Records::default();
    let status = refuse(guard, &frame(args), ram, &mut records);
    (status, records.0)
}

fn request(ram: &mut Ram, base: u32, words: &[u32]) {
    for (index, word) in words.iter().enumerate() {
        ram.words.insert(base + 4 * index as u32, *word);
    }
}

#[test]
fn table_is_indexed_by_guard_with_distinct_sites_and_entries() {
    for (index, entry) in ENTRIES.iter().enumerate() {
        assert_eq!(entry.guard.index(), index);
        assert_eq!(usize::from(entry.site - ENTRIES[0].site), index, "budgeted counters follow the sites");
        assert!(symbol_is(index, entry.symbol));
        assert_eq!(entry.address % 4, 0, "{}", entry.symbol);
    }
    let sites: std::collections::BTreeSet<_> = ENTRIES.iter().map(|entry| entry.site).collect();
    let addresses: std::collections::BTreeSet<_> = ENTRIES.iter().map(|entry| entry.address).collect();
    assert_eq!(sites.len(), ENTRIES.len());
    assert_eq!(addresses.len(), ENTRIES.len());
    assert!(!symbol_is(12, "xm1_c1_guard_write_transfer"));
    assert!(!symbol_is(ENTRIES.len(), "xm1_c1_guard_write_pages"));
}

#[test]
fn read_only_request_entry_is_not_guarded() {
    assert!(ENTRIES.iter().all(|entry| entry.address != 0x006f_c138));
}

#[test]
fn nand_layers_fail_and_the_backup_guard_reports_success() {
    for entry in ENTRIES {
        let expected = match entry.layer {
            Layer::Request | Layer::Named => -255,
            Layer::Issuer => 11,
            Layer::Backup | Layer::Charger | Layer::Spi => 0,
            Layer::Lens => LINK_REFUSED_EVENT,
        };
        assert_eq!(entry.status, expected, "{}", entry.symbol);
    }
}

#[test]
fn physical_write_refusal_reports_no_bad_blocks_and_records_the_extent() {
    let mut ram = Ram::default();
    request(&mut ram, 0x1000, &[0x125, 1, 0x42e4_0000, 0, 0, 7, 0, 1000]);
    let (status, records) = run(Guard::WritePhysicalBlocks, [0x1000, 0, 0, 0], &mut ram);
    assert_eq!(status, -255);
    assert_eq!(ram.writes, vec![(0x1014, 0)]);
    assert_eq!(
        records,
        vec![
            Event::Enter { site: 0x0384, target: 0x006f_af5c, lr: LR },
            Event::Refused { site: 0x0384, op: PROGRAM, kind: 0xf, layer: 1, offset: 0x125, length: 1 },
        ]
    );
}

#[test]
fn physical_erase_refusal_clears_its_bad_block_count_word() {
    let mut ram = Ram::default();
    request(&mut ram, 0x2000, &[0, 0x126, 9, 1, 1000]);
    let (status, records) = run(Guard::ErasePhysicalBlocks, [0x2000, 0, 0, 0], &mut ram);
    assert_eq!(status, -255);
    assert_eq!(ram.writes, vec![(0x2008, 0)]);
    assert_eq!(records[1], Event::Refused { site: 0x0385, op: ERASE, kind: 0xf, layer: 1, offset: 0, length: 0x126 });
}

#[test]
fn mapped_requests_write_nothing_back() {
    for guard in [Guard::WriteMappedBlocks, Guard::EraseMappedBlocks, Guard::WriteMappedBlocksDefault] {
        let mut ram = Ram::default();
        request(&mut ram, 0x3000, &[0x29, 0x21, 0x41ac_d800, 0]);
        let (status, records) = run(guard, [0x3000, 0, 0, 0], &mut ram);
        assert_eq!(status, -255);
        assert!(ram.writes.is_empty());
        assert!(matches!(records[1], Event::Refused { offset: 0x29, length: 0x21, layer: 1, .. }));
    }
}

#[test]
fn mapped_bytes_records_block_offset_and_byte_count() {
    let mut ram = Ram::default();
    request(&mut ram, 0x3000, &[0x11, 0x800, 0x40, 0x4100_0000, 0, 1, 1000, 2]);
    let (_, records) = run(Guard::WriteMappedBytes, [0x3000, 0, 0, 0], &mut ram);
    assert_eq!(records[1], Event::Refused { site: 0x0389, op: PROGRAM, kind: 0xf, layer: 1, offset: 0x11 << 20 | 0x800, length: 0x40 });
}

#[test]
fn named_entries_record_their_stock_arguments() {
    let mut ram = Ram::default();
    ram.words.insert(TRAILER_COUNT_WORD, 1);
    ram.words.insert(CONFIGURATION_CACHE_WORD, 0x41ac_d800);
    let cases = [
        (Guard::RawErase, [0x125, 1, 0, 0], ERASE, 0x125, 1),
        (Guard::RawWrite, [7, 3, 0x42e4_0000, 0], PROGRAM, 7, 3),
        (Guard::TrailerErase, [0xdead, 0, 0, 0], ERASE, 0x125, 1),
        (Guard::FirmwareWrite, [1, 0x42e4_025c, 0, 0], PROGRAM, 1, 0),
        (Guard::ConfigurationFlushAll, [0, 0, 0, 0], PROGRAM, 0x41ac_d800, 0x42_0000),
        (Guard::ConfigurationFlush, [0x41ac_d800, 0x42_0000, 0, 0], PROGRAM, 0x41ac_d800, 0x42_0000),
    ];
    for (guard, args, op, offset, length) in cases {
        let (status, records) = run(guard, args, &mut ram);
        assert_eq!(status, -255, "{guard:?}");
        assert_eq!(records[1], Event::Refused { site: guard.entry().site, op, kind: 0xf, layer: 2, offset, length }, "{guard:?}");
    }
    assert!(ram.writes.is_empty());
}

#[test]
fn issuers_return_the_status_byte_failure_and_record_page_and_count() {
    let mut ram = Ram::default();
    for (guard, args, op, offset, length) in [
        (Guard::WritePages, [0x2_0040, 4, 0x4100_0000, 0], PROGRAM, 0x2_0040, 4),
        (Guard::WriteTransfer, [0x1_c3c0, 1, 0x4100_0000, 1], PROGRAM, 0x1_c3c0, 1),
        (Guard::EraseBlock, [0x3a9, 0, 0, 0], ERASE, 0x3a9, 1),
        (Guard::EraseRepeated, [0x1_d480, 1, 0, 0], ERASE, 0x1_d480, 1),
    ] {
        let (status, records) = run(guard, args, &mut ram);
        assert_eq!(status, 11, "{guard:?}");
        assert_eq!(records[0], Event::Enter { site: guard.entry().site, target: guard.entry().address, lr: LR });
        assert_eq!(records[1], Event::Refused { site: guard.entry().site, op, kind: 0xf, layer: 3, offset, length });
        let command = if op == PROGRAM { 0x80 } else { 0x60 };
        assert_eq!(records[2..], [Event::Untrusted { site: guard.entry().site, command, detail: offset }]);
    }
    assert!(ram.writes.is_empty());
}

#[test]
fn only_issuer_refusals_mark_storage_untrusted() {
    let mut ram = Ram::default();
    request(&mut ram, 0x3000, &[0x29, 0x21, 0x41ac_d800, 0, 0, 7, 0, 1000]);
    ram.words.insert(TRAILER_COUNT_WORD, 1);
    ram.words.insert(CONFIGURATION_CACHE_WORD, 0x41ac_d800);
    ram.words.insert(0x4000_1000, 0);
    lens_message(&mut ram, 0x63, 0x006c_4a84);
    for entry in ENTRIES {
        let (_, records) = run(entry.guard, [0x3000, 1, 2, 3], &mut ram);
        let untrusted = records.iter().filter(|event| matches!(event, Event::Untrusted { .. })).count();
        assert_eq!(untrusted, usize::from(entry.layer == Layer::Issuer), "{}", entry.symbol);
    }
}

#[test]
fn vector_write_refusal_clears_the_error_byte_as_stock_does_first() {
    let mut ram = Ram::default();
    ram.words.insert(0x4000_1000, 0x5000);
    ram.words.insert(0x6000, 0x1_0000);
    let (status, records) = run(Guard::WritePagesDma, [0x6000, 0x6100, 2, 0x4100_0000], &mut ram);
    assert_eq!(status, 11);
    assert_eq!(ram.bytes.get(&0x5000), Some(&0));
    assert_eq!(records[1], Event::Refused { site: 0x0391, op: PROGRAM, kind: 0xf, layer: 3, offset: 0x1_0000, length: 2 });
}

fn backup(key: u32, value: u32, mode: u32, lr: u32) -> (i32, Vec<Event>) {
    let mut records = Records::default();
    let mut ram = Ram::default();
    let frame = Frame { args: [key, value, mode, 0], lr, stack: 0 };
    let status = refuse(Guard::BackupWrite, &frame, &mut ram, &mut records);
    assert!(ram.writes.is_empty());
    (status, records.0)
}

#[test]
fn header_and_clock_writes_are_accepted_without_being_performed() {
    // Power-off's header byte and checksum (C1Lens: (0x15, 0x00) and (0x1e, 0x95) from 0x6a6e50),
    // and a clock counter field.
    for (key, value) in [(0x15, 0x00), (0x1e, 0x95), (0x09, 0x80)] {
        let (status, records) = backup(key, value, 0, 0x006a_6e50);
        assert_eq!(status, 0, "{key:#x}");
        assert_eq!(
            records,
            vec![
                Event::Enter { site: 0x0395, target: 0x006a_59b8, lr: 0x006a_6e50 },
                Event::Refused { site: 0x0395, op: PROGRAM, kind: 0xf, layer: 4, offset: key << 8 | value, length: 1 },
            ]
        );
    }
}

#[test]
fn exactly_the_three_admitted_writes_reach_stock() {
    for (key, value, mode, lr) in
        [(0x22, 0x00, 0, 0x0069_d210), (0x05, 0xf0, 0, 0x006a_5c90), (0x07, 0x00, 1, 0x006a_5b34), (0x07, 0x00, 1, 0x0069_d0c0)]
    {
        let (status, records) = backup(key, value, mode, lr);
        assert_eq!(status, ADMIT);
        assert_eq!(records, vec![Event::Admitted { site: 0x0395, target: 0x006a_59b8, lr }]);
    }
    // The same registers with another value, mode or caller are accepted, not performed: the
    // shutdown branch's 0x68 = 0x00 at 0x69d238 and 0x68 = 0x01 at 0x69d268, 0x60 = 0xf1, bit 2 set,
    // the bit-2 clear in mode 0, and from another caller.
    for (key, value, mode, lr) in [
        (0x22, 0x00, 0, 0x0069_d23c),
        (0x22, 0x01, 0, 0x0069_d26c),
        (0x05, 0xf1, 0, 0x006a_5c90),
        (0x07, 0x01, 1, 0x006a_5b34),
        (0x07, 0x00, 0, 0x006a_5b34),
        (0x07, 0x00, 1, 0x006a_5b38),
    ] {
        assert_eq!(backup(key, value, mode, lr).0, 0, "{key:#x} {value:#x} {mode} {lr:#x}");
    }
}

#[test]
fn flash_charger_start_is_refused_with_its_only_return_and_touches_nothing() {
    // `flash_restart_trickle_charge`'s call: the flash descriptor and duty 0x1e.
    let mut ram = Ram::default();
    let (status, records) = run(Guard::FlashStartOutput, [0x4089_ea5c, 0x1e, 0, 0], &mut ram);
    assert_eq!(status, 0);
    assert!(ram.writes.is_empty());
    assert_eq!(
        records,
        vec![
            Event::Enter { site: 0x0396, target: 0x006b_5b40, lr: LR },
            Event::Refused { site: 0x0396, op: CHARGE, kind: 0xf, layer: 5, offset: 0x4089_ea5c, length: 0x1e },
        ]
    );
}

#[test]
fn contaminated_fifo_control_local_stores_the_clean_value_and_is_recorded() {
    // The picker-273 trip: the IRQ entry left r2 = 0xfff84000 in the local's slot, so the local
    // reads 0xfff87311; FIFO_CONTROL's upper half (r3) is kept, the local's replaced by 0x3311.
    let mut ram = Ram::default();
    let (status, records) = run(Guard::FifoControl, [0, 0xfff8_7311, 0xfff8_400c, 0x0012_0000], &mut ram);
    assert_eq!(status as u32, 0x0012_3311);
    assert!(ram.writes.is_empty());
    assert_eq!(records, vec![Event::Masked { site: 0x0397, target: 0x0064_c5e0, local: 0xfff8_7311 }]);
    // Stock's residue with a CPSR in the slot (0x20000053 | 0x3311) is contaminated as well.
    assert_eq!(fifo_control_value(0xabcd_0000), 0xabcd_3311);
}

/// Lens communication's receive buffer holding a `0x7200` from `sender` with `callback` as its
/// first payload word (`0x6bd934`'s descriptor: opcode, sender, queue 98).
fn lens_message(ram: &mut Ram, sender: u8, callback: u32) {
    ram.words.insert(LENS_COM_MESSAGE, 0x6200_7200 | u32::from(sender) << 16);
    ram.words.insert(LENS_COM_CALLBACK, callback);
}

#[test]
fn lens_link_open_is_refused_with_a_null_event_and_records_sender_and_callback() {
    // The machine `0x6b9b8c` calls the action with the event (2) from 0x6b9c2c; the trampoline sees
    // the return 0x6b9c30.
    for (sender, callback) in [(0x63, 0x006c_4a84), (0x07, 0)] {
        let mut ram = Ram::default();
        lens_message(&mut ram, sender, callback);
        let mut records = Records::default();
        let frame = Frame { args: [2, 0, 0, 0], lr: 0x006b_9c30, stack: 0x4000_1000 };
        let status = refuse(Guard::LensLinkOpen, &frame, &mut ram, &mut records);
        assert_eq!(status, LINK_REFUSED_EVENT);
        assert!(ram.writes.is_empty(), "nothing is stored: state words, link gate, callback");
        assert_eq!(
            records.0,
            vec![
                Event::Enter { site: 0x0398, target: 0x006b_8f78, lr: 0x006b_9c30 },
                Event::Refused { site: 0x0398, op: LINK, kind: 0xf, layer: 7, offset: callback, length: u32::from(sender) },
            ]
        );
    }
}
