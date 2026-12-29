#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

//! saclac's peer ports: each request goes to its peer's queue through the kernel with the header
//! its stock sender writes (`xm1_saclac_interface::stock::peers`).

use core::num::NonZeroU8;

use xm1_kernel::{Backend, Header, InterruptContext, MessageQueue, PostError, QueueId, TaskContext};
use xm1_saclac_interface::stock::peers::{self, PeerRoute};
use xm1_saclac_interface::{
    lens_effect, Calc, Calc1, Calc1Request, CalcRequest, CalcSub, CalcSubRequest, Flash, FlashRequest, ImageProcessor, ImageProcessorRequest, ImgDc,
    ImgDcRequest, LensCom, LensComRequest, LensDc, LensDcRequest, LensEffect, Parameters, PeerOperation, Statistics,
    StatisticsRequest,
};

#[cfg(test)]
mod tests;

/// The context a request is posted from.
pub trait Poster {
    /// What 0x723cb8 returns in this context.
    fn running_task(&self) -> Option<NonZeroU8>;
    fn post(&self, queue: MessageQueue, header: Header, payload: &[u8]) -> Result<(), PostError>;
}

impl<B: Backend> Poster for TaskContext<'_, B> {
    fn running_task(&self) -> Option<NonZeroU8> { NonZeroU8::new(self.id().get()) }

    fn post(&self, queue: MessageQueue, header: Header, payload: &[u8]) -> Result<(), PostError> {
        queue.post(self, header, payload)
    }
}

impl<B: Backend> Poster for InterruptContext<'_, B> {
    fn running_task(&self) -> Option<NonZeroU8> { None }

    fn post(&self, queue: MessageQueue, header: Header, payload: &[u8]) -> Result<(), PostError> {
        queue.post(self, header, payload)
    }
}

mod sealed {
    pub trait Sealed {}
}

/// Which requests a port posts, by the effect `lens_effect` gives them (decision Q9).
pub trait LensAccess: sealed::Sealed {
    fn admits(&self, effect: LensEffect) -> bool;
}

/// Posts only requests that cannot reach a lens drive.
#[derive(Clone, Copy, Debug)]
pub struct LensDriveRefused;

/// Posts every request, lens-reaching ones included.
#[derive(Clone, Copy, Debug)]
pub struct EmulatorOnly(());

impl EmulatorOnly {
    /// `marker` is the image's `XM1_REQUIRES_LENS_SAFETY_CONTRACT`, from which the fixed-image
    /// stager marks the image `emulator_only`.
    pub fn new(marker: &'static u32) -> Option<Self> { (*marker == 1).then_some(Self(())) }
}

impl sealed::Sealed for LensDriveRefused {}
impl sealed::Sealed for EmulatorOnly {}

impl LensAccess for LensDriveRefused {
    fn admits(&self, effect: LensEffect) -> bool { !effect.requires_lens_safety_contract() }
}

impl LensAccess for EmulatorOnly {
    fn admits(&self, _: LensEffect) -> bool { true }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerError {
    /// Not posted: the policy refuses the request's lens effect.
    LensSafetyContract(LensEffect),
    /// Not posted: the separate Root image takes no picture (`xm1_saclac_interface::still_sequence`).
    #[cfg(xm1_root_placed)]
    StillSequence,
    /// The kernel refused the post and reported it as 0x72503c does.
    Refused(PostError),
}

pub struct PeerPorts<'c, P, L> {
    poster: &'c P,
    lens: L,
}

impl<'c, P: Poster, L: LensAccess> PeerPorts<'c, P, L> {
    pub fn new(poster: &'c P, lens: L) -> Self { Self { poster, lens } }

    fn post(&self, operation: PeerOperation, parameters: Parameters<'_>) -> Result<(), PeerError> {
        #[cfg(xm1_root_placed)]
        if xm1_saclac_interface::still_sequence(operation) { return Err(PeerError::StillSequence); }
        let effect = lens_effect(operation);
        if !self.lens.admits(effect) {
            #[cfg(xm1_c1)]
            c1::refused(self.poster.running_task(), operation, effect);
            return Err(PeerError::LensSafetyContract(effect));
        }
        let route = peers::route(operation);
        let header = Header {
            operation: peers::operation_code(operation),
            sender: route.sender.byte(self.poster.running_task()),
            destination: route.queue.number(),
        };
        #[cfg(xm1_c1)]
        return c1::posted(self.poster.running_task(), header, self.poster.post(kernel_queue(operation), header, parameters.bytes())).map_err(PeerError::Refused);
        self.poster.post(kernel_queue(operation), header, parameters.bytes()).map_err(PeerError::Refused)
    }
}

/// C1 telemetry of the peer ports; the site table is `replacement/saclac/c1-sites.json`.
#[cfg(xm1_c1)]
pub mod c1 {
    use super::{peers, Header, LensEffect, NonZeroU8, PeerOperation, PostError};

