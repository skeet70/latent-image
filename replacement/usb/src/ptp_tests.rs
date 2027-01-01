use crate::device::Transaction;
use crate::ptp::*;

struct Fixture {
    space: Option<Space>,
    folders: Vec<[u8; 8]>,
    files: Vec<File>,
}

impl Card for Fixture {
    fn space(&self) -> Option<Space> {
        self.space
    }

    fn folders(&self) -> u16 {
        self.folders.len() as u16
    }

    fn folder(&self, index: FolderIndex) -> Option<[u8; 8]> {
        self.folders.get(usize::from(index.0)).copied()
    }

    fn files(&self) -> u32 {
        self.files.len() as u32
    }

    fn file(&self, index: FileIndex) -> Option<File> {
        self.files.get(index.0 as usize).copied()
    }
}

const TAKEN: Taken = Taken { year: 2026, month: 12, day: 30, hour: 7, minute: 5, second: 9 };

fn file(folder: u16, kind: Kind, name: &[u8; 12], bytes: u64) -> File {
    File { folder: FolderIndex(folder), kind, name: *name, bytes, taken: TAKEN, thumbnail: kind != Kind::Clip }
}

fn card() -> Fixture {
    Fixture {
        space: Some(Space { capacity: 64 << 30, free: 5 << 30 }),
        folders: vec![*b"100_FUJI", *b"101_FUJI"],
        files: vec![
            file(0, Kind::Photo, b"DSCF0001.JPG", 4_881_787),
            file(0, Kind::Raw, b"DSCF0001.RAF", 26_000_000),
            file(1, Kind::Clip, b"DSCF0002.MOV", 0xffff_fff4),
        ],
    }
}

fn command(code: u16, transaction: u32, parameters: &[u32]) -> Vec<u8> {
    let mut bytes = ((12 + 4 * parameters.len()) as u32).to_le_bytes().to_vec();
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(code.to_le_bytes());
    bytes.extend(transaction.to_le_bytes());
    parameters.iter().for_each(|parameter| bytes.extend(parameter.to_le_bytes()));
    bytes
}

struct Bench {
    session: Session,
    card: Fixture,
    camera: Camera,
    to: Vec<u8>,
    transaction: u32,
}

#[derive(Debug, PartialEq)]
struct Answer {
    code: u16,
    values: Vec<u32>,
    data: Vec<u8>,
}

