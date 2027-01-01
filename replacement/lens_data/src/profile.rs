use crate::shared::{Callback, Shared};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticks(pub(crate) u32);
const ANSWER: Ticks = Ticks(5000);
const IDENTIFICATION_ROUND: Ticks = Ticks(10);
/// Ten seconds of rounds.
const IDENTIFICATION_ROUNDS: u32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Status(pub(crate) u32);
impl Status {
    pub(crate) const DONE: Self = Self(0);
    pub(crate) const REFUSED: Self = Self(-255i32 as u32);
}

/// What the task is told or asked. Stock's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Request(pub(crate) u16);
impl Request {
    pub(crate) const LOAD: Self = Self(0x7400);
    pub(crate) const STORE: Self = Self(0x7401);
    const LAST: Self = Self(0x7405);
}
/// What a load is for. Stock's other values belong to its lens service.
pub(crate) const ATTACHED_LENS: u32 = 0;

/// A page of the profile, or one of two words the lens takes in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct PageNumber(pub(crate) u16);
impl PageNumber {
    pub(crate) const LAST: Self = Self(0xffff);
    pub(crate) const END: Self = Self(0xff00);
    fn after(self, count: PageCount) -> Self {
        if self.0 < count.0 - 1 { Self(self.0 + 1) } else if self == Self::LAST { Self::END } else { Self::LAST }
    }
}

/// How many pages a lens has: some of tables, then four of its description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PageCount(u16);
impl PageCount {
    const DESCRIPTION: u16 = 4;
    const BANK: u16 = 128;
    pub(crate) fn new(count: u16) -> Option<Self> { (Self::DESCRIPTION..=Self::BANK).contains(&count).then_some(Self(count)) }
    fn tables(self) -> u16 { self.0 - Self::DESCRIPTION }
    fn holds(self, page: PageNumber) -> bool { page.0 < self.0 }
    fn place(self, page: PageNumber) -> BankPage {
        if page.0 < self.tables() { BankPage(TABLES + page.0 as u32 * PAGE_BYTES) } else { BankPage(DESCRIPTION + (page.0 - self.tables()) as u32 * PAGE_BYTES) }
    }
}
pub(crate) const PAGE_BYTES: u32 = 0x800;
const DESCRIPTION: u32 = 0x3e_0000;
const TABLES: u32 = 0x3e_2000;
/// A page's key in the settings bank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BankPage(pub(crate) u32);

pub(crate) const DESCRIPTION_BYTES: usize = 0x80;
/// What the lens said of itself when it was attached.
pub(crate) type Description = [u8; DESCRIPTION_BYTES];

const PLACES: usize = 20;
const MARK: u32 = 0xabc1_23f9;
#[repr(C)]
pub(crate) struct Entry {
    title: [Shared<u8>; 16],
    name: [Shared<u8>; 8],
    number: [Shared<u8>; 16],
    unused_28: [Shared<u8>; 2],
    version: [Shared<u8>; 2],
    unused_2c: [Shared<u8>; 0x1c],
    camera: [Shared<u8>; 2],
    unused_4a: [Shared<u8>; 0x36],
}
/// The lenses whose profiles the camera keeps. Stock's `0x919b40`, 2,568 bytes of its flash memory.
#[repr(C)]
pub(crate) struct Directory {
    newest: Shared<u8>,
    oldest: Shared<u8>,
    count: Shared<u8>,
    unused_3: Shared<u8>,
    mark: Shared<u32>,
    entries: [Entry; PLACES],
}
pub(crate) const DIRECTORY_BYTES: usize = 0xa08;
const _: () = assert!(core::mem::size_of::<Entry>() == 0x80);
const _: () = assert!(core::mem::size_of::<Directory>() == DIRECTORY_BYTES);

/// The settings `0x204` and `0x205`, which a kept profile has to share.
#[derive(Clone, Copy)]
pub(crate) struct CameraVersion(pub(crate) [u8; 2]);

