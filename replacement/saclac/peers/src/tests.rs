use xm1_kernel::fake::{Call, Fake};
use xm1_kernel::{Context, Form, Header, Kernel, PostError, QueueId, TaskId};
use xm1_saclac_interface::calc::{Calc1Payload, CalcPayload, SharedAddress};
use xm1_saclac_interface::round_acquisition::SelectionRequest;
use xm1_saclac_interface::stock::round_acquisition::LIVE_REGION;
use xm1_saclac_interface::lens::{DriveOwner, LensPayload, ProfileSlotReference};
use xm1_saclac_interface::shared::{ImageProcessorTriplet, LensComCode, LensComCommand};
use xm1_saclac_interface::statistics::StatisticsPayload;
use xm1_saclac_interface::stock::{self, StockCallbackWord};
use xm1_saclac_interface::{
    Calc, Calc1, Calc1Request, CalcRequest, Flash, FlashOperation, FlashRequest, ImageProcessor, ImageProcessorOperation,
    ImageProcessorRequest, ImgDc, ImgDcOperation, ImgDcRequest, LensCom, LensComOperation, LensComRequest, LensDc,
    LensDcOperation, LensDcRequest, LensEffect, ParameterValue, Statistics, StatisticsRequest,
};

use xm1_saclac_shared::stock::{Guest, Machine};

use super::{
    C1LensSource, EmulatorOnly, LensDriveRefused, LensPresence, LensPresenceSource, LenslessAccess, PeerError, PeerPorts,
    StockLensDetect, StockLensWords, LENS_ATTACHED_WORD, LENS_DETECT_FLAG, LENS_WORDS,
};

static MARKER: u32 = 1;
static UNMARKED: u32 = 0;

const SACLAC: u8 = 43;

fn emulator_only() -> EmulatorOnly { EmulatorOnly::new(&MARKER).unwrap() }

fn saclac_task() -> Kernel<Fake> { Kernel::new(Fake::with_task(TaskId::new(SACLAC).unwrap())) }

fn posts(kernel: &Kernel<Fake>) -> Vec<Call> {
    kernel.backend().calls().into_iter().filter(|call| matches!(call, Call::Post { .. })).collect()
}

fn post(queue: u8, form: Form, operation: u16, sender: u8, payload: &[u8]) -> Call {
    Call::Post {
        id: QueueId::new(queue).unwrap(),
        form,
        header: Header { operation, sender, destination: queue },
        payload: payload.to_vec(),
    }
}

fn words(values: &[u32]) -> Vec<u8> { values.iter().flat_map(|value| value.to_le_bytes()).collect() }

#[test]
fn lens_drive_posts_its_payload_to_lensdc() {
    let kernel = saclac_task();
    let cx = kernel.task().unwrap();
    let payload = LensPayload::Drive {
        owner: DriveOwner::Live,
        parameters: [ParameterValue(1), ParameterValue(2), ParameterValue(3), ParameterValue(4)],
        slot: ProfileSlotReference(0x16b_5000),
    };
    let mut bytes = [0; stock::LENS_PAYLOAD_BYTES];
    LensDc::request(&mut PeerPorts::new(&cx, emulator_only()), stock::lens_dc_request(&payload, &mut bytes)).unwrap();
    assert_eq!(posts(&kernel), [post(50, Form::Task, 0x4207, SACLAC, &words(&[0xf14be4, 1, 2, 3, 4, 0x16b_5000]))]);
}

