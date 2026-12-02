use core::arch::asm;
use core::ptr::{addr_of, read_volatile, write_volatile};
use xm1_fixed_image_layout::{BLOCK_BYTES, HEADER_BYTES, IMAGE_BASE, IMAGE_LIMIT, RECORD_FLASH, RECORD_MAGIC};
use super::fixed_crc;
use super::fixed_read::RecordRead;
use super::media;

#[used]
#[no_mangle]
#[link_section = ".rodata.xm1_first_stage_contract"]
pub static XM1_FIXED_IMAGE_BUILD_ID: u32 = 0xfeed_1170;

#[derive(Debug)]
pub enum LoadError {
    Media(media::MediaError),
    Header,
    Integrity,
    Build,
}

unsafe fn header(index: u32) -> u32 {
    read_volatile(((IMAGE_BASE | 0x4000_0000) + index * 4) as *const u32)
}

#[inline(never)]
#[no_mangle]
unsafe extern "C" fn xm1_first_stage_fixed_image_crc(address: usize, length: usize) -> u32 {
    fixed_crc::update_range(0xffff_ffff, address, length)
}

#[inline(never)]
#[no_mangle]
#[allow(named_asm_labels, reason = "the observer binds the CRC return site by symbol")]
pub unsafe fn xm1_first_stage_fixed_image_load() -> Result<(), LoadError> {
    media::read_units(RECORD_FLASH, IMAGE_BASE, 1).map_err(LoadError::Media)?;
    let length = header(2);
    let remainder = RecordRead::remainder(length).map_err(|()| LoadError::Header)?;
    if header(0) != RECORD_MAGIC || header(1) != IMAGE_BASE {
        return Err(LoadError::Header);
    }
    let begin = header(5);
    let end = header(6);
    if begin < IMAGE_BASE + length || begin > end || end > IMAGE_LIMIT
        || (begin | end) & 3 != 0 || header(7) != 0 {
        return Err(LoadError::Header);
    }
    if let Some(bytes) = remainder {
        media::read_bounded_units(RECORD_FLASH + BLOCK_BYTES, IMAGE_BASE + BLOCK_BYTES, bytes).map_err(LoadError::Media)?;
    }
    let crc = xm1_first_stage_fixed_image_crc(((IMAGE_BASE | 0x4000_0000) + HEADER_BYTES) as usize, (length - HEADER_BYTES) as usize);
    asm!(".globl xm1_first_stage_fixed_image_crc_end", "xm1_first_stage_fixed_image_crc_end:", in("r0") crc, options(nomem, nostack, preserves_flags));
    if !crc != header(3) {
        return Err(LoadError::Integrity);
    }
    if header(4) != read_volatile(addr_of!(XM1_FIXED_IMAGE_BUILD_ID)) {
        return Err(LoadError::Build);
    }
    for address in (begin..end).step_by(4) {
        write_volatile(address as *mut u32, 0);
    }
    asm!("dsb sy", "mcr p15, 0, {zero}, c7, c5, 0", "isb sy", zero = in(reg) 0u32, options(nostack));
    Ok(())
}

#[inline(never)]
#[no_mangle]
pub(super) unsafe fn xm1_first_stage_fixed_image_halt(error: super::BootError) -> ! {
    super::fail(error)
}
