//! What the camera says about itself. Stock's tables: `0xd7ee28`, `0xd7ee50`, `0xd7eeec`, `0xd7ef00`, `0xd7ef14`.

use crate::readback::Build;

/// Which device the computer sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Personality {
    /// The memory readback alone.
    Readback,
    /// A camera to copy from, with the readback beside it.
    Camera,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Full,
    High,
}

impl Speed {
    pub const fn bulk_packet(self) -> usize {
        match self {
            Self::Full => 64,
            Self::High => 512,
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Full => Self::High,
            Self::High => Self::Full,
        }
    }
}

pub const CONTROL_PACKET: usize = 64;
pub const LONGEST_PACKET: usize = 512;

pub const FROM_HOST: u8 = 0x01;
pub const TO_HOST: u8 = 0x82;
pub const NOTICE: u8 = 0x83;

const VENDOR: u16 = 0x04cb;
const PRODUCT_NAME: &str = "X-M1 latent-image ";
const PRODUCT_NAME_INDEX: u8 = 2;
const ENGLISH: [u8; 4] = [4, 3, 0x09, 0x04];

const CONFIGURATION: u8 = 2;
const OTHER_SPEED: u8 = 7;

const DEVICE_BYTES: usize = 18;
const QUALIFIER_BYTES: usize = 10;
const HEAD_BYTES: usize = 18;
const ENDPOINT_BYTES: usize = 7;
const NAME_BYTES: usize = 2 + 2 * (PRODUCT_NAME.len() + 8);
/// One less than a control packet: no descriptor ends with an empty packet.
pub const LONGEST: usize = CONTROL_PACKET - 1;
const _: () = assert!(NAME_BYTES <= LONGEST && HEAD_BYTES + 3 * ENDPOINT_BYTES <= LONGEST);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Descriptor {
    Device,
    Configuration,
    Text(u8),
    Qualifier,
    OtherSpeed,
}

impl Personality {
    const fn product(self) -> u16 {
        match self {
            Self::Readback => 0xff80,
            Self::Camera => 0x02b6,
        }
    }

    /// Stock's is the firmware's version, 1.00.
    const fn release(self) -> u16 {
        match self {
            Self::Readback => 0x5a01,
            Self::Camera => 0x5a02,
        }
    }

    /// Fills `to` from the front.
    pub fn describe(self, what: Descriptor, speed: Speed, build: Build, to: &mut [u8; LONGEST]) -> Option<usize> {
        match what {
            Descriptor::Device => {
                let [vendor_low, vendor_high] = VENDOR.to_le_bytes();
                let [product_low, product_high] = self.product().to_le_bytes();
                let [release_low, release_high] = self.release().to_le_bytes();
                Some(put(
                    to,
                    &[
                        DEVICE_BYTES as u8, 1, 0, 2, 0, 0, 0, CONTROL_PACKET as u8, vendor_low, vendor_high, product_low, product_high, release_low,
                        release_high, 0, PRODUCT_NAME_INDEX, 0, 1,
                    ],
                ))
            }
            Descriptor::Qualifier => Some(put(to, &[QUALIFIER_BYTES as u8, 6, 0, 2, 0, 0, 0, CONTROL_PACKET as u8, 1, 0])),
            Descriptor::Configuration => Some(self.configuration(CONFIGURATION, speed, to)),
            Descriptor::OtherSpeed => Some(self.configuration(OTHER_SPEED, speed.other(), to)),
            Descriptor::Text(0) => Some(put(to, &ENGLISH)),
            Descriptor::Text(PRODUCT_NAME_INDEX) => {
                to[..2].copy_from_slice(&[NAME_BYTES as u8, 3]);
                let digits = (0..8).map(|digit| b"0123456789abcdef"[(build.0 >> (28 - 4 * digit) & 0xf) as usize]);
                for (pair, letter) in to[2..NAME_BYTES].chunks_exact_mut(2).zip(PRODUCT_NAME.bytes().chain(digits)) {
                    pair.copy_from_slice(&[letter, 0]);
                }
                Some(NAME_BYTES)
            }
            Descriptor::Text(_) => None,
        }
    }

    pub const fn endpoints(self) -> usize {
        match self {
            Self::Readback => 0,
            Self::Camera => 3,
        }
    }

    fn configuration(self, kind: u8, speed: Speed, to: &mut [u8; LONGEST]) -> usize {
        let endpoints = self.endpoints();
        let bytes = HEAD_BYTES + endpoints * ENDPOINT_BYTES;
        let (class, subclass, protocol) = match self {
            Self::Readback => (0xff, 0xff, 0xff),
            Self::Camera => (6, 1, 1),
        };
        put(to, &[9, kind, bytes as u8, 0, 1, 1, 0, 0xc0, 25, 9, 4, 0, 0, endpoints as u8, class, subclass, protocol, 0]);
        let [low, high] = (speed.bulk_packet() as u16).to_le_bytes();
        let (from_host, notice) = match speed {
            Speed::High => (1, 11),
            Speed::Full => (0, 100),
        };
        let all = [[7, 5, FROM_HOST, 2, low, high, from_host], [7, 5, TO_HOST, 2, low, high, 0], [7, 5, NOTICE, 3, 32, 0, notice]];
        for (place, endpoint) in to[HEAD_BYTES..bytes].chunks_exact_mut(ENDPOINT_BYTES).zip(all) {
            place.copy_from_slice(&endpoint);
        }
        bytes
    }
}

fn put(to: &mut [u8; LONGEST], bytes: &[u8]) -> usize {
    to[..bytes.len()].copy_from_slice(bytes);
    bytes.len()
}
