#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Colour {
    Green,
    Red,
}

/// A light by stock's row number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lamp {
    Status,
    /// With the configuration item of its brightness.
    Front(u16),
    Pin15_1,
}
impl Lamp {
    pub(crate) const fn new(row: u32) -> Option<Self> {
        Some(match row {
            0 => Self::Front(0x29c),
            1 => Self::Status,
            2 => Self::Front(0x28d),
            3..=7 => Self::Front(0x292 + (row as u16 - 3)),
            9..=11 => Self::Front(0x299 + (row as u16 - 9)),
            13 => Self::Front(0x29f),
            16 => Self::Pin15_1,
            _ => return None,
        })
    }
    pub(crate) const fn channel(self) -> Channel {
        match self { Self::Status => Channel::Status, Self::Front(_) => Channel::Front, Self::Pin15_1 => Channel::Pin15_1 }
    }
    const fn light(self) -> Light {
        match self { Self::Status => Light::Status(Colour::Green), Self::Front(level) => Light::Front(level), Self::Pin15_1 => Light::Pin15_1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    Status = 0,
    Front = 1,
    Pin15_1 = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Light {
    Status(Colour),
    Front(u16),
    Pin15_1,
}

const GREEN: Light = Light::Status(Colour::Green);
const RED: Light = Light::Status(Colour::Red);

/// What the status lamp shows. The other lights have one look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Look {
    Green = 0,
    Both = 1,
    /// Red blinks beside a lit green.
    GreenAndRed = 2,
    Red = 3,
}
impl Look {
    pub(crate) const fn new(number: u32) -> Option<Self> {
        Some(match number { 0 => Self::Green, 1 => Self::Both, 2 => Self::GreenAndRed, 3 => Self::Red, _ => return None })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Blink {
    pub(crate) lit: u32,
    pub(crate) dark: u32,
}

/// One light's last request. The timer's handle is the platform's.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct Request {
    pub(crate) row: u32,
    pub(crate) look: u32,
    pub(crate) blink: Blink,
    /// 1 while the time in `dark` runs.
    pub(crate) phase: u32,
}

pub(crate) trait Board {
    fn lit(&mut self, light: Light) -> bool;
    fn set(&mut self, light: Light, lit: bool);
    fn timer_runs(&mut self, channel: Channel) -> bool;
    fn start_timer(&mut self, channel: Channel, milliseconds: u32, repeats: bool);
    fn stop_timer(&mut self, channel: Channel);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refused;

fn stop_timer(board: &mut impl Board, channel: Channel) {
    if board.timer_runs(channel) { board.stop_timer(channel); }
}
fn change(board: &mut impl Board, light: Light, was: bool, lit: bool) {
    if was != lit { board.set(light, lit); }
}
fn turn(board: &mut impl Board, light: Light, lit: bool) {
    let was = board.lit(light);
    change(board, light, was, lit);
}

pub(crate) fn stop(board: &mut impl Board, lamp: Lamp) {
    stop_timer(board, lamp.channel());
    turn(board, lamp.light(), false);
    if lamp == Lamp::Status { turn(board, RED, false); }
}

/// `lit` 0 turns the light off, and `dark` 0 keeps it lit.
pub(crate) fn start(board: &mut impl Board, request: &mut Request, row: u32, look: u32, blink: Blink) -> Result<(), Refused> {
    let lamp = Lamp::new(row).ok_or(Refused)?;
    request.row = row;
    if lamp == Lamp::Status {
        return start_status(board, request, Look::new(look).ok_or(Refused), look, blink);
    }
    let channel = lamp.channel();
    stop_timer(board, channel);
    if blink.lit == 0 { stop(board, lamp); }
    else if blink.dark == 0 { turn(board, lamp.light(), true); }
    else {
        let first = !board.lit(lamp.light());
        board.set(lamp.light(), first);
        begin(board, request, channel, look, blink, first);
        return Ok(());
    }
    (request.look, request.blink) = (look, blink);
    Ok(())
}

fn start_status(board: &mut impl Board, request: &mut Request, look: Result<Look, Refused>, number: u32, blink: Blink) -> Result<(), Refused> {
    let channel = Channel::Status;
    if blink.lit == 0 {
        // Turning one colour off leaves the other colour's blinking alone.
        match look? {
            Look::Green => {
                if request.look == Look::Green as u32 { stop_timer(board, channel); }
                turn(board, GREEN, false);
            }
            Look::Red => {
                if request.look == Look::Red as u32 { stop_timer(board, channel); }
                turn(board, RED, false);
            }
            Look::Both | Look::GreenAndRed => stop(board, Lamp::Status),
        }
        (request.look, request.blink) = (number, blink);
        return Ok(());
    }
    stop_timer(board, channel);
    let look = look?;
    let (green, red) = (board.lit(GREEN), board.lit(RED));
    if blink.dark == 0 {
        if look == Look::GreenAndRed { return Err(Refused); }
        change(board, GREEN, green, look != Look::Red);
        change(board, RED, red, look != Look::Green);
        (request.look, request.blink) = (number, blink);
        return Ok(());
    }
    let first_lit = match look {
        Look::Green => {
            change(board, RED, red, false);
            board.set(GREEN, !green);
            !green
        }
        Look::Both => {
            change(board, GREEN, green, true);
            change(board, RED, red, true);
            true
        }
        Look::Red => {
            change(board, GREEN, green, false);
            board.set(RED, !red);
            !red
        }
        Look::GreenAndRed if !green => {
            board.set(GREEN, true);
            red
        }
        Look::GreenAndRed => {
            board.set(RED, !red);
            !red
        }
    };
    begin(board, request, channel, number, blink, first_lit);
    Ok(())
}

fn begin(board: &mut impl Board, request: &mut Request, channel: Channel, look: u32, blink: Blink, lit: bool) {
    *request = Request { look, blink, phase: 0, ..*request };
    board.start_timer(channel, if lit { blink.lit } else { blink.dark }, blink.lit == blink.dark);
}

/// The timer of `channel` has ended.
#[inline(never)]
pub(crate) fn blink(board: &mut impl Board, request: &mut Request, channel: Channel) {
    let Some(lamp) = Lamp::new(request.row) else { return };
    if !board.timer_runs(channel) { return; }
    let Blink { lit, dark } = request.blink;
    if lit != dark {
        request.phase ^= 1;
        board.start_timer(channel, if request.phase == 0 { lit } else { dark }, false);
    }
    let light = lamp.light();
    if lamp != Lamp::Status {
        let lit = board.lit(light);
        return board.set(light, !lit);
    }
    let (green, red) = (board.lit(GREEN), board.lit(RED));
    match Look::new(request.look) {
        Some(Look::Green) => board.set(GREEN, !green),
        Some(Look::Both) => for colour in [GREEN, RED] { board.set(colour, !(green || red)); },
        Some(Look::GreenAndRed | Look::Red) => board.set(RED, !red),
        None => {}
    }
}
