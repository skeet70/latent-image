//! The playback request block at 0x014ea6e4 keeps its stock layout while stock builds, copies and
//! reads it by offset: the queue-4 receive writes the message code halfword at +0 and copies the
//! payload to 0x014ea6f0. Owned machines name what they read through these views.

pub const BLOCK: u32 = 0x014e_a6e4;
pub const PAYLOAD: u32 = BLOCK + 0xc;

/// Payload words of message 0x119, by offset: the words its stock builder (image 5 0x00db2fc0)
/// stores, named by the builder argument word each copies. The other 148 of its 196 payload bytes
/// are unspecified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Message119 {
    Argument18 = 0x00,
    Argument1c = 0x04,
    Argument14 = 0x18,
    Argument10 = 0x1c,
    /// Argument word 0; machine 7 routes on it.
    Event = 0x20,
    Argument04 = 0x24,
    Argument0c = 0x2c,
    /// The builder's own 0x119.
    Code = 0x48,
    Argument08 = 0x58,
    Argument20 = 0x60,
    Argument2c = 0xbc,
    Argument30 = 0xc0,
}

impl Message119 {
    pub const fn address(self) -> u32 {
        PAYLOAD + self as u32
    }
}

pub const MESSAGE119_BYTES: usize = 196;

/// The eleven caller-supplied words of the ordinary 0119 builder. The
/// twelfth word, Code, is the fixed message code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Message119Fields {
    pub argument18: u32,
    pub argument1c: u32,
    pub argument14: u32,
    pub argument10: u32,
    pub event: u32,
    pub argument04: u32,
    pub argument0c: u32,
    pub argument08: u32,
    pub argument20: u32,
    pub argument2c: u32,
    pub argument30: u32,
}

/// Owns the initialized-field proof and borrows the producer's original
/// extent. Its remaining bytes are opaque; no initialized slice is formed.
#[derive(Debug)]
pub struct Message119Payload<'a> {
    fields: Message119Fields,
    bytes: &'a [core::mem::MaybeUninit<u8>; MESSAGE119_BYTES],
}
impl<'a> Message119Payload<'a> {
    pub const CODE: u16 = 0x0119;
    pub fn fields(&self) -> &Message119Fields { &self.fields }
    pub fn bytes(&self) -> &'a [core::mem::MaybeUninit<u8>; MESSAGE119_BYTES] { self.bytes }
}

impl Message119Fields {
    pub fn encode<'a>(self, bytes: &'a mut [core::mem::MaybeUninit<u8>; MESSAGE119_BYTES]) -> Message119Payload<'a> {
        use Message119 as W;
        for (word, value) in [
            (W::Argument18, self.argument18), (W::Argument1c, self.argument1c),
            (W::Argument14, self.argument14), (W::Argument10, self.argument10),
            (W::Event, self.event), (W::Argument04, self.argument04),
            (W::Argument0c, self.argument0c), (W::Code, u32::from(Message119Payload::CODE)),
            (W::Argument08, self.argument08), (W::Argument20, self.argument20),
            (W::Argument2c, self.argument2c), (W::Argument30, self.argument30),
        ] {
            let offset = word as usize;
            for (byte, value) in bytes[offset..offset + 4].iter_mut().zip(value.to_le_bytes()) {
                byte.write(value);
            }
        }
        Message119Payload { fields: self, bytes }
    }
}
