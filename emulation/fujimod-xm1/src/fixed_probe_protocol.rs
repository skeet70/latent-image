use fujimod_xm1::ff80::Transfer;
use fujimod_xm1::native_sd_application::{FIXED_PROBE_ADDRESS as ADDRESS, FIXED_PROBE_BYTES as BYTES};
use fujimod_xm1::startup_dispatch_transcript::{WINDOWS, Wire};

const HEADER_BYTES: usize = 36;
const READ_TRANSFERS: usize = 4;

#[derive(Clone, Copy)]
enum Control { Open, Send, Receive, Close }

#[derive(Clone, Copy)]
enum Frame { Identity, Config, Block(ReadWindow) }

#[derive(Clone, Copy)]
enum Incoming { Open, Identity, Config, Block(ReadWindow), Close }

#[derive(Clone, Copy)]
enum TransferStep { Control(Control, u16), Out(Frame), In(Incoming) }

use TransferStep::{Control as Setup, In, Out};
const PREFIX: [TransferStep; 10] = [
    Setup(Control::Open, 8), In(Incoming::Open),
    Setup(Control::Send, 32), Out(Frame::Identity), Setup(Control::Receive, 128), In(Incoming::Identity),
    Setup(Control::Send, 36), Out(Frame::Config), Setup(Control::Receive, 292), In(Incoming::Config),
];
const CLOSE: [TransferStep; 2] = [
    Setup(Control::Close, 2), In(Incoming::Close),
];

#[derive(Clone, Copy)]
struct ReadWindow { address: u32, bytes: usize }

impl ReadWindow {
    fn header(self) -> [u32; 9] {
        [0x0020_0001, 0, 0, 0, 2, 0, 0, self.address, self.bytes as u32]
    }
}

fn words<const N: usize>(bytes: &[u8], expected: [u32; N]) -> bool {
    bytes.len() == 4 * N && bytes.chunks_exact(4).zip(expected).all(|(actual, word)| actual == word.to_le_bytes())
}

fn hex_matches(text: &str, length: usize, expected: impl IntoIterator<Item = u8>) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    text.len() == 2 * length && text.as_bytes().chunks_exact(2).zip(expected)
        .all(|(hex, byte)| hex == [DIGITS[usize::from(byte >> 4)], DIGITS[usize::from(byte & 15)]])
}

impl Frame {
    fn matches(self, text: &str) -> bool {
        let words: [u32; 9] = match self {
            Self::Identity => [0x0015_0000, 0, 0, 0, 4, 0, 0, 0, 0],
            Self::Config => [0x001a_0002, 0, 0, 0, 2, 1, 0, 0, 256],
            Self::Block(window) => window.header(),
        };
        hex_matches(text, self.length(), words.into_iter().flat_map(u32::to_le_bytes))
    }

    fn length(self) -> usize {
        match self { Self::Identity => 32, Self::Config | Self::Block(_) => HEADER_BYTES }
    }
}

impl Incoming {
    fn length(self) -> usize {
        match self {
            Self::Open => 8,
            Self::Identity => 128,
            Self::Config => 292,
            Self::Block(window) => HEADER_BYTES + window.bytes,
            Self::Close => 2,
        }
    }
}

#[derive(Clone, Copy)]
struct SessionId([u8; 2]);

enum Exchange<'a> {
    FixedProbe(&'a [u8; BYTES]),
    StartupDispatch(&'a Wire),
}

impl Exchange<'_> {
    fn name(&self) -> &'static str {
        match self { Self::FixedProbe(_) => "fixed probe", Self::StartupDispatch(_) => "startup dispatch" }
    }

    fn windows(&self) -> &'static [(u32, usize)] {
        match self { Self::FixedProbe(_) => &[(ADDRESS, BYTES)], Self::StartupDispatch(_) => &WINDOWS }
    }

    fn detached(&self) -> &[u8] {
        match self { Self::FixedProbe(block) => *block, Self::StartupDispatch(wire) => *wire }
    }
}

pub(super) struct Protocol<'a> {
    step: usize,
    sid: Option<SessionId>,
    exchange: Exchange<'a>,
    detached_cursor: usize,
}

impl<'a> Protocol<'a> {
    pub(super) fn new(detached: &'a [u8; BYTES]) -> Self {
        Self { step: 0, sid: None, exchange: Exchange::FixedProbe(detached), detached_cursor: 0 }
    }

