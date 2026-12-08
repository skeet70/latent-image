use crate::writer::{self, callback, kind, Guest, DEBUG, SETTINGS, WRITER};
use std::cell::Cell;
use std::collections::BTreeMap;

/// Byte-addressed guest memory; unwritten bytes read as zero. Services act on it directly and
/// append to `calls`; frames come from a bump region at `0x3000_0000`.
#[derive(Default)]
struct Sim {
    memory: BTreeMap<u32, u8>,
    calls: Vec<(&'static str, u32, u32, u32)>,
    frames: u32,
    read_count: Cell<u32>,
    last_read: Cell<u32>,
}

impl Sim {
    fn put(&mut self, address: u32, bytes: &[u8]) {
        for (index, byte) in bytes.iter().enumerate() {
            self.memory.insert(address + index as u32, *byte);
        }
    }
    fn bytes(&self, address: u32, length: u32) -> Vec<u8> {
        (0..length).map(|index| self.r8(address + index)).collect()
    }
}

impl Guest for Sim {
    fn r8(&self, address: u32) -> u8 {
        self.read_count.set(self.read_count.get() + 1);
        self.last_read.set(address);
        *self.memory.get(&address).unwrap_or(&0)
    }
    fn r16(&self, address: u32) -> u16 {
        u16::from_le_bytes([self.r8(address), self.r8(address + 1)])
    }
    fn r32(&self, address: u32) -> u32 {
        u32::from_le_bytes([self.r8(address), self.r8(address + 1), self.r8(address + 2), self.r8(address + 3)])
    }
    fn w8(&mut self, address: u32, value: u8) {
        self.calls.push(("write8", address, value as u32, 1));
        self.memory.insert(address, value);
    }
    fn w16(&mut self, address: u32, value: u16) {
        self.put(address, &value.to_le_bytes())
    }
    fn w32(&mut self, address: u32, value: u32) {
        self.put(address, &value.to_le_bytes())
    }
    fn copy_bytes(&mut self, destination: u32, source: u32, length: u32) {
        self.calls.push(("copy_bytes", destination, source, length));
        let bytes = self.bytes(source, length);
        self.put(destination, &bytes);
    }
    fn copy_memory(&mut self, destination: u32, source: u32, length: u32) {
        self.calls.push(("memcpy", destination, source, length));
        let bytes = self.bytes(source, length);
        self.put(destination, &bytes);
    }
    fn copy_string(&mut self, destination: u32, source: u32) {
        let length = self.string_length(source) + 1;
        let bytes = self.bytes(source, length);
        self.put(destination, &bytes);
    }
    fn copy_string_bounded(&mut self, destination: u32, source: u32, length: u32) {
        let text = self.string_length(source).min(length);
        let mut bytes = self.bytes(source, text);
        bytes.resize(length as usize, 0);
        self.put(destination, &bytes);
    }
    fn string_length(&mut self, source: u32) -> u32 {
        (0..).find(|index| self.r8(source + index) == 0).unwrap()
    }
    fn fill(&mut self, destination: u32, value: u32, length: u32) {
        self.calls.push(("memset", destination, value, length));
        self.put(destination, &vec![value as u8; length as usize]);
    }
    fn rule_callback(&mut self, callback: u32, source: u32, slot: u32, _: u32, _: u32, entry: u32) {
        match callback {
            0x011c_ed18 => callback::exif_pointer(self, slot, entry),
            0x011c_ed80 => callback::one(self, entry),
            other => panic!("no callback at {other:#x}"),
        }
        let _ = source;
    }
    fn frame<R>(&mut self, body: impl FnOnce(&mut Self, u32) -> R) -> R {
        let base = 0x3000_0000 + 64 * self.frames;
        self.frames += 1;
        let result = body(self, base);
        self.frames -= 1;
        result
    }
}

fn rule(tag: u16, flags: u16, value_type: u16, limit: u16, callback: u32, offset: u32) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    bytes[0..2].copy_from_slice(&tag.to_le_bytes());
    bytes[2..4].copy_from_slice(&flags.to_le_bytes());
    bytes[4..6].copy_from_slice(&value_type.to_le_bytes());
    bytes[6..8].copy_from_slice(&limit.to_le_bytes());
    bytes[8..12].copy_from_slice(&callback.to_le_bytes());
    bytes[28..32].copy_from_slice(&offset.to_le_bytes());
    bytes
}

const SOURCE: u32 = 0x0050_0000;
const OUTPUT: u32 = 0x0040_0000;
const TYPE_SIZES: [u8; 13] = [1, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 16, 16];

/// A guest with the type-size and mode-mask tables and the Exif table (kind 1) holding `rules`.
fn guest(rules: &[[u8; 32]]) -> Sim {
    let mut sim = Sim::default();
    sim.put(0x011c_2cb8, &TYPE_SIZES);
    sim.put(0x011d_230c, &[1, 0, 2, 0, 4, 0, 8, 0]);
    let table = writer::select_table(kind::EXIF);
    for (index, bytes) in rules.iter().enumerate() {
        sim.put(table + 32 * index as u32, bytes);
    }
    sim
}

