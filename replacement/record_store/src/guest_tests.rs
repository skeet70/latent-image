use super::*;
use std::{sync::Mutex, vec, vec::Vec};

#[export_name = "record_store_initialized"]
static mut INITIALIZED: u32 = 0;
#[export_name = "record_store_wrappers"]
static mut WRAPPERS: [Wrapper; 5] = [const { Wrapper { active: 0, banks: 0, slot: ptr::null_mut() } }; 5];
#[repr(C, align(8))]
struct State([u8; 360]);
#[export_name = "record_store_state"]
static mut STATE: State = State([0; 360]);
#[export_name = "record_store_block"]
static mut BLOCK: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];
#[export_name = "record_store_second_block"]
static mut SECOND_BLOCK: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];
#[export_name = "record_store_cache_tags"]
static mut CACHE_TAGS: [u32; 2] = [u32::MAX; 2];
#[export_name = "record_store_cache_timestamp"]
static mut CACHE_TIMESTAMP: u32 = 0;
#[export_name = "record_store_cache_ages"]
static mut CACHE_AGES: [u32; 2] = [0; 2];
const _: () = assert!(core::mem::size_of::<u32>() == 4 && core::mem::align_of::<u32>() == 4);
#[export_name = "record_store_staging_0"]
static mut STAGING0: [u8; 0x20000] = [0; 0x20000];
#[export_name = "record_store_staging_1"]
static mut STAGING1: [u8; 0x20000] = [0; 0x20000];
#[export_name = "record_store_staging_2"]
static mut STAGING2: [u8; 0x20000] = [0; 0x20000];
#[export_name = "record_store_staging_3"]
static mut STAGING3: [u8; 0x20000] = [0; 0x20000];
#[export_name = "record_store_staging_4"]
static mut STAGING4: [u8; 0x20000] = [0; 0x20000];
struct Backend { banks: [Vec<u8>; 2], other_banks: [Vec<u8>; 2], held: bool, reads: usize, writes: usize, preempt_on_release: bool, fail_next_read: bool, erases: usize }
static TEST_LOCK: Mutex<()> = Mutex::new(());
static BACKEND: Mutex<Option<Backend>> = Mutex::new(None);
#[export_name = "record_raw_region_read"]
unsafe extern "C" fn read(address: u32, buffer: *mut u8) -> i32 {
    let mut backend = BACKEND.lock().unwrap();
    let backend = backend.as_mut().unwrap();
    assert!(backend.held);
    backend.reads += 1;
    if core::mem::take(&mut backend.fail_next_read) { return -7; }
    let bank = ((address >> 17) & 1) as usize;
    let banks = if address >> 17 & !1 == 0x54 { &backend.banks } else { &backend.other_banks };
    slice::from_raw_parts_mut(buffer, BLOCK_BYTES).copy_from_slice(&banks[bank]);
    0
}
unsafe extern "C" fn write(buffer: *const u8, bank: u32, offset: u32, length: u32) -> i32 {
    let mut backend = BACKEND.lock().unwrap();
    let backend = backend.as_mut().unwrap();
    assert!(!backend.held);
    backend.writes += 1;
    for (dest, source) in backend.banks[bank as usize][offset as usize..].iter_mut().zip(slice::from_raw_parts(buffer, length as usize)) { *dest &= source; }
    0
}
unsafe extern "C" fn erase(bank: u32) -> i32 {
    let mut backend = BACKEND.lock().unwrap();
    let backend = backend.as_mut().unwrap();
    assert!(!backend.held);
    backend.erases += 1;
    backend.banks[bank as usize].fill(0xff);
    0
}
macro_rules! write_import { ($name:ident, $symbol:literal) => { #[export_name = $symbol] unsafe extern "C" fn $name(buffer: *const u8, bank: u32, offset: u32, length: u32) -> i32 { write(buffer, bank, offset, length) } }; }
macro_rules! erase_import { ($name:ident, $symbol:literal) => { #[export_name = $symbol] unsafe extern "C" fn $name(bank: u32) -> i32 { erase(bank) } }; }
write_import!(write0, "record_raw_write_0"); write_import!(write1, "record_raw_write_1"); write_import!(write2, "record_raw_write_2"); write_import!(write3, "record_raw_write_3"); write_import!(write4, "record_raw_write_4");
erase_import!(erase0, "record_raw_erase_0"); erase_import!(erase1, "record_raw_erase_1"); erase_import!(erase2, "record_raw_erase_2"); erase_import!(erase3, "record_raw_erase_3"); erase_import!(erase4, "record_raw_erase_4");
#[export_name = "record_semaphore_take"]
unsafe extern "C" fn take(id: u32, timeout: i32) -> i32 { assert_eq!((id, timeout), (0x4b, -1)); let mut backend = BACKEND.lock().unwrap(); let backend = backend.as_mut().unwrap(); assert!(!backend.held); backend.held = true; 0 }
#[export_name = "record_semaphore_give"]
unsafe extern "C" fn give(id: u32) -> i32 {
    assert_eq!(id, 0x4b);
    let preempt = {
        let mut backend = BACKEND.lock().unwrap();
        let backend = backend.as_mut().unwrap();
        assert!(backend.held);
        backend.held = false;
        core::mem::take(&mut backend.preempt_on_release)
    };
    if preempt { read_other_kind(); }
    0
}
unsafe fn read_other_kind() {
    let mut bytes = [0; 3];
    assert_eq!(record_store_read_at(1, 0, 3, bytes.as_mut_ptr()), 0);
    assert_eq!(bytes, [7, 0, 0xb6]);
    assert_eq!(record_store_read_at(1, 0x20000, 3, bytes.as_mut_ptr()), 0);
    assert_eq!(bytes, [8, 0, 0xb7]);
}
unsafe extern "C" fn check_with_cross_kind_preemption(_: *mut u8, _: *mut u8) -> i32 {
    assert!(!BACKEND.lock().unwrap().as_ref().unwrap().held);
    read_other_kind();
    0
}
unsafe extern "C" fn seal_with_cross_kind_preemption(_: *mut u8, _: *mut u8) {
    assert!(!BACKEND.lock().unwrap().as_ref().unwrap().held);
    read_other_kind();
}

#[cfg(not(xm1_c1))]
#[test]
fn rsc_nine_guest_entries_status_outputs_and_read_only_semaphore() {
    let _serial = TEST_LOCK.lock().unwrap();
    unsafe {
        INITIALIZED = 0;
        *BACKEND.lock().unwrap() = Some(Backend { banks: [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]], other_banks: [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]], held: false, reads: 0, writes: 0, preempt_on_release: false, fail_next_read: false, erases: 0 });
        let register = |client: *mut *mut Wrapper| record_store_register(0, 0x60, 6, 0, None, ptr::null_mut(), None, ptr::null_mut(), client);
        let mut client = 0x1234usize as *mut Wrapper;
        assert_eq!(register(&mut client), -14);
        assert!(client.is_null());
        assert_eq!(record_store_open(0), 0);
        assert_eq!(record_store_open(0), -14);
        assert_eq!(register(&mut client), 0);
        assert_eq!(client, ptr::addr_of_mut!(WRAPPERS).cast::<Wrapper>());
        let mut output = 0x1234usize as *const u8;
        let mut skipped = 0x9876;
        assert_eq!(record_store_read_latest(client, &mut skipped, &mut output), -255);
        assert_eq!(output as usize, 0x1234);
        assert_eq!(skipped, 0x9876);
        assert_eq!(record_store_append(client, 0x9234, [0xa5u8; 0x60].as_ptr()), 0);
        assert_eq!(record_store_read_latest(client, &mut skipped, &mut output), 0);
        assert_eq!(output, ptr::addr_of!(STAGING0).cast::<u8>());
        assert_eq!(slice::from_raw_parts(output, 3), &[0x34, 0x92, 0xa5]);
        let mut collected = [0x71; 0x240];
        let mut count = 0;
        assert_eq!(record_store_collect(client, collected.as_mut_ptr(), &mut count), 0);
        assert_eq!(count, 0x60);
        let mut bytes = [0x71; 4];
        assert_eq!(record_store_read_at(0, 0x40000, 4, bytes.as_mut_ptr()), -30);
        assert_eq!(bytes, [0, 0x71, 0x71, 0x71]);
        bytes.fill(0x71);
        assert_eq!(record_store_read_at(0, 0x40000, 0, bytes.as_mut_ptr()), -30);
        assert_eq!(bytes, [0, 0x71, 0x71, 0x71]);
        assert_eq!(record_store_erase_all(client), 0);
        record_store_close(client);
        assert!(!client.is_null());
        assert_eq!(record_store_read_latest(client, ptr::null_mut(), &mut output), -14);
        assert!(output.is_null());
        let sentinel = client;
        assert_eq!(record_store_register(0, 1, 6, 0, None, ptr::null_mut(), None, ptr::null_mut(), &mut client), -30);
        assert_eq!(client, sentinel);
        assert_eq!(register(&mut client), 0);
        assert_eq!(client, sentinel);
        assert_eq!(record_store_zero(), 0);
        {
            let backend = BACKEND.lock().unwrap();
            let backend = backend.as_ref().unwrap();
            assert!(backend.reads > 0);
            assert_eq!(backend.writes, 1);
            assert!(!backend.held);
        }
        {
            let mut backend = BACKEND.lock().unwrap();
            let backend = backend.as_mut().unwrap();
            for p in 0..3 {
                let offset = p * 0x60;
                backend.banks[0][offset..offset + 2].copy_from_slice(&(p as u16).to_le_bytes());
            }
        }
        assert_eq!(record_store_append(client, 0, [0xa5u8; 0x60].as_ptr()), 0);
        let mut full_bank_tail = [0; 3];
        assert_eq!(record_store_read_at(0, 0x120, 3, full_bank_tail.as_mut_ptr()), 0);
        assert_eq!(full_bank_tail, [0xff; 3]);
        let mut destination = [0; 3];
        assert_eq!(record_store_read_at(0, 0x20000, 3, destination.as_mut_ptr()), 0);
        assert_eq!(destination, [3, 0, 0xa5]);
    }
}

#[cfg(not(xm1_c1))]
#[test]
fn cross_kind_preemption_preserves_latest_collect_and_addressed_bytes() {
    let _serial = TEST_LOCK.lock().unwrap();
    unsafe {
        let mut banks = [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]];
        let first = [3, 0, 0xa5];
        let second = [4, 0, 0xa6];
        banks[0][..0x60].fill(0xa5);
        banks[0][..3].copy_from_slice(&first);
        banks[0][0x60..0xc0].fill(0xa6);
        banks[0][0x60..0x63].copy_from_slice(&second);
        let mut other_banks = [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]];
        other_banks[0][..3].copy_from_slice(&[7, 0, 0xb6]);
        other_banks[1][..3].copy_from_slice(&[8, 0, 0xb7]);
        INITIALIZED = 0;
        *BACKEND.lock().unwrap() = Some(Backend { banks, other_banks, held: false, reads: 0, writes: 0, preempt_on_release: false, fail_next_read: false, erases: 0 });
        assert_eq!(record_store_open(0), 0);
        let mut client = ptr::null_mut();
        assert_eq!(record_store_register(0, 0x60, 6, 0, Some(seal_with_cross_kind_preemption), ptr::null_mut(), Some(check_with_cross_kind_preemption), ptr::null_mut(), &mut client), 0);

        BACKEND.lock().unwrap().as_mut().unwrap().preempt_on_release = true;
        let mut addressed = [0; 3];
        assert_eq!(record_store_read_at(0, 0, 3, addressed.as_mut_ptr()), 0);
        assert_eq!(addressed, first);

        BACKEND.lock().unwrap().as_mut().unwrap().preempt_on_release = true;
        let mut collected = [0x71; 0x240];
        let mut count = 0;
        assert_eq!(record_store_collect(client, collected.as_mut_ptr(), &mut count), 0);
        assert_eq!(count, 0xc0);
        assert_eq!(&collected[..3], &first);
        assert_eq!(&collected[0x60..0x63], &second);
        assert!(collected[3..0x60].iter().all(|byte| *byte == 0xa5));
        assert!(collected[0x63..0xc0].iter().all(|byte| *byte == 0xa6));

        BACKEND.lock().unwrap().as_mut().unwrap().preempt_on_release = true;
        let mut output = ptr::null();
        assert_eq!(record_store_read_latest(client, ptr::null_mut(), &mut output), 0);
        assert_eq!(slice::from_raw_parts(output, 3), &second);
        assert!(slice::from_raw_parts(output.add(3), 0x5d).iter().all(|byte| *byte == 0xa6));

        assert_eq!(record_store_append(client, 0, [0xacu8; 0x60].as_ptr()), 0);
        let mut appended = [0; 0x60];
        assert_eq!(record_store_read_at(0, 0xc0, 0x60, appended.as_mut_ptr()), 0);
        assert_eq!(&appended[..2], &[5, 0]);
        assert!(appended[2..].iter().all(|byte| *byte == 0xac));
    }
}

