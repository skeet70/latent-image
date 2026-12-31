//! A task over stubs of the kernel's calls: created, stopped where it waits for a message, and given one.

use std::collections::VecDeque;

use crate::{DeviceWrite, Fault, Stock, Suspended, RETURN};

/// Stubs keep their arguments here.
const KEPT: u32 = 0x7001_5000;
/// The waiting task's buffer and where it goes on.
const WAITING: u32 = KEPT;
/// Entry and argument.
const CREATED: u32 = KEPT + 0x10;
const TIMER_ENDED: u32 = KEPT + 0x20;
const TIMER_TIME: u32 = KEPT + 0x24;

/// No device of the camera.
const POSTS: u32 = 0xfff7_1000;
const BODY: u32 = POSTS + 4;

const NO_ERROR: u32 = 0xe3a0_0000;
const BACK: u32 = 0xe12f_ff1e;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    pub code: u16,
    pub body: Option<[u32; 4]>,
}

pub struct Task<'a> {
    machine: &'a Stock,
    task: Suspended,
    queue: VecDeque<Message>,
}

impl<'a> Task<'a> {
    pub fn prepare(stock: &mut Stock) {
        const QUEUE_CREATE: u32 = 0x0072_4cdc;
        const TASK_CREATE: u32 = 0x0072_5dd8;
        const POST: u32 = 0x0072_503c;
        const RECEIVE: u32 = 0x0072_5318;
        const TIMER_START: u32 = 0x0069_b328;
        const TIMER_CANCEL: u32 = 0x0069_b7a4;
        stock.add_devices(POSTS);
        stock.answer(QUEUE_CREATE, 0);
        // ldr r3, [pc, #20]; ldr r1, [r0, #16]; str r1, [r3]; ldr r1, [r0, #20]; str r1, [r3, #4]
        stock.write_words(TASK_CREATE, &[0xe59f_3014, 0xe590_1010, 0xe583_1000, 0xe590_1014, 0xe583_1004, NO_ERROR, BACK, CREATED]);
        // ldr r12, [pc, #56]; ldrh r2, [r1]; str r2, [r12]; ldr r1, [r1, #8]; cmp r1, #0; beq past the body;
        // four times ldr r2, [r1, #]; str r2, [r12, #4]
        stock.write_words(POST, &[
            0xe59f_c038, 0xe1d1_20b0, 0xe58c_2000, 0xe591_1008, 0xe351_0000, 0x0a00_0007,
            0xe591_2000, 0xe58c_2004, 0xe591_2004, 0xe58c_2004, 0xe591_2008, 0xe58c_2004, 0xe591_200c, 0xe58c_2004,
            NO_ERROR, BACK, POSTS,
        ]);
        // ldr r3, [pc, #8]; str r1, [r3]; str lr, [r3, #4]; ldr pc, [pc]
        stock.write_words(RECEIVE, &[0xe59f_3008, 0xe583_1000, 0xe583_e004, 0xe59f_f000, WAITING, RETURN]);
        // The handle becomes 1: ldr r12, [pc, #20]; str r2, [r12]; str r0, [r12, #4]; mov r0, #1; str r0, [r3]; mov r0, #0
        stock.write_words(TIMER_START, &[0xe59f_c014, 0xe58c_2000, 0xe58c_0004, 0xe3a0_0001, 0xe583_0000, NO_ERROR, BACK, TIMER_ENDED]);
        // ldr r1, [pc, #8]; mov r0, #0; str r0, [r1]
        stock.write_words(TIMER_CANCEL, &[0xe59f_1008, NO_ERROR, 0xe581_0000, BACK, TIMER_ENDED]);
    }

    /// Calls `create` and runs the task it creates to its first wait.
    pub fn new(machine: &'a Stock, create: u32, arguments: &[u32]) -> Result<Self, Fault> {
        machine.write_words(TIMER_ENDED, &[0, 0]);
        machine.call(create, arguments)?;
        let task = machine.words(CREATED, 2);
        machine.call(task[0], &task[1..])?;
        Ok(Self { machine, task: machine.suspended(), queue: VecDeque::new() })
    }

    /// Takes the posts out of the writes and queues them.
    pub fn take_posts(&mut self, writes: Vec<DeviceWrite>) -> Vec<DeviceWrite> {
        let mut others = Vec::new();
        let mut body = Vec::new();
        for write in writes {
            match write.address {
                POSTS => self.queue.push_back(Message { code: write.value as u16, body: None }),
                BODY => {
                    body.push(write.value);
                    if let Ok(words) = body[..].try_into() {
                        self.queue.back_mut().expect("a body follows its code").body = Some(words);
                        body.clear();
                    }
                }
                _ => others.push(write),
            }
        }
        others
    }

    pub fn next_message(&mut self) -> Option<Message> {
        self.queue.pop_front()
    }

    /// The task's own context stays apart from calls through `Stock::call_beside`.
    pub fn deliver(&mut self, message: Message) -> Result<(), Fault> {
        let waiting = self.machine.words(WAITING, 2);
        self.machine.write_words(waiting[0], &[message.code.into()]);
        if let Some(body) = message.body {
            let place = self.machine.words(waiting[0] + 8, 1)[0];
            self.machine.write_words(place, &body);
        }
        self.machine.resume(&self.task, waiting[1], 0)?;
        self.task = self.machine.suspended();
        Ok(())
    }

    /// The running timer's handler and its time.
    pub fn timer(&self) -> Option<(u32, u32)> {
        let timer = self.machine.words(TIMER_ENDED, 2);
        (timer[0] != 0).then_some((timer[0], timer[1]))
    }
}
