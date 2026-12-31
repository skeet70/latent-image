//! The erase of one picture, in stock's delete on Task 28. A picture on a FAT card goes only by an order of the player.

use super::*;
use crate::chain::uncrossed;
use crate::erase::{erase_picture, identify, DamagedChain, Failure, Volume as ErasedFrom, Workspace};
use crate::identity::{Conditions, PictureIdentity, PictureName, Supply};
use crate::order::{Answer, Ask, EraseOrder};
use core::mem::{align_of, size_of};

core::arch::global_asm!(
    r#".section .entry.6ff84c,"ax",%progbits
    b xm1_picture_erase
    .section .text.picture_stock_erase,"ax",%progbits
    .type picture_stock_erase,%function
picture_stock_erase:
    push {{r4, r5, r6, r7, r8, r9, r10, r11, lr}}
    b picture_stock_erase_rest"#
);

extern "C" {
    fn picture_stock_erase(path: *const OpenPath, first: u32) -> u32;
}

const SUPPLY_LEVEL: u32 = 0x95_039c;

#[link_section = ".erase_order"]
#[export_name = "picture_erase_order"]
static mut ORDER: EraseOrder = EraseOrder::new();

/// Entered at 0x6ff84c.
#[no_mangle]
unsafe extern "C" fn xm1_picture_erase(path: *const OpenPath, first: u32) -> u32 {
    if picture_open() {
        return Raw::TooManyOpen as u32;
    }
    // SAFETY: the service's copy of the path, which outlives the call.
    let bytes = unsafe { &*path };
    let order = unsafe { &mut *addr_of_mut!(ORDER) };
    // SAFETY: the player writes the order before its request and does not touch it until the answer.
    let ask = Ask::from_word(unsafe { read_volatile(&order.ask) });
    order.ask = 0;
    let volume = match (volume_for(bytes), PictureName::from_path(bytes)) {
        (Ok(Some(volume)), Some(name)) => ask.map(|ask| (volume, name, ask)).ok_or(Raw::TooManyOpen),
        (_, _) if ask.is_some() => Err(Raw::NoCard),
        _ => return unsafe { picture_stock_erase(path, first) },
    };
    let (answer, raw) = match volume {
        Ok((volume, name, ask)) => {
            let answer = run(volume, name, ask, order);
            (answer, raw_of(answer))
        }
        Err(raw) => (Answer::CardGone, raw),
    };
    // SAFETY: as above. The answer is written last.
    unsafe { write_volatile(&mut order.answer, answer as u32) };
    raw as u32
}

/// What stock's service does with it: it reads the card's folders again after either.
fn raw_of(answer: Answer) -> Raw {
    match answer {
        Answer::Identified | Answer::CardSound => Raw::Done,
        answer if answer.erased() => Raw::Done,
        Answer::WriteProtected => Raw::WriteProtected,
        Answer::CardGone => Raw::NoCard,
        Answer::ReadFailed => Raw::ReadFailed,
        _ => Raw::TooManyOpen,
    }
}

fn run(volume: Volume, name: PictureName, ask: Ask, order: &mut EraseOrder) -> Answer {
    // Stock's changed pages go to the card first.
    if let Err(raw) = may_write(volume) {
        return refused(raw);
    }
    // SAFETY: Task 28.
    let (_, mut card) = unsafe { parts(volume) };
    match mounted(&mut card) {
        Ok((insertions, layout)) => carry_out(&mut card, volume, &ErasedFrom { layout: &layout, card: insertions }, name, ask, order),
        Err(raw) => refused(raw),
    }
}
fn refused(raw: Raw) -> Answer {
    match raw {
        Raw::WriteProtected => Answer::WriteProtected,
        Raw::TooManyOpen => Answer::FileOpen,
        Raw::ReadFailed | Raw::CachesNotWritten => Answer::ReadFailed,
        Raw::NoCard => Answer::CardGone,
        Raw::CardNeedsCheck => Answer::TableDamaged,
        _ => Answer::Unsupported,
    }
}

#[inline(never)]
fn carry_out(card: &mut CameraCard, volume: Volume, from: &ErasedFrom<'_>, name: PictureName, ask: Ask, order: &mut EraseOrder) -> Answer {
    let conditions = Conditions { supply: Supply::from_level(load(SUPPLY_LEVEL)), file_open: load(OPEN_COUNT) != 0, write_protected: false };
    // Before the question, not after it.
    if conditions.supply == Supply::Low {
        return Answer::SupplyLow;
    }
    let Some((workspace, marks)) = split(order.memory, order.memory_bytes) else { return Answer::Unsupported };
    let damaged = match ask {
        Ask::Identify => {
            return match identify(card, from, name, workspace) {
                Ok(picture) => {
                    order.identity = picture.into();
                    Answer::Identified
                }
                Err(refusal) => Failure::Refused(refusal).into(),
            };
        }
        Ask::CheckCard => return uncrossed(card, from.layout, marks, workspace.page()).into(),
        Ask::Erase => DamagedChain::Refuse,
        Ask::EraseNameOnly => DamagedChain::EraseNameOnly,
    };
    let Some(picture) = PictureIdentity::from_order(&order.identity).filter(|picture| picture.name == name) else { return Answer::Changed };
    let answer = match erase_picture(card, from, conditions, &picture, damaged, marks, workspace) {
        Ok(space) => Answer::from(space),
        Err(failure) => failure.into(),
    };
    if answer == Answer::Erased {
        let free = volume.record() + FREE_CLUSTERS;
        let cluster = u32::from(from.layout.cluster_sectors) * u32::from(from.layout.sector_bytes);
        store(free, load(free).wrapping_add(picture.size.div_ceil(cluster)));
    }
    drop_caches();
    answer
}

fn split(memory: u32, bytes: u32) -> Option<(&'static mut Workspace, &'static mut [u8])> {
    let marks = (bytes as usize).checked_sub(size_of::<Workspace>())?;
    if memory == 0 || memory as usize % align_of::<Workspace>() != 0 {
        return None;
    }
    // SAFETY: the player lends the memory until the answer. A workspace is integers, so zeros are one.
    unsafe {
        core::ptr::write_bytes(memory as *mut u8, 0, size_of::<Workspace>());
        Some((&mut *(memory as *mut Workspace), core::slice::from_raw_parts_mut((memory as usize + size_of::<Workspace>()) as *mut u8, marks)))
    }
}