#[test]
fn shared_cache_reuses_two_kinds_evicts_oldest_and_memoizes_failed_fill() {
    let _serial = TEST_LOCK.lock().unwrap();
    unsafe {
        INITIALIZED = 0;
        *BACKEND.lock().unwrap() = Some(Backend {
            banks: [vec![0xa0; BLOCK_BYTES], vec![0xa2; BLOCK_BYTES]],
            other_banks: [vec![0xb0; BLOCK_BYTES], vec![0xb2; BLOCK_BYTES]],
            held: false, reads: 0, writes: 0, preempt_on_release: false, fail_next_read: false, erases: 0,
        });
        assert_eq!(record_store_open(0), 0);
        let read_byte = |kind, offset| {
            let mut byte = 0;
            assert_eq!(record_store_read_at(kind, offset, 1, &mut byte), 0);
            byte
        };
        assert_eq!(read_byte(0, 0), 0xa0);
        assert_eq!(read_byte(1, 0), 0xb0);
        {
            let mut backend = BACKEND.lock().unwrap();
            let backend = backend.as_mut().unwrap();
            backend.banks[0].fill(0xa1);
            backend.other_banks[0].fill(0xb1);
        }
        assert_eq!(read_byte(0, 0), 0xa0);
        assert_eq!(BACKEND.lock().unwrap().as_ref().unwrap().reads, 2);
        assert_eq!(read_byte(0, 0x20000), 0xa2);
        assert_eq!(read_byte(1, 0), 0xb1);
        BACKEND.lock().unwrap().as_mut().unwrap().fail_next_read = true;
        assert_eq!(read_byte(0, 0), 0xa2);
        assert_eq!(read_byte(0, 0), 0xa2);
        assert_eq!(BACKEND.lock().unwrap().as_ref().unwrap().reads, 5);
    }
}

