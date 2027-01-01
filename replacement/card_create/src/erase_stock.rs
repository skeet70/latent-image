//! The erase of one picture, in stock's delete on Task 28. A picture on a FAT card goes only by an order of the player.

use super::*;
use crate::below_dcim;
use crate::chain::uncrossed;
use crate::erase::{erase_shown, identify, DamagedChain, Failure, Outcome, Partner, Refusal, Volume as ErasedFrom, Workspace};
use crate::identity::{Conditions, PictureIdentity, PictureName, Supply};
use crate::order::{Answer, Ask, EraseOrder, Identity};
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
    // SAFETY: the service's copy of the path, which outlives the call.
    let bytes = unsafe { &*path };
    let order = unsafe { &mut *addr_of_mut!(ORDER) };
    // SAFETY: the player writes the order before its request and does not touch it until the answer.
    let word = unsafe { read_volatile(&order.ask) };
    let ask = Ask::from_word(word);
    order.ask = 0;
    #[cfg(card_listing)]
    if word == crate::order::ASK_LIST {
        let answer = match volume_for(bytes) {
            _ if picture_open() => Answer::FileOpen,
            Ok(Some(volume)) => list(volume, order),
            Ok(None) => Answer::Unsupported,
            Err(_) => Answer::CardGone,
        };
        // SAFETY: as above. The answer is written last.
        unsafe { write_volatile(&mut order.answer, answer as u32) };
        return raw_of(answer) as u32;
    }
    if picture_open() {
        if ask.is_some() {
            // SAFETY: as above.
            unsafe { write_volatile(&mut order.answer, Answer::FileOpen as u32) };
        }
        return Raw::TooManyOpen as u32;
    }
    let (on_card, name) = (volume_for(bytes), PictureName::from_path(bytes));
    let answer = match (ask, &on_card, name) {
        (Some(ask), Ok(Some(volume)), Some(name)) => run(*volume, name, ask, order),
        (Some(_), Ok(_), _) => Answer::Unsupported,
        (Some(_), Err(_), _) => Answer::CardGone,
        // Stock's erase and its next step take patterns.
        (None, Ok(Some(_)), name) if name.is_some() || names_pictures(bytes) => return Raw::TooManyOpen as u32,
        (None, ..) => return unsafe { picture_stock_erase(path, first) },
    };
    // SAFETY: as above. The answer is written last.
    unsafe { write_volatile(&mut order.answer, answer as u32) };
    raw_of(answer) as u32
}

/// A pattern below `DCIM`.
fn names_pictures(path: &OpenPath) -> bool {
    path.first_chunk().is_some_and(below_dcim) && path.iter().take_while(|byte| **byte != 0).any(|byte| matches!(byte, b'?' | b'*'))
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
    let (_, card) = unsafe { parts(volume) };
    match mounted(card) {
        Ok((insertions, layout)) => carry_out(card, volume, &ErasedFrom { layout: &layout, card: insertions }, name, ask, order),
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

/// Inlined, and the two ways to the card are not: neither lies on the other's frame. Task 28's stack is small.
#[inline(always)]
fn carry_out(card: &mut CameraCard, volume: Volume, from: &ErasedFrom<'_>, name: PictureName, ask: Ask, order: &mut EraseOrder) -> Answer {
    // Before the question, not after it.
    if Supply::from_level(load(SUPPLY_LEVEL)) == Supply::Low {
        return Answer::SupplyLow;
    }
    let Some((workspace, marks)) = split(order.memory, order.memory_bytes) else { return Answer::Unsupported };
    match ask {
        Ask::Identify => identify_both(card, from, name, workspace, order).unwrap_or_else(|refusal| Failure::Refused(refusal).into()),
        Ask::CheckCard => {
            order.identity = Identity { insertions: from.card.0, ..Identity::NONE };
            uncrossed(card, from.layout, marks, workspace).into()
        }
        Ask::Erase => erase_ordered(card, volume, from, name, DamagedChain::Refuse, marks, workspace, order),
        Ask::EraseNameOnly => erase_ordered(card, volume, from, name, DamagedChain::EraseNameOnly, marks, workspace, order),
    }
}

#[inline(never)]
fn erase_ordered(
    card: &mut CameraCard,
    volume: Volume,
    from: &ErasedFrom<'_>,
    name: PictureName,
    damaged: DamagedChain,
    marks: &mut [u8],
    workspace: &mut Workspace,
    order: &mut EraseOrder,
) -> Answer {
    let conditions = Conditions { supply: Supply::from_level(load(SUPPLY_LEVEL)), file_open: load(OPEN_COUNT) != 0, write_protected: false };
    let Some(shown) = PictureIdentity::from_order(&order.identity).filter(|picture| picture.name == name) else { return Answer::Changed };
    let other = PictureIdentity::from_order(&order.partner);
    let Outcome { answer, returned } = erase_shown(card, from, conditions, &shown, other.as_ref(), damaged, marks, workspace);
    let free = volume.record() + FREE_CLUSTERS;
    store(free, load(free).wrapping_add(returned));
    drop_caches();
    answer
}

#[cfg(card_listing)]
#[inline(never)]
fn list(volume: Volume, order: &mut EraseOrder) -> Answer {
    match may_write(volume) {
        Ok(()) | Err(Raw::WriteProtected) => {}
        Err(raw) => return refused(raw),
    }
    // SAFETY: Task 28.
    let (_, mut card) = unsafe { parts(volume) };
    let layout = match mounted(&mut card) {
        Ok((_, layout)) => layout,
        Err(raw) => return refused(raw),
    };
    let Some((workspace, memory)) = split(order.memory, order.memory_bytes) else { return Answer::Unsupported };
    let within = Some(order.identity.folder).filter(|name| name[0] != 0).map(crate::identity::ShortName);
    let listed = crate::listing::list(&mut card, &layout, within, load(volume.record() + FREE_CLUSTERS), memory, workspace);
    order.identity.first = memory.as_ptr() as u32;
    listed.map_or_else(|refusal| Failure::Refused(refusal).into(), |()| Answer::Identified)
}

#[inline(never)]
fn identify_both(card: &mut CameraCard, from: &ErasedFrom<'_>, name: PictureName, workspace: &mut Workspace, order: &mut EraseOrder) -> Result<Answer, Refusal> {
    order.identity = identify(card, from, name, Partner::Goes, workspace)?.into();
    order.partner = match name.with_partner().map(|other| identify(card, from, other, Partner::Goes, workspace)) {
        Some(Ok(other)) => other.into(),
        None | Some(Err(Refusal::PictureChanged)) => Identity::NONE,
        Some(Err(refusal)) => return Err(refusal),
    };
    Ok(Answer::Identified)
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
