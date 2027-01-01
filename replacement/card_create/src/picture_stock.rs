//! Stock's side of the owned writer: the filesystem calls of the file service, all on Task 28.

use crate::filesystem_card::{CardSectors, CardTransfer, Page, CARD_SECTOR_BYTES};
use crate::filesystem_catalog::FatTimestamp;
use crate::filesystem_format::{FatKind, FormatControl, FormatError, Layout, Sector, SectorCount};
use crate::filesystem_mount::{mount_with, BootSector};
use crate::filesystem_permit::{Card, CardStop, Insertions};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_writer::{PictureWriter, SaveError, Stamp};
use crate::filesystem_mount::MountError;
use crate::picture::{folder_below_dcim, Loss, OpenPath, Picture, PictureNumber, Raw};
use crate::{creates, stock, Stem};
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

#[cfg(card_erase)]
#[path = "erase_stock.rs"]
mod erase_stock;
#[cfg(not(card_erase))]
core::arch::global_asm!(
    r#".section .entry.6ff84c,"ax",%progbits
    b picture_erase_file"#
);

#[path = "clip_stock.rs"]
mod clip;

#[path = "../../vendor_protocol/filesystem_write_gate.rs"]
mod gate_abi;

core::arch::global_asm!(
    ".global picture_write_gate_address",
    ".set picture_write_gate_address, {slot}",
    ".pushsection .text.write_gate,\"ax\",%progbits",
    ".word {signature}",
    "b {stopped}",
    ".popsection",
    slot = const gate_abi::SLOT,
    signature = const gate_abi::SIGNATURE,
    stopped = sym request_writes_stopped,
);

extern "C" fn request_writes_stopped() -> bool { writes_stopped() }

extern "C" {
    /// 0x700cd8
    fn picture_volume_read(volume: u32, first: u32, count: u32, buffer: *mut u8) -> u32;
    /// 0x700d20
    fn picture_volume_write(volume: u32, first: u32, count: u32, buffer: *const u8) -> u32;
    /// 0x7021b0. All ones for a letter without a volume.
    fn picture_volume_of(letter: u32) -> u32;
    /// 0x705688
    fn picture_volume_state(volume: u32) -> u32;
    /// 0x720db8. Writes one cache's changed pages: 0 the tables, 1 the folders. An error drops both caches.
    fn picture_write_cache(which: u32) -> u32;
    /// 0x720064
    fn picture_drop_cache(which: u32);
    /// 0x7022ec. Returns whether the second is odd.
    fn picture_now(time: *mut FatTimestamp) -> u32;
    /// 0x70220c, from `YYYY:MM:DD HH:MM:SS`.
    fn picture_time_of(time: *mut FatTimestamp, text: *const u8) -> u32;
    /// Stock's functions past the branches to the entries below.
    fn picture_stock_write(index: u32, source: *const u8, length: u32, raw: *mut u32) -> u32;
    fn picture_stock_seek(index: u32, pad: u32, low: u32, high: u32, whence: u32) -> u32;
    fn picture_stock_close(index: u32) -> u32;
    fn picture_stock_close_named(index: u32, limit: u32, time: *const u8) -> u32;
    fn picture_stock_close_entry(index: u32, attributes: u32, created: *const u8, modified: *const u8) -> u32;
    fn picture_stock_release(index: u32) -> u32;
    fn picture_stock_folder(path: *const OpenPath, entry: *mut u8, flags: u32) -> u32;
}

/// Stock's page of the exFAT bitmap, beside its two caches.
mod bitmap_page {
    #[cfg(card_exfat)]
    extern "C" {
        /// 0x70a5b4. Writes the page if it was changed.
        fn picture_write_bitmap(volume: u32) -> u32;
    }
    /// Holds the address of the page's sector, a word that says it was changed, and its bytes.
    #[cfg(card_exfat)]
    const PAGE: u32 = 0x8f_c884;

    #[cfg(card_exfat)]
    pub fn write() -> bool {
        // SAFETY: Task 28, with no stock write open.
        unsafe { picture_write_bitmap(0) == 0 }
    }
    /// As stock's start leaves it, 0x700d80.
    #[cfg(card_exfat)]
    pub fn drop() {
        let page = super::load(PAGE);
        super::store(page, u32::MAX);
        super::store(page + 4, 0);
    }
    #[cfg(card_exfat)]
    pub fn changed() -> bool { super::load(super::load(PAGE) + 4) != 0 }

