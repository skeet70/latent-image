//! After each of stock's scans of the card on Task 28, the owned survey, for a comparison. Nothing acts on its result.

use crate::camera::Volume;
use crate::filesystem_card::{CardSectors, Page};
use crate::filesystem_catalog::CatalogError;
use crate::filesystem_format::{FormatControl, FormatError};
use crate::filesystem_mount::mount;
use crate::session::{writer_open, Place, Refusal};
use crate::filesystem_survey::{survey, Survey, Workspace};
use core::ptr::{addr_of_mut, read_volatile, write_volatile};

extern "C" {
    /// 0x719de0 past the branch to [`xm1_card_survey_scan`].
    fn card_survey_stock_scan(kind: u32, word: u32) -> u32;
    /// 0x712d08. Writes the drive of the card in use, a colon and a zero.
    fn card_survey_drive(output: *mut [u8; 4]);
}

/// Holds the address of stock's media context.
const MEDIA: u32 = 0x91_0204;
/// Milliseconds.
const TICKS: u32 = 0x96_e97c;

#[repr(u32)]
enum State {
    Running = 0xffff_ffff,
    Done = 0,
}

/// The first is a halfword pair, folder first. Zero is no number.
#[repr(C)]
struct Numbers {
    own_folder: u16,
    own_file: u16,
    highest_folder: u32,
}

/// Read over USB.
#[repr(C)]
struct Receipt {
    scans: u32,
    /// `State`, or a `Refusal`.
    state: u32,
    ours: Numbers,
    stock: Numbers,
    files: u32,
    /// Bit 0: the number exists twice. Bit 1: a long name is higher.
    flags: u32,
    milliseconds: u32,
}

#[link_section = ".state.receipt"]
#[export_name = "card_survey_receipt"]
static mut RECEIPT: Receipt = Receipt {
    scans: 0,
    state: 0,
    ours: Numbers { own_folder: 0, own_file: 0, highest_folder: 0 },
    stock: Numbers { own_folder: 0, own_file: 0, highest_folder: 0 },
    files: 0,
    flags: 0,
    milliseconds: 0,
};
#[link_section = ".state.workspace"]
static mut WORKSPACE: Workspace = Workspace::new();
#[link_section = ".state.page"]
static mut PAGE: Page = Page::new();

fn stock_numbers() -> Numbers {
    // SAFETY: the context exists since stock's scan used it.
    unsafe {
        let media = read_volatile(MEDIA as *const u32);
        Numbers {
            own_folder: read_volatile((media + 0x21d4) as *const u16),
            own_file: read_volatile((media + 0x21d6) as *const u16),
            highest_folder: read_volatile((media + 0x2168) as *const u32),
        }
    }
}

fn surveyed(workspace: &mut Workspace, page: &mut Page) -> Result<Survey, Refusal> {
    if writer_open() {
        return Err(Refusal::WriterOpen);
    }
    let mut drive = [0; 4];
    // SAFETY: it writes three bytes.
    unsafe { card_survey_drive(&mut drive) };
    let place = Place::whole(Volume::of(drive[0]));
    let mut io = CardSectors::new(place, place.capacity, page);
    let layout = mount(&mut io, place.capacity, &FormatControl::new())?.layout;
    survey(&mut io, layout, workspace).map_err(|error| match error {
        CatalogError::NotFound => Refusal::Missing,
        CatalogError::Io(FormatError::Device(_)) => Refusal::Unreadable,
        _ => Refusal::Unsupported,
    })
}

/// # Safety
/// Stock's callers, on Task 28.
#[no_mangle]
pub unsafe extern "C" fn xm1_card_survey_scan(kind: u32, word: u32) -> u32 {
    // SAFETY: the statics belong to Task 28.
    unsafe {
        let status = card_survey_stock_scan(kind, word);
        if status != 0 {
            return status;
        }
        let receipt = addr_of_mut!(RECEIPT);
        write_volatile(addr_of_mut!((*receipt).state), State::Running as u32);
        let start = read_volatile(TICKS as *const u32);
        let result = surveyed(&mut *addr_of_mut!(WORKSPACE), &mut *addr_of_mut!(PAGE));
        let ours = result.ok();
        let number = |number: Option<u16>| number.unwrap_or(0);
        write_volatile(addr_of_mut!((*receipt).milliseconds), read_volatile(TICKS as *const u32).wrapping_sub(start));
        write_volatile(addr_of_mut!((*receipt).stock), stock_numbers());
        write_volatile(addr_of_mut!((*receipt).ours), Numbers {
            own_folder: number(ours.and_then(|survey| survey.own_folder).map(|folder| folder.0)),
            own_file: number(ours.and_then(|survey| survey.highest_file).map(|file| file.0)),
            highest_folder: number(ours.and_then(|survey| survey.highest_folder).map(|folder| folder.0)).into(),
        });
        write_volatile(addr_of_mut!((*receipt).files), ours.map_or(0, |survey| survey.files));
        write_volatile(addr_of_mut!((*receipt).flags), ours.map_or(0, |survey| u32::from(survey.doubled) | u32::from(survey.long_name_higher) << 1));
        write_volatile(addr_of_mut!((*receipt).scans), read_volatile(addr_of_mut!((*receipt).scans)).wrapping_add(1));
        write_volatile(addr_of_mut!((*receipt).state), match result {
            Ok(_) => State::Done as u32,
            Err(refusal) => refusal as u32,
        });
        status
    }
}
