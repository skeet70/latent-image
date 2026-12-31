use crate::completion::*;
use crate::routing::*;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Send(u16, u8, u8),
    Sleep,
    Wake(u8),
    Complete(u32, u32, u32),
}

#[derive(Clone)]
struct Model {
    memory: HashMap<u32, u8>,
    class: u32,
    open_result: (u32, u32),
    open_count: u32,
    saved: u32,
    open_set: [u32; 20],
    deferred: Vec<Option<(Vec<u8>, Vec<u8>)>>,
    deferred_count: u32,
    sleeps: Vec<(i32, u32, u32)>,
    send_result: i32,
    /// Indices of the sends, counted from 0, that fail with status 1.
    failing_sends: Vec<usize>,
    sends: usize,
    events: Vec<Event>,
    scratch: u32,
}

impl Model {
    fn new() -> Model {
        Model {
            memory: HashMap::new(),
            class: 0,
            open_result: (0, 0),
            open_count: 0,
            saved: 0,
            open_set: [0; 20],
            deferred: vec![None; 48],
            deferred_count: 0,
            sleeps: Vec::new(),
            send_result: 0,
            failing_sends: Vec::new(),
            sends: 0,
            events: Vec::new(),
            scratch: 0x8000,
        }
    }
    fn put(&mut self, address: u32, bytes: &[u8]) {
        for (offset, byte) in bytes.iter().enumerate() {
            self.memory.insert(address + offset as u32, *byte);
        }
    }
    fn get(&self, address: u32, length: u32) -> Vec<u8> {
        (0..length).map(|offset| *self.memory.get(&(address + offset)).unwrap_or(&0)).collect()
    }
    /// A request at `header` with code `code` and an 8-byte payload {callback, handle}.
    fn request(&mut self, header: u32, code: u16, callback: u32, handle: u32) -> Header {
        let payload = header + 0x40;
        self.put(header, &code.to_le_bytes());
        self.put(header + 2, &[0, 0]);
        self.put(header + 4, &8u32.to_le_bytes());
        self.put(header + 8, &payload.to_le_bytes());
        self.put(payload, &callback.to_le_bytes());
        self.put(payload + 4, &handle.to_le_bytes());
        Header(header)
    }
}