    #[cfg(not(card_exfat))]
    pub fn write() -> bool { true }
    #[cfg(not(card_exfat))]
    pub fn drop() {}
    #[cfg(not(card_exfat))]
    pub fn changed() -> bool { false }
}

/// Holds the address of stock's volume records.
const VOLUMES: u32 = 0x8f_c87c;
const VOLUME_BYTES: u32 = 0xa4;
const CAPACITY: u32 = 4;
const FAT_START: u32 = 0x28;
const DATA_START: u32 = 0x30;
const FREE_CLUSTERS: u32 = 0x40;
const KIND: u32 = 0x4b;
const FLAGS: u32 = 0x78;
const EXFAT: u8 = 3;
const PROTECTED: u8 = 0x10;
/// Holds the address of stock's open files.
const FILES: u32 = 0x8f_c880;
const FILE_COUNT: u32 = 0x94_4468;
/// The card driver's words: the card has power, and its transfers are to end.
const CARD_POWERED: u32 = 0x94_129c;
const CARD_ABORT: u32 = 0x91_660c;
const OPEN_COUNT: u32 = 0x93_a914;
const FILE_BYTES: u32 = 0xe00;
const FILE_STATE: usize = 0x188;
const FILE_MODE: u32 = 0x84;
const FREE: u32 = u32::MAX;

#[link_section = ".state.writer"]
static mut WRITER: PictureWriter = PictureWriter::new();
#[link_section = ".state.page"]
static mut PAGE: Page = Page::new();
/// Cleared by boot, not by reattaching or formatting. The screen reads the cause.
#[link_section = ".state.stop"]
#[export_name = "picture_card_stop"]
static mut STOP: CardStop = CardStop::new();
/// The last picture that got no name, for the screen. `count` changes last.
#[repr(C)]
struct LostPictures {
    count: u32,
    folder: u32,
    file: u32,
    /// [`Loss`], 0 before the first.
    reason: u32,
}
#[link_section = ".state.lost"]
#[export_name = "picture_lost"]
static mut LOST: LostPictures = LostPictures { count: 0, folder: 0, file: 0, reason: 0 };
/// The open picture, until its loss is reported.
#[link_section = ".state.current"]
static mut CURRENT: Option<PictureNumber> = None;

/// Starts of a card. One that was put in anew takes no command before its start.
#[link_section = ".state.cards"]
static mut CARDS: u32 = 0;
/// Nonzero while stock may open a folder and not make it, for the entry at 0x702e30.
#[link_section = ".state.folder_held"]
#[export_name = "picture_folder_held"]
static mut FOLDER_HELD: u32 = 0;

#[link_section = ".state.boot"]
static mut BOOT_SECTOR: BootSector = [0; CARD_SECTOR_BYTES];
/// The card and its layout, for the entry that is running. They lie here and not on the stack.
#[link_section = ".state.card"]
static mut CARD: core::mem::MaybeUninit<CameraCard> = core::mem::MaybeUninit::uninit();
#[link_section = ".state.layout"]
static mut LAYOUT: core::mem::MaybeUninit<Layout> = core::mem::MaybeUninit::zeroed();

/// Stock's index of the file that is ours, or 0.
#[link_section = ".state.index"]
static mut INDEX: u32 = 0;

fn load(address: u32) -> u32 {
    // SAFETY: stock's words, which exist from its start-up on.
    unsafe { read_volatile(address as *const u32) }
}
fn byte(address: u32) -> u8 {
    // SAFETY: as for `load`.
    unsafe { read_volatile(address as *const u8) }
}
fn store(address: u32, value: u32) {
    // SAFETY: as for `load`. Only Task 28 changes these words.
    unsafe { write_volatile(address as *mut u32, value) }
}

