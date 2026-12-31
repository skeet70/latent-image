/// Text of a display list: a fixed string or a short one made from a value.
#[derive(Clone, Copy, Debug)]
pub enum Label {
    Fixed(&'static str),
    Short(Short),
}

impl Label {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Fixed(text) => text,
            Self::Short(text) => text.as_str(),
        }
    }
}

impl PartialEq for Label {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for Label {}

impl From<&'static str> for Label {
    fn from(text: &'static str) -> Self {
        Self::Fixed(text)
    }
}
impl From<Short> for Label {
    fn from(text: Short) -> Self {
        Self::Short(text)
    }
}

/// Up to `Short::CAPACITY` ASCII characters. What does not fit is left out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Short {
    bytes: [u8; Self::CAPACITY],
    length: u8,
}

impl Short {
    pub const CAPACITY: usize = 15;

    pub fn text(mut self, text: &str) -> Self {
        for byte in text.bytes().filter(u8::is_ascii) {
            if let Some(slot) = self.bytes.get_mut(usize::from(self.length)) {
                *slot = byte;
                self.length += 1;
            }
        }
        self
    }
    pub fn number(self, value: u32) -> Self {
        let mut digits = [0; 10];
        let mut start = digits.len();
        let mut rest = value;
        loop {
            start -= 1;
            digits[start] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        self.text(core::str::from_utf8(&digits[start..]).unwrap_or(""))
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.length)]).unwrap_or("")
    }
}
