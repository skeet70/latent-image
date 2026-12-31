//! `software-camera FOLDER`: the owned descriptors and picture transfer session as a USB device of this kernel, with FOLDER for a card.
//!
//! It needs the dummy_hcd and raw_gadget modules and root; `vm.nix` has them. A file whose name begins with `FAIL` cannot be read past its middle.

mod folder;
mod gadget;

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use folder::Folder;
use gadget::{Event, Gadget};
use xm1_usb::control::{Bus, Request, Setup};
use xm1_usb::descriptors::{Descriptor, Personality, Speed, LONGEST};
use xm1_usb::device::{Transaction, TransferState};
use xm1_usb::ptp::{ends_full, pieces, Battery, Camera, Outcome, Session, Step};
use xm1_usb::readback::Build;

const PACKET: usize = 512;
const PIECE: u32 = 1 << 20;
const WORKSPACE: usize = 1 << 20;

struct Shared {
    session: Session,
    state: TransferState,
    buffer: Vec<u8>,
}

struct Port {
    gadget: Gadget,
    card: Folder,
    shared: Mutex<Shared>,
}

fn main() {
    let folder = std::env::args().nth(1).expect("usage: software-camera FOLDER");
    let port = Arc::new(Port {
        gadget: Gadget::new(),
        card: Folder::read(folder.as_ref()),
        shared: Mutex::new(Shared { session: Session::new(), state: TransferState::Ready, buffer: vec![0; WORKSPACE] }),
    });
    let gadget = &port.gadget;
    let mut bus = Bus::Default;
    let mut serving = false;
    loop {
        let setup = match gadget.event() {
            Event::Control(setup) => setup,
            Event::Gone => {
                port.break_off(None);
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
                if !serving {
                    let mut bytes = [0; LONGEST];
                    let count = Personality::Camera.describe(Descriptor::Configuration, Speed::High, Build(1), &mut bytes).unwrap();
                    gadget.enable(&bytes[18..count]);
                    let (steps, taken) = channel();
                    let (taker, sender) = (port.clone(), port.clone());
                    std::thread::spawn(move || taker.take(&steps));
                    std::thread::spawn(move || sender.send(&taken));
                    serving = true;
                }
                gadget.configured();
                bus = Bus::Configured;
                gadget.accept(0);
            }
            Some(Request::Cancel) => {
                let bytes = gadget.accept(6);
                let transaction = Transaction(u32::from_le_bytes(bytes[2..6].try_into().unwrap()));
                eprintln!("camera: cancelled {transaction:?}");
                if port.break_off(Some(transaction)) {
                    port.shared.lock().unwrap().state = TransferState::Cancelled;
                }
            }
            Some(Request::TransferState) => {
                let mut shared = port.shared.lock().unwrap();
                let [low, high] = shared.state.code().to_le_bytes();
                if shared.state == TransferState::Cancelled {
                    shared.state = TransferState::Ready;
                }
                gadget.reply(&[4, 0, low, high]);
            }
            Some(Request::ResetTransfer) => {
                eprintln!("camera: transfers reset");
                port.break_off(None);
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

impl Port {
    /// Returns with nothing on the way to the computer, unless `cancelled` is not the last transaction.
    fn break_off(&self, cancelled: Option<Transaction>) -> bool {
        let last = self.shared.lock().unwrap().session.broken_off(cancelled);
        if last {
            self.gadget.stop_sending();
        }
        last
    }

    /// Commands, also while an answer is on its way.
    fn take(&self, steps: &Sender<Step>) {
        let mut packet = [0; PACKET];
        loop {
            let Some(count) = self.gadget.take(&mut packet) else { continue };
            let mut shared = self.shared.lock().unwrap();
            let Shared { session, buffer, .. } = &mut *shared;
            let step = session.packet(&packet[..count], PACKET, Camera::Free, Battery::Full, &self.card, buffer);
            eprintln!("camera: {:02x}{:02x} {step:?}", packet[7], packet[6]);
            drop(shared);
            match step {
                Step::Nothing => {}
                Step::Halt { .. } => self.halt(),
                step => {
                    if step == Step::Open {
                        self.gadget.stop_sending();
                    }
                    self.gadget.start_sending();
                    steps.send(step).unwrap();
                }
            }
        }
    }

    fn halt(&self) {
        self.gadget.stop_sending();
        self.gadget.halt();
    }

    fn send(&self, steps: &Receiver<Step>) {
        self.gadget.this_thread_sends();
        for mut step in steps {
            while step != Step::Nothing {
                step = match self.run(step) {
                    Some(Step::Halt { .. }) => {
                        eprintln!("camera: halted by the card");
                        self.gadget.sending_is_over();
                        self.gadget.halt();
                        Step::Nothing
                    }
                    Some(step) => step,
                    None => {
                        eprintln!("camera: broken off");
                        Step::Nothing
                    }
                };
            }
            self.gadget.sending_is_over();
        }
    }

    /// `None`: broken off.
    fn run(&self, step: Step) -> Option<Step> {
        let next = |change: &dyn Fn(&mut Session, &mut [u8]) -> Step| {
            let mut shared = self.shared.lock().unwrap();
            let Shared { session, buffer, .. } = &mut *shared;
            (!self.gadget.stopping()).then(|| change(session, buffer))
        };
        match step {
            Step::Nothing | Step::Halt { .. } => Some(step),
            Step::Open => next(&|session, buffer| session.opened(Outcome::Done, buffer)),
            Step::Send { bytes } | Step::Close { bytes } => {
                let data = self.shared.lock().unwrap().buffer[..bytes].to_vec();
                self.gadget.give(&data, ends_full(bytes, PACKET))?;
                next(&|session, buffer| session.sent(buffer))
            }
            Step::Thumbnail(index) => {
                let thumbnail = self.card.thumbnail(index);
                next(&|session, buffer| {
                    let bytes = thumbnail.as_ref().map(|bytes| {
                        buffer[12..12 + bytes.len()].copy_from_slice(bytes);
                        bytes.len()
                    });
                    session.thumbnail(bytes, buffer)
                })
            }
            Step::File(part) => {
                let head = self.shared.lock().unwrap().buffer[..12].to_vec();
                for piece in pieces(part, PIECE, PACKET) {
                    let Some(data) = self.card.part(part.file, piece.from, piece.bytes) else {
                        return next(&|session, _| session.failed());
                    };
                    let bytes = if piece.head { [&head[..], &data].concat() } else { data };
                    self.gadget.give(&bytes, piece.empty_packet)?;
                }
                next(&|session, buffer| session.sent(buffer))
            }
        }
    }
}