#[derive(Clone, Copy)]
struct Volume(u32);
impl Volume {
    fn record(self) -> u32 {
        load(VOLUMES) + self.0 * VOLUME_BYTES
    }
}
impl CardTransfer for Volume {
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        // SAFETY: the read stores whole sectors, no more than `output` holds.
        match unsafe { picture_volume_read(self.0, first.0, (output.len() / 512) as u32, output.as_mut_ptr()) } {
            0 => Ok(()),
            status => Err(FormatError::Device(status)),
        }
    }
    fn store(&mut self, first: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        // SAFETY: the write reads whole sectors, no more than `bytes` holds.
        match unsafe { picture_volume_write(self.0, first.0, (bytes.len() / 512) as u32, bytes.as_ptr()) } {
            0 => Ok(()),
            status => Err(FormatError::Device(status)),
        }
    }
}

struct CameraCard {
    sectors: CardSectors<'static, Volume>,
    stop: &'static mut CardStop,
}
impl SectorIo for CameraCard {
    fn sector_bytes(&self) -> u16 {
        self.sectors.sector_bytes()
    }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.sectors.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.sectors.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        Ok(())
    }
    fn read_bytes(&mut self, sector: Sector, offset: usize, output: &mut [u8]) -> Result<(), FormatError> {
        self.sectors.read_bytes(sector, offset, output)
    }
    fn read_run(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.sectors.read_run(first, output)
    }
}
impl Card for CameraCard {
    fn insertions(&self) -> Insertions {
        cards()
    }
    fn stop(&mut self) -> &mut CardStop {
        self.stop
    }
}

fn cards() -> Insertions {
    // SAFETY: Task 28's own word.
    Insertions(unsafe { read_volatile(addr_of!(CARDS)) })
}

/// The writer and the card of `volume`.
///
/// # Safety
/// On Task 28, once per entry.
unsafe fn parts(volume: Volume) -> (&'static mut PictureWriter, &'static mut CameraCard) {
    // SAFETY: the entries do not nest, so each static is borrowed once.
    unsafe {
        let sectors = CardSectors::new(volume, SectorCount(load(volume.record() + CAPACITY)), &mut *addr_of_mut!(PAGE));
        (&mut *addr_of_mut!(WRITER), (*addr_of_mut!(CARD)).write(CameraCard { sectors, stop: &mut *addr_of_mut!(STOP) }))
    }
}

fn file(index: u32) -> u32 {
    load(FILES) + (index - 1) * FILE_BYTES
}

fn stock_writes() -> bool {
    (1..=load(FILE_COUNT)).map(file).any(|file| load(file) != FREE && byte(file + FILE_MODE) != b'r')
}

/// The volume of a picture that the owned writer can take, or what stock's open answers first.
fn volume_for(path: &OpenPath) -> Result<Option<Volume>, u32> {
    // SAFETY: both functions read stock's words.
    let volume = unsafe { picture_volume_of(path[0].to_ascii_uppercase().into()) };
    // The camera has one card.
    if volume != 0 {
        return Ok(None);
    }
    match unsafe { picture_volume_state(volume) } {
        0 => {}
        state => return Err(state),
    }
    let volume = Volume(volume);
    Ok((crate::filesystem_catalog::EXFAT || byte(volume.record() + KIND) != EXFAT).then_some(volume))
}

fn mounted(card: &mut CameraCard) -> Result<(Insertions, &'static Layout), Raw> {
    let insertions = cards();
    let capacity = card.sectors.capacity();
    // SAFETY: Task 28.
    let layout = mount_with(card, capacity, &FormatControl::new(), unsafe { &mut *addr_of_mut!(BOOT_SECTOR) })?.layout;
    // Stock keeps 16 bits of a partition's start and takes FAT12 for FAT16 by the card's size.
    let stock = Volume(0).record();
    let kind = match layout.kind { FatKind::Fat12 => 0, FatKind::Fat16 => 1, FatKind::Fat32 => 2, FatKind::ExFat => EXFAT };
    if byte(stock + KIND) != kind || (load(stock + FAT_START), load(stock + DATA_START)) != (layout.fat_start.0, layout.data_start.0) {
        return Err(Raw::CardNeedsCheck);
    }
    // SAFETY: Task 28, and no entry keeps the layout of an earlier one.
    Ok((insertions, unsafe { (*addr_of_mut!(LAYOUT)).write(layout) }))
}