#[inline(never)]
fn same(kept: &[Shared<u8>], said: &[u8]) -> bool { kept.iter().zip(said).all(|(kept, said)| kept.get() == *said) }
impl Directory {
    pub(crate) fn begin(&self) {
        let sound = self.mark.get() == MARK && usize::from(self.count.get()) <= PLACES && usize::from(self.newest.get()) < PLACES && usize::from(self.oldest.get()) < PLACES;
        if sound { return; }
        for byte in [&self.newest, &self.oldest, &self.count] { byte.set(0); }
        self.mark.set(MARK);
    }
    #[inline(never)]
    pub(crate) fn find(&self, lens: &Description, camera: CameraVersion) -> Option<usize> {
        self.entries.iter().take(usize::from(self.count.get())).position(|entry| {
            same(&entry.name, &lens[8..16]) && same(&entry.number[..10], &lens[0x50..0x5a]) && same(&entry.version, &lens[0x5a..0x5c])
                && same(&entry.camera, &camera.0)
        })
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Message {
    pub(crate) request: Request,
    pub(crate) sender: u8,
    pub(crate) receiver: u8,
    pub(crate) bytes: u32,
    pub(crate) payload: u32,
}
/// Stock's `0x956774`.
#[repr(C)]
pub(crate) struct Loading {
    pub(crate) message: Shared<Message>,
    pub(crate) caller: Shared<Callback>,
    pub(crate) purpose: Shared<u32>,
    pub(crate) status: Shared<Status>,
    unused_18: Shared<u16>,
    /// The page asked for, or where the lens broke off.
    pub(crate) wanted: Shared<PageNumber>,
    pub(crate) delivered: Shared<PageNumber>,
    unused_1e: Shared<u16>,
    pub(crate) data: Shared<u32>,
    unused_24: [Shared<u32>; 3],
    pub(crate) pages: Shared<u16>,
    unused_32: Shared<u16>,
    unused_34: [Shared<u32>; 2],
    /// The bank holds the default. Stock's lens service reads it.
    pub(crate) default_loaded: Shared<u32>,
    last: [Shared<u8>; DESCRIPTION_BYTES],
}
const _: () = assert!(core::mem::size_of::<Loading>() == 0xc0);
const _: () = assert!(core::mem::offset_of!(Loading, wanted) == 0x1a);
const _: () = assert!(core::mem::offset_of!(Loading, pages) == 0x30);
const _: () = assert!(core::mem::offset_of!(Loading, default_loaded) == 0x3c);

/// What the link or the watch has done, as bits of the task's event word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Event { Counted = 8, Page = 0x20, Paused = 0x80 }

/// Where the profile in the bank is from, as the calibration takes it. The default counts as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Origin { Stored = 0, Lens = 1 }

/// How far the watch is with the attached lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Identified { Yes, No, UnderWay }

pub(crate) trait Services {
    fn attached(&mut self) -> bool;
    fn description(&mut self, to: &mut Description) -> Identified;
    fn camera_version(&self) -> CameraVersion;
    fn delay(&mut self, ticks: Ticks);
    fn forget_events(&mut self);
    /// False once the ticks are over.
    fn wait(&mut self, event: Event, ticks: Ticks) -> bool;
    fn pause_polling(&mut self);
    fn resume_polling(&mut self);
    fn ask_page_count(&mut self);
    fn ask_page(&mut self, page: PageNumber);
    /// The profile's signature is where a sound page of descriptions has it.
    fn signed(&self, data: u32) -> bool;
    fn keep_page(&mut self, page: BankPage, data: u32);
    fn stored_profile(&mut self, place: usize) -> bool;
    fn default_profile(&mut self);
    fn unreadable(&mut self);
    fn prepare(&mut self, origin: Origin);
    fn use_tables(&mut self);
    fn call(&mut self, callback: Callback, status: Status);
}

pub(crate) struct Loader<'a, S> { pub(crate) loading: &'static Loading, pub(crate) directory: &'static Directory, pub(crate) services: &'a mut S }

impl<S: Services> Loader<'_, S> {
    pub(crate) fn handle_message(&mut self) {
        let loading = self.loading;
        let request = loading.message.get().request;
        let status = match request {
            Request::LOAD if loading.purpose.get() == ATTACHED_LENS => { self.load(); Status::DONE }
            Request::STORE => Status::DONE,
            _ if (Request::LOAD.0..=Request::LAST.0).contains(&request.0) => Status::REFUSED,
            _ => return,
        };
        if let Some(caller) = loading.caller.get().given() { self.services.call(caller, status); }
    }

    fn load(&mut self) {
        let loading = self.loading;
        loading.default_loaded.set(0);
        let mut lens = [0; DESCRIPTION_BYTES];
        let identified = self.identify(&mut lens);
        if !identified || !same(&loading.last, &lens) {
            let fetched = if identified { self.fetch(&lens) } else { None };
            if identified { self.services.resume_polling(); }
            let origin = fetched.unwrap_or_else(|| {
                loading.default_loaded.set(1);
                self.services.default_profile();
                lens.fill(0);
                Origin::Stored
            });
            for (kept, byte) in loading.last.iter().zip(&lens) { kept.set(*byte); }
            self.services.prepare(origin);
        }
        self.services.use_tables();
    }
    fn identify(&mut self, lens: &mut Description) -> bool {
        if !self.services.attached() { return false; }
        for _ in 0..IDENTIFICATION_ROUNDS {
            match self.services.description(lens) {
                Identified::Yes => return true,
                Identified::No => return false,
                Identified::UnderWay => self.services.delay(IDENTIFICATION_ROUND),
            }
        }
        false
    }

    fn fetch(&mut self, lens: &Description) -> Option<Origin> {
        let place = self.directory.find(lens, self.services.camera_version());
        self.services.forget_events();
        self.services.pause_polling();
        if !self.services.wait(Event::Paused, ANSWER) { return None; }
        if let Some(place) = place { return self.services.stored_profile(place).then_some(Origin::Stored); }
        let read = self.read_from_lens();
        if read.is_none() { self.services.unreadable(); }
        read.map(|()| Origin::Lens)
    }

    fn answered(&mut self, event: Event) -> Option<()> { self.services.wait(event, ANSWER).then_some(()) }
    fn read_from_lens(&mut self) -> Option<()> {
        let loading = self.loading;
        self.services.ask_page_count();
        self.answered(Event::Counted)?;
        if loading.status.get() != Status::DONE { return None; }
        let count = PageCount::new(loading.pages.get())?;
        loading.wanted.set(PageNumber(1));
        loop {
            self.services.ask_page(loading.wanted.get());
            self.answered(Event::Page)?;
            let wanted = loading.wanted.get();
            if wanted == PageNumber::END { return Some(()); }
            if loading.status.get() != Status::DONE { return None; }
            loading.wanted.set(wanted.after(count));
            let page = loading.delivered.get();
            if !count.holds(page) { continue; }
            let data = loading.data.get();
            if page.0 == count.tables() && !self.services.signed(data) { return None; }
            self.services.keep_page(count.place(page), data);
        }
    }
}
