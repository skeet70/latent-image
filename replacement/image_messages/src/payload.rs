use core::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Callback(pub NonZeroU32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GuestAddress(pub NonZeroU32);

/// A stock record that is carried whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Block<const N: usize>(pub [u8; N]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PayloadError {
    Length,
    /// A word that has to be an address is 0.
    NoAddress,
}

trait Field: Sized {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError>;
    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8];
}

fn put<'a>(value: &[u8], out: &'a mut [u8]) -> &'a mut [u8] {
    out.iter_mut().zip(value).for_each(|(to, from)| *to = *from);
    out.get_mut(value.len()..).unwrap_or_default()
}

impl<const N: usize> Field for Block<N> {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError> {
        let (head, rest) = bytes.split_first_chunk::<N>().ok_or(PayloadError::Length)?;
        *bytes = rest;
        Ok(Self(*head))
    }

    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8] { put(&self.0, out) }
}

impl Field for u32 {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError> { Block::<4>::read(bytes).map(|word| Self::from_le_bytes(word.0)) }

    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8] { put(&self.to_le_bytes(), out) }
}

impl Field for Option<Callback> {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError> { u32::read(bytes).map(|word| NonZeroU32::new(word).map(Callback)) }

    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8] { self.map_or(0, |callback| callback.0.get()).write(out) }
}

impl Field for Callback {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError> { Option::<Self>::read(bytes)?.ok_or(PayloadError::NoAddress) }

    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8] { self.0.get().write(out) }
}

impl Field for GuestAddress {
    fn read(bytes: &mut &[u8]) -> Result<Self, PayloadError> { NonZeroU32::new(u32::read(bytes)?).map(Self).ok_or(PayloadError::NoAddress) }

    fn write<'a>(&self, out: &'a mut [u8]) -> &'a mut [u8] { self.0.get().write(out) }
}

macro_rules! payloads {
    ($($(#[$meta:meta])* $name:ident, $length:literal { $($(#[$doc:meta])* $field:ident: $type:ty,)* })*) => {
        $(
            $(#[$meta])*
            #[derive(Clone, Copy, Debug, Eq, PartialEq)]
            pub struct $name { $($(#[$doc])* pub $field: $type,)* }

            impl $name {
                pub const LENGTH: usize = $length;

                pub fn parse(bytes: &[u8]) -> Result<Self, PayloadError> {
                    if bytes.len() != Self::LENGTH { return Err(PayloadError::Length); }
                    let mut rest = bytes;
                    Ok(Self { $($field: <$type as Field>::read(&mut rest)?,)* })
                }

                pub fn encode(&self) -> [u8; $length] {
                    let mut bytes = [0; $length];
                    let out = &mut bytes[..];
                    $(let out = self.$field.write(out);)*
                    let _ = out;
                    bytes
                }
            }
        )*
    };
}

/// The optional fourth part of a display start. Stock leaves it 0 when the sender has none.
pub type ResultSlot = Block<12>;

payloads! {
    /// `0x3f13`
    ImageUnitStart, 12 {
        first: u32,
        second: u32,
        started: Callback,
    }

    /// `0x3f1a`. The record of 220 B is copied to a fixed place before the send.
    ExposureStatistics, 8 {
        /// Called with 3 when the statistics are ready, with another value after the release.
        progress: Callback,
        record: GuestAddress,
    }

    /// `0x3f26`
    LiveStart, 232 {
        started: Callback,
        settled: Callback,
        frame: Callback,
        configuration: Block<220>,
    }

    /// `0x3f27`
    LiveStop, 8 {
        first: u32,
        second: u32,
    }

    /// `0x3f42`
    MeteredFrames, 136 {
        configuration: Block<124>,
        started: Callback,
        ended: Callback,
        frame: Callback,
    }

    /// `0x3f43`
    MeteredFramesEnd, 4 {
        mode: u32,
    }

    /// `0x3f49`
    CaptureRequest, 176 {
        done: Callback,
        frame_ready: Option<Callback>,
        statistics_ready: Option<Callback>,
        completion_64: Option<Callback>,
        exposed: Callback,
        /// Reports to the client of the capture command.
        progress: Callback,
        exposure: Block<152>,
    }

    /// `0x3f4e`
    CaptureDisplay, 20 {
        areas: Block<20>,
    }

    /// `0x4002`
    DisplayRequest, 208 {
        output: Block<16>,
        dimensions: Block<24>,
        second_output: Block<16>,
        mode: Block<16>,
        configuration: Block<56>,
        channel: Block<56>,
        slot: ResultSlot,
        started: Callback,
        enabled: u32,
        value: u32,
    }

    /// `0x4004`
    MeteredDisplayRequest, 208 {
        output: Block<16>,
        dimensions: Block<24>,
        second_output: Block<16>,
        mode: Block<16>,
        configuration: Block<56>,
        channel: Block<56>,
        enabled: u32,
        slot: ResultSlot,
        value: u32,
        started: Callback,
    }

    /// `0x4005`
    LiveViewDuringCapture, 148 {
        configuration: Block<56>,
        output: Block<16>,
        second_output: Block<16>,
        channel: Block<56>,
        done: Callback,
    }

    /// `0x4007`
    LiveViewStop, 12 {
        stop: u32,
        pending: u32,
        stopped: Callback,
    }

    /// `0x4016`, from task 47 to task 48.
    SyncedUpdate, 4 {
        value: u32,
    }
}