fn now() -> Stamp {
    let mut time = FatTimestamp(0);
    // SAFETY: it stores four bytes.
    let odd = unsafe { picture_now(&mut time) } != 0;
    Stamp { odd_second: odd, ..time.into() }
}
/// # Safety
/// `text` is a time as `picture_time_of` takes it, or begins with 0 or 0xff for now.
unsafe fn time_at(text: *const u8) -> Stamp {
    // SAFETY: the caller's text.
    unsafe {
        if matches!(text.read(), 0 | 0xff) {
            return now();
        }
        let mut time = FatTimestamp(0);
        let odd = picture_time_of(&mut time, text) != 0;
        Stamp { odd_second: odd, ..time.into() }
    }
}

/// Entered at 0x701634.
#[no_mangle]
unsafe extern "C" fn xm1_picture_open(path: *const OpenPath, mode: u32, index: u32, word: u32) -> u32 {
    // SAFETY: the service's copy of the path, which outlives the call.
    let bytes = unsafe { &*path };
    let writing = creates(mode as u8) || (mode as u8).eq_ignore_ascii_case(&b'a');
    if writing && writes_stopped() {
        if let Some(picture) = Picture::of(bytes).filter(|picture| !picture.is_clip()) {
            lost(picture.number(), Raw::CardNeedsCheck as u32);
        }
        return Raw::CardNeedsCheck as u32;
    }
    if writing && picture_open() {
        if let Some(picture) = Picture::of(bytes) {
            if picture.is_clip() {
                return Raw::PictureOpen as u32;
            }
            lost(picture.number(), Raw::TooManyOpen as u32);
        }
        return Raw::TooManyOpen as u32;
    }
    let stock = || unsafe { stock::xm1_create_open(path.cast(), mode, index, word) };
    let Some(picture) = Picture::of(bytes).filter(|_| creates(mode as u8)) else { return stock() };
    let opened = match volume_for(bytes) {
        Ok(Some(volume)) => open(volume, bytes, picture, index).map_err(|raw| raw as u32),
        Ok(None) => return match stock() {
            0 => 0,
            raw => {
                lost(picture.number(), raw);
                raw
            }
        },
        Err(state) => Err(state),
    };
    match opened {
        Ok(()) => {
            // SAFETY: Task 28.
            unsafe { CURRENT = Some(picture.number()) };
            Raw::Done as u32
        }
        // Nothing of a clip has been recorded yet.
        Err(raw) if picture.is_clip() => raw,
        Err(raw) => {
            lost(picture.number(), raw);
            raw
        }
    }
}

fn lost(number: PictureNumber, raw: u32) {
    // SAFETY: it reads stock's words. A transfer to a card that is out ends in an error like any other.
    let out = unsafe { picture_volume_state(0) } == Raw::NoCard as u32 || byte(CARD_POWERED) == 0 || load(CARD_ABORT) != 0;
    let Some(reason) = Loss::of(if out { Raw::NoCard as u32 } else { raw }) else { return };
    // SAFETY: Task 28 alone writes it.
    unsafe {
        let lost = addr_of_mut!(LOST);
        write_volatile(addr_of_mut!((*lost).folder), number.folder);
        write_volatile(addr_of_mut!((*lost).file), number.file);
        write_volatile(addr_of_mut!((*lost).reason), reason as u32);
        write_volatile(addr_of_mut!((*lost).count), (*lost).count.wrapping_add(1));
    }
}
/// Reports the open picture, once.
fn current_lost(raw: u32) {
    // SAFETY: Task 28.
    if let Some(number) = unsafe { (*addr_of_mut!(CURRENT)).take() } {
        lost(number, raw);
    }
}

/// Entered at 0x701e18: opens a folder and makes a missing one. `entry` takes what stock found.
#[no_mangle]
unsafe extern "C" fn xm1_picture_folder(path: *const OpenPath, entry: *mut u8, flags: u32) -> u32 {
    let bytes = unsafe { &*path };
    let (Some(name), Ok(Some(volume))) = (folder_below_dcim(bytes), volume_for(bytes)) else {
        return unsafe { picture_stock_folder(path, entry, flags) };
    };
    let made = make_folder(volume, name);
    // SAFETY: Task 28.
    let found = unsafe {
        write_volatile(addr_of_mut!(FOLDER_HELD), 1);
        let found = picture_stock_folder(path, entry, flags);
        write_volatile(addr_of_mut!(FOLDER_HELD), 0);
        found
    };
    // A folder that exists is found although no picture could be written now.
    match made {
        Err(raw) if found != 0 => raw as u32,
        _ => found,
    }
}

