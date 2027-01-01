use crate::{
    CaptureRequest, Completion, DisplayRequest, Exchange, ExposureOperation, LiveStart, LiveViewDuringCapture, LiveViewOperation, LiveViewStop,
    MeteredDisplayRequest, MeteredFrames, OperationNumber, Origin, PayloadError, TaskId,
};

const FINE: &str = include_str!("../recordings/fine-shot.tsv");
const FINE_RAW: &str = include_str!("../recordings/fine-raw-shot.tsv");
const LIVE_VIEW: &str = include_str!("../recordings/live-view.tsv");
const RECORDINGS: [&str; 3] = [FINE, FINE_RAW, LIVE_VIEW];

const NO_TASK: TaskId = TaskId(0);
const TO_CONTROLLER: u8 = 43;

#[derive(Clone, Copy, Debug)]
enum Sent {
    ToExposure(ExposureOperation),
    ToLiveView(LiveViewOperation),
    Answer(Completion),
}

#[derive(Clone, Copy, Debug)]
struct Row {
    sender: TaskId,
    length: u32,
    interrupt: bool,
    sent: Sent,
}

fn row(line: &str) -> Row {
    let fields: Vec<&str> = line.split('\t').collect();
    let [_, context, sender, queue, operation, length] = fields[..] else { panic!("{line}") };
    let number = OperationNumber(u16::from_str_radix(operation, 16).unwrap());
    let sent = match queue.parse().unwrap() {
        47 => ExposureOperation::from_number(number).map(Sent::ToExposure),
        48 => LiveViewOperation::from_number(number).map(Sent::ToLiveView),
        TO_CONTROLLER => Completion::from_number(number).map(Sent::Answer),
        other => panic!("queue {other}"),
    };
    Row {
        sender: TaskId(sender.parse().unwrap()),
        length: length.parse().unwrap(),
        interrupt: context == "interrupt",
        sent: sent.unwrap_or_else(|| panic!("unknown message: {line}")),
    }
}

fn rows(recording: &str) -> Vec<Row> { recording.lines().filter(|line| !line.starts_with('#')).map(row).collect() }

fn exchange(sent: Sent) -> Option<Exchange> {
    match sent {
        Sent::ToExposure(operation) => operation.exchange(),
        Sent::ToLiveView(operation) => operation.exchange(),
        Sent::Answer(_) => None,
    }
}

fn origin(sent: Sent) -> Option<Origin> {
    match sent {
        Sent::ToExposure(operation) => Some(operation.origin()),
        Sent::ToLiveView(operation) => Some(operation.origin()),
        Sent::Answer(_) => None,
    }
}

#[test]
fn recorded_messages_have_the_declared_length_and_origin() {
    for row in RECORDINGS.into_iter().flat_map(rows) {
        let length = match row.sent {
            Sent::ToExposure(operation) => operation.length(),
            Sent::ToLiveView(operation) => operation.length(),
            Sent::Answer(_) => row.length,
        };
        assert_eq!(row.length, length, "{row:?}");
        match origin(row.sent) {
            Some(Origin::Controller) => assert_eq!((row.sender, row.interrupt), (TaskId::CONTROLLER, false), "{row:?}"),
            Some(Origin::Exposure) => assert_eq!((row.sender, row.interrupt), (TaskId::EXPOSURE, false), "{row:?}"),
            Some(Origin::Callback) => assert_ne!(row.sender, TaskId::CONTROLLER, "{row:?}"),
            Some(other) => panic!("{other:?} sent {row:?}"),
            None => assert!([TaskId::EXPOSURE, TaskId::LIVE_VIEW].contains(&row.sender) && row.sender != NO_TASK, "{row:?}"),
        }
    }
}