fn halves(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks(2).map(|half| u16::from_le_bytes(half.try_into().unwrap())).collect()
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

impl Bench {
    fn new() -> Self {
        Self { session: Session::new(), card: card(), camera: Camera::Free, to: vec![0; 4096], transaction: 0 }
    }

    fn open() -> Self {
        let mut bench = Self::new();
        assert_eq!(bench.ask(0x1002, &[1]).code, 0x2001);
        bench
    }

    fn packet(&mut self, packet: &[u8]) -> Step {
        self.session.packet(packet, 512, self.camera, Battery::Medium, &self.card, &mut self.to)
    }

    fn finish(&mut self, mut step: Step) -> Answer {
        let mut data = Vec::new();
        loop {
            step = match step {
                Step::Open => self.session.opened(Outcome::Done, &mut self.to),
                Step::Send { bytes } | Step::Close { bytes } => {
                    let container = self.to[..bytes].to_vec();
                    assert_eq!(words(&container[..4]), [bytes as u32]);
                    assert_eq!(words(&container[8..12]), [self.transaction]);
                    let [kind, code] = halves(&container[4..8])[..] else { unreachable!() };
                    let next = self.session.sent(&mut self.to);
                    if kind == 3 {
                        assert_eq!(next, Step::Nothing);
                        return Answer { code, values: words(&container[12..]), data };
                    }
                    assert_eq!(kind, 2);
                    data = container[12..].to_vec();
                    next
                }
                Step::File(part) => {
                    assert_eq!(words(&self.to[..4]), [12 + part.bytes]);
                    data = part.bytes.to_le_bytes().to_vec();
                    self.session.sent(&mut self.to)
                }
                Step::Thumbnail(_) => self.session.thumbnail(Some(100), &mut self.to),
                Step::Nothing | Step::Halt { .. } => panic!("{step:?}"),
            };
        }
    }

    fn ask(&mut self, code: u16, parameters: &[u32]) -> Answer {
        self.transaction += 1;
        let step = self.packet(&command(code, self.transaction, parameters));
        self.finish(step)
    }
}

/// Uploading and formatting are among them.
#[test]
fn every_unlisted_code_is_refused_in_any_state() {
    let states: [fn() -> Bench; 6] = [
        Bench::new,
        Bench::open,
        || Bench { camera: Camera::Occupied, ..Bench::new() },
        || Bench { camera: Camera::Occupied, ..Bench::open() },
        || {
            let mut bench = Bench::open();
            bench.card.space = None;
            bench
        },
        || {
            let mut bench = Bench::open();
            bench.packet(&[0; 5]);
            bench
        },
    ];
    for make in states {
        let mut bench = make();
        for code in 0x1000..=0x9fff {
            if Operation::ALL.iter().any(|&operation| operation as u16 == code) {
                continue;
            }
            for parameters in [&[][..], &[0x0001_0001], &[0xffff_ffff, 0], &[1, 0, 0, 0, 0]] {
                let answer = bench.ask(code, parameters);
                assert_eq!(answer, Answer { code: 0x2005, values: vec![], data: vec![] }, "{code:#x} {parameters:x?}");
            }
        }
    }
}

#[test]
fn data_sent_with_a_refused_command_is_swallowed_whole() {
    for bytes in [12usize, 13, 511, 512, 513, 1024, 5000] {
        for longest in [64, 512] {
            for before_the_answer_has_gone in [true, false] {
                let mut bench = Bench::open();
                bench.transaction += 1;
                let step = bench.packet(&command(0x100d, bench.transaction, &[]));
                if !before_the_answer_has_gone {
                    bench.finish(step);
                }
                let mut data = vec![0x55; bytes];
                data[..4].copy_from_slice(&(bytes as u32).to_le_bytes());
                data[4..8].copy_from_slice(&[2, 0, 0x0d, 0x10]);
                data[8..12].copy_from_slice(&bench.transaction.to_le_bytes());
                for packet in data.chunks(longest) {
                    assert_eq!(bench.session.packet(packet, longest, bench.camera, Battery::Full, &bench.card, &mut bench.to), Step::Nothing);
                }
                if before_the_answer_has_gone {
                    bench.finish(step);
                }
                assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
            }
        }
    }
}

#[test]
fn a_short_packet_ends_the_data_of_a_refused_command() {
    for full_packets in [0, 1, 3] {
        let mut bench = Bench::open();
        bench.transaction += 1;
        let step = bench.packet(&command(0x100d, bench.transaction, &[]));
        bench.finish(step);
        let mut data = vec![0x55; 512 * full_packets + 100];
        data[..4].copy_from_slice(&5000u32.to_le_bytes());
        data[4..8].copy_from_slice(&[2, 0, 0x0d, 0x10]);
        data[8..12].copy_from_slice(&bench.transaction.to_le_bytes());
        for packet in data.chunks(512) {
            assert_eq!(bench.packet(packet), Step::Nothing);
        }
        assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
    }
}

#[test]
fn a_session_opens_once_and_only_when_the_camera_is_free() {
    let mut bench = Bench::new();
    for operation in Operation::ALL {
        let expected = match operation {
            Operation::DeviceInformation => 0x2001,
            Operation::OpenSession => 0x201d,
            _ => 0x2003,
        };
        assert_eq!(bench.ask(operation as u16, &[]).code, expected);
    }
    bench.camera = Camera::Occupied;
    assert_eq!(bench.ask(0x1002, &[7]).code, 0x2019);
    assert!(!bench.session.is_open());
    bench.camera = Camera::Free;
    assert_eq!(bench.ask(0x1002, &[7, 1]).code, 0x2006);
    assert_eq!(bench.ask(0x1002, &[7]).code, 0x2001);
    assert_eq!(bench.ask(0x1002, &[8]).code, 0x201e);
    assert_eq!(bench.ask(0x1003, &[]).code, 0x2001);
    assert!(!bench.session.is_open());

    bench.transaction += 1;
    assert_eq!(bench.packet(&command(0x1002, bench.transaction, &[3])), Step::Open);
    let step = bench.session.opened(Outcome::Busy, &mut bench.to);
    assert_eq!(bench.finish(step).code, 0x2019);
    assert!(!bench.session.is_open());
}

#[test]
fn a_delete_is_refused_as_on_a_write_protected_card() {
    let mut bench = Bench::open();
    for handle in [1, 3, 4, 0x4000_0000, 0x4000_0001, 0xffff_ffff] {
        assert_eq!(bench.ask(0x100b, &[handle]), Answer { code: 0x200e, values: vec![], data: vec![] });
    }
    assert_eq!(bench.ask(0x1006, &[0xffff_ffff]).values, [6]);
}

#[test]
fn the_device_lists_its_operations_and_a_store_that_is_read_only() {
    let data = Bench::new().ask(0x1001, &[]).data;
    let operations = usize::from(data[11]);
    assert_eq!(words(&data[11..15]), [14]);
    assert_eq!(halves(&data[15..15 + 2 * operations]), Operation::ALL.map(|operation| operation as u16));
    let mut bench = Bench::open();
    assert_eq!(halves(&bench.ask(0x1005, &[0x0001_0001]).data[..6]), [4, 3, 1]);
    assert_eq!(bench.ask(0x1005, &[2]).code, 0x2008);
    bench.card.space = None;
    assert_eq!(words(&bench.ask(0x1004, &[]).data), [0]);
    assert_eq!(bench.ask(0x1005, &[0x0001_0001]).code, 0x2013);
    assert_eq!(bench.ask(0x1007, &[0xffff_ffff]).code, 0x2013);
}

#[test]
fn a_computer_finds_every_file_from_the_top() {
    let mut bench = Bench::open();
    let top = words(&bench.ask(0x1007, &[0xffff_ffff, 0, 0xffff_ffff]).data);
    assert_eq!(top.len(), 2);
    let folders = words(&bench.ask(0x1007, &[0x0001_0001, 0, top[1]]).data);
    assert_eq!(folders[0], 2);
    let first = words(&bench.ask(0x1007, &[0x0001_0001, 0, folders[1]]).data);
    let second = words(&bench.ask(0x1007, &[0x0001_0001, 0, folders[2]]).data);
    assert_eq!((first[0], second[0]), (2, 1));
    assert_eq!(bench.ask(0x1006, &[0xffff_ffff]).values, [6]);
    assert_eq!(bench.ask(0x1006, &[0xffff_ffff, 0x3801]).values, [1]);
    assert_eq!(bench.ask(0x1006, &[0xffff_ffff, 0, first[1]]).code, 0x2009);

    let information = bench.ask(0x1008, &[first[1]]).data;
    assert_eq!(words(&information[8..12]), [4_881_787]);
    assert_eq!(words(&information[38..42]), [folders[1]]);
    let text: Vec<u16> = halves(&information[53..53 + 26]);
    assert_eq!(information[52], 13);
    assert_eq!(String::from_utf16(&text[..12]).unwrap(), "DSCF0001.JPG");
    assert_eq!(information[79], 16);
    assert_eq!(String::from_utf16(&halves(&information[80..110])).unwrap(), "20261230T070509");
    let folder = bench.ask(0x1008, &[folders[2]]).data;
    assert_eq!(halves(&folder[4..8]), [0x3001, 1]);
    assert_eq!(words(&folder[38..42]), [top[1]]);

    assert_eq!(bench.ask(0x1009, &[second[1]]).code, 0x200f, "too long for a container");
    bench.card.files[2].bytes = LONGEST_FILE.into();
    assert_eq!(bench.ask(0x1009, &[second[1]]).data, LONGEST_FILE.to_le_bytes());
}

#[test]
fn a_part_of_a_file_never_goes_past_its_end() {
    let mut bench = Bench::open();
    let part = |bench: &mut Bench, from, bytes| {
        bench.transaction += 1;
        let step = bench.packet(&command(0x101b, bench.transaction, &[1, from, bytes]));
        let answer = bench.finish(step);
        (step, answer)
    };
    let size = 4_881_787;
    for (from, bytes, expected) in [(0, 10, 10), (5, size, size - 5), (size, 10, 0), (100, 0xffff_ffff, size - 100)] {
        let (step, answer) = part(&mut bench, from, bytes);
        assert_eq!(step, Step::File(Part { file: FileIndex(0), from, bytes: expected }));
        assert_eq!(answer.values, [expected]);
    }
    assert_eq!(part(&mut bench, size + 1, 1).1.code, 0x201d);
}

#[test]
fn thumbnails_come_from_photos() {
    let mut bench = Bench::open();
    assert_eq!(bench.ask(0x100a, &[1]).data.len(), 100);
    assert_eq!(bench.ask(0x100a, &[3]).code, 0x2010);
    assert_eq!(bench.ask(0x100a, &[0x4000_0000]).code, 0x2010);
    assert_eq!(bench.ask(0x100a, &[4]).code, 0x2009);
    bench.transaction += 1;
    assert_eq!(bench.packet(&command(0x100a, bench.transaction, &[2])), Step::Thumbnail(FileIndex(1)));
    let step = bench.session.thumbnail(None, &mut bench.to);
    assert_eq!(bench.finish(step).code, 0x2010);
}

#[test]
fn the_battery_is_the_only_property() {
    let mut bench = Bench::open();
    assert_eq!(bench.ask(0x1015, &[0x5001]).data, [2]);
    assert_eq!(bench.ask(0x1014, &[0x5001]).data, [1, 0x50, 2, 0, 0, 3, 2, 1, 0, 3, 1]);
    assert_eq!(bench.ask(0x1015, &[0xd303]).code, 0x200a);
}

#[test]
fn a_list_too_long_for_the_buffer_is_an_error() {
    let mut bench = Bench::open();
    bench.card.files = vec![bench.card.files[0]; 2000];
    assert_eq!(bench.ask(0x1007, &[0xffff_ffff]).code, 0x2002);
    bench.to = vec![0; 9000];
    assert_eq!(bench.ask(0x1007, &[0xffff_ffff]).data.len(), 4 + 4 * 2003);
}

#[test]
fn a_bad_packet_halts_and_the_third_in_a_row_ends_the_session() {
    for bytes in 0..=600usize {
        for fill in [0, 1, 0xff] {
            let mut bench = Bench::open();
            let mut packet = vec![fill; bytes];
            if bytes >= 12 {
                packet[..4].copy_from_slice(&(bytes as u32 + 1).to_le_bytes());
                packet[4..6].copy_from_slice(&[1, 0]);
            }
            for over in [false, false, true] {
                assert_eq!(bench.packet(&packet), Step::Halt { session_over: over }, "{bytes}");
            }
            assert!(!bench.session.is_open());
            assert_eq!(bench.ask(0x1002, &[1]).code, 0x2001);
        }
    }
    for (declared, parameters) in [(12u32, 1), (16, 2), (32, 6)] {
        let mut packet = command(0x1004, 9, &vec![0; parameters]);
        packet[..4].copy_from_slice(&declared.to_le_bytes());
        assert_eq!(Bench::open().packet(&packet), Step::Halt { session_over: false }, "{declared}");
    }
    let mut bench = Bench::open();
    for _ in 0..5 {
        assert_eq!(bench.packet(&[0; 3]), Step::Halt { session_over: false });
        assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
    }
}

#[test]
fn a_command_before_the_last_answer_has_gone_halts() {
    let mut bench = Bench::open();
    bench.packet(&command(0x1009, 9, &[1]));
    assert_eq!(bench.packet(&command(0x1004, 10, &[])), Step::Halt { session_over: false });
    assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
}

#[test]
fn a_program_that_starts_while_an_old_answer_waits_gets_a_new_session() {
    for left_behind in [command(0x1004, 9, &[]), command(0x1009, 9, &[1]), command(0x100a, 9, &[1]), command(0x1003, 9, &[])] {
        let mut bench = Bench::open();
        bench.packet(&left_behind);
        bench.transaction = 0;
        assert_eq!(bench.ask(0x1002, &[2]).code, 0x2001);
        assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
    }
}

#[test]
fn a_cancel_keeps_the_session_and_a_reset_ends_it() {
    let mut bench = Bench::open();
    bench.packet(&command(0x1009, 9, &[1]));
    assert!(!bench.session.broken_off(Some(Transaction(8))));
    assert_ne!(bench.session.sent(&mut bench.to), Step::Nothing);
    assert!(bench.session.broken_off(Some(Transaction(9))));
    assert_eq!(bench.session.sent(&mut bench.to), Step::Nothing);
    assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
    bench.session.broken_off(None);
    assert!(!bench.session.is_open());
}

#[test]
fn a_card_that_fails_in_a_file_halts_and_the_session_goes_on() {
    let mut bench = Bench::open();
    bench.packet(&command(0x1009, 9, &[1]));
    assert_eq!(bench.session.failed(), Step::Halt { session_over: false });
    assert_eq!(bench.ask(0x1004, &[]).code, 0x2001);
}

#[test]
fn pieces_cover_a_file_once_and_end_with_an_empty_packet_when_full() {
    const BUFFER: u32 = 4096;
    for packet in [64, 512] {
        for bytes in (0..=1100).chain([4595, 4596, 4597, 8692, 100_000]) {
            let all: Vec<Piece> = pieces(Part { file: FileIndex(0), from: 7, bytes }, BUFFER, packet).collect();
            let mut next = 7;
            for (number, piece) in all.iter().enumerate() {
                assert_eq!((piece.from, piece.head), (next, number == 0));
                next += piece.bytes;
                let last = number + 1 == all.len();
                let sent = piece.bytes as usize + if piece.head { 12 } else { 0 };
                assert!(last || sent % 512 == 0);
                assert_eq!(piece.empty_packet, last && (bytes as usize + 12) % packet == 0, "{bytes}");
            }
            assert_eq!(next, 7 + bytes);
        }
    }
}