#[inline(never)]
fn make_folder(volume: Volume, name: &str) -> Result<(), Raw> {
    may_write(volume)?;
    // SAFETY: Task 28.
    let (writer, card) = unsafe { parts(volume) };
    let (insertions, layout) = mounted(card)?;
    let made = writer.create_folder(card, insertions, layout, name, now().created);
    settle(volume, writer);
    match made {
        Err(SaveError::NameTaken) => Ok(()),
        made => Ok(made?),
    }
}

/// Afterwards the card holds all that stock had to write.
fn may_write(volume: Volume) -> Result<(), Raw> {
    if writes_stopped() {
        return Err(Raw::CardNeedsCheck);
    }
    if byte(volume.record() + FLAGS) & PROTECTED != 0 {
        return Err(Raw::WriteProtected);
    }
    // SAFETY: Task 28.
    if unsafe { (*addr_of!(WRITER)).is_open() } || stock_writes() {
        return Err(Raw::TooManyOpen);
    }
    // SAFETY: no stock write is open.
    unsafe { write_caches() }
}

#[inline(never)]
fn open(volume: Volume, path: &OpenPath, picture: Picture<'_>, index: u32) -> Result<(), Raw> {
    let files = load(FILE_COUNT);
    if !(1..=files).contains(&index) || load(file(index)) != FREE || load(OPEN_COUNT) >= files {
        return Err(Raw::TooManyOpen);
    }
    may_write(volume)?;
    // SAFETY: Task 28.
    let (writer, card) = unsafe { parts(volume) };
    let (insertions, layout) = mounted(card)?;
    let stem = Stem::of(path.iter().copied());
    let partner = picture.partner();
    let partner = (stem.is_some() && stem == stock::last_created()).then(|| partner.as_str());
    let mut opened = writer.open(card, insertions, layout, picture.folder_path, picture.name, partner);
    if opened == Err(SaveError::NoFolder) {
        opened = writer.create_folder(card, insertions, layout, picture.folder, now().created)
            .and_then(|()| writer.open(card, insertions, layout, picture.folder_path, picture.name, partner));
    }
    let opened = opened.and_then(|()| clip::begin(writer, card, picture));
    settle(volume, writer);
    opened?;
    if let Some(stem) = stem {
        stock::set_last_created(stem);
    }
    let file = file(index);
    // SAFETY: the service claimed this record of stock's for the open. A zeroed one with its index and mode is an open writer.
    unsafe {
        core::ptr::write_bytes(file as *mut u8, 0, FILE_STATE);
        write_volatile((file + FILE_MODE) as *mut u8, b'w');
        write_volatile(addr_of_mut!(INDEX), index);
    }
    store(file, index);
    store(OPEN_COUNT, load(OPEN_COUNT) + 1);
    Ok(())
}

/// Lets stock see what the writer changed.
fn settle(volume: Volume, writer: &mut PictureWriter) {
    let taken = writer.take_count();
    if taken == 0 {
        // A write that failed may have changed the bitmap.
        bitmap_page::drop();
        return;
    }
    let free = volume.record() + FREE_CLUSTERS;
    store(free, load(free).saturating_sub(taken));
    drop_caches();
}
/// In stock's order, 0x7068b0.
///
/// # Safety
/// On Task 28.
unsafe fn write_caches() -> Result<(), Raw> {
    if unsafe { !bitmap_page::write() || picture_write_cache(1) != 0 || picture_write_cache(0) != 0 } { Err(Raw::CachesNotWritten) } else { Ok(()) }
}
fn drop_caches() {
    // SAFETY: stock wrote its changed pages before the first write of ours, and no stock write is open.
    unsafe {
        picture_drop_cache(0);
        picture_drop_cache(1);
    }
    bitmap_page::drop();
}

fn writes_stopped() -> bool {
    // SAFETY: Task 28.
    unsafe { (*addr_of!(STOP)).stopped() }
}

