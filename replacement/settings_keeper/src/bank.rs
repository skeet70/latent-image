use xm1_settings_file::notes::{Notes, Stamp, Tick};
use xm1_settings_file::record::{Bank, BankEntry, EntryIndex, Generation, BANK_ENTRIES, NAME_BYTES, PAYLOAD_BYTES};
use xm1_settings_file::store::Store;

pub type EntryName = [u8; NAME_BYTES];
pub type Payload = [u8; PAYLOAD_BYTES];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Use(EntryIndex),
    /// Saves the values in use at C. Without a name the entry keeps its own.
    Save(EntryIndex, Option<EntryName>),
    Clear(EntryIndex),
    MakeDefault(EntryIndex),
    /// Keep the settings on this card, which has no area yet.
    KeepOnCard,
    /// The camera has formatted the card. The settings go back onto it.
    Formatted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Reply {
    Done = 1,
    EmptyEntry = 2,
    NotNow = 3,
    NotKept = 4,
}

/// The bank as the screens show it. The current entry is the one C's record holds; an empty entry has no name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub current: Option<EntryIndex>,
    pub default: Option<EntryIndex>,
    pub names: [Option<EntryName>; BANK_ENTRIES],
}

/// C's record in the camera, and the screens' words.
pub trait Custom {
    /// The dial is at C.
    fn at_custom(&self) -> bool;
    fn custom(&self) -> Payload;
    /// Puts the values into C's record. Stock reads them when the dial comes to C.
    fn put_custom(&mut self, payload: &Payload);
    /// Has stock take C's record as if the dial had just come to C, once this task goes on. `false` if stock cannot be told.
    fn enter_custom(&mut self) -> bool;
    /// What the screens ask for. It stays until `reply`.
    fn request(&self) -> Option<Request>;
    fn reply(&mut self, reply: Reply);
    fn show_bank(&mut self, bank: &Shown);
}

/// What the settings task knows of C.
pub struct Dial {
    at_custom: bool,
    /// The entry whose values were last put into C's record.
    loaded: Option<EntryIndex>,
    shown: Option<(Generation, Stamp, Option<EntryIndex>)>,
}

impl Dial {
    pub const fn new() -> Self {
        Self { at_custom: false, loaded: None, shown: None }
    }

    /// Whether the dial has come to C or left it since the last `follow`.
    pub fn moved(&self, body: &impl Custom) -> bool {
        self.at_custom != body.at_custom()
    }

    /// Before the camera takes its settings: the entry in use if it starts at C, else the default.
    pub fn start<const N: usize>(&mut self, notes: &Notes<N>, bank: &Bank, body: &mut impl Custom) {
        self.at_custom = body.at_custom();
        let (default, current) = (notes.default_entry(bank), notes.current_entry(bank));
        if let Some(at) = if self.at_custom { current.or(default) } else { default.or(current) } {
            self.load(notes, bank, at, body);
        }
    }

    /// Follows the dial, serves one request and shows the bank. `busy` holds back a change of the values in use.
    #[inline(never)]
    pub fn follow<const N: usize>(&mut self, notes: &mut Notes<N>, store: &Store, body: &mut impl Custom, busy: bool, now: Tick) {
        let moved = self.moved(body);
        self.at_custom ^= moved;
        let Some(slot) = store.slot() else {
            if body.request().is_some() {
                body.reply(Reply::NotKept);
            }
            return;
        };
        let bank = slot.bank();
        if moved && self.at_custom {
            if let Some(at) = self.loaded.filter(|&at| notes.current_entry(&bank) != Some(at)) {
                notes.use_entry(at, now);
            }
        } else if moved {
            self.load_default(notes, &bank, body);
        }
        if let Some(request) = body.request() {
            let reply = self.serve(notes, &bank, body, request, busy, store.writes(), now);
            body.reply(reply);
        }
        let state = (slot.generation(), notes.stamp(), self.loaded);
        if self.shown != Some(state) {
            self.shown = Some(state);
            self.show(notes, &bank, body);
        }
    }

    #[inline(never)]
    fn show<const N: usize>(&self, notes: &Notes<N>, bank: &Bank, body: &mut impl Custom) {
        body.show_bank(&Shown {
            current: notes.current_entry(bank).filter(|&at| self.loaded == Some(at)),
            default: notes.default_entry(bank),
            names: core::array::from_fn(|index| Some(notes.entry(bank, EntryIndex::new(index)?)?.name)),
        });
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn serve<const N: usize>(&mut self, notes: &mut Notes<N>, bank: &Bank, body: &mut impl Custom, request: Request, busy: bool, writes: bool, now: Tick) -> Reply {
        match request {
            Request::KeepOnCard | Request::Formatted => return Reply::NotNow,
            Request::Use(_) if !self.at_custom || busy => return Reply::NotNow,
            Request::Use(at) => {
                if notes.entry(bank, at).is_none() {
                    return Reply::EmptyEntry;
                }
                if !body.enter_custom() {
                    return Reply::NotNow;
                }
                self.load(notes, bank, at, body);
                notes.use_entry(at, now);
            }
            _ if !writes => return Reply::NotKept,
            Request::Save(..) if !self.at_custom => return Reply::NotNow,
            Request::Save(at, name) => {
                let name = name.or(notes.entry(bank, at).map(|entry| entry.name)).unwrap_or([0; NAME_BYTES]);
                notes.save_entry(at, BankEntry { name, payload: body.custom() }, now);
                notes.use_entry(at, now);
                self.loaded = Some(at);
            }
            Request::Clear(at) => {
                notes.clear_entry(at, now);
                self.loaded = self.loaded.filter(|&loaded| loaded != at);
            }
            Request::MakeDefault(at) => {
                if notes.entry(bank, at).is_none() {
                    return Reply::EmptyEntry;
                }
                notes.choose_default(Some(at), now);
                if !self.at_custom {
                    self.load_default(notes, bank, body);
                }
            }
        }
        Reply::Done
    }

    /// Changes made at C to the default entry's values stay until the camera is off.
    fn load_default<const N: usize>(&mut self, notes: &Notes<N>, bank: &Bank, body: &mut impl Custom) {
        if let Some(at) = notes.default_entry(bank).filter(|&at| self.loaded != Some(at)) {
            self.load(notes, bank, at, body);
        }
    }

    #[inline(never)]
    fn load<const N: usize>(&mut self, notes: &Notes<N>, bank: &Bank, at: EntryIndex, body: &mut impl Custom) {
        if let Some(entry) = notes.entry(bank, at) {
            body.put_custom(&entry.payload);
            self.loaded = Some(at);
        }
    }
}