#[test]
fn calc_and_calc1_jobs_post_the_encoded_message() {
    let kernel = saclac_task();
    let cx = kernel.task().unwrap();
    let mut ports = PeerPorts::new(&cx, LensDriveRefused);
    let (operation, message) = stock::calc_payload(&CalcPayload::Calculation {
        block: SharedAddress(0x16b_5428),
        source: SharedAddress(0x16b_665c),
        callback: StockCallbackWord(0xf1d154),
    });
    Calc::request(&mut ports, CalcRequest { operation, parameters: stock::parameters(message.bytes()), completions: &[] }).unwrap();
    let selection = Calc1Payload::Selection {
        request: SelectionRequest::default(),
        region: LIVE_REGION,
        callback: StockCallbackWord(0xf37854),
    };
    let (operation, message) = stock::calc1_payload(&selection);
    Calc1::request(&mut ports, Calc1Request { operation, parameters: stock::parameters(message.bytes()), completions: &[] }).unwrap();

    let mut calculation = words(&[0xf1d154, 0x16b_5428, 0x16b_665c]);
    calculation.resize(232, 0);
    let selection = message.bytes().to_vec();
    assert_eq!((selection.len(), &selection[228..]), (232, &0xf37854u32.to_le_bytes()[..]));
    assert_eq!(
        posts(&kernel),
        [post(44, Form::Task, 0x3c02, SACLAC, &calculation), post(45, Form::Task, 0x3d01, SACLAC, &selection)]
    );
}

#[test]
fn statistics_imaging_flash_lenscom_and_image_processor_requests_reach_their_queues() {
    let kernel = saclac_task();
    let cx = kernel.task().unwrap();
    let mut ports = PeerPorts::new(&cx, emulator_only());

    let (operation, message) = stock::statistics::statistics_payload(&StatisticsPayload::Stop {
        pause: true,
        shot_idle: false,
        callback: StockCallbackWord(0xf2f6ac),
    });
    Statistics::request(&mut ports, StatisticsRequest { operation, parameters: stock::parameters(message.bytes()), completions: &[] }).unwrap();
    let adjustment = words(&[0xf2f684, 5, 6, 7, 8]);
    ImgDc::request(&mut ports, ImgDcRequest { operation: ImgDcOperation::Request34, parameters: stock::parameters(&adjustment), completions: &[] }).unwrap();
    let mask = words(&[4]);
    Flash::request(&mut ports, FlashRequest { operation: FlashOperation::Request0e, parameters: stock::parameters(&mask), completions: &[] }).unwrap();
    let command = stock::shared::lens_com(&LensComCommand { code: LensComCode::new(2).unwrap(), completion: StockCallbackWord(0x6bbf98) });
    LensCom::request(&mut ports, LensComRequest { operation: LensComOperation::Request2d, parameters: stock::parameters(&command), completions: &[] }).unwrap();
    let triplet = stock::shared::image_processor_triplet(&ImageProcessorTriplet { completion: StockCallbackWord(1), values: [2, 3, 4] });
    ImageProcessor::request(&mut ports, ImageProcessorRequest { operation: ImageProcessorOperation::Request03, parameters: stock::parameters(&triplet) }).unwrap();

    assert_eq!(
        posts(&kernel),
        [
            post(48, Form::Task, 0x4007, SACLAC, &words(&[1, 0, 0xf2f6ac])),
            post(47, Form::Task, 0x3f34, SACLAC, &adjustment),
            post(10, Form::Task, 0x1a0e, SACLAC, &mask),
            post(98, Form::Task, 0x722d, SACLAC, &command),
            post(55, Form::Task, 0x4703, SACLAC, &words(&[1, 2, 3, 4])),
        ]
    );
}

#[test]
fn a_refused_post_is_returned_after_one_attempt() {
    let kernel = Kernel::new(Fake::with_task(TaskId::new(SACLAC).unwrap()).post_result(Err(PostError::NoBlock)));
    let cx = kernel.task().unwrap();
    let request = LensDcRequest { operation: LensDcOperation::Request12, parameters: stock::parameters(&[]), completions: &[] };
    assert_eq!(LensDc::request(&mut PeerPorts::new(&cx, emulator_only()), request), Err(PeerError::Refused(PostError::NoBlock)));
    assert_eq!(posts(&kernel), [post(50, Form::Task, 0x4212, SACLAC, &[])]);
}