    pub(super) fn startup_dispatch(detached: &'a Wire) -> Self {
        Self { step: 0, sid: None, exchange: Exchange::StartupDispatch(detached), detached_cursor: 0 }
    }

    fn step(&self) -> Result<TransferStep, String> {
        if let Some(step) = PREFIX.get(self.step) { return Ok(*step); }
        let read_step = self.step - PREFIX.len();
        let windows = self.exchange.windows();
        if let Some(&(address, bytes)) = windows.get(read_step / READ_TRANSFERS) {
            let window = ReadWindow { address, bytes };
            let reply = Incoming::Block(window);
            return Ok(match read_step % READ_TRANSFERS {
                0 => Setup(Control::Send, HEADER_BYTES as u16),
                1 => Out(Frame::Block(window)),
                2 => Setup(Control::Receive, reply.length() as u16),
                _ => In(reply),
            });
        }
        CLOSE.get(read_step - READ_TRANSFERS * windows.len()).copied()
            .ok_or_else(|| format!("{} has already closed its one vendor exchange", self.exchange.name()))
    }

    pub(super) fn admit(&self, request: &Transfer) -> Result<(), String> {
        let matches = match (self.step()?, request) {
            (Setup(control, length), Transfer::Control { bytes }) => {
                let (op, [hi, lo]) = match control {
                    Control::Open => (0xc0, [0, 0]),
                    control => {
                        let SessionId(sid) = self.sid.ok_or_else(|| format!("{} lacks the returned session ID", self.exchange.name()))?;
                        (match control {
                            Control::Send => 0xd0, Control::Receive => 0xd1, Control::Close => 0xc4, Control::Open => unreachable!(),
                        }, sid)
                    }
                };
                let [length_hi, length_lo] = length.to_be_bytes();
                hex_matches(bytes, 12, [op, 0, 0, 0, 0, 0, 0, 0, length_hi, length_lo, hi, lo])
            }
            (Out(frame), Transfer::BulkOut { endpoint: 2, bytes }) => frame.matches(bytes),
            (In(reply), Transfer::BulkIn { endpoint: 0x81, count }) => *count == reply.length(),
            _ => false,
        };
        if matches { Ok(()) } else { Err(format!("{} vendor request differs at transfer {}", self.exchange.name(), self.step + 1)) }
    }