    pub const PEER_POST: u16 = 0x0201;

    pub fn effect_word(effect: LensEffect) -> u32 {
        match effect { LensEffect::NoLensDrive => 0, LensEffect::DirectDrive => 1, LensEffect::DriveThroughImageBridge => 2, LensEffect::Unclassified => 3 }
    }

    fn context(task: Option<NonZeroU8>) -> u8 { task.map_or(0, NonZeroU8::get) }

    /// A refused lens-reaching request: its route and operation code, and the effect.
    pub fn refused(task: Option<NonZeroU8>, operation: PeerOperation, effect: LensEffect) {
        let route = peers::route(operation);
        xm1_trace::peer_refused(PEER_POST, context(task), route.sender.byte(task), route.queue.number(), peers::operation_code(operation), effect_word(effect));
    }

    pub fn posted(task: Option<NonZeroU8>, header: Header, result: Result<(), PostError>) -> Result<(), PostError> {
        xm1_trace::peer_post(PEER_POST, context(task), header.sender, header.destination, header.operation, xm1_kernel::slot_table::c1::post_result(&result));
        result
    }
}

const fn stock_queue(route: PeerRoute) -> MessageQueue {
    match QueueId::new(route.queue.number()) {
        Some(id) => MessageQueue::stock(id),
        None => panic!("peer queue outside the kernel's range"),
    }
}

fn kernel_queue(operation: PeerOperation) -> MessageQueue {
    match operation {
        PeerOperation::LensDc(_) => const { stock_queue(peers::LENS_DC) },
        PeerOperation::ImgDc(_) => const { stock_queue(peers::IMG_DC) },
        PeerOperation::Calc(_) => const { stock_queue(peers::CALC) },
        PeerOperation::Calc1(_) => const { stock_queue(peers::CALC1) },
        PeerOperation::CalcSub(_) => const { stock_queue(peers::CALC_SUB) },
        PeerOperation::Statistics(_) => const { stock_queue(peers::STATISTICS) },
        PeerOperation::Flash(_) => const { stock_queue(peers::FLASH) },
        PeerOperation::LensCom(_) => const { stock_queue(peers::LENS_COM) },
        PeerOperation::ImageProcessor(_) => const { stock_queue(peers::IMAGE_PROCESSOR) },
    }
}

macro_rules! port {
    ($port:ident, $request:ident) => {
        impl<P: Poster, L: LensAccess> $port for PeerPorts<'_, P, L> {
            type Error = PeerError;

            fn request(&mut self, request: $request<'_>) -> Result<(), PeerError> {
                self.post(PeerOperation::$port(request.operation), request.parameters)
            }
        }
    };
}

port!(LensDc, LensDcRequest);
port!(ImgDc, ImgDcRequest);
port!(Calc, CalcRequest);
port!(Calc1, Calc1Request);
port!(CalcSub, CalcSubRequest);
port!(Statistics, StatisticsRequest);
port!(Flash, FlashRequest);
port!(LensCom, LensComRequest);
port!(ImageProcessor, ImageProcessorRequest);

/// The lens-absent tier, compiled only for host tests and the C1 bank twin (`--cfg xm1_c1`) so the
/// base bank stays byte-identical.
#[cfg(any(test, xm1_c1))]
mod lensless {
    use xm1_saclac_interface::LensEffect;
    use xm1_saclac_shared::stock::Machine;

    use super::{sealed, LensAccess};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum LensPresence { Absent, Present, Unknown }

    pub trait LensPresenceSource {
        /// One sample, taken when a lens-reaching post is admitted. Absent requires an established
        /// no-lens observation; anything else returns Present or Unknown. The post happens after
        /// the sample, so no source can hold the answer through it: for C1 that holds only by the
        /// run condition (no lens mounted, body cap on).
        fn presence(&self) -> LensPresence;
    }

    /// Stock's S1-gate lens words, `0x00944580 + 0xbf54` and `+ 0xbf88` (literal `0x00d2529c`, test
    /// at `0x00d25158..0x00d2517c`). The stock application images write them only through
    /// `0x00634b1c` and `0x00634ed8`, with 0 or 1; the gate treats either word nonzero as a lens.
    /// Read, never written.
    pub const LENS_WORDS: [u32; 2] = [0x0095_04d4, 0x0095_0508];