#[test]
fn lens_reaching_requests_are_not_posted_without_the_emulator_marker() {
    let kernel = saclac_task();
    let cx = kernel.task().unwrap();
    let mut ports = PeerPorts::new(&cx, LensDriveRefused);
    let drive = LensDcRequest { operation: LensDcOperation::Request07, parameters: stock::parameters(&[0; 24]), completions: &[] };
    assert_eq!(LensDc::request(&mut ports, drive), Err(PeerError::LensSafetyContract(LensEffect::DirectDrive)));
    let bridge = ImgDcRequest { operation: ImgDcOperation::Request2e, parameters: stock::parameters(&[0; 44]), completions: &[] };
    assert_eq!(ImgDc::request(&mut ports, bridge), Err(PeerError::LensSafetyContract(LensEffect::DriveThroughImageBridge)));
    let flash = FlashRequest { operation: FlashOperation::Request0d, parameters: stock::parameters(&[0; 8]), completions: &[] };
    assert_eq!(Flash::request(&mut ports, flash), Err(PeerError::LensSafetyContract(LensEffect::Unclassified)));
    assert_eq!(posts(&kernel), []);
}

#[test]
fn lensless_policy_resamples_and_refuses_present_or_unknown_lens_effects() {
    use core::cell::Cell;
    struct Presence { value: Cell<LensPresence>, samples: Cell<usize> }
    impl LensPresenceSource for &Presence {
        fn presence(&self) -> LensPresence {
            self.samples.set(self.samples.get() + 1);
            self.value.get()
        }
    }
    let presence = Presence { value: Cell::new(LensPresence::Unknown), samples: Cell::new(0) };
    let kernel = saclac_task();
    let cx = kernel.task().unwrap();
    let mut ports = PeerPorts::new(&cx, LenslessAccess::<_, false>::new(&MARKER, &presence).unwrap());
    for (index, state) in [LensPresence::Unknown, LensPresence::Absent, LensPresence::Present,
        LensPresence::Unknown, LensPresence::Absent].into_iter().enumerate() {
        presence.value.set(state);
        let before = posts(&kernel).len();
        Statistics::request(&mut ports, StatisticsRequest {
            operation: xm1_saclac_interface::StatisticsOperation::Request0c,
            parameters: stock::parameters(&[]), completions: &[],
        }).unwrap();
        let direct = LensDc::request(&mut ports, LensDcRequest {
            operation: LensDcOperation::Request07, parameters: stock::parameters(&[0; 24]), completions: &[],
        });
        let bridge = ImgDc::request(&mut ports, ImgDcRequest {
            operation: ImgDcOperation::Request2e, parameters: stock::parameters(&[0; 44]), completions: &[],
        });
        let unclassified = Flash::request(&mut ports, FlashRequest {
            operation: FlashOperation::Request0d, parameters: stock::parameters(&[0; 8]), completions: &[],
        });
        assert_eq!(presence.samples.get(), (index + 1) * 3);
        if state == LensPresence::Absent {
            assert_eq!([direct, bridge, unclassified], [Ok(()); 3]);
            let reference = saclac_task();
            let reference_context = reference.task().unwrap();
            let mut base = PeerPorts::new(&reference_context, emulator_only());
            Statistics::request(&mut base, StatisticsRequest {
                operation: xm1_saclac_interface::StatisticsOperation::Request0c,
                parameters: stock::parameters(&[]), completions: &[],
            }).unwrap();
            LensDc::request(&mut base, LensDcRequest {
                operation: LensDcOperation::Request07, parameters: stock::parameters(&[0; 24]), completions: &[],
            }).unwrap();
            ImgDc::request(&mut base, ImgDcRequest {
                operation: ImgDcOperation::Request2e, parameters: stock::parameters(&[0; 44]), completions: &[],
            }).unwrap();
            Flash::request(&mut base, FlashRequest {
                operation: FlashOperation::Request0d, parameters: stock::parameters(&[0; 8]), completions: &[],
            }).unwrap();
            assert_eq!(&posts(&kernel)[before..], &posts(&reference));
        } else {
            assert_eq!(direct, Err(PeerError::LensSafetyContract(LensEffect::DirectDrive)));
            assert_eq!(bridge, Err(PeerError::LensSafetyContract(LensEffect::DriveThroughImageBridge)));
            assert_eq!(unclassified, Err(PeerError::LensSafetyContract(LensEffect::Unclassified)));
            assert_eq!(posts(&kernel).len(), before + 1);
        }
    }
}