    pub(super) fn observe(&mut self, count: usize, payload: &[u8]) -> Result<(), String> {
        let valid = match self.step()? {
            Setup(..) => count == 12 && payload.is_empty(),
            Out(frame) => count == frame.length() && payload.is_empty(),
            In(reply) if count == reply.length() && count == payload.len() => match reply {
                Incoming::Open if payload[2..] == [0, 0, 0, 0, 1, 0] => {
                    self.sid = Some(SessionId([payload[1], payload[0]]));
                    true
                }
                Incoming::Open => false,
                Incoming::Identity => words(&payload[..16], [0x0015_0000, 0, 0, 0])
                    && payload[16..26] == *b"X\0-\0M\x001\0\0\0",
                Incoming::Config => words(&payload[..HEADER_BYTES], [0x001a_0002, 0, 0, 0, 2, 1, 0, 0, 256])
                    && payload[HEADER_BYTES + 0xf7] != 0,
                Incoming::Block(window) => {
                    let end = self.detached_cursor + window.bytes;
                    let matches = words(&payload[..HEADER_BYTES], window.header())
                        && self.exchange.detached().get(self.detached_cursor..end) == Some(&payload[HEADER_BYTES..]);
                    if matches { self.detached_cursor = end; }
                    matches
                }
                Incoming::Close => true,
            },
            In(_) => false,
        };
        if !valid { return Err(format!("{} vendor reply differs at transfer {}", self.exchange.name(), self.step + 1)); }
        self.step += 1;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<(), String> {
        let transfers = PREFIX.len() + READ_TRANSFERS * self.exchange.windows().len() + CLOSE.len();
        if self.step == transfers && self.detached_cursor == self.exchange.detached().len() {
            Ok(())
        } else {
            Err(format!("{} finished before the single vendor exchange closed", self.exchange.name()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DETACHED: [u8; 144] = [0x5a; 144];

    fn control(bytes: &str) -> Transfer { Transfer::Control { bytes: bytes.into() } }
    fn out(bytes: &str) -> Transfer { Transfer::BulkOut { endpoint: 2, bytes: bytes.into() } }
    fn input(count: usize) -> Transfer { Transfer::BulkIn { endpoint: 0x81, count } }

    fn exchanges() -> [(Transfer, usize, Vec<u8>); 16] {
        let mut identity = vec![0; 128];
        identity[..26].copy_from_slice(&[0,0,21,0, 0,0,0,0, 0,0,0,0, 0,0,0,0, 88,0,45,0,77,0,49,0,0,0]);
        let mut configuration = vec![0; 292];
        configuration[..36].copy_from_slice(&[2,0,26,0, 0,0,0,0, 0,0,0,0, 0,0,0,0, 2,0,0,0, 1,0,0,0, 0,0,0,0, 0,0,0,0, 0,1,0,0]);
        configuration[283] = 1;
        let mut reply = vec![1,0,32,0, 0,0,0,0, 0,0,0,0, 0,0,0,0, 2,0,0,0, 0,0,0,0, 0,0,0,0, 0,164,172,0, 144,0,0,0];
        reply.extend_from_slice(&DETACHED);
        [
            (control("c00000000000000000080000"),12,vec![]), (input(8),8,vec![0x61,0x2b,0,0,0,0,1,0]),
            (control("d00000000000000000202b61"),12,vec![]), (out("0000150000000000000000000000000004000000000000000000000000000000"),32,vec![]),
            (control("d10000000000000000802b61"),12,vec![]), (input(128),128,identity),
            (control("d00000000000000000242b61"),12,vec![]), (out("02001a000000000000000000000000000200000001000000000000000000000000010000"),36,vec![]),
            (control("d10000000000000001242b61"),12,vec![]), (input(292),292,configuration),
            (control("d00000000000000000242b61"),12,vec![]), (out("0100200000000000000000000000000002000000000000000000000000a4ac0090000000"),36,vec![]),
            (control("d10000000000000000b42b61"),12,vec![]), (input(180),180,reply),
            (control("c40000000000000000022b61"),12,vec![]), (input(2),2,vec![0x9c,0x27]),
        ]
    }

    fn replay(steps: impl IntoIterator<Item = (Transfer, usize, Vec<u8>)>) -> Result<Protocol<'static>, String> {
        drive(Protocol::new(&DETACHED), steps)
    }

    fn drive<'a>(mut probe: Protocol<'a>, steps: impl IntoIterator<Item = (Transfer, usize, Vec<u8>)>) -> Result<Protocol<'a>, String> {
        for (request, count, reply) in steps {
            probe.admit(&request)?;
            probe.observe(count, &reply)?;
        }
        Ok(probe)
    }

    #[test]
    fn one_exact_read_and_close_admit_finish_but_not_a_second_exchange() {
        let probe = replay(exchanges()).unwrap();
        assert!(probe.admit(&control("c00000000000000000080000")).is_err());
        assert!(probe.finish().is_ok());
        assert!(replay(exchanges().into_iter().take(15)).unwrap().finish().is_err());
    }

    #[test]
    fn wrong_endpoint_sequence_session_and_window_are_refused() {
        for (index, request) in [
            (0, input(8)),
            (0, control("d00000000000000000080000")),
            (2, control("d0000000000000000020612b")),
            (11, out("0100200000000000000000000000000002000000000000000000000004a4ac0090000000")),
            (11, out("0100200000000000000000000000000002000000000000000000000000a4ac0080000000")),
            (13, Transfer::BulkIn { endpoint: 0x82, count: 180 }),
        ] {
            let mut steps = exchanges();
            steps[index].0 = request;
            assert!(replay(steps).is_err());
        }
    }

    #[test]
    fn short_wrong_status_wrong_echo_and_torn_or_substituted_blocks_do_not_admit_finish() {
        for (index, offset) in [(1, 6), (5, 16), (9, 283), (13, 4), (13, 28), (13, 36), (13, 179)] {
            let mut steps = exchanges();
            steps[index].2[offset] ^= 1;
            assert!(replay(steps).is_err());
        }
        let mut steps = exchanges();
        steps[13].1 -= 1;
        steps[13].2.pop();
        assert!(replay(steps).is_err());
        let mut steps = exchanges();
        steps[13].2[36..].fill(0xa5);
        assert!(replay(steps).is_err());
    }

    const DISPATCH_DETACHED: Wire = {
        let mut wire = [0; 928];
        let mut i = 0;
        while i < wire.len() {
            wire[i] = (i ^ (i >> 8)) as u8;
            i += 1;
        }
        wire
    };

    fn dispatch_exchanges() -> Vec<(Transfer, usize, Vec<u8>)> {
        let [prefix @ .., _, _, _, _, close_setup, close] = exchanges();
        let mut steps = Vec::from(prefix);
        for (address, range) in [
            (0x40ac_a920_u32, 0..32),
            (0x40ac_a940, 32..256),
            (0x40ac_aa20, 256..480),
            (0x40ac_ab00, 480..640),
            (0x40ac_aba0, 640..864),
            (0x40ac_ac80, 864..928),
        ] {
            let data = &DISPATCH_DETACHED[range];
            let mut reply = vec![1,0,32,0, 0,0,0,0, 0,0,0,0, 0,0,0,0, 2,0,0,0, 0,0,0,0, 0,0,0,0];
            reply.extend_from_slice(&address.to_le_bytes());
            reply.extend_from_slice(&(data.len() as u32).to_le_bytes());
            let request: String = reply.iter().map(|byte| format!("{byte:02x}")).collect();
            reply.extend_from_slice(data);
            let count = reply.len();
            steps.extend([
                (control("d00000000000000000242b61"), 12, vec![]),
                (out(&request), 36, vec![]),
                (control(&format!("d100000000000000{count:04x}2b61")), 12, vec![]),
                (input(count), count, reply),
            ]);
        }
        steps.extend([close_setup, close]);
        steps
    }

    fn replay_dispatch(steps: impl IntoIterator<Item = (Transfer, usize, Vec<u8>)>) -> Result<Protocol<'static>, String> {
        drive(Protocol::startup_dispatch(&DISPATCH_DETACHED), steps)
    }

    #[test]
    fn dispatch_requires_all_36_transfers_and_explicit_finish() {
        let protocol = replay_dispatch(dispatch_exchanges()).unwrap();
        assert!(protocol.admit(&control("d00000000000000000242b61")).is_err());
        assert!(protocol.finish().is_ok());
        assert!(replay_dispatch(dispatch_exchanges().into_iter().take(35)).unwrap().finish().is_err());
    }

    #[test]
    fn dispatch_refuses_old_probe_aliases_and_wrong_operations() {
        assert!(replay_dispatch(exchanges()).is_err());
        for (index, request) in [
            (2, control("d0000000000000000020612b")),
            (11, out("0100200000000000000000000000000002000000000000000000000020a9ac0020000000")),
            (11, out("0100200000000000000000000000000001000000000000000000000020a9ac4020000000")),
            (11, out("0200200000000000000000000000000002000000000000000000000020a9ac4020000000")),
            (34, control("d00000000000000000242b61")),
        ] {
            let mut steps = dispatch_exchanges();
            steps[index].0 = request;
            assert!(replay_dispatch(steps).is_err());
        }
    }

    #[test]
    fn dispatch_refuses_missing_extra_and_reordered_windows() {
        let mut missing = dispatch_exchanges();
        missing.drain(30..34);
        assert!(replay_dispatch(missing).is_err());

        let mut extra = dispatch_exchanges();
        extra.splice(34..34, dispatch_exchanges().into_iter().skip(30).take(4));
        assert!(replay_dispatch(extra).is_err());

        let mut reordered = dispatch_exchanges();
        reordered[14..22].rotate_left(4);
        assert!(replay_dispatch(reordered).is_err());
    }

    #[test]
    fn dispatch_refuses_wrong_preamble_echo_and_detached_snapshot_bytes() {
        for (index, offset) in [(1, 0), (1, 6), (5, 16), (5, 24), (9, 283), (13, 28), (13, 32), (13, 36), (33, 99)] {
            let mut steps = dispatch_exchanges();
            steps[index].2[offset] ^= 1;
            assert!(replay_dispatch(steps).is_err());
        }

        let mut steps = dispatch_exchanges();
        steps[21].2[36..].copy_from_slice(&DISPATCH_DETACHED[32..256]);
        assert!(replay_dispatch(steps).is_err());
    }

    #[test]
    fn dispatch_uses_the_sid_from_the_open_reply_for_all_later_controls() {
        let mut steps = dispatch_exchanges();
        steps[1].2[..2].copy_from_slice(&[0xe9, 0x3c]);
        for (request, _, _) in &mut steps[2..] {
            if let Transfer::Control { bytes } = request {
                bytes.replace_range(20..24, "3ce9");
            }
        }
        assert!(replay_dispatch(steps).unwrap().finish().is_ok());

        let mut steps = dispatch_exchanges();
        steps[34].0 = control("c4000000000000000002612b");
        assert!(replay_dispatch(steps).is_err());
    }
}