    /// Lens presence from [`LENS_WORDS`] through the machine's reads: Absent only when both read 0,
    /// Present when both hold a value stock writes and one is 1, otherwise Unknown. Zero-sized over
    /// `Guest`.
    #[derive(Clone, Copy, Debug)]
    pub struct StockLensWords<M>(pub M);

    impl<M: Machine> LensPresenceSource for StockLensWords<M> {
        fn presence(&self) -> LensPresence { s1_gate(&self.0) }
    }

    fn s1_gate(machine: &impl Machine) -> LensPresence {
        match LENS_WORDS.map(|address| machine.read_u32(address)) {
            [0, 0] => LensPresence::Absent,
            [0 | 1, 0 | 1] => LensPresence::Present,
            _ => LensPresence::Unknown,
        }
    }

    /// The UI's lens-detect flag: bit `0x38` of stock's flag bitmap at `0x00944580 + 4 * 0x2cce`,
    /// set by notification `0x38` and cleared by `0xb8` (`0x006329c4`/`0x00632a00`, bit index from
    /// the range table at `0x007748dc`).
    pub const LENS_DETECT_FLAG: (u32, u32) = (0x0094_f8bc, 1 << 24);

    /// The lens driver's attach word, `0x0095e1d0 + 4`. In the application images only the retained
    /// lens driver stores it (`0x006c1f00`, `0x006c2460`, `0x006c2868`, `0x006c28c0`, `0x006c2968`,
    /// `0x006c6288`, `0x006c629c`), with 0 or 1.
    pub const LENS_ATTACHED_WORD: u32 = 0x0095_e1d4;

    /// [`StockLensWords`] that also requires stock's own detect state: Absent only when both S1-gate
    /// words, the detect flag and the attach word all read 0; Present when every word holds a value
    /// stock writes and any of them says attached; otherwise Unknown. Closes the windows where the
    /// two words read 0 with a lens detected (each `0x38` message, `+0xbf5c`/`+0xbf7c` set).
    #[derive(Clone, Copy, Debug)]
    pub struct StockLensDetect<M>(pub M);

    impl<M: Machine> LensPresenceSource for StockLensDetect<M> {
        fn presence(&self) -> LensPresence {
            let words = s1_gate(&self.0);
            let flag = self.0.read_u32(LENS_DETECT_FLAG.0) & LENS_DETECT_FLAG.1 != 0;
            match (words, flag, self.0.read_u32(LENS_ATTACHED_WORD)) {
                (LensPresence::Absent, false, 0) => LensPresence::Absent,
                (LensPresence::Unknown, _, _) | (_, _, 2..) => LensPresence::Unknown,
                _ => LensPresence::Present,
            }
        }
    }

    /// The source the C1 bank builds: the two S1-gate words until body evidence admits the detect
    /// state (`--cfg xm1_c1_lens_detect`), as brief §3.8 requires.
    #[cfg(not(xm1_c1_lens_detect))]
    pub type C1LensSource<M> = StockLensWords<M>;
    #[cfg(xm1_c1_lens_detect)]
    pub type C1LensSource<M> = StockLensDetect<M>;

    /// Posts requests that cannot reach a lens drive, and the others only while the source reports
    /// Absent.
    #[derive(Clone, Copy, Debug)]
    pub struct LenslessAccess<S> { source: S }
    impl<S: LensPresenceSource> LenslessAccess<S> {
        /// `marker` is the image's `XM1_LENS_ABSENT_ONLY`, from which the fixed-image stager marks
        /// the image `lens_absent_only`.
        pub fn new(marker: &'static u32, source: S) -> Option<Self> { (*marker == 1).then_some(Self { source }) }
    }

    impl<S: LensPresenceSource> sealed::Sealed for LenslessAccess<S> {}

    impl<S: LensPresenceSource> LensAccess for LenslessAccess<S> {
        fn admits(&self, effect: LensEffect) -> bool {
            !effect.requires_lens_safety_contract() || self.source.presence() == LensPresence::Absent
        }
    }
}

#[cfg(any(test, xm1_c1))]
pub use lensless::{
    C1LensSource, LensPresence, LensPresenceSource, LenslessAccess, StockLensDetect, StockLensWords, LENS_ATTACHED_WORD,
    LENS_DETECT_FLAG, LENS_WORDS,
};
