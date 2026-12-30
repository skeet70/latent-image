//! Walks stock's wireless screens with every network request refused: each state that user and key events reach, each
//! refusal's event delivered as Task 4 delivers it.

#![no_std]

use core::ptr::{addr_of, addr_of_mut, copy_nonoverlapping, read_volatile, write_volatile};

const PLAYBACK_TASK: u8 = 4;
/// Stock's screen machines 90 to 94.
const MACHINES: u32 = 5;
const STATES: u32 = 0x14e_a5ac + 2 * 90;
const CURRENT: *mut Message = 0x14e_a6e4 as *mut Message;
/// The wireless screens' own record; the error is its word 0x98.
const SCREENS: u32 = 0x151_49a0;
/// All RAM that the machines and the screens write.
const RAM: [(u32, usize); 2] = [(0x14e_a400, 0x400), (0x151_4000, 0x800)];
/// The command that starts the network. Its second word names the record it fills.
const ENTER: u16 = 0x800;
const NETWORK_ANSWERS: u16 = 0xe600;
/// Its second word is the result a service command ends with.
const SERVICE_RESULT: u16 = 0x3408;
const QUEUED: usize = 32;
const NODES: usize = 256;
const LONGEST_PATH: usize = 32;

/// Stock's task message.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message {
    event: u16,
    from: u8,
    to: u8,
    length: u32,
    value: *const u32,
}

/// Commands and keys of the wireless screens, a timer's end, a dialog's two answers, and an event they do not name.
const INPUTS: [(u16, u32); 52] = {
    let mut inputs = [(1, 0); 52];
    let mut command = 0;
    while command < 22 {
        inputs[command] = (0x800 + command as u16, 0);
        inputs[22 + command] = (0x800 + command as u16, 1);
        command += 1;
    }
    inputs[44] = (0x1413, 0);
    inputs[45] = (0x1410, 0);
    inputs[46] = (0x1410, 1);
    inputs[47] = (0x1410, 2);
    inputs[48] = (0x1410, 3);
    inputs[49] = (0x1411, 0);
    inputs[50] = (0x1412, 0);
    inputs
};

unsafe extern "C" {
    fn stock_wireless_event() -> u32;
    static probe_refused_network: u32;
}

#[derive(Clone, Copy, PartialEq)]
struct Key {
    states: [u16; MACHINES as usize],
    first: u32,
    error: u32,
}

#[derive(Clone, Copy)]
struct Node {
    key: Key,
    from: usize,
    input: usize,
    leaves: bool,
    /// The node an input leads to plus one, or 0.
    next: [u16; INPUTS.len()],
}

/// The screens' answer when a command is finished and the next may come.
const STEP_DONE: u32 = 4;

#[repr(u32)]
#[derive(Clone, Copy)]
enum Problem {
    LostMessage = 1,
    EndlessRequests = 2,
    TooManyStates = 3,
    LongPath = 4,
}

#[repr(C)]
pub struct Report {
    /// Set once every state has been walked.
    done: u32,
    walked: u32,
    nodes: u32,
    steps: u32,
    requests: u32,
    answers: u32,
    most_answers: u32,
    without_exit: u32,
    problem: u32,
    problem_detail: u32,
    answered: [u32; 32],
    /// Exits by the value the screens end with.
    ended: [u32; 16],
    stuck: [[u16; 8]; 16],
    /// Each event of the inputs that led to a request: the event, its value, what the screens returned and their states.
    trail: [[u16; 8]; 128],
    trailed: u32,
}

impl Report {
    unsafe fn note(&mut self, event: u16, value: u32, returned: u32) {
        if let Some(row) = self.trail.get_mut(self.trailed as usize) {
            (row[0], row[1], row[2]) = (event, value as u16, returned as u16);
            row[3..].copy_from_slice(&key().states);
            self.trailed += 1;
        }
    }
}

struct Queue {
    messages: [(u8, u16, u32); QUEUED],
    taken: usize,
    held: usize,
}

static mut QUEUE: Queue = Queue { messages: [(0, 0, 0); QUEUED], taken: 0, held: 0 };
static mut START: [[u32; 0x800]; 2] = [[0; 0x800]; 2];
static mut GRAPH: [Node; NODES] = [Node { key: Key { states: [0; MACHINES as usize], first: 0, error: 0 }, from: 0, input: 0, leaves: false, next: [0; INPUTS.len()] }; NODES];
static mut PAYLOAD: [u32; 64] = [0; 64];
static mut ENTERED: [u32; 64] = [0; 64];
#[no_mangle]
static mut xm1_probe_picture: [u32; 512] = [0; 512];
#[no_mangle]
static mut xm1_probe_report: Report = unsafe { core::mem::zeroed() };

/// In place of stock's send.
#[no_mangle]
unsafe extern "C" fn xm1_probe_send(to: u32, message: &Message) -> u32 {
    let queue = &mut *addr_of_mut!(QUEUE);
    if queue.held < QUEUED {
        let value = message.value.add(if message.event == SERVICE_RESULT { 1 } else { 0 });
        queue.messages[queue.held] = (to as u8, message.event, if message.length == 0 { 0 } else { *value });
    }
    queue.held += 1;
    0
}

unsafe fn deliver(event: u16, value: u32) -> u32 {
    let payload = &mut *addr_of_mut!(PAYLOAD);
    payload.fill(value);
    if event == ENTER {
        payload[1] = addr_of_mut!(ENTERED) as u32;
    }
    write_volatile(CURRENT, Message { event, from: 0, to: PLAYBACK_TASK, length: 4 * payload.len() as u32, value: payload.as_ptr() });
    stock_wireless_event()
}