#[no_mangle]
extern "C" fn xm1_picture_write_gate() -> u32 {
    if writes_stopped() { return Raw::CardNeedsCheck as u32; }
    if picture_open() { return Raw::PictureOpen as u32; }
    Raw::Done as u32
}

fn picture_open() -> bool {
    // SAFETY: Task 28.
    unsafe { (*addr_of!(WRITER)).is_open() }
}

fn ours(index: u32) -> bool {
    // SAFETY: Task 28's own word.
    index != 0 && index == unsafe { read_volatile(addr_of!(INDEX)) }
}

/// Entered at 0x6ff000. Returns the count written.
#[no_mangle]
unsafe extern "C" fn xm1_picture_write(index: u32, source: *const u8, length: u32, raw: *mut u32) -> u32 {
    if !ours(index) {
        return unsafe { picture_stock_write(index, source, length, raw) };
    }
    let (result, count) = if length == 0 {
        clip::forget_place();
        (Raw::NothingToWrite, 0)
    } else {
        // SAFETY: the client's buffer of `length` bytes. The volume cannot change without a start of a card.
        let (writer, card) = unsafe { parts(Volume(0)) };
        match clip::write(writer, card, unsafe { core::slice::from_raw_parts(source, length as usize) }) {
            Ok(()) => (Raw::Done, length),
            Err(result) => {
                if writer.has_failed() && !clip::is_named(writer) {
                    current_lost(result as u32);
                }
                (result, 0)
            }
        }
    };
    unsafe { raw.write(result as u32) };
    count
}

/// Entered at 0x6ff138. A picture is only appended to; for a clip see [`clip::seek`].
#[no_mangle]
unsafe extern "C" fn xm1_picture_seek(index: u32, pad: u32, low: u32, high: u32, whence: u32) -> u32 {
    if !ours(index) {
        return unsafe { picture_stock_seek(index, pad, low, high, whence) };
    }
    if let Some(raw) = clip::seek(low, high, whence) {
        return raw as u32;
    }
    let size = unsafe { (*addr_of!(WRITER)).size() };
    let stays = high == 0 && match whence {
        0 => Some(low) == size,
        1 | 2 => low == 0,
        _ => false,
    };
    if stays { Raw::Done as u32 } else { Raw::BadSeek as u32 }
}

#[inline(never)]
fn finish(index: u32, limit: Option<u32>, stamp: Stamp) -> u32 {
    // SAFETY: Task 28.
    let (writer, card) = unsafe { parts(Volume(0)) };
    let named = clip::is_named(writer);
    let result = unsafe { write_caches() }.and_then(|()| Ok(clip::close(writer, card, limit, stamp)?));
    writer.release();
    settle(Volume(0), writer);
    // The name lies in no table.
    drop_caches();
    forget(index);
    let raw = result.map_or_else(|raw| raw as u32, |()| Raw::Done as u32);
    if raw != Raw::Done as u32 && !named {
        current_lost(raw);
    }
    raw
}
fn forget(index: u32) {
    // SAFETY: stock's release frees the record that the open marked.
    unsafe {
        write_volatile(addr_of_mut!(INDEX), 0);
        picture_stock_release(index);
    }
}

/// Entered at 0x6ffff4.
#[no_mangle]
unsafe extern "C" fn xm1_picture_close(index: u32) -> u32 {
    if !ours(index) {
        return unsafe { picture_stock_close(index) };
    }
    let raw = finish(index, None, now());
    #[cfg(card_trial_stock_file)]
    trial::after_a_picture();
    raw
}

#[cfg(card_trial_stock_file)]
#[path = "trial_stock.rs"]
mod trial;

/// Entered at 0x6ffdcc.
#[no_mangle]
unsafe extern "C" fn xm1_picture_close_named(index: u32, limit: u32, time: *const u8) -> u32 {
    if !ours(index) {
        if writes_stopped() {
            unsafe { picture_stock_release(index) };
            return Raw::CardNeedsCheck as u32;
        }
        return unsafe { picture_stock_close_named(index, limit, time) };
    }
    finish(index, (limit != 0).then_some(limit), unsafe { time_at(time) })
}

