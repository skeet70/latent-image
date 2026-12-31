//! `software-camera FOLDER`: the owned descriptors and copy task as a USB device of this kernel, with FOLDER for a card.
//!
//! It needs the dummy_hcd and raw_gadget modules and root; `vm.nix` has them. A file whose name begins with `FAIL` cannot be read past its middle.

mod folder;
mod gadget;

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use folder::{Folder, Order};
use gadget::{Event, Gadget};
use xm1_usb::control::{Bus, Request, Setup};
use xm1_usb::copy::{Buffer, FileHandle, Message, Port, Task, PIECE_BYTES};
use xm1_usb::descriptors::{Descriptor, Personality, Speed, LONGEST};
use xm1_usb::device::{Transaction, TransferState};
use xm1_usb::list::List;
use xm1_usb::ptp::{Battery, Camera, File, FolderIndex, Kind, Space, Taken};
use xm1_usb::readback::Build;

const PACKET: usize = 512;
const FRONT_BYTES: usize = 1 << 20;
const FOLDERS: usize = 900;
const FILES: usize = 100_000;
const NO_TIME: Taken = Taken { year: 1980, month: 1, day: 1, hour: 0, minute: 0, second: 0 };

#[derive(Clone, Copy, PartialEq, Eq)]
struct Number(u32);

