use crate::memory::{Description, PAGE};
use crate::shared::Shared;
use crate::watch::{copy, Ask, Outcome, Page, PageStep, Request, Services, Status, Watching};

/// An answer during the attach, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Step {
    Opened = 0x0d,
    Greeted = 0x11,
    DescriptionAllowed = 0x12,
    Description = 0x13,
    SecondAllowed = 0x14,
    Second = 0x15,
    Described = 0x16,
    Restricted = 0x17,
    CameraPage = 0x18,
    Verdict = 0x19,
    OpenFailed = 0x1b,
}
impl Step {
    const ALL: [Self; 11] = [Self::Opened, Self::Greeted, Self::DescriptionAllowed, Self::Description, Self::SecondAllowed, Self::Second, Self::Described, Self::Restricted,
        Self::CameraPage, Self::Verdict, Self::OpenFailed];
}

/// The versions of the lens interface this camera knows, and the class byte of each.
static VERSIONS: [([u8; 2], u8); 15] = [([1, 0x00], 4), ([1, 0x01], 4), ([1, 0x10], 4), ([2, 0x01], 4), ([2, 0x10], 4), ([2, 0x12], 4), ([2, 0x13], 4), ([2, 0x20], 1), ([2, 0x21], 1),
    ([2, 0x30], 1), ([2, 0x31], 1), ([2, 0x32], 1), ([2, 0x40], 1), ([2, 0x50], 1), ([2, 0x00], 1)];
const NEWER: [u8; 2] = [4, 1];
static MODELS: [([u8; 8], u8); 14] = [(*b"LX201B\0\0", 0), (*b"LX202A\0\0", 1), (*b"LX204A\0\0", 2), (*b"LX210A\0\0", 3), (*b"LX206A\0\0", 4), (*b"LX207A\0\0", 5), (*b"LX208A\0\0", 6), (*b"LX209A\0\0", 8),
    (*b"LX211A\0\0", 7), (*b"LX212A\0\0", 9), (*b"LX213A\0\0", 10), (*b"LX215B\0\0", 11), (*b"LX216A\0\0", 12), (*b"LX221A\0\0", 13)];
const OTHER_MODEL: u8 = 14;
/// Lens version 1.09. A later lens counts the steps of its focus ring.
const LAST_WITHOUT_COUNT: u16 = 109;

const NAME: core::ops::Range<usize> = 8..16;
const KIND: usize = 9;
const VERSION: usize = 0x62;
const ABILITIES: usize = 0x64;

pub(crate) enum Interface { Newer, Known(u8), Unknown }
/// `newest` is the version the camera's settings name.
pub(crate) fn interface(version: [u8; 2], newest: [u8; 2]) -> Interface {
    if version > newest { return Interface::Newer; }
    VERSIONS.iter().find(|(known, _)| *known == version).map_or(Interface::Unknown, |(_, class)| Interface::Known(*class))
}

fn at(page: &Description, index: usize) -> u8 { page.get(index).map_or(0, Shared::get) }

