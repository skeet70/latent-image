/// A message's first halfword.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OperationNumber(pub u16);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TaskId(pub u8);

impl TaskId {
    pub const CONTROLLER: Self = Self(43);
    pub const EXPOSURE: Self = Self(47);
    pub const LIVE_VIEW: Self = Self(48);
}

/// Who builds a message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    /// Task 43.
    Controller,
    /// Stock's recording task, past task 43.
    Recorder,
    /// Code of task 47, in task 47.
    Exposure,
    /// A callback that one of the two image tasks handed out. It runs in an interrupt or in the task that answers.
    Callback,
    /// The adjustment service of stock's USB connection.
    Service,
}

/// An output outside the image pipeline that a request's handling can drive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Output {
    /// Motor pins 1.1, 1.2, 3.4, 3.5 and the curtain outputs 7.0, 7.1.
    Shutter,
    /// A request to the lens task.
    Lens,
    /// Pin 7.5.
    FlashTrigger,
    Cleaning,
}

macro_rules! operations {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident = $number:literal, $length:literal, $origin:ident;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u16)]
        pub enum $name { $($(#[$doc])* $variant = $number,)* }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub const fn number(self) -> OperationNumber { OperationNumber(self as u16) }

            pub const fn from_number(number: OperationNumber) -> Option<Self> {
                match number.0 {
                    $($number => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// Payload bytes.
            pub const fn length(self) -> u32 {
                match self { $(Self::$variant => $length,)* }
            }

            pub const fn origin(self) -> Origin {
                match self { $(Self::$variant => Origin::$origin,)* }
            }
        }
    };
}

operations! {
    /// Queue `0x2f`.
    ExposureOperation {
        /// The frame signal asked for with `0x7411c4`.
        FrameSignal = 0x3f00, 0, Callback;
        /// The same signal, for the units that measure or show.
        MeasureSignal = 0x3f01, 0, Callback;
        MotorPositionFirst = 0x3f02, 0, Callback;
        MotorPositionSecond = 0x3f03, 0, Callback;
        FrameStatistics = 0x3f07, 224, Callback;
        /// The raw frame is in memory.
        FrameRead = 0x3f08, 24, Callback;
        ManagedOutputDone = 0x3f09, 0, Callback;
        /// An operation of the pipeline controller ended with a status other than 0.
        OperationStopped = 0x3f0a, 0, Callback;
        LensDone = 0x3f0b, 0, Callback;
        LensRestored = 0x3f0c, 0, Callback;
        LensEvent0d = 0x3f0d, 0, Callback;
        LensEvent0e = 0x3f0e, 0, Callback;
        LensEvent0f = 0x3f0f, 0, Callback;
        LensEvent10 = 0x3f10, 0, Callback;
        LensEvent11 = 0x3f11, 0, Callback;
        LensEvent12 = 0x3f12, 0, Callback;
        ImageUnitStart = 0x3f13, 12, Controller;
        ImageUnitSupplied = 0x3f14, 0, Callback;
        ImageUnitSettled = 0x3f15, 0, Callback;
        ImageUnitStop = 0x3f16, 16, Controller;
        ImageUnitReleased = 0x3f17, 0, Callback;
        CleaningStart = 0x3f18, 8, Controller;
        CleaningStep = 0x3f19, 0, Callback;
        ExposureStatisticsStart = 0x3f1a, 8, Controller;
        ExposureStatisticsRelease = 0x3f1b, 0, Controller;
        PressImage = 0x3f1d, 52, Controller;
        PressSequenceStart = 0x3f1e, 56, Controller;
        PressSequenceFrame = 0x3f1f, 128, Controller;
        PressSequenceScan = 0x3f20, 8, Controller;
        PressSequenceNext = 0x3f21, 0, Controller;
        PressSequenceEnd = 0x3f22, 4, Controller;
        PressSequenceRelease = 0x3f23, 4, Controller;
        LiveStart = 0x3f26, 232, Controller;
        LiveStop = 0x3f27, 8, Controller;
        LiveRequest28 = 0x3f28, 4, Controller;
        LiveRequest29 = 0x3f29, 8, Controller;
        LiveRequest2a = 0x3f2a, 8, Controller;
        LiveRequest2b = 0x3f2b, 40, Controller;
        /// Its 296 B lie at `0x016f4488` before the send.
        LiveRequest2c = 0x3f2c, 0, Controller;
        LiveRequest2d = 0x3f2d, 44, Controller;
        LiveRequest2e = 0x3f2e, 44, Controller;
        LiveRequest2f = 0x3f2f, 0, Controller;
        LiveRequest30 = 0x3f30, 20, Controller;
        LiveRequest31 = 0x3f31, 4, Controller;
        LiveRequest32 = 0x3f32, 4, Controller;
        LiveRequest33 = 0x3f33, 16, Controller;
        LiveEvent35 = 0x3f35, 0, Callback;
        LiveTimer36 = 0x3f36, 0, Callback;
        LiveViewLeft = 0x3f37, 0, Callback;
        LiveViewLeftForChange = 0x3f38, 0, Callback;
        /// Once a second while live view runs.
        MotorRestCheck = 0x3f39, 0, Callback;
        LiveRequest3a = 0x3f3a, 40, Controller;
        LiveRequest3b = 0x3f3b, 0, Controller;
        MeteredFramesStart = 0x3f42, 136, Controller;
        MeteredFramesEnd = 0x3f43, 4, Controller;
        MeteredFramesLens = 0x3f44, 24, Controller;
        /// Its 80 B lie at `0x016f224c` before the send.
        MeteredFramesUpdate = 0x3f45, 0, Controller;
        AreaMeasurement = 0x3f46, 116, Controller;
        AreaTransfer = 0x3f47, 8, Controller;
        AreaMeasurementSaved = 0x3f48, 0, Callback;
        Capture = 0x3f49, 176, Controller;
        CaptureChange = 0x3f4a, 12, Controller;
        /// Set by `CaptureDisplay`, ten ticks for each unit of configuration byte `0xa01b` or `0xa01d`.
        CaptureDisplayTimeOver = 0x3f4d, 0, Callback;
        CaptureDisplay = 0x3f4e, 20, Controller;
        CaptureEnd = 0x3f4f, 4, Controller;
        MotorPulseEnd = 0x3f50, 0, Callback;
        CaptureDelayOver = 0x3f51, 0, Callback;
        FacesDone = 0x3f52, 0, Callback;
        CaptureFrameArmed = 0x3f53, 0, Exposure;
        CaptureWorkDone = 0x3f54, 0, Callback;
        AdjustmentCapture = 0x3f56, 68, Service;
        AdjustmentExposure = 0x3f57, 20, Service;
    }
}

operations! {
    /// Queue `0x30`.
    LiveViewOperation {
        Start = 0x4002, 208, Controller;
        PressStart = 0x4003, 176, Controller;
        MeteredStart = 0x4004, 208, Controller;
        /// Two further outputs while the exposure's frame is read.
        CaptureStart = 0x4005, 148, Controller;
        MagnifiedStart = 0x4006, 204, Controller;
        Stop = 0x4007, 12, Controller;
        PairedStart = 0x4008, 248, Controller;
        Request09 = 0x4009, 8, Controller;
        Request0a = 0x400a, 24, Controller;
        Request0b = 0x400b, 4, Controller;
        Request0c = 0x400c, 0, Controller;
        Request0e = 0x400e, 32, Controller;
        Request0f = 0x400f, 4, Controller;
        Window = 0x4010, 28, Controller;
        Request11 = 0x4011, 20, Controller;
        Configuration = 0x4012, 60, Controller;
        Request13 = 0x4013, 20, Controller;
        Request14 = 0x4014, 12, Controller;
        FromExposure15 = 0x4015, 4, Exposure;
        FromExposure16 = 0x4016, 4, Exposure;
        ContrastStatisticsStart = 0x4017, 92, Controller;
        ContrastStatistics = 0x4018, 4, Callback;
        LiveFrameFirst = 0x4019, 0, Callback;
        LiveFrameSecond = 0x401a, 0, Callback;
        LiveDisplaySignal = 0x401b, 0, Callback;
        PressFrameFirst = 0x401c, 0, Callback;
        PressFrameSecond = 0x401d, 0, Callback;
        PressDisplaySignal = 0x401e, 0, Callback;
        MeteredFrameFirst = 0x401f, 0, Callback;
        MeteredFrameSecond = 0x4020, 0, Callback;
        MeteredDisplaySignal = 0x4021, 0, Callback;
        PairedFrameFirst = 0x4022, 0, Callback;
        PairedFrameSecond = 0x4023, 0, Callback;
        PairedDisplaySignal = 0x4024, 0, Callback;
        CaptureFrameFirst = 0x4025, 0, Callback;
        CaptureFrameSecond = 0x4026, 0, Callback;
        Callbacks = 0x402a, 20, Controller;
        FromExposure2b = 0x402b, 4, Exposure;
        ConfigurationWithCallback = 0x402c, 60, Controller;
        Event2d = 0x402d, 0, Callback;
        Request2e = 0x402e, 28, Controller;
        Event2f = 0x402f, 8, Callback;
        Event32 = 0x4032, 4, Callback;
        Event33 = 0x4033, 36, Callback;
        ScalerStart = 0x4034, 4, Callback;
        RecorderRequest36 = 0x4036, 4, Recorder;
        RecorderRequest37 = 0x4037, 4, Recorder;
        ScalerProgress = 0x4038, 12, Callback;
        ScalerEvent39 = 0x4039, 12, Callback;
        ScalerEvent3a = 0x403a, 12, Callback;
        ScalerEvent3b = 0x403b, 24, Callback;
        ScalerEvent3c = 0x403c, 0, Callback;
        ScalerEvent3d = 0x403d, 24, Callback;
        FromExposure3f = 0x403f, 4, Exposure;
        RecorderRequest40 = 0x4040, 4, Recorder;
        Request41 = 0x4041, 12, Controller;
        Event42 = 0x4042, 0, Callback;
        Request43 = 0x4043, 0, Controller;
        FrameShown = 0x4053, 0, Callback;
        PairedFrameShown = 0x4054, 0, Callback;
    }
}

impl ExposureOperation {
    /// Outputs the request's handling can reach in stock, its unit's later events included. Static upper bound.
    pub const fn outputs(self) -> &'static [Output] {
        match self {
            Self::Capture | Self::CaptureChange | Self::CaptureEnd => &[Output::Shutter, Output::Lens, Output::FlashTrigger],
            Self::AdjustmentCapture | Self::AdjustmentExposure | Self::LiveStart | Self::LiveStop => &[Output::Shutter, Output::Lens],
            Self::ImageUnitStart => &[Output::Shutter],
            Self::ExposureStatisticsStart
            | Self::ExposureStatisticsRelease
            | Self::PressImage
            | Self::PressSequenceStart
            | Self::PressSequenceFrame
            | Self::PressSequenceScan
            | Self::PressSequenceNext
            | Self::LiveRequest28
            | Self::LiveRequest2e
            | Self::LiveRequest2f
            | Self::LiveRequest30
            | Self::LiveRequest33
            | Self::MeteredFramesStart
            | Self::MeteredFramesEnd
            | Self::MeteredFramesLens
            | Self::AreaMeasurement => &[Output::Lens],
            Self::CleaningStart => &[Output::Cleaning],
            _ => &[],
        }
    }
}