enum Post {
    Packet(Vec<u8>),
    Sent(Number),
    /// The sender goes on when the task has dealt with it.
    FromBus(Message<'static>, Sender<()>),
    FromCard(Message<'static>),
    Claimed,
}

struct Transfer {
    number: Number,
    data: Vec<u8>,
    empty_packet: bool,
}

struct Computer {
    gadget: Arc<Gadget>,
    posts: Sender<Post>,
    orders: Sender<Order>,
    transfers: Sender<Transfer>,
    last: Number,
    buffers: Arc<[Mutex<Vec<u8>>; 2]>,
    state: Arc<Mutex<TransferState>>,
}

impl Computer {
    fn start(&mut self, data: Vec<u8>, empty_packet: bool) {
        self.last.0 += 1;
        self.gadget.start_sending();
        self.transfers.send(Transfer { number: self.last, data, empty_packet }).unwrap();
    }
}

impl Port for Computer {
    fn camera(&self) -> Camera {
        Camera::Free
    }
    fn battery(&self) -> Battery {
        Battery::Full
    }
    fn space(&self) -> Option<Space> {
        Some(Space { capacity: 32 << 30, free: 16 << 30 })
    }
    fn packet_bytes(&self) -> usize {
        PACKET
    }
    fn claim(&mut self) {
        eprintln!("camera: playback closes");
        self.posts.send(Post::Claimed).unwrap();
    }
    fn release(&mut self) {
        eprintln!("camera: live view");
    }
    fn find(&mut self, folder: Option<[u8; 8]>) {
        self.orders.send(Order::Find(folder)).unwrap();
    }
    fn find_next(&mut self) {
        self.orders.send(Order::FindNext).unwrap();
    }
    fn open(&mut self, folder: [u8; 8], name: [u8; 12]) {
        self.orders.send(Order::Open(folder, name)).unwrap();
    }
    fn position(&mut self, _: FileHandle, offset: u32) {
        self.orders.send(Order::Position(offset)).unwrap();
    }
    fn read(&mut self, _: FileHandle, bytes: u32, to: Buffer) {
        self.orders.send(Order::Read(bytes, to)).unwrap();
    }
    fn close(&mut self, _: FileHandle) {
        self.orders.send(Order::Close).unwrap();
    }
    fn copy_from(&self, buffer: Buffer, to: &mut [u8]) {
        to.copy_from_slice(&self.buffers[buffer as usize].lock().unwrap()[..to.len()]);
    }
    fn send_front(&mut self, bytes: &[u8], empty_packet: bool) {
        self.start(bytes.to_vec(), empty_packet);
    }
    fn send(&mut self, buffer: Buffer, bytes: u32, empty_packet: bool) {
        let data = self.buffers[buffer as usize].lock().unwrap()[..bytes as usize].to_vec();
        self.start(data, empty_packet);
    }
    fn drop_transfers(&mut self) {
        self.last.0 += 1;
        self.gadget.stop_sending();
    }
    fn halt(&mut self) {
        eprintln!("camera: halted");
        self.gadget.halt();
    }
    fn ready(&mut self) {
        *self.state.lock().unwrap() = TransferState::Ready;
    }
    fn notify(&mut self, _: &[u8; 16]) {}
}

/// Starts the threads of the card, of both bulk endpoints and of the task.
fn serve(gadget: &Arc<Gadget>, folder: &str, state: &Arc<Mutex<TransferState>>) -> Sender<Post> {
    let (posts, messages) = channel();
    let (orders, taken) = channel();
    let (transfers, waiting) = channel::<Transfer>();
    let buffers = Arc::new([(); 2].map(|()| Mutex::new(vec![0; PIECE_BYTES as usize])));

    let (mut card, filled, answers) = (Folder::new(folder.as_ref()), buffers.clone(), posts.clone());
    std::thread::spawn(move || {
        for order in taken {
            answers.send(Post::FromCard(card.carry_out(order, &filled))).unwrap();
        }
    });

    let (sender, done) = (gadget.clone(), posts.clone());
    std::thread::spawn(move || {
        sender.this_thread_sends();
        for transfer in waiting {
            let sent = sender.give(&transfer.data, transfer.empty_packet).is_some();
            sender.sending_is_over();
            if sent {
                done.send(Post::Sent(transfer.number)).unwrap();
            } else {
                eprintln!("camera: broken off");
            }
        }
    });

    let (taker, packets) = (gadget.clone(), posts.clone());
    std::thread::spawn(move || {
        let mut packet = [0; PACKET];
        loop {
            if let Some(count) = taker.take(&mut packet) {
                packets.send(Post::Packet(packet[..count].to_vec())).unwrap();
            }
        }
    });

    let (gadget, own, state) = (gadget.clone(), posts.clone(), state.clone());
    std::thread::spawn(move || {
        let mut port = Computer { gadget, posts: own, orders, transfers, last: Number(0), buffers, state };
        let empty = File { folder: FolderIndex(0), kind: Kind::Photo, name: [0; 12], bytes: 0, taken: NO_TIME, thumbnail: false };
        let list = List::new(vec![[0; 8]; FOLDERS].leak(), vec![empty; FILES].leak());
        let mut task = Task::new(list, vec![0; FRONT_BYTES].leak());
        for post in messages {
            match post {
                Post::Packet(packet) => {
                    eprintln!("camera: {:02x}{:02x}", packet[7], packet[6]);
                    task.handle(Message::Packet(&packet), &mut port);
                }
                Post::Sent(number) if number == port.last => task.handle(Message::Sent, &mut port),
                Post::Sent(_) => {}
                Post::FromCard(message) => task.handle(message, &mut port),
                Post::Claimed => task.handle(Message::Claimed(true), &mut port),
                Post::FromBus(message, dealt_with) => {
                    task.handle(message, &mut port);
                    dealt_with.send(()).unwrap();
                }
            }
        }
    });
    posts
}

fn main() {
    let folder = std::env::args().nth(1).expect("usage: software-camera FOLDER");
    let gadget = Arc::new(Gadget::new());
    let state = Arc::new(Mutex::new(TransferState::Ready));
    let mut task: Option<Sender<Post>> = None;
    let mut bus = Bus::Default;
    let tell = |task: &Option<Sender<Post>>, message| {
        if let Some(task) = task {
            let (dealt_with, waits) = channel();
            task.send(Post::FromBus(message, dealt_with)).unwrap();
            waits.recv().unwrap();
        }
    };
    loop {
        let setup = match gadget.event() {
            Event::Control(setup) => setup,
            Event::Gone => {
                tell(&task, Message::Reset);
                continue;
            }
            Event::Other => continue,
        };
        if bus == Bus::Default {
            // This kernel answers the address itself.
            bus = Bus::Addressed;
        }
        let setup = Setup::parse(setup);
        let length = usize::from(setup.length);
        match Request::read(&setup, bus, Personality::Camera) {
            Some(Request::Describe(what)) => {
                let mut bytes = [0; LONGEST];
                match Personality::Camera.describe(what, Speed::High, Build(1), &mut bytes) {
                    Some(count) => gadget.reply(&bytes[..count.min(length)]),
                    None => gadget.refuse(),
                }
            }
            Some(Request::DeviceStatus) => gadget.reply(&[1, 0]),
            Some(Request::InterfaceStatus | Request::ControlStatus | Request::EndpointStatus(_)) => gadget.reply(&[0, 0]),
            Some(Request::Configuration) => gadget.reply(&[u8::from(bus == Bus::Configured)]),
            Some(Request::Alternative) => gadget.reply(&[0]),
            Some(Request::Configure) => {
                if task.is_none() {
                    let mut bytes = [0; LONGEST];
                    let count = Personality::Camera.describe(Descriptor::Configuration, Speed::High, Build(1), &mut bytes).unwrap();
                    gadget.enable(&bytes[18..count]);
                    task = Some(serve(&gadget, &folder, &state));
                }
                gadget.configured();
                bus = Bus::Configured;
                gadget.accept(0);
            }
            Some(Request::Cancel) => {
                *state.lock().unwrap() = TransferState::Cancelled;
                let bytes = gadget.accept(6);
                let transaction = Transaction(u32::from_le_bytes(bytes[2..6].try_into().unwrap()));
                eprintln!("camera: cancelled {transaction:?}");
                tell(&task, Message::Cancelled(transaction));
            }
            Some(Request::TransferState) => {
                let [low, high] = state.lock().unwrap().code().to_le_bytes();
                gadget.reply(&[4, 0, low, high]);
            }
            Some(Request::ResetTransfer) => {
                eprintln!("camera: transfers reset");
                tell(&task, Message::Reset);
                gadget.accept(0);
            }
            Some(Request::NoChange | Request::ChooseAlternative) => gadget.accept(0).truncate(0),
            other => {
                eprintln!("camera: refused {setup:?}, {other:?}");
                gadget.refuse();
            }
        }
    }
}
