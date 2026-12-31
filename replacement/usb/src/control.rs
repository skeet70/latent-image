//! Requests on the control endpoint. Stock's handlers: table `0xd7e9b4`, class requests `0xd859d8` and `0xd85c18`.

use crate::descriptors::{Descriptor, Personality, FROM_HOST, NOTICE, TO_HOST};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    pub kind: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl Setup {
    pub const fn parse(bytes: [u8; 8]) -> Self {
        let [kind, request, value, value_high, index, index_high, length, length_high] = bytes;
        Self {
            kind,
            request,
            value: u16::from_le_bytes([value, value_high]),
            index: u16::from_le_bytes([index, index_high]),
            length: u16::from_le_bytes([length, length_high]),
        }
    }

    pub const fn to_host(&self) -> bool {
        self.kind & 0x80 != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    /// No address yet.
    Default,
    Addressed,
    Configured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halted {
    FromHost,
    ToHost,
    Notice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestSignal {
    J,
    K,
    NotReady,
    Packet,
}

impl TestSignal {
    pub const fn number(self) -> u16 {
        match self {
            Self::J => 1,
            Self::K => 2,
            Self::NotReady => 3,
            Self::Packet => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// The camera has its own supply and does not wake the computer.
    DeviceStatus,
    InterfaceStatus,
    ControlStatus,
    EndpointStatus(Halted),
    Halt(Halted),
    Resume(Halted),
    /// Accepted without effect.
    NoChange,
    Test(TestSignal),
    Address(u8),
    Describe(Descriptor),
    Configuration,
    Configure,
    Deconfigure,
    Alternative,
    /// The only one there is.
    ChooseAlternative,
    /// Six bytes follow.
    Cancel,
    TransferState,
    ResetTransfer,
    Memory { address: u32 },
    Identity,
    Areas,
}

impl Request {
    /// `None` is refused.
    pub fn read(setup: &Setup, bus: Bus, personality: Personality) -> Option<Self> {
        let Setup { kind, request, value, index, length } = *setup;
        let configured = bus == Bus::Configured;
        let endpoints = configured && personality.endpoints() > 0;
        let class = configured && personality == Personality::Camera && value == 0 && index == 0;
        Some(match (kind, request) {
            (0x80, 0) if value == 0 && index == 0 && length == 2 => Self::DeviceStatus,
            (0x81, 0) if value == 0 && index == 0 && length == 2 && configured => Self::InterfaceStatus,
            (0x82, 0) if value == 0 && length == 2 && bus != Bus::Default => match halted(index) {
                Some(Endpoint::Control) => Self::ControlStatus,
                Some(Endpoint::Other(endpoint)) if endpoints => Self::EndpointStatus(endpoint),
                _ => return None,
            },
            (0x02, 1 | 3) if value == 0 && length == 0 && bus != Bus::Default => match halted(index) {
                Some(Endpoint::Control) => Self::NoChange,
                Some(Endpoint::Other(endpoint)) if endpoints && request == 1 => Self::Resume(endpoint),
                Some(Endpoint::Other(endpoint)) if endpoints => Self::Halt(endpoint),
                _ => return None,
            },
            (0x00, 1) if value == 2 && length == 0 => Self::NoChange,
            (0x00, 3) if value == 2 && length == 0 && index & 0xff == 0 => Self::Test(match index >> 8 {
                1 => TestSignal::J,
                2 => TestSignal::K,
                3 => TestSignal::NotReady,
                4 => TestSignal::Packet,
                _ => return None,
            }),
            (0x00, 5) if value < 128 && index == 0 && length == 0 && !configured => Self::Address(value as u8),
            (0x80, 6) => {
                let [number, table] = value.to_le_bytes();
                match (table, number, index) {
                    (1, 0, 0) => Self::Describe(Descriptor::Device),
                    (2, 0, 0) => Self::Describe(Descriptor::Configuration),
                    (3, number, _) => Self::Describe(Descriptor::Text(number)),
                    (6, 0, 0) => Self::Describe(Descriptor::Qualifier),
                    (7, 0, 0) => Self::Describe(Descriptor::OtherSpeed),
                    _ => return None,
                }
            }
            (0x80, 8) if value == 0 && index == 0 && length == 1 && bus != Bus::Default => Self::Configuration,
            (0x00, 9) if index == 0 && length == 0 && bus != Bus::Default => match value {
                0 => Self::Deconfigure,
                1 => Self::Configure,
                _ => return None,
            },
            (0x81, 10) if value == 0 && index == 0 && length == 1 && configured => Self::Alternative,
            (0x01, 11) if value == 0 && index == 0 && length == 0 && configured => Self::ChooseAlternative,
            (0x21, 0x64) if class && length == 6 => Self::Cancel,
            (0x21, 0x66) if class && length == 0 => Self::ResetTransfer,
            (0xa1, 0x67) if class && length >= 4 => Self::TransferState,
            (0xc0, b'M') => Self::Memory { address: u32::from(index) << 16 | u32::from(value) },
            (0xc0, b'I') if value == 0 && index == 0 => Self::Identity,
            (0xc0, b'T') if value == 0 && index == 0 => Self::Areas,
            _ => return None,
        })
    }
}

enum Endpoint {
    Control,
    Other(Halted),
}

fn halted(index: u16) -> Option<Endpoint> {
    match u8::try_from(index).ok()? {
        0 | 0x80 => Some(Endpoint::Control),
        FROM_HOST => Some(Endpoint::Other(Halted::FromHost)),
        TO_HOST => Some(Endpoint::Other(Halted::ToHost)),
        NOTICE => Some(Endpoint::Other(Halted::Notice)),
        _ => None,
    }
}