#[test]
fn only_a_marker_of_one_grants_lens_access() {
    struct Absent;
    impl LensPresenceSource for Absent {
        fn presence(&self) -> LensPresence { LensPresence::Absent }
    }
    assert!(EmulatorOnly::new(&UNMARKED).is_none());
    assert!(LenslessAccess::<_, true>::new(&UNMARKED, Absent).is_none());
}

/// Synthetic guest memory: the two S1-gate words, the detect flag word and the attach word; any
/// other access fails.
struct LensWordMemory { words: [u32; 4], reads: core::cell::Cell<[usize; 4]> }

const STATE_WORDS: [u32; 4] = [LENS_WORDS[0], LENS_WORDS[1], LENS_DETECT_FLAG.0, LENS_ATTACHED_WORD];

impl LensWordMemory {
    fn new(words: [u32; 4]) -> Self { Self { words, reads: Default::default() } }
}

impl Machine for LensWordMemory {
    fn read_u8(&self, address: u32) -> u8 { panic!("byte read at {address:#x}") }
    fn read_u16(&self, address: u32) -> u16 { panic!("halfword read at {address:#x}") }
    fn read_u32(&self, address: u32) -> u32 {
        let index = STATE_WORDS.iter().position(|&word| word == address).unwrap_or_else(|| panic!("word read at {address:#x}"));
        let mut reads = self.reads.get();
        reads[index] += 1;
        self.reads.set(reads);
        self.words[index]
    }
    fn write_u8(&mut self, address: u32, _: u8) { panic!("write at {address:#x}") }
    fn write_u32(&mut self, address: u32, _: u32) { panic!("write at {address:#x}") }
    fn enter(&self, address: u32, _: &[usize]) -> u32 { panic!("entry {address:#x}") }
}

#[test]
fn stock_lens_words_are_absent_only_when_both_read_zero() {
    assert_eq!(LENS_WORDS, [0x0094_4580 + 0xbf54, 0x0094_4580 + 0xbf88]);
    for (words, expected) in [
        ([0, 0], LensPresence::Absent),
        // The Viltrox-mounted Run-3 body capture.
        ([1, 0], LensPresence::Present),
        ([0, 1], LensPresence::Present),
        ([1, 1], LensPresence::Present),
        ([2, 0], LensPresence::Unknown),
        ([0, 2], LensPresence::Unknown),
        ([1, u32::MAX], LensPresence::Unknown),
        ([u32::MAX, 0], LensPresence::Unknown),
    ] {
        // The detect words are set to attached: the two-word source must not read them.
        let source = StockLensWords(LensWordMemory::new([words[0], words[1], LENS_DETECT_FLAG.1, 1]));
        assert_eq!(source.presence(), expected, "{words:x?}");
        assert_eq!(source.0.reads.get(), [1, 1, 0, 0], "{words:x?}: each sample reads both words once");
        assert_eq!(source.presence(), expected, "{words:x?}");
        assert_eq!(source.0.reads.get(), [2, 2, 0, 0], "{words:x?}: each sample rereads both words");
    }
}

#[test]
fn stock_lens_detect_is_absent_only_with_no_detect_state() {
    assert_eq!(LENS_DETECT_FLAG, (0x0094_4580 + 4 * (0x2cce + 0x38 / 32), 1 << (0x38 % 32)));
    let flag = LENS_DETECT_FLAG.1;
    for (words, expected) in [
        // The detect-deasserted emulator route throughout.
        ([0, 0, 0, 0], LensPresence::Absent),
        // Other flag bits do not count.
        ([0, 0, !flag, 0], LensPresence::Absent),
        // The default emulator route's idle screen: words 0, detect flag and attach word set.
        ([0, 0, flag, 1], LensPresence::Present),
        ([0, 0, flag, 0], LensPresence::Present),
        ([0, 0, 0, 1], LensPresence::Present),
        ([1, 0, flag, 1], LensPresence::Present),
        ([0, 1, 0, 0], LensPresence::Present),
        ([2, 0, 0, 0], LensPresence::Unknown),
        ([0, 0, 0, 2], LensPresence::Unknown),
        ([1, 0, flag, u32::MAX], LensPresence::Unknown),
    ] {
        let source = StockLensDetect(LensWordMemory::new(words));
        assert_eq!(source.presence(), expected, "{words:x?}");
        assert_eq!(source.0.reads.get(), [1; 4], "{words:x?}: each sample reads every word once");
    }
}