unsafe fn restart() {
    for (index, (address, words)) in RAM.into_iter().enumerate() {
        copy_nonoverlapping((*addr_of!(START))[index].as_ptr(), address as *mut u32, words);
    }
}

/// One input and every event that follows from it. Some value when the screens end.
unsafe fn step(input: usize, report: &mut Report) -> Result<Option<u32>, (Problem, u32)> {
    let queue = addr_of_mut!(QUEUE);
    (*queue).taken = 0;
    (*queue).held = 0;
    let (event, value) = INPUTS[input];
    let mut ended = deliver(event, value);
    if (*queue).held > 0 {
        report.note(event, value, ended);
    }
    let mut answers = 0;
    while (*queue).taken < (*queue).held {
        if (*queue).held > QUEUED {
            return Err((Problem::EndlessRequests, input as u32));
        }
        let (to, event, value) = (*queue).messages[(*queue).taken];
        (*queue).taken += 1;
        if to != PLAYBACK_TASK {
            return Err((Problem::LostMessage, u32::from(to) << 16 | u32::from(event)));
        }
        if event & 0xffe0 == NETWORK_ANSWERS {
            answers += 1;
            report.answered[usize::from(event & 31)] += 1;
        }
        let end = deliver(event, value);
        report.note(event, value, end);
        if ended == 0 || ended == STEP_DONE {
            ended = end;
        }
    }
    report.answers += answers;
    report.most_answers = report.most_answers.max(answers);
    Ok((ended != 0 && ended != STEP_DONE).then_some(ended))
}

unsafe fn key() -> Key {
    let mut states = [0; MACHINES as usize];
    for (index, state) in states.iter_mut().enumerate() {
        *state = read_volatile((STATES as *const u16).add(index));
    }
    Key { states, first: read_volatile(SCREENS as *const u32), error: read_volatile((SCREENS + 0x98) as *const u32) }
}

/// Walks one state's inputs. The caller keeps this unit's memory from one call to the next.
unsafe fn walk(report: &mut Report) -> Result<(), (Problem, u32)> {
    let graph = &mut *addr_of_mut!(GRAPH);
    if report.nodes == 0 {
        for (index, (address, words)) in RAM.into_iter().enumerate() {
            copy_nonoverlapping(address as *const u32, (*addr_of_mut!(START))[index].as_mut_ptr(), words);
        }
        graph[0].key = key();
        report.nodes = 1;
    }
    let (mut known, at) = (report.nodes as usize, report.walked as usize);
    if at < known {
        for input in 0..INPUTS.len() {
            restart();
            let mut path = [0; LONGEST_PATH];
            let (mut length, mut node) = (0, at);
            while node != 0 {
                *path.get_mut(length).ok_or((Problem::LongPath, at as u32))? = graph[node].input;
                length += 1;
                node = graph[node].from;
            }
            let mut unused: Report = core::mem::zeroed();
            for &earlier in path[..length].iter().rev() {
                step(earlier, &mut unused)?;
            }
            let before = read_volatile(addr_of!(probe_refused_network));
            let ended = step(input, report)?;
            report.steps += 1;
            report.requests += read_volatile(addr_of!(probe_refused_network)) - before;
            if let Some(value) = ended {
                report.ended[value.min(15) as usize] += 1;
                graph[at].leaves = true;
                continue;
            }
            let reached = key();
            let next = match graph[..known].iter().position(|node| node.key == reached) {
                Some(next) => next,
                None => {
                    let node = graph.get_mut(known).ok_or((Problem::TooManyStates, at as u32))?;
                    (node.key, node.from, node.input) = (reached, at, input);
                    known += 1;
                    known - 1
                }
            };
            graph[at].next[input] = next as u16 + 1;
        }
        report.walked += 1;
        report.nodes = known as u32;
        return Ok(());
    }
    report.done = 1;
    loop {
        let mut changed = false;
        for index in 0..known {
            if !graph[index].leaves && graph[index].next.iter().any(|&next| next != 0 && graph[usize::from(next) - 1].leaves) {
                graph[index].leaves = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for node in graph[..known].iter().filter(|node| !node.leaves) {
        if let Some(row) = report.stuck.get_mut(report.without_exit as usize) {
            row[..5].copy_from_slice(&node.key.states);
            (row[5], row[6], row[7]) = (node.key.first as u16, node.key.error as u16, node.input as u16);
        }
        report.without_exit += 1;
    }
    Ok(())
}

#[no_mangle]
unsafe extern "C" fn xm1_probe_walk() -> u32 {
    let report = &mut *addr_of_mut!(xm1_probe_report);
    match walk(report) {
        Ok(()) => 0,
        Err((problem, detail)) => {
            (report.problem, report.problem_detail) = (problem as u32, detail);
            problem as u32
        }
    }
}

/// One request at each refused entry with stock's own callback, and the event that comes of it.
#[repr(C)]
pub struct Asked {
    entry: u32,
    registers: [u32; 4],
    returned: u32,
    messages: u32,
    to: u32,
    event: u32,
    value: u32,
}

#[no_mangle]
unsafe extern "C" fn xm1_probe_ask(rows: *mut Asked, count: usize) -> u32 {
    for index in 0..count {
        let row = &mut *rows.add(index);
        let queue = &mut *addr_of_mut!(QUEUE);
        (queue.taken, queue.held) = (0, 0);
        let entry: extern "C" fn(u32, u32, u32, u32) -> u32 = core::mem::transmute(row.entry);
        let [a, b, c, d] = row.registers;
        row.returned = entry(a, b, c, d);
        row.messages = queue.held as u32;
        let (to, event, value) = queue.messages[0];
        (row.to, row.event, row.value) = (to.into(), event.into(), value);
    }
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