#[test]
fn filtered_directory_writes_selected_entries_and_out_of_line_values() {
    let mut sim = guest(&[
        rule(0x829a, 0x3, 5, 1, 0, 0x0),
        rule(0x8827, 0x2, 3, 1, 0, 0x12),
        rule(0x8830, 0x3, 3, 1, 0x011c_ed80, 0),
        rule(0xa433, 0x3, 2, 13, 0, 0x2dc),
    ]);
    sim.put(SOURCE, &[1, 0, 0, 0, 250, 0, 0, 0]);
    sim.put(SOURCE + 0x2dc, b"FUJIFILM\0\0\0\0\0");
    let base = OUTPUT - 8;
    let size = writer::write_filtered_directory(&mut sim, kind::EXIF, SOURCE, OUTPUT, base);
    // Rules 0, 2 and 3 carry mode-0 flag bit 0; rule 1 does not.
    assert_eq!(sim.r16(OUTPUT), 3);
    let entry = |index: u32| OUTPUT + 2 + 12 * index;
    let values = OUTPUT + 2 + 3 * 12 + 4;
    assert_eq!(sim.bytes(entry(0), 8), [0x9a, 0x82, 5, 0, 1, 0, 0, 0]);
    assert_eq!(sim.r32(entry(0) + 8), values - base);
    assert_eq!(sim.bytes(values, 8), [1, 0, 0, 0, 250, 0, 0, 0]);
    assert_eq!(sim.bytes(entry(1), 12), [0x30, 0x88, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(sim.r16(entry(2)), 0xa433);
    assert_eq!(sim.r32(entry(2) + 4), 13);
    assert_eq!(sim.r32(entry(2) + 8), values + 8 - base);
    assert_eq!(sim.bytes(values + 8, 14), b"FUJIFILM\0\0\0\0\0\0");
    assert_eq!(sim.r32(OUTPUT + 2 + 36), 0, "next-IFD word");
    assert_eq!(size, 2 + 36 + 4 + 8 + 14);
    assert_eq!(sim.r32(DEBUG), kind::EXIF);
}

#[test]
fn values_of_four_bytes_or_fewer_stay_in_the_entry_zero_filled() {
    let mut sim = guest(&[rule(0xa300, 0x3, 7, 1, 0, 0x2a8)]);
    sim.put(SOURCE + 0x2a8, &[3, 0xee, 0xee, 0xee]);
    writer::write_filtered_directory(&mut sim, kind::EXIF, SOURCE, OUTPUT, OUTPUT);
    assert_eq!(sim.bytes(OUTPUT + 2 + 8, 4), [3, 0, 0, 0]);
    assert!(sim.calls.contains(&("memset", OUTPUT + 2 + 9, 0, 3)));
}

#[test]
fn selection_follows_the_option_flag_only_when_the_option_is_set() {
    let rules = [rule(0x0001, 0x10, 2, 2, 0, 0x4)];
    let mut sim = guest(&rules);
    writer::write_filtered_directory(&mut sim, kind::EXIF, SOURCE, OUTPUT, OUTPUT);
    assert_eq!(sim.r16(OUTPUT), 0);
    let mut sim = guest(&rules);
    sim.w16(SETTINGS + 12, 1);
    writer::write_filtered_directory(&mut sim, kind::EXIF, SOURCE, OUTPUT, OUTPUT);
    assert_eq!(sim.r16(OUTPUT), 1);
}

#[test]
fn types_the_stock_table_does_not_define_have_size_one() {
    let mut sim = guest(&[]);
    sim.put(0x011c_2cb8 + 13, &[0, 0, 0, 0x5a]);
    assert_eq!(writer::type_size(&sim, 12), 16);
    assert_eq!((sim.read_count.get(), sim.last_read.get()), (1, 0x011c_2cb8 + 12));
    assert_eq!(writer::type_size(&sim, 13), 1);
    assert_eq!(writer::type_size(&sim, 16), 1);
    assert_eq!(writer::type_size(&sim, 0xffff), 1);
    assert_eq!(sim.read_count.get(), 1, "undefined types must not read beyond the table");
}

#[test]
fn saved_directory_preserves_slot_bytes_and_external_span() {
    let state = 0x0060_0000;
    let tiff_base = OUTPUT - 0x80;
    let maker_base = OUTPUT - 0x180;
    let pad = !cfg!(exif_control_saved_values_unpadded);
    for (directory, slots_offset, values_offset, base) in [
        (kind::EXIF, 0x1c4c, 0x1e5c, tiff_base),
        (kind::MAKER, 0x250c, 0x2c44, maker_base),
    ] {
        let mut sim = guest(&[]);
        sim.w32(0x014e_9e50, state);
        sim.w32(WRITER, tiff_base);
        sim.w32(WRITER + 0x1c, maker_base);
        sim.w32(0x011d_24e4, 1);
        sim.w32(0x011d_040c, 2);
        sim.w32(0x011d_2314, 4);
        let table = writer::select_table(directory);
        let slots = state + slots_offset;
        let payload = state + values_offset;
        let inline = [0x12, 0x34, 0x56, 0x78];
        let odd = [0x21, 0x22, 0x23, 0x24, 0x25];
        let following = [0x31, 0x32, 0x33, 0x34, 0x35, 0x36];
        for (index, tag, saved_type, count, offset) in [
            (0, 0x101, 1, 1, 0x20),
            (1, 0x102, 7, 5, 0x30),
            (2, 0x103, 3, 3, 0x40),
        ] {
            let address = table + index * 32;
            sim.put(address, &rule(tag, 0, 1, 1, 0, 0));
            sim.w32(address + 0x18, 1);
            let slot = slots + index * 12;
            sim.w32(slot, count);
            sim.w32(slot + 4, offset);
            sim.w16(slot + 8, saved_type);
        }
        sim.put(payload + 0x20, &inline);
        sim.put(payload + 0x30, &odd);
        sim.put(payload + 0x40, &following);
        sim.put(OUTPUT - 1, &[0xa5; 64]);
        sim.calls.clear();

        let size = writer::write_saved_directory(&mut sim, SOURCE, OUTPUT, directory, 1);
        let entry = |index: u32| OUTPUT + 2 + 12 * index;
        let first_value = OUTPUT + 2 + 3 * 12 + 4;
        let second_value = first_value + 5 + u32::from(pad);
        let end = second_value + 6;
        assert_eq!(sim.r16(OUTPUT), 3);
        assert_eq!(sim.bytes(entry(0), 8), [1, 1, 1, 0, 1, 0, 0, 0]);
        assert_eq!(sim.bytes(entry(0) + 8, 4), inline, "saved inline bytes include the unused part");
        assert_eq!(sim.bytes(entry(1), 8), [2, 1, 7, 0, 5, 0, 0, 0]);
        assert_eq!(sim.r32(entry(1) + 8), first_value - base);
        assert_eq!(sim.bytes(first_value, 5), odd);
        if pad {
            assert_eq!(sim.r8(first_value + 5), 0);
        }
        assert_eq!(sim.bytes(entry(2), 8), [3, 1, 3, 0, 3, 0, 0, 0]);
        assert_eq!(sim.r32(entry(2) + 8), second_value - base);
        assert_eq!(sim.bytes(second_value, 6), following);
        assert_eq!(sim.r32(OUTPUT + 2 + 3 * 12), 0);
        assert_eq!(size, end - OUTPUT);
        assert_eq!(sim.r8(OUTPUT - 1), 0xa5);
        assert_eq!(sim.bytes(end, OUTPUT + 63 - end), vec![0xa5; (OUTPUT + 63 - end) as usize]);

        let copy = sim.calls.iter().position(|call| *call == ("memcpy", first_value, payload + 0x30, 5)).unwrap();
        let publish = sim.calls.iter().position(|call| call.0 == "memcpy" && call.1 == entry(1) && call.3 == 12).unwrap();
        assert!(copy < publish);
        let pad_write = sim.calls.iter().position(|call| *call == ("write8", first_value + 5, 0, 1));
        if pad {
            let pad_write = pad_write.unwrap();
            assert!(copy < pad_write && pad_write < publish);
        } else {
            assert_eq!(pad_write, None);
        }
    }
}

#[test]
fn finish_stores_the_app1_length_big_endian_and_the_thumbnail_length() {
    let mut sim = Sim::default();
    sim.w32(WRITER + 0x2c, OUTPUT + 4);
    sim.w32(WRITER + 0x20, OUTPUT + 0x1f0);
    writer::finish_exif(&mut sim, 0x2a14, 0x1d80);
    assert_eq!(sim.bytes(OUTPUT + 4, 2), [0x2a, 0x10]);
    assert_eq!(sim.r32(OUTPUT + 0x1f0), 0x1d80);
}

#[test]
fn gps_dilution_is_written_only_with_a_measurement() {
    let mut sim = Sim::default();
    assert_eq!(writer::should_write_tag(&sim, kind::GPS, 11, SOURCE), 0);
    sim.w32(SOURCE + 0x6c, 1);
    assert_eq!(writer::should_write_tag(&sim, kind::GPS, 11, SOURCE), 1);
    sim.w32(SOURCE + 0x68, 5);
    sim.w32(SOURCE + 0x6c, 0);
    assert_eq!(writer::should_write_tag(&sim, kind::GPS, 11, SOURCE), 1);
}

#[test]
fn maker_face_tags_need_detection_data() {
    let mut sim = Sim::default();
    assert_eq!(writer::should_write_tag(&sim, kind::MAKER, 0x4282, SOURCE), 0);
    sim.w8(SOURCE + 0x1e8, 1);
    sim.w16(SOURCE + 0x1f0, 1);
    sim.w8(SOURCE + 0x1f2, 1);
    sim.w16(SOURCE + 0x58a, 2);
    sim.w32(SOURCE + 0x1d38, 1);
    assert_eq!(writer::should_write_tag(&sim, kind::MAKER, 0x4282, SOURCE), 1);
}