/// The bank exports `xm1_trace_record` on the camera; the host test exports the same entry over the
/// trace crate's host instance.
#[cfg(xm1_c1)]
#[no_mangle]
extern "C" fn xm1_trace_record(site: u32, kind: u32, context: u32, a: u32, b: u32) {
    let kind = xm1_trace::Kind::from_byte(kind as u8).expect("trace kind");
    xm1_trace::record(site as u16, kind, context as u8, a, b);
}

/// The guest entries' `PersistRefused` records written since `since` records of that kind.
#[cfg(xm1_c1)]
fn refusals_since(since: usize) -> Vec<xm1_trace::Record> {
    let mut records = Vec::new();
    xm1_trace::XM1_TRACE.read(0, |entry| if entry.record.kind == xm1_trace::Kind::PersistRefused as u8 && matches!(entry.record.site, 0x0301 | 0x0302) { records.push(entry.record) });
    records.split_off(since)
}

#[cfg(xm1_c1)]
#[test]
fn c1_guest_entries_refuse_every_program_and_erase_and_record_each() {
    let _serial = TEST_LOCK.lock().unwrap();
    let program = |bank: u32, offset: u32| [xm1_trace::persist_word(xm1_trace::persist::PROGRAM, 0, bank as u8, 0x60), offset];
    let erase = |bank: u32| [xm1_trace::persist_word(xm1_trace::persist::ERASE, 0, bank as u8, BLOCK_BYTES as u32), 0];
    unsafe {
        // A bank with room: the append's program is refused; the stock status of an append whose
        // program failed is 0 (RSC 0x6ac978), and the latest record stays the persisted one.
        let mut banks = [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]];
        banks[0][..0x60].fill(0xa5);
        banks[0][..3].copy_from_slice(&[3, 0, 0xa5]);
        let before = banks.clone();
        INITIALIZED = 0;
        *BACKEND.lock().unwrap() = Some(Backend { banks, other_banks: [vec![0xff; BLOCK_BYTES], vec![0xff; BLOCK_BYTES]], held: false, reads: 0, writes: 0, preempt_on_release: false, fail_next_read: false, erases: 0 });
        let since = refusals_since(0).len();
        assert_eq!(record_store_open(0), 0);
        let mut client = ptr::null_mut();
        assert_eq!(record_store_register(0, 0x60, 6, 0, None, ptr::null_mut(), None, ptr::null_mut(), &mut client), 0);
        assert_eq!(record_store_append(client, 0, [0xacu8; 0x60].as_ptr()), 0);
        assert_eq!(record_store_erase_all(client), 0);
        let mut output = ptr::null();
        assert_eq!(record_store_read_latest(client, ptr::null_mut(), &mut output), 0);
        assert_eq!(slice::from_raw_parts(output, 3), &[3, 0, 0xa5]);
        let records = refusals_since(since);
        let words: Vec<[u32; 2]> = records.iter().map(|record| record.words).collect();
        assert_eq!(words, vec![program(0, 0x60), erase(0), erase(1)]);
        assert_eq!(records.iter().map(|record| record.site).collect::<Vec<_>>(), vec![0x0301, 0x0302, 0x0302]);
        {
            let backend = BACKEND.lock().unwrap();
            let backend = backend.as_ref().unwrap();
            assert_eq!((backend.writes, backend.erases), (0, 0));
            assert_eq!(backend.banks, before);
        }

        // Both banks full: the rotation's erase is refused and the append reports the full
        // destination (-255), with no retry.
        {
            let mut backend = BACKEND.lock().unwrap();
            let backend = backend.as_mut().unwrap();
            for bank in 0..2 {
                for position in 0..3 {
                    let offset = position * 0x60;
                    backend.banks[bank][offset..offset + 2].copy_from_slice(&((bank * 3 + position) as u16).to_le_bytes());
                }
            }
        }
        CACHE_TAGS = [u32::MAX; 2];
        let full = BACKEND.lock().unwrap().as_ref().unwrap().banks.clone();
        let since = refusals_since(0).len();
        assert_eq!(record_store_append(client, 0, [0xacu8; 0x60].as_ptr()), -255);
        let records = refusals_since(since);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].site, 0x0302);
        assert_eq!(records[0].words[0] >> 28, u32::from(xm1_trace::persist::ERASE));
        let backend = BACKEND.lock().unwrap();
        let backend = backend.as_ref().unwrap();
        assert_eq!((backend.writes, backend.erases), (0, 0));
        assert_eq!(backend.banks, full);
    }
}
