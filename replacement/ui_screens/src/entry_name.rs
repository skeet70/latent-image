use ui_drawing::Short;

/// The name of an entry of the bank, as the screen edits it. Blank is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryName([u8; Self::LETTERS]);

/// Four letters of a name and their place in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NamePart {
    index: u8,
    letters: [u8; 4],
}

impl NamePart {
    pub const COUNT: usize = EntryName::LETTERS / 4;

    pub fn new(index: u8, word: u32) -> Option<Self> {
        (usize::from(index) < Self::COUNT).then_some(Self { index, letters: word.to_le_bytes() })
    }
    pub const fn index(self) -> u8 {
        self.index
    }
    pub const fn word(self) -> u32 {
        u32::from_le_bytes(self.letters)
    }
}

impl EntryName {
    pub const LETTERS: usize = 12;
    const CHOICES: &'static [u8] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-+&.";
    pub const BLANK: Self = Self([b' '; Self::LETTERS]);

    pub fn new(text: &str) -> Self {
        let mut letters = text.bytes().map(|byte| byte.to_ascii_uppercase()).filter(|byte| Self::CHOICES.contains(byte));
        Self(core::array::from_fn(|_| letters.next().unwrap_or(b' ')))
    }
    pub fn parts(self) -> [NamePart; NamePart::COUNT] {
        core::array::from_fn(|index| NamePart { index: index as u8, letters: core::array::from_fn(|at| self.0[4 * index + at]) })
    }
    pub fn with(mut self, part: NamePart) -> Self {
        let from = 4 * usize::from(part.index);
        self.0[from..from + 4].copy_from_slice(&part.letters);
        self
    }
    /// The letter at `place`, `steps` on in the list, which goes round.
    pub fn turned(mut self, place: NamePlace, steps: i8) -> Self {
        let letter = &mut self.0[usize::from(place.0)];
        let count = Self::CHOICES.len() as i16;
        let at = Self::CHOICES.iter().position(|choice| choice == letter).unwrap_or(0) as i16;
        let mut to = at + i16::from(steps);
        while to < 0 {
            to += count;
        }
        while to >= count {
            to -= count;
        }
        *letter = Self::CHOICES[to as usize];
        self
    }
    /// Without the blanks behind it.
    pub fn letters(&self) -> &[u8] {
        let end = self.0.iter().rposition(|letter| *letter != b' ').map_or(0, |last| last + 1);
        &self.0[..end]
    }
    pub(crate) fn letter(&self, place: NamePlace) -> Short {
        Short::default().text(core::str::from_utf8(&self.0[usize::from(place.0)..][..1]).unwrap_or(""))
    }
}

/// A place in the name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NamePlace(u8);

impl NamePlace {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        (0..EntryName::LETTERS as u8).map(Self)
    }
    /// It ends at the first and the last.
    pub fn along(self, steps: i8) -> Self {
        Self(self.0.saturating_add_signed(steps).min(EntryName::LETTERS as u8 - 1))
    }
}