impl Mediamsg for Model {
    fn code(&self, header: Header) -> RequestCode {
        let bytes = self.get(header.0, 2);
        RequestCode(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    fn set_code(&mut self, header: Header, code: RequestCode) {
        self.put(header.0, &code.0.to_le_bytes())
    }
    fn set_route(&mut self, header: Header, source: u8, destination: u8) {
        self.put(header.0 + 2, &[source, destination])
    }
    fn payload(&self, header: Header) -> u32 {
        self.word(header.0 + 8)
    }
    fn word(&self, address: u32) -> u32 {
        let bytes = self.get(address, 4);
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
    fn set_word(&mut self, address: u32, value: u32) {
        self.put(address, &value.to_le_bytes())
    }
    fn class(&self) -> SessionClass {
        SessionClass(self.class)
    }
    fn set_class(&mut self, class: SessionClass) {
        self.class = class.0
    }
    fn open_result(&self) -> (u32, u32) {
        self.open_result
    }
    fn set_open_result(&mut self, status: u32, handle: u32) {
        self.open_result = (status, handle)
    }
    fn open_count(&self) -> u32 {
        self.open_count
    }
    fn set_open_count(&mut self, count: u32) {
        self.open_count = count
    }
    fn saved_callback(&self) -> u32 {
        self.saved
    }
    fn set_saved_callback(&mut self, callback: u32) {
        self.saved = callback
    }
    fn open_handle(&self, slot: usize) -> u32 {
        self.open_set[slot]
    }
    fn set_open_handle(&mut self, slot: usize, handle: u32) {
        self.open_set[slot] = handle
    }
    fn clear_open_set(&mut self) {
        self.open_set = [0; 20]
    }
    fn deferred_count(&self) -> u32 {
        self.deferred_count
    }
    fn set_deferred_count(&mut self, count: u32) {
        self.deferred_count = count
    }
    fn deferred_code(&self, slot: usize) -> RequestCode {
        match &self.deferred[slot] {
            Some((header, _)) => RequestCode(u16::from_le_bytes([header[0], header[1]])),
            None => RequestCode(0),
        }
    }
    fn store_deferred(&mut self, slot: usize, header: Header) {
        let length = self.word(header.0 + 4);
        let payload = self.get(self.payload(header), length);
        self.deferred[slot] = Some((self.get(header.0, 12), payload));
    }
    fn take_deferred(&mut self, slot: usize, _request: &mut ReplayRequest) -> Header {
        let (header, payload) = self.deferred[slot].take().unwrap();
        let mut bytes = header;
        bytes.resize(16, 0);
        bytes.extend(payload);
        bytes.resize(96, 0);
        let address = self.scratch;
        self.scratch += 0x100;
        self.put(address, &bytes);
        self.set_word(address + 8, address + 16);
        Header(address)
    }
    fn interceptor(&self) -> u32 {
        0x7217f0
    }
    fn send(&mut self, task: u8, header: Header) -> i32 {
        let bytes = self.get(header.0, 4);
        self.events.push(Event::Send(u16::from_le_bytes([bytes[0], bytes[1]]), bytes[2], bytes[3]));
        assert_eq!(task, MEDIA_TASK);
        let index = self.sends;
        self.sends += 1;
        if self.failing_sends.contains(&index) { 1 } else { self.send_result }
    }
    fn sleep(&mut self) -> i32 {
        self.events.push(Event::Sleep);
        let (status, open_status, handle) = self.sleeps.remove(0);
        self.open_result = (open_status, handle);
        status
    }
    fn wake(&mut self, task: u8) {
        self.events.push(Event::Wake(task))
    }
    fn complete(&mut self, callback: u32, status: u32, handle: u32) {
        self.events.push(Event::Complete(callback, status, handle))
    }
}

#[test]
fn translation_follows_the_raw_status_table() {
    assert_eq!(translate(RawStatus(0)), Translation { status: ClientStatus(0), report: None });
    assert_eq!(translate(RawStatus(1)), Translation { status: ClientStatus(1), report: Some(MediaReport(0x50)) });
    assert_eq!(translate(RawStatus(14)).status, ClientStatus(3));
    assert_eq!(translate(RawStatus(33)), Translation { status: ClientStatus(13), report: Some(MediaReport(0x54)) });
    assert_eq!(translate(RawStatus(38)).report, Some(MediaReport(0x5b)));
    for (raw, status) in [(39, 5), (40, 15), (41, 16), (42, 17), (43, 5)] {
        assert_eq!(translate(RawStatus(raw)), Translation { status: ClientStatus(status), report: None });
    }
    assert_eq!(translate(RawStatus(u32::MAX)).status, ClientStatus(5));
}

#[test]
fn readiness_takes_the_first_flag_in_bit_order() {
    let mode = ReadinessMode(0);
    assert_eq!(readiness(Media::Absent, mode), Translation { status: ClientStatus(5), report: None });
    assert_eq!(readiness(Media::Present { flags: 0b1111 }, mode).report, Some(MediaReport(0x50)));
    assert_eq!(readiness(Media::Present { flags: 0b0010 }, ReadinessMode(2)).status, ClientStatus(0));
    assert_eq!(readiness(Media::Present { flags: 0b0010 }, ReadinessMode(1)).report, Some(MediaReport(0x55)));
    assert_eq!(readiness(Media::Present { flags: 0b1000 }, mode), Translation { status: ClientStatus(2), report: Some(MediaReport(0x52)) });
    assert_eq!(readiness(Media::Present { flags: 0b1000 }, ReadinessMode(1)).status, ClientStatus(0));
    assert_eq!(readiness(Media::Present { flags: 0 }, mode).status, ClientStatus(0));
}

#[test]
fn alternate_codes_reach_the_media_task_as_primary_codes() {
    let mut model = Model::new();
    let header = model.request(0x1000, 0x2c2e, 0, 3);
    assert_eq!(route(&mut model, header), 0);
    assert_eq!(model.events, [Event::Send(0x2c18, MEDIAMSG_TASK, MEDIA_TASK)]);
}

#[test]
fn an_open_records_its_handle_and_session_class() {
    let mut model = Model::new();
    model.sleeps.push((0, 0, 0x77));
    let header = model.request(0x1000, 0x2c17, 0x5000, 0);
    assert_eq!(route(&mut model, header), 0);
    assert_eq!(model.saved, 0x5000);
    assert_eq!(model.word(0x1040), 0x7217f0);
    assert_eq!(model.open_set[0], 0x77);
    assert_eq!(model.open_count, 1);
    assert_eq!(model.class, 2);
}

#[test]
fn a_failed_open_leaves_the_session_alone() {
    let mut model = Model::new();
    model.sleeps.push((0, 4, 0));
    let header = model.request(0x1000, 0x2c2d, 0, 0);
    assert_eq!(route(&mut model, header), 0);
    assert_eq!((model.class, model.open_count), (0, 0));
}

#[test]
fn a_failed_sleep_refuses_the_open() {
    let mut model = Model::new();
    model.sleeps.push((1, 0, 0x77));
    let header = model.request(0x1000, 0x2c17, 0, 0);
    assert_eq!(route(&mut model, header), -255);
    assert_eq!(model.class, 0);
}

#[test]
fn requests_of_the_other_class_wait_and_replay_when_the_last_handle_closes() {
    let mut model = Model::new();
    model.sleeps.push((0, 0, 0x77));
    let open = model.request(0x1000, 0x2c17, 0, 0);
    route(&mut model, open);
    let alternate_read = model.request(0x1100, 0x2c2e, 0, 0x77);
    assert_eq!(route(&mut model, alternate_read), 0);
    assert_eq!(model.deferred_count, 1);
    model.events.clear();
    let close = model.request(0x1200, 0x2c1a, 0, 0x77);
    assert_eq!(route(&mut model, close), 0);
    assert_eq!(
        model.events,
        [Event::Send(0x2c1a, MEDIAMSG_TASK, MEDIA_TASK), Event::Send(0x2c18, MEDIAMSG_TASK, MEDIA_TASK)]
    );
    assert_eq!((model.class, model.open_count, model.deferred_count), (0, 0, 0));
}

#[test]
fn a_close_with_handles_still_open_keeps_the_class() {
    let mut model = Model::new();
    model.class = 2;
    model.open_set[0] = 5;
    model.open_set[1] = 6;
    model.open_count = 2;
    let close = model.request(0x1000, 0x2c1a, 0, 5);
    route(&mut model, close);
    assert_eq!((model.class, model.open_count, model.open_set[0]), (2, 1, 0));
}

#[test]
fn a_refused_send_is_reported_and_skips_the_bookkeeping() {
    let mut model = Model::new();
    model.send_result = 3;
    model.class = 2;
    model.open_set[0] = 5;
    model.open_count = 1;
    let close = model.request(0x1000, 0x2c1a, 0, 5);
    assert_eq!(route(&mut model, close), -255);
    assert_eq!(model.open_count, 1);
}

#[test]
fn detach_clears_the_session_even_when_its_send_fails() {
    let mut model = Model::new();
    model.send_result = 1;
    model.class = 2;
    model.open_set[3] = 9;
    model.open_count = 1;
    model.saved = 0x44;
    let detach = model.request(0x1000, 0x2c01, 0, 0);
    assert_eq!(route(&mut model, detach), -255);
    assert_eq!((model.class, model.open_count, model.saved, model.open_set[3]), (0, 0, 0, 0));
}

#[test]
fn detach_waits_behind_an_alternate_session() {
    let mut model = Model::new();
    model.class = 1;
    let detach = model.request(0x1000, 0x2c01, 0, 0);
    assert_eq!(route(&mut model, detach), 0);
    assert_eq!(model.deferred_count, 1);
    assert!(model.events.is_empty());
}

#[test]
fn a_full_deferred_queue_refuses() {
    let mut model = Model::new();
    model.class = 1;
    for slot in 0..48 {
        model.deferred[slot] = Some((vec![1, 0x2c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], vec![]));
    }
    let read = model.request(0x1000, 0x2c18, 0, 0);
    assert_eq!(route(&mut model, read), -255);
}

#[test]
fn the_interceptor_records_completes_and_wakes() {
    let mut model = Model::new();
    model.saved = 0x5000;
    intercept(&mut model, 3, 0x21);
    assert_eq!(model.open_result, (3, 0x21));
    assert_eq!(model.saved, 0);
    assert_eq!(model.events, [Event::Complete(0x5000, 3, 0x21), Event::Wake(MEDIAMSG_TASK)]);
}

#[test]
fn the_worker_table_holds_the_open_worker_first_and_no_unknown_code() {
    assert_eq!(worker(RequestCode::OPEN), Some(0x7115a4));
    assert_eq!(worker(RequestCode(0x2c26)), Some(0x715a58));
    assert_eq!(worker(RequestCode(0x2c2d)), None);
    assert_eq!(worker(RequestCode(0)), None);
}

#[test]
fn worker_rows_follow_the_stock_table_order() {
    assert_eq!(worker_row(RequestCode::OPEN), Some(WorkerRow { row: 0, worker: 0x7115a4 }));
    assert_eq!(worker_row(RequestCode::ATTACH), Some(WorkerRow { row: 18, worker: 0x7120d8 }));
    assert_eq!(worker_row(RequestCode(0x2c12)), Some(WorkerRow { row: 33, worker: 0x712580 }));
    assert_eq!(worker_row(RequestCode(0x2c2d)), None);
}

/// The routing as it was before the drain became iterative: a replayed close that empties the
/// open set drains the queue from inside its own replay.
mod recursive {
    use crate::routing::*;

    fn pass<P: Mediamsg>(port: &mut P, header: Header, blocked: SessionClass) -> i32 {
        if port.class() == blocked { defer(port, header) } else { forward(port, header) }
    }

    fn open<P: Mediamsg>(port: &mut P, header: Header, blocked: SessionClass, class: SessionClass) -> i32 {
        let payload = port.payload(header);
        if port.class() == blocked {
            defer(port, header);
            return 0;
        }
        port.set_saved_callback(port.word(payload));
        port.set_word(payload, port.interceptor());
        let sent = forward(port, header);
        if sent != 0 {
            return sent;
        }
        if port.sleep() != 0 {
            return -255;
        }
        let (status, handle) = port.open_result();
        if status != 0 {
            return 0;
        }
        if !(0..OPEN_SET_SLOTS).any(|slot| port.open_handle(slot) == handle) {
            let slot = (0..OPEN_SET_SLOTS).find(|&slot| port.open_handle(slot) == 0).unwrap();
            port.set_open_handle(slot, handle);
            port.set_open_count(port.open_count().wrapping_add(1));
        }
        port.set_class(class);
        0
    }

    fn close<P: Mediamsg>(port: &mut P, header: Header, blocked: SessionClass, handle: u32) -> i32 {
        if port.class() == blocked {
            defer(port, header);
            return 0;
        }
        let sent = forward(port, header);
        if sent != 0 {
            return sent;
        }
        if let Some(slot) = (0..OPEN_SET_SLOTS).find(|&slot| port.open_handle(slot) == handle) {
            port.set_open_handle(slot, 0);
            port.set_open_count(port.open_count().wrapping_sub(1));
        }
        if port.open_count() != 0 {
            return 0;
        }
        port.set_class(SessionClass::IDLE);
        for slot in 0..DEFERRED_SLOTS {
            let pending = port.deferred_count();
            if pending == 0 {
                break;
            }
            if port.deferred_code(slot).0 != 0 {
                port.set_deferred_count(pending.wrapping_sub(1));
                let copy = port.take_deferred(slot, &mut ReplayRequest::new());
                if route(port, copy) != 0 {
                    break;
                }
            }
        }
        0
    }

    fn detach<P: Mediamsg>(port: &mut P, header: Header) -> i32 {
        if port.class() == SessionClass::ALTERNATE {
            return defer(port, header);
        }
        let sent = forward(port, header);
        port.set_open_result(0, 0);
        port.set_open_count(0);
        port.set_saved_callback(0);
        port.clear_open_set();
        port.set_class(SessionClass::IDLE);
        sent
    }

    pub fn route<P: Mediamsg>(port: &mut P, header: Header) -> i32 {
        let handle = |port: &P| port.word(port.payload(header).wrapping_add(4));
        match port.code(header).0 {
            0x2c01 => detach(port, header),
            0x2c17 => open(port, header, SessionClass::ALTERNATE, SessionClass::PRIMARY),
            0x2c2d => open(port, header, SessionClass::PRIMARY, SessionClass::ALTERNATE),
            0x2c1a | 0x2c1b | 0x2c1d => {
                let handle = handle(port);
                close(port, header, SessionClass::ALTERNATE, handle)
            }
            0x2c30 => {
                let handle = handle(port);
                close(port, header, SessionClass::PRIMARY, handle)
            }
            0x2c2e | 0x2c2f | 0x2c31..=0x2c34 => pass(port, header, SessionClass::PRIMARY),
            _ => pass(port, header, SessionClass::ALTERNATE),
        }
    }
}

/// A deferred slot holding a request with an 8-byte payload {callback 0, handle}.
fn deferred_entry(code: u16, handle: u32) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut header = code.to_le_bytes().to_vec();
    header.extend([0, 0]);
    header.extend(8u32.to_le_bytes());
    header.extend(0u32.to_le_bytes());
    let mut payload = 0u32.to_le_bytes().to_vec();
    payload.extend(handle.to_le_bytes());
    Some((header, payload))
}

type Observed = (i32, Vec<Event>, u32, (u32, u32), u32, u32, [u32; 20], Vec<Option<(Vec<u8>, Vec<u8>)>>, u32, usize, usize);

fn observe(model: &mut Model, header: Header, route: fn(&mut Model, Header) -> i32) -> Observed {
    let result = route(model, header);
    (
        result,
        model.events.clone(),
        model.class,
        model.open_result,
        model.open_count,
        model.saved,
        model.open_set,
        model.deferred.clone(),
        model.deferred_count,
        model.sends,
        model.sleeps.len(),
    )
}

/// Routes `header` through the iterative and the recursive routing from the same state.
fn both(model: &Model, header: Header) -> (Observed, Observed) {
    let iterative = observe(&mut model.clone(), header, route::<Model>);
    let reference = observe(&mut model.clone(), header, recursive::route::<Model>);
    (iterative, reference)
}

#[test]
fn a_replayed_request_that_defers_again_is_replayed_by_the_nested_drain() {
    let mut model = Model::new();
    model.class = SessionClass::PRIMARY.0;
    model.open_set[0] = 0x77;
    model.open_count = 1;
    model.deferred[0] = deferred_entry(0x2c17, 0);
    model.deferred[1] = deferred_entry(0x2c2e, 0x88);
    model.deferred[2] = deferred_entry(0x2c1a, 0x88);
    model.deferred_count = 3;
    model.sleeps.push((0, 0, 0x88));
    let close = model.request(0x1000, 0x2c1a, 0, 0x77);
    let (iterative, reference) = both(&model, close);
    assert_eq!(iterative, reference);
    let (result, events, class, _, open_count, _, _, deferred, deferred_count, _, _) = iterative;
    assert_eq!(result, 0);
    assert_eq!(
        events,
        [
            Event::Send(0x2c1a, MEDIAMSG_TASK, MEDIA_TASK),
            Event::Send(0x2c17, MEDIAMSG_TASK, MEDIA_TASK),
            Event::Sleep,
            Event::Send(0x2c1a, MEDIAMSG_TASK, MEDIA_TASK),
            Event::Send(0x2c18, MEDIAMSG_TASK, MEDIA_TASK),
        ]
    );
    assert_eq!((class, open_count, deferred_count), (0, 0, 0));
    assert!(deferred.iter().all(Option::is_none));
}

#[test]
fn forty_eight_deferred_closes_each_drain_inside_the_last() {
    let mut model = Model::new();
    model.class = SessionClass::PRIMARY.0;
    for slot in 0..DEFERRED_SLOTS {
        model.deferred[slot] = deferred_entry(0x2c1a, 0x100 + slot as u32);
    }
    model.deferred_count = DEFERRED_SLOTS as u32;
    let close = model.request(0x1000, 0x2c1a, 0, 0x77);
    let (iterative, reference) = both(&model, close);
    assert_eq!(iterative, reference);
    assert_eq!(iterative.0, 0);
    assert_eq!(iterative.1, vec![Event::Send(0x2c1a, MEDIAMSG_TASK, MEDIA_TASK); DEFERRED_SLOTS + 1]);
    assert_eq!(iterative.8, 0);
}

#[test]
fn a_full_queue_of_alternate_requests_replays_in_slot_order() {
    let mut model = Model::new();
    model.class = SessionClass::PRIMARY.0;
    model.open_set[0] = 0x77;
    model.open_count = 1;
    for slot in 0..DEFERRED_SLOTS {
        model.deferred[slot] = deferred_entry(0x2c2e + (slot % 2) as u16, 0x77);
    }
    model.deferred_count = DEFERRED_SLOTS as u32;
    model.failing_sends = vec![20];
    let close = model.request(0x1000, 0x2c1a, 0, 0x77);
    let (iterative, reference) = both(&model, close);
    assert_eq!(iterative, reference);
    assert_eq!(iterative.9, 21);
    assert_eq!(iterative.8, DEFERRED_SLOTS as u32 - 20);
}

#[test]
fn generated_queues_route_as_the_recursive_routing_did() {
    const CODES: [u16; 11] = [0x2c01, 0x2c17, 0x2c2d, 0x2c1a, 0x2c1b, 0x2c1d, 0x2c30, 0x2c2e, 0x2c18, 0x2c31, 0x2c19];
    let mut seed: u64 = 0x2c1a_2c30;
    let mut next = move |bound: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % bound
    };
    for _ in 0..4000 {
        let mut model = Model::new();
        model.class = next(3) as u32;
        for slot in 0..4 {
            if next(2) == 0 {
                model.open_set[slot] = 1 + next(4) as u32;
            }
        }
        model.open_count = model.open_set.iter().filter(|&&handle| handle != 0).count() as u32;
        let filled = next(DEFERRED_SLOTS as u64 + 1);
        for slot in 0..DEFERRED_SLOTS {
            if next(DEFERRED_SLOTS as u64) < filled {
                model.deferred[slot] = deferred_entry(CODES[next(CODES.len() as u64) as usize], 1 + next(4) as u32);
                model.deferred_count += 1;
            }
        }
        for _ in 0..200 {
            model.sleeps.push((if next(10) == 0 { 1 } else { 0 }, if next(5) == 0 { 2 } else { 0 }, 1 + next(4) as u32));
        }
        model.failing_sends = (0..next(3)).map(|_| next(30) as usize).collect();
        let request = model.request(0x1000, CODES[next(CODES.len() as u64) as usize], 0, 1 + next(4) as u32);
        let (iterative, reference) = both(&model, request);
        assert_eq!(iterative, reference);
    }
}
