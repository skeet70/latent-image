use fujimod_xm1::ff80::Transfer;
use fujimod_xm1::native_sd_application::{FIXED_PROBE_ADDRESS as ADDRESS, FIXED_PROBE_BYTES as BYTES};
const HEADER_BYTES: usize = 36;
const REPLY_BYTES: usize = HEADER_BYTES + BYTES;

#[derive(Clone, Copy)]
enum Control { Open, Send, Receive, Close }

#[derive(Clone, Copy)]
enum Frame { Identity, Config, Block }

#[derive(Clone, Copy)]
enum Incoming { Open, Identity, Config, Block, Close }

#[derive(Clone, Copy)]
enum TransferStep { Control(Control, u16), Out(Frame), In(Incoming) }

use TransferStep::{Control as Setup, In, Out};
const STEPS: [TransferStep; 16] = [
    Setup(Control::Open, 8), In(Incoming::Open),
    Setup(Control::Send, 32), Out(Frame::Identity), Setup(Control::Receive, 128), In(Incoming::Identity),
    Setup(Control::Send, 36), Out(Frame::Config), Setup(Control::Receive, 292), In(Incoming::Config),
    Setup(Control::Send, 36), Out(Frame::Block), Setup(Control::Receive, REPLY_BYTES as u16), In(Incoming::Block),
    Setup(Control::Close, 2), In(Incoming::Close),
];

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
            Self::Block => [0x0020_0001, 0, 0, 0, 2, 0, 0, ADDRESS, BYTES as u32],
        };
        hex_matches(text, self.length(), words.into_iter().flat_map(u32::to_le_bytes))
    }

    fn length(self) -> usize {
        match self { Self::Identity => 32, Self::Config | Self::Block => HEADER_BYTES }
    }
}

impl Incoming {
    fn length(self) -> usize {
        match self { Self::Open => 8, Self::Identity => 128, Self::Config => 292, Self::Block => REPLY_BYTES, Self::Close => 2 }
    }
}

#[derive(Clone, Copy)]
struct SessionId([u8; 2]);

pub(super) struct Protocol<'a> {
    step: usize,
    sid: Option<SessionId>,
    detached: &'a [u8; BYTES],
}

impl<'a> Protocol<'a> {
    pub(super) fn new(detached: &'a [u8; BYTES]) -> Self {
        Self { step: 0, sid: None, detached }
    }

    fn step(&self) -> Result<TransferStep, String> {
        STEPS.get(self.step).copied().ok_or_else(|| "fixed probe has already closed its one vendor exchange".into())
    }

    pub(super) fn admit(&self, request: &Transfer) -> Result<(), String> {
        let matches = match (self.step()?, request) {
            (Setup(control, length), Transfer::Control { bytes }) => {
                let (op, [hi, lo]) = match control {
                    Control::Open => (0xc0, [0, 0]),
                    control => {
                        let SessionId(sid) = self.sid.ok_or("fixed probe lacks the returned session ID")?;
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
        if matches { Ok(()) } else { Err(format!("fixed probe vendor request differs at transfer {}", self.step + 1)) }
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
                Incoming::Block => words(&payload[..HEADER_BYTES], [0x0020_0001, 0, 0, 0, 2, 0, 0, ADDRESS, BYTES as u32])
                    && &payload[HEADER_BYTES..] == self.detached,
                Incoming::Close => true,
            },
            In(_) => false,
        };
        if !valid { return Err(format!("fixed probe vendor reply differs at transfer {}", self.step + 1)); }
        self.step += 1;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<(), String> {
        if self.step == STEPS.len() { Ok(()) } else { Err("fixed probe finished before the single vendor exchange closed".into()) }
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
        let mut probe = Protocol::new(&DETACHED);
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
}
