#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

//! saclac's peer ports: each request goes to its peer's queue through the kernel with the header
//! its stock sender writes (`xm1_saclac_interface::stock::peers`).

use core::num::NonZeroU8;

use xm1_kernel::{Backend, Header, InterruptContext, MessageQueue, PostError, QueueId, TaskContext};
use xm1_saclac_interface::stock::peers::{self, PeerRoute};
use xm1_saclac_interface::{
    lens_effect, still_sequence, Calc, Calc1, Calc1Request, CalcRequest, CalcSub, CalcSubRequest, Flash, FlashRequest, ImageProcessor,
    ImageProcessorRequest, ImgDc, ImgDcOperation, ImgDcRequest, LensCom, LensComRequest, LensDc, LensDcRequest, LensEffect, Parameters, PeerOperation, Statistics,
    StatisticsRequest,
};

pub mod shot;
#[cfg(test)]
mod tests;

/// The context a request is posted from.
pub trait Poster {
    /// What 0x723cb8 returns in this context.
    fn running_task(&self) -> Option<NonZeroU8>;
    fn post(&self, queue: MessageQueue, header: Header, payload: &[u8]) -> Result<(), PostError>;
    fn header(&self, operation: PeerOperation) -> Header {
        let route = peers::route(operation);
        Header { operation: peers::operation_code(operation), sender: route.sender.byte(self.running_task()), destination: route.queue.number() }
    }
    /// The separate Root image sends a still only through a poster that holds the shot's state.
    fn send_image(&self, operation: ImgDcOperation, _payload: &[u8], post: impl FnOnce() -> Result<(), PostError>) -> Result<(), PeerError> {
        if cfg!(xm1_root_placed) && still_sequence(PeerOperation::ImgDc(operation)) {
            return Err(PeerError::Shot(shot::ShotRefusal::NotMeasured));
        }
        post().map_err(PeerError::Refused)
    }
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
    fn admits(&self, operation: PeerOperation, effect: LensEffect) -> bool;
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
    fn admits(&self, _: PeerOperation, effect: LensEffect) -> bool { !effect.requires_lens_safety_contract() }
}

impl LensAccess for EmulatorOnly {
    fn admits(&self, _: PeerOperation, _: LensEffect) -> bool { true }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerError {
    /// Not posted: the policy refuses the request's lens effect.
    LensSafetyContract(LensEffect),
    /// Not posted: `shot::send` refuses it.
    Shot(shot::ShotRefusal),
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
        let effect = lens_effect(operation);
        if !self.lens.admits(operation, effect) {
            #[cfg(xm1_c1)]
            c1::refused(self.poster.running_task(), operation, effect);
            return Err(PeerError::LensSafetyContract(effect));
        }
        let header = self.poster.header(operation);
        let post = || {
            let result = self.poster.post(kernel_queue(operation), header, parameters.bytes());
            #[cfg(xm1_c1)]
            let result = c1::posted(self.poster.running_task(), header, result);
            result
        };
        match operation {
            PeerOperation::ImgDc(image) => self.poster.send_image(image, parameters.bytes(), post),
            _ => post().map_err(PeerError::Refused),
        }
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
    use xm1_saclac_interface::{af_s_without_photo, LensEffect, PeerOperation};
    use xm1_saclac_shared::lens_entries::{self, AttachedLens, LensPresence, LENS_ATTACHED_WORD, LENS_DETECT_FLAG};
    use xm1_saclac_shared::stock::Machine;

    use super::{sealed, LensAccess};

    pub trait LensPresenceSource {
        /// One sample, taken when a lens-reaching post is admitted. Absent requires an established
        /// no-lens observation; anything else returns Present or Unknown. The post happens after
        /// the sample, so no source can hold the answer through it: for C1 that holds only by the
        /// run condition (no lens mounted, body cap on).
        fn presence(&self) -> LensPresence;
    }

    /// Lens presence from [`LENS_WORDS`] through the machine's reads: Absent only when both read 0,
    /// Present when both hold a value stock writes and one is 1, otherwise Unknown. Zero-sized over
    /// `Guest`.
    #[derive(Clone, Copy, Debug)]
    pub struct StockLensWords<M>(pub M);

    impl<M: Machine> LensPresenceSource for StockLensWords<M> {
        fn presence(&self) -> LensPresence { s1_gate(&self.0) }
    }

    fn s1_gate(machine: &impl Machine) -> LensPresence { lens_entries::s1_gate(machine) }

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

    /// Posts requests that cannot reach a lens drive, the others while the source reports Absent, and with `WITHOUT_PHOTO` what
    /// `AttachedLens::WithoutPhoto` names.
    #[derive(Clone, Copy, Debug)]
    pub struct LenslessAccess<S, const WITHOUT_PHOTO: bool> { source: S }
    impl<S: LensPresenceSource, const WITHOUT_PHOTO: bool> LenslessAccess<S, WITHOUT_PHOTO> {
        const ATTACHED: AttachedLens = if WITHOUT_PHOTO { AttachedLens::WithoutPhoto } else { AttachedLens::Refused };

        /// `marker` is the image's word for the policy, `XM1_LENS_ABSENT_ONLY` or `XM1_LENS_BY_LAYER`, by which the stage
        /// tells them apart.
        pub fn new(marker: &'static u32, source: S) -> Option<Self> { (*marker == 1).then_some(Self { source }) }
    }

    impl<S: LensPresenceSource, const WITHOUT_PHOTO: bool> sealed::Sealed for LenslessAccess<S, WITHOUT_PHOTO> {}

    impl<S: LensPresenceSource, const WITHOUT_PHOTO: bool> LensAccess for LenslessAccess<S, WITHOUT_PHOTO> {
        fn admits(&self, operation: PeerOperation, effect: LensEffect) -> bool {
            !effect.requires_lens_safety_contract() || Self::ATTACHED.admits(self.source.presence(), af_s_without_photo(operation))
        }
    }
}

#[cfg(any(test, xm1_c1))]
pub use lensless::{C1LensSource, LensPresenceSource, LenslessAccess, StockLensDetect, StockLensWords};
#[cfg(any(test, xm1_c1))]
pub use xm1_saclac_shared::lens_entries::{AttachedLens, LensPresence, ATTACHED_LENS, LENS_ATTACHED_WORD, LENS_DETECT_FLAG, LENS_WORDS};