#[test]
fn each_recorded_request_is_answered_before_its_like_is_sent_again() {
    for recording in [FINE, FINE_RAW] {
        let rows = rows(recording);
        let mut answered = 0;
        for (at, request) in rows.iter().enumerate() {
            let Some(exchange) = exchange(request.sent) else { continue };
            let end = rows[at + 1..].iter().find_map(|later| match later.sent {
                Sent::Answer(completion) if exchange.done.contains(&completion) => Some(true),
                sent if core::mem::discriminant(&sent) == core::mem::discriminant(&request.sent) && number(sent) == number(request.sent) => Some(false),
                _ => None,
            });
            assert_eq!(end, Some(true), "{:?}", request.sent);
            answered += 1;
        }
        assert_eq!(answered, 14);
    }
}

fn number(sent: Sent) -> OperationNumber {
    match sent {
        Sent::ToExposure(operation) => operation.number(),
        Sent::ToLiveView(operation) => operation.number(),
        Sent::Answer(completion) => completion.number(),
    }
}

#[test]
fn every_recorded_answer_belongs_to_an_earlier_request() {
    for recording in [FINE, FINE_RAW] {
        let rows = rows(recording);
        let first_request = rows.iter().position(|row| exchange(row.sent).is_some()).unwrap();
        let mut open: Vec<Exchange> = vec![ExposureOperation::LiveStart.exchange().unwrap()];
        for row in &rows[first_request..] {
            match row.sent {
                Sent::Answer(completion) => {
                    assert!(open.iter().any(|exchange| exchange.done.contains(&completion) || exchange.during.contains(&completion)), "{row:?}")
                }
                sent => open.extend(exchange(sent)),
            }
        }
    }
}

#[test]
fn an_unsent_operation_is_refused() {
    let unsent = [0x3f06, 0x3f1c, 0x3f24, 0x3f34, 0x3f3f, 0x3f55, 0x3f58];
    assert!(unsent.into_iter().all(|number| ExposureOperation::from_number(OperationNumber(number)).is_none()));
    let unsent = [0x4000, 0x400d, 0x4027, 0x4030, 0x403e];
    assert!(unsent.into_iter().all(|number| LiveViewOperation::from_number(OperationNumber(number)).is_none()));
}

/// Words that each hold their own offset plus one.
fn numbered<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    bytes.chunks_exact_mut(4).enumerate().for_each(|(index, word)| word.copy_from_slice(&(index as u32 * 4 + 1).to_le_bytes()));
    bytes
}

#[test]
fn callbacks_lie_where_stock_stores_them() {
    let capture = CaptureRequest::parse(&numbered::<176>()).unwrap();
    let words = [Some(capture.done), capture.frame_ready, capture.statistics_ready, capture.completion_64, Some(capture.exposed), Some(capture.progress)];
    assert_eq!(words.map(|callback| callback.unwrap().0.get()), [1, 5, 9, 13, 17, 21]);
    let live = LiveStart::parse(&numbered::<232>()).unwrap();
    assert_eq!([live.started, live.settled, live.frame].map(|callback| callback.0.get()), [1, 5, 9]);
    let metered = MeteredFrames::parse(&numbered::<136>()).unwrap();
    assert_eq!([metered.started, metered.ended, metered.frame].map(|callback| callback.0.get()), [0x7d, 0x81, 0x85]);
    assert_eq!(DisplayRequest::parse(&numbered::<208>()).unwrap().started.0.get(), 0xc5);
    assert_eq!(MeteredDisplayRequest::parse(&numbered::<208>()).unwrap().started.0.get(), 0xcd);
    assert_eq!(LiveViewDuringCapture::parse(&numbered::<148>()).unwrap().done.0.get(), 0x91);
}

#[test]
fn a_parsed_payload_encodes_to_the_same_bytes() {
    let mut capture = numbered::<176>();
    capture[4..16].fill(0);
    assert_eq!(CaptureRequest::parse(&capture).unwrap().encode(), capture);
    assert_eq!(MeteredDisplayRequest::parse(&numbered::<208>()).unwrap().encode(), numbered::<208>());
}

#[test]
fn a_short_payload_and_a_missing_callback_are_refused() {
    assert_eq!(LiveViewStop::parse(&[0; 8]), Err(PayloadError::Length));
    assert_eq!(LiveViewStop::parse(&[0; 12]), Err(PayloadError::NoAddress));
}