#[test]
fn the_stock_sources_and_their_policy_add_no_state_over_guest() {
    assert_eq!(core::mem::size_of::<StockLensWords<Guest>>(), 0);
    assert_eq!(core::mem::size_of::<StockLensDetect<Guest>>(), 0);
    assert_eq!(core::mem::size_of::<LenslessAccess<C1LensSource<Guest>, true>>(), 0);
}

#[test]
fn handler_context_posts_in_handler_form_with_each_sender_byte_rule() {
    let kernel = Kernel::new(Fake::new().in_handler());
    let Context::Interrupt(cx) = kernel.context() else { panic!("not handler context") };
    let mut ports = PeerPorts::new(&cx, emulator_only());
    LensDc::request(&mut ports, LensDcRequest { operation: LensDcOperation::Request09, parameters: stock::parameters(&[]), completions: &[] }).unwrap();
    let release = StatisticsRequest {
        operation: xm1_saclac_interface::StatisticsOperation::Request0c,
        parameters: stock::parameters(&[]),
        completions: &[],
    };
    Statistics::request(&mut ports, release).unwrap();
    let triplet = [0; 16];
    ImageProcessor::request(&mut ports, ImageProcessorRequest { operation: ImageProcessorOperation::Request03, parameters: stock::parameters(&triplet) }).unwrap();
    assert_eq!(
        posts(&kernel),
        [
            post(50, Form::Handler, 0x4209, 0xff, &[]),
            post(48, Form::Handler, 0x400c, 0, &[]),
            post(55, Form::Handler, 0x4703, 0xff, &triplet),
        ]
    );
}

#[test]
fn classification_keeps_the_calling_task_sender_including_refusal() {
    use xm1_saclac_interface::{CalcSub, CalcSubOperation, CalcSubRequest};
    let payload = words(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0x102df28]);
    for sender in [11, 43, 59] {
        let kernel = Kernel::new(Fake::with_task(TaskId::new(sender).unwrap()).post_result(Err(PostError::NoBlock)));
        let cx = kernel.task().unwrap();
        let mut ports = PeerPorts::new(&cx, LensDriveRefused);
        assert_eq!(CalcSub::request(&mut ports, CalcSubRequest { operation: CalcSubOperation::Request00, parameters: stock::parameters(&payload) }), Err(PeerError::Refused(PostError::NoBlock)));
        assert_eq!(posts(&kernel), [post(46, Form::Task, 0x3e00, sender, &payload)]);
    }
}

#[test]
fn a_root_over_the_lens_layer_sends_an_attached_lens_what_stock_sends_without_a_photo() {
    struct Seen(LensPresence);
    impl LensPresenceSource for Seen {
        fn presence(&self) -> LensPresence { self.0 }
    }
    let send = |presence, operation: LensDcOperation| {
        let kernel = saclac_task();
        let cx = kernel.task().unwrap();
        let mut ports = PeerPorts::new(&cx, LenslessAccess::<_, true>::new(&MARKER, Seen(presence)).unwrap());
        LensDc::request(&mut ports, LensDcRequest { operation, parameters: stock::parameters(&[0; 24]), completions: &[] }).is_ok()
    };
    assert!(send(LensPresence::Present, LensDcOperation::Request0b));
    assert!(!send(LensPresence::Present, LensDcOperation::Request07));
    assert!(!send(LensPresence::Unknown, LensDcOperation::Request0b));
    assert!(send(LensPresence::Absent, LensDcOperation::Request07));
}