impl<S: Services> Watching<'_, S> {
    #[inline(never)]
    pub(crate) fn identify(&mut self) {
        let Some(step) = Step::ALL.into_iter().find(|step| *step as u32 == self.payload(0)) else { return };
        let done = self.payload(1) == Status::DONE.0;
        match step {
            Step::Opened => self.opened(),
            Step::Described => self.classify(),
            Step::Greeted if done => self.services.ask(Ask::Description),
            Step::DescriptionAllowed if done => self.services.ask(Ask::Page(PageStep::Begin, Page::Description)),
            Step::SecondAllowed if done => self.services.ask(Ask::Page(PageStep::Begin, Page::Second)),
            Step::Restricted if done => self.services.ask(Ask::CameraPage(PageStep::Start)),
            Step::Description if done => if self.page(Page::Description) {
                if self.named() && at(self.memory.description, ABILITIES + 1) & 2 != 0 { self.services.ask(Ask::SecondPage); } else { self.described(); }
            },
            Step::Second if done => if self.page(Page::Second) { self.described(); },
            Step::CameraPage if done => match self.payload(2) as u16 {
                0xffff => self.services.ask(Ask::CameraPage(PageStep::Begin)),
                _ => self.services.ask(Ask::Verdict),
            },
            Step::Verdict if done => self.judged(),
            _ => self.finish(Outcome::Failed),
        }
    }
    /// Takes the page the lens sent. True at the end of the exchange.
    fn page(&mut self, page: Page) -> bool {
        if self.payload(2) as u16 != 0 { return true; }
        let from = self.payload(3);
        let to = match page { Page::Description => self.memory.description, Page::Second => self.memory.second };
        for (at, byte) in to.iter().enumerate().take(PAGE) { byte.set(self.services.received(from + at as u32)); }
        self.services.ask(Ask::Page(PageStep::Confirm, page));
        false
    }
    fn described(&mut self) { self.services.post(Request::ANSWER, Some([Step::Described as u32, 0, 0, 0, 0, 0])); }
    fn named(&self) -> bool { NAME.into_iter().any(|index| at(self.memory.description, index) != 0xff) }
    fn kind_known(&self) -> bool {
        let letter = |index: usize, known: &[u8]| known.contains(&at(self.memory.description, KIND + index));
        letter(0, b"L") && letter(1, b"SZP") && letter(2, b"NGS") && letter(3, b"AFW")
    }
    fn name_starts_with_c(&self) -> bool { matches!(at(self.memory.description, NAME.start), b'c' | b'C') }

    #[inline(never)]
    fn classify(&mut self) {
        let description = self.memory.description;
        let page = &self.memory.camera.page;
        let newest = [page[0x53].get(), page[0x54].get()];
        let known = if !self.named() {
            self.memory.watch.polling.get() == 0
        } else if !self.kind_known() {
            false
        } else {
            self.memory.watch.works_limited.set(u32::from(at(description, ABILITIES) & 1));
            match interface([at(description, VERSION), at(description, VERSION + 1)], newest) {
                Interface::Newer => {
                    self.set_class(NEWER);
                    self.remember();
                    self.services.ask(Ask::Restrict);
                    return self.memory.watch.restricted.set(1);
                }
                Interface::Known(class) => { self.set_class([class, 0]); true }
                Interface::Unknown => false,
            }
        };
        self.remember();
        if known {
            if self.memory.class.byte_a.get() == 1 { self.services.ask(Ask::First720f); }
            self.finish(Outcome::Fits);
        } else {
            self.memory.watch.unknown.set(1);
            self.report(Outcome::Failed);
            self.finish(Outcome::Unknown);
        }
    }
    fn set_class(&mut self, interface: [u8; 2]) {
        let class = self.memory.class;
        let description = self.memory.description;
        let model = MODELS.iter().find(|(name, _)| name.iter().enumerate().all(|(index, letter)| at(description, index) == *letter));
        class.model.set(model.map_or(OTHER_MODEL, |(_, number)| *number));
        self.services.lens_version(&class.version);
        for (byte, value) in class.bytes_4.iter().zip(interface) { byte.set(value); }
        let abilities = at(description, ABILITIES);
        let optics = at(description, 0x0d);
        let kind = if abilities & 2 != 0 { 0 } else if abilities & 4 != 0 { 2 } else { 1 };
        for byte in &class.bytes_6 { byte.set(kind); }
        match at(description, KIND + 2) {
            b'N' => class.optics.set(0),
            b'G' => class.optics.set(if optics & 3 == 0 { 1 } else { 2 }),
            _ => {}
        }
        class.sends_ring_count.set(u8::from(class.version.get() > LAST_WITHOUT_COUNT));
        class.byte_a.set(abilities >> 4 & 3);
        class.byte_c.set(abilities >> 3 & 1);
        class.byte_9.set(u8::from(optics & 4 != 0));
    }
    fn remember(&mut self) {
        let (description, last) = (self.memory.description, self.memory.last);
        copy(&description[0x10..0x18], &last[8..16]);
        copy(&description[8..16], &last[..8]);
        copy(&description[0x50..0x5a], &last[0x48..]);
        self.services.lens_named();
    }

    fn judged(&mut self) {
        let watch = self.memory.watch;
        for (byte, value) in [&watch.unsupported, &watch.outdated, &watch.limited].into_iter().zip(self.payload(2).to_le_bytes()) { byte.set(value); }
        if watch.limited.get() != 0 {
            self.report_lens();
            self.finish(Outcome::Limited);
            watch.restricted.set(1);
        } else if watch.unsupported.get() == 1 {
            self.finish(Outcome::Unsupported);
        } else if watch.outdated.get() == 1 && !self.name_starts_with_c() {
            self.finish(Outcome::Outdated);
        } else {
            self.finish(Outcome::Fits);
        }
    }
}