/// Entered at 0x6ffb10.
#[no_mangle]
unsafe extern "C" fn xm1_picture_close_entry(index: u32, attributes: u32, created: *const u8, modified: *const u8) -> u32 {
    if !ours(index) {
        if writes_stopped() {
            unsafe { picture_stock_release(index) };
            return Raw::CardNeedsCheck as u32;
        }
        return unsafe { picture_stock_close_entry(index, attributes, created, modified) };
    }
    let (created, modified) = unsafe { (time_at(created), time_at(modified)) };
    finish(index, None, Stamp { attributes: attributes as u8, modified: modified.created, ..created })
}

/// Entered at 0x703f94. The picture gets no name.
#[no_mangle]
unsafe extern "C" fn xm1_picture_release(index: u32) -> u32 {
    if !ours(index) {
        return unsafe { picture_stock_release(index) };
    }
    unsafe { (*addr_of_mut!(WRITER)).release() };
    forget(index);
    Raw::Done as u32
}

/// Entered at 0x6faa38, before stock starts a card.
#[no_mangle]
unsafe extern "C" fn xm1_picture_card_starts() {
    unsafe {
        write_volatile(addr_of_mut!(CARDS), cards().0.wrapping_add(1));
        if (*addr_of!(WRITER)).is_open() && !clip::is_named(&*addr_of!(WRITER)) {
            current_lost(Raw::NoCard as u32);
        }
        (*addr_of_mut!(WRITER)).release();
        // Stock's start frees every file.
        write_volatile(addr_of_mut!(INDEX), 0);
    }
}

/// Whether a picture could be saved as `path`: 0, 21, 40, 41 or stock's error. Nothing is written.
#[no_mangle]
pub unsafe extern "C" fn xm1_card_name_free(path: *const u8) -> u32 {
    // SAFETY: the caller's path.
    unsafe { ours_free(&*path.cast()).unwrap_or_else(|| stock::name_free(path)) }
}

/// `None` for a file that stock creates.
#[inline(never)]
fn ours_free(path: &OpenPath) -> Option<u32> {
    let picture = Picture::of(path)?;
    Some(match volume_for(path) {
        Ok(volume) => check(volume?, picture) as u32,
        Err(state) => state,
    })
}

#[inline(always)]
fn check(volume: Volume, picture: Picture<'_>) -> Raw {
    if writes_stopped() {
        return Raw::CardNeedsCheck;
    }
    // SAFETY: Task 28.
    let (writer, card) = unsafe { parts(volume) };
    if stock_writes() {
        return Raw::TooManyOpen;
    }
    // SAFETY: Task 28, with no stock write open.
    if bitmap_page::changed() && unsafe { write_caches() }.is_err() {
        return Raw::CachesNotWritten;
    }
    match mounted(card) {
        Ok((insertions, layout)) => answer(writer.check(card, insertions, layout, picture.folder_path, picture.name)),
        Err(raw) => raw,
    }
}

impl From<SaveError> for Raw {
    fn from(error: SaveError) -> Self {
        match error {
            SaveError::Stopped | SaveError::NeedsCheck => Self::CardNeedsCheck,
            SaveError::Busy => Self::TooManyOpen,
            SaveError::NotOpen => Self::NotOpen,
            SaveError::NameTaken => Self::NameTaken,
            SaveError::NoFolder => Self::NoFolder,
            SaveError::FolderFull => Self::FolderUnusable,
            SaveError::Unsupported => Self::BadArgument,
            SaveError::Full | SaveError::Fragmented => Self::CardFull,
            SaveError::CardChanged => Self::NoCard,
            SaveError::Read => Self::ReadFailed,
            SaveError::Write => Self::WriteFailed,
        }
    }
}
impl From<MountError> for Raw {
    fn from(error: MountError) -> Self {
        match error {
            MountError::Io(_) => Self::ReadFailed,
            MountError::Unformatted => Self::Unformatted,
            MountError::Unsupported => Self::BadArgument,
            MountError::Inconsistent | MountError::Changed => Self::CardNeedsCheck,
        }
    }
}

/// The answer to the question before a shot. A folder that needs a check does not keep the picture from another folder.
fn answer(checked: Result<(), SaveError>) -> Raw {
    match checked {
        Ok(()) | Err(SaveError::NoFolder) => Raw::Done,
        Err(SaveError::NeedsCheck) => Raw::FolderUnusable,
        Err(error) => error.into(),
    }
}
