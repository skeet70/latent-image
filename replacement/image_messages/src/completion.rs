use crate::operation::{ExposureOperation, LiveViewOperation, OperationNumber};

macro_rules! completions {
    ($($variant:ident = $code:literal;)*) => {
        /// What task 43 receives when a request's callback runs, as message `0x3b00` plus the code.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u8)]
        pub enum Completion { $($variant = $code,)* }

        impl Completion {
            pub const fn number(self) -> OperationNumber { OperationNumber(0x3b00 | self as u16) }

            pub const fn from_number(number: OperationNumber) -> Option<Self> {
                match number.0.wrapping_sub(0x3b00) {
                    $($code => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

completions! {
    ImageUnitStarted = 0x3f;
    ImageUnitStopped = 0x40;
    LiveStarted = 0x41;
    LiveStopped = 0x42;
    Live43 = 0x43;
    Live44 = 0x44;
    Live45 = 0x45;
    Live46 = 0x46;
    Live47 = 0x47;
    LiveSettled = 0x4a;
    LiveFrame = 0x4b;
    ExposureStatisticsReleased = 0x4c;
    ExposureStatisticsReady = 0x4d;
    PressImageDone = 0x4e;
    PressSequenceStarted = 0x4f;
    PressSequenceFrame = 0x50;
    PressSequenceFrameExtra = 0x51;
    PressSequenceEnded = 0x52;
    PressSequenceReleased = 0x53;
    MeteredFramesStarted = 0x57;
    MeteredFramesEnded = 0x58;
    MeteredFrame = 0x59;
    MeteredLens = 0x5a;
    AreasMeasured = 0x5b;
    AreasFirst = 0x5c;
    AreasTransferred = 0x5d;
    CaptureDone = 0x5e;
    CaptureFrameReady = 0x60;
    CaptureStatisticsReady = 0x61;
    CaptureExposed = 0x62;
    Capture64 = 0x64;
    CleaningDone = 0x65;
    Live66 = 0x66;
    LiveViewStarted = 0x69;
    LiveViewStopped = 0x6b;
    Paired6c = 0x6c;
    LiveView6d = 0x6d;
    LiveView6e = 0x6e;
    LiveView6f = 0x6f;
    LiveView70 = 0x70;
    WindowSet = 0x71;
    LiveView72 = 0x72;
    ConfigurationSet = 0x73;
    LiveView75 = 0x75;
    LiveView76 = 0x76;
    ContrastStatistics = 0x77;
    Paired78 = 0x78;
    Paired79 = 0x79;
    PressDisplayStarted = 0x7a;
    MeteredDisplayStarted = 0x7b;
    MeteredDisplayStopped = 0x7c;
    CaptureDisplayDone = 0x7d;
    LiveView7e = 0x7e;
    LiveView7f = 0x7f;
    ConfigurationChanged = 0x80;
    LiveView82 = 0x82;
    CaptureDisplayStopped = 0x83;
    CaptureDisplaySet = 0x85;
    LiveView9b = 0x9b;
}

/// The answers a request leads to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exchange {
    /// One of these ends the request. Which one depends on the callback the sender put into it.
    pub done: &'static [Completion],
    /// These can come before or after, some of them once a frame.
    pub during: &'static [Completion],
}

const fn done(done: &'static [Completion]) -> Option<Exchange> { Some(Exchange { done, during: &[] }) }

const fn with(done: &'static [Completion], during: &'static [Completion]) -> Option<Exchange> { Some(Exchange { done, during }) }

impl ExposureOperation {
    /// `None` for an event and for a request that stock never answers.
    pub const fn exchange(self) -> Option<Exchange> {
        use Completion::*;
        match self {
            Self::ImageUnitStart => done(&[ImageUnitStarted]),
            Self::ImageUnitStop => done(&[ImageUnitStopped]),
            Self::CleaningStart => done(&[CleaningDone]),
            Self::ExposureStatisticsStart => done(&[ExposureStatisticsReady]),
            Self::ExposureStatisticsRelease => done(&[ExposureStatisticsReleased]),
            Self::PressImage => done(&[PressImageDone]),
            Self::PressSequenceStart => done(&[PressSequenceStarted]),
            Self::PressSequenceFrame => with(&[Completion::PressSequenceFrame], &[PressSequenceFrameExtra]),
            Self::PressSequenceEnd => done(&[PressSequenceEnded]),
            Self::PressSequenceRelease => done(&[PressSequenceReleased]),
            Self::LiveStart => with(&[LiveStarted], &[LiveSettled, LiveFrame]),
            Self::LiveStop => done(&[LiveStopped]),
            Self::LiveRequest28 => done(&[Live43]),
            Self::LiveRequest29 => done(&[Live44]),
            Self::LiveRequest2a => done(&[Live45]),
            Self::LiveRequest2e => done(&[Live46]),
            Self::LiveRequest30 => done(&[Live47]),
            Self::LiveRequest33 => done(&[Live66]),
            Self::MeteredFramesStart => with(&[MeteredFramesStarted], &[MeteredFrame]),
            Self::MeteredFramesEnd => done(&[MeteredFramesEnded]),
            Self::MeteredFramesLens => done(&[MeteredLens]),
            Self::AreaMeasurement => with(&[AreasMeasured], &[AreasFirst]),
            Self::AreaTransfer => done(&[AreasTransferred]),
            Self::Capture => with(&[CaptureDone], &[CaptureExposed, CaptureStatisticsReady, CaptureFrameReady, Capture64]),
            _ => None,
        }
    }
}

impl LiveViewOperation {
    /// `None` for an event and for a request that stock never answers.
    pub const fn exchange(self) -> Option<Exchange> {
        use Completion::*;
        match self {
            Self::Start => done(&[LiveViewStarted]),
            Self::PressStart => done(&[PressDisplayStarted]),
            Self::MeteredStart => with(&[MeteredDisplayStarted], &[LiveView7f]),
            Self::CaptureStart => done(&[CaptureDisplayDone, CaptureDisplaySet]),
            Self::MagnifiedStart => with(&[LiveViewStarted, MeteredDisplayStarted], &[LiveView7f]),
            Self::Stop => done(&[LiveViewStopped, MeteredDisplayStopped, CaptureDisplayStopped]),
            Self::PairedStart => with(&[Paired6c], &[Paired78, Paired79]),
            Self::Request09 => done(&[LiveView6d]),
            Self::Request0a => with(&[LiveView6e], &[LiveView76]),
            Self::Request0e => done(&[LiveView6f]),
            Self::Request0f => done(&[LiveView70]),
            Self::Window => done(&[WindowSet]),
            Self::Request11 => done(&[LiveView72]),
            Self::Configuration => done(&[ConfigurationSet]),
            Self::Request13 => done(&[LiveView75]),
            Self::ContrastStatisticsStart => with(&[], &[ContrastStatistics]),
            Self::Callbacks => with(&[], &[LiveView7e, LiveView7f]),
            Self::ConfigurationWithCallback => done(&[ConfigurationChanged]),
            Self::Request2e => done(&[LiveView82]),
            Self::Request43 => done(&[LiveView9b]),
            _ => None,
        }
    }
}
