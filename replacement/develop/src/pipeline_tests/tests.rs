use super::font_script_store::GuestStore;
use super::font_scripts::{xm1_pipeline_image_font_detect_mode, xm1_pipeline_image_font_detect_script_run};
use super::shared::Address32;
use crate::develop::font_core::shaping::{
    CharacterCode, CharacterIndex, GlyphIndex, RunIndex, ShapingStore,
};
use crate::develop::font_core::FontError;

#[cfg(target_os = "linux")]
fn map_guest_page(base: usize, length: usize) -> GuestStore {
    unsafe extern "C" {
        fn mmap(address: *mut core::ffi::c_void, length: usize, protection: i32, flags: i32, fd: i32, offset: isize) -> *mut core::ffi::c_void;
    }
    unsafe {
        let mapped = mmap(base as *mut _, length, 3, 0x100022, -1, 0);
        assert_eq!(mapped as usize, base);
        GuestStore::new(Address32(base as u32))
    }
}

#[cfg(target_os = "linux")]
#[test]
fn store_accessors_stop_at_the_fiftieth_record() {
    let mut store = map_guest_page(0x0094_3000, 0x10000);
    let base = Address32(0x0094_3000);
    unsafe { base.offset(super::shared::ByteOffset(0x53c)).write_word(0x0094_b000) };
    unsafe { base.offset(super::shared::ByteOffset(0x606)).write_half(0x1234) };

    assert_eq!(store.main_run(RunIndex(49)).map(|_| ()), Ok(()));
    assert_eq!(store.main_run(RunIndex(50)), Err(FontError::Truncated));
    assert_eq!(store.position(GlyphIndex(49)).map(|_| ()), Ok(()));
    assert_eq!(store.position(GlyphIndex(50)), Err(FontError::Truncated));
    assert_eq!(store.output_code(GlyphIndex(49)), Ok(CharacterCode(0)));
    assert_eq!(store.output_code(GlyphIndex(50)), Err(FontError::Truncated));
    assert_eq!(store.set_output_code(GlyphIndex(50), CharacterCode(0x41)), Err(FontError::Truncated));
    assert_eq!(store.mapping(CharacterIndex(50)).map(|_| ()), Err(FontError::Truncated));
    assert_eq!(store.metric(CharacterIndex(50)).map(|_| ()), Err(FontError::Truncated));
}

#[cfg(target_os = "linux")]
#[test]
fn glyph_before_zero_reads_the_halfword_before_the_first_mapping() {
    let mut store = map_guest_page(0x0096_0000, 0x1000);
    unsafe { Address32(0x0096_0000).offset(super::shared::ByteOffset(0x606)).write_half(0x1234) };
    assert_eq!(store.glyph_before(CharacterIndex(0)), Ok(GlyphIndex(0x1234)));
    assert_eq!(store.glyph_before(CharacterIndex(51)), Err(FontError::Truncated));
}

#[test]
fn detect_mode_accepts_a_null_text_pointer() {
    let mut mode = -1;
    let mut language = -1;
    let direction = unsafe { xm1_pipeline_image_font_detect_mode(core::ptr::null(), 0, &mut mode, &mut language) };
    assert_eq!((mode, language, direction), (0, 0, 0));
    let direction = unsafe { xm1_pipeline_image_font_detect_mode(core::ptr::null(), 4, &mut mode, &mut language) };
    assert_eq!((mode, language, direction), (0, 0, 0));
    let mut mode = -1;
    let mut language = -1;
    let direction = unsafe { xm1_pipeline_image_font_detect_mode(core::ptr::null(), -3, &mut mode, &mut language) };
    assert_eq!((mode, language, direction), (0, 0, 0));
}

#[test]
fn detect_script_run_accepts_a_null_text_pointer() {
    let mut end = 0xffffu16;
    let mut mode = -1;
    let mut language = -1;
    let mut direction = 0xffffu16;
    let length = unsafe {
        xm1_pipeline_image_font_detect_script_run(core::ptr::null(), 0, 0, &mut end, 0x200e, &mut mode, &mut language, &mut direction)
    };
    assert_eq!((end, mode, language, direction, length), (0, 1, 1, 0x200e, 0));
    let length = unsafe {
        xm1_pipeline_image_font_detect_script_run(core::ptr::null(), 0, 0, &mut end, 0x200f, &mut mode, &mut language, &mut direction)
    };
    assert_eq!((end, mode, language, direction, length), (0, 2, 5, 0x200f, 0));
}

#[test]
fn detect_script_run_writes_only_the_outputs_it_is_given() {
    let text = [0x41u16];
    let length = unsafe {
        xm1_pipeline_image_font_detect_script_run(text.as_ptr(), 1, 0, core::ptr::null_mut(), 0x200e, core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())
    };
    assert_eq!(length, 1);
}

#[test]
fn saved_exif_policy_places_inline_and_external_values() {
    use super::saved_value::{placement, type_width, Placement};
    let mut reads = Vec::new();
    assert_eq!(type_width(12, |kind| { reads.push(kind); 16 }), 16);
    assert_eq!(type_width(13, |kind| { reads.push(kind); 0 }), 1);
    assert_eq!(reads, vec![12]);
    // This real accessor's undefined-type branch must not read retained memory.
    assert_eq!(unsafe { super::output_jpeg::xm1_pipeline_image_tiff_type_size(13) }, 1);
    assert_eq!(placement(1, 1, 0x200, 0x120, true), Placement::Inline { length: 4 });
    assert_eq!(placement(5, 1, 0x200, 0x120, true), Placement::External {
        relative_offset: 0xe0, length: 5, padding: Some(0x205), next_cursor: 0x206,
    });
    assert_eq!(placement(3, 2, 0x206, 0x120, true), Placement::External {
        relative_offset: 0xe6, length: 6, padding: None, next_cursor: 0x20c,
    });
    assert_eq!(placement(5, 1, 0x200, 0x120, false), Placement::External {
        relative_offset: 0xe0, length: 5, padding: None, next_cursor: 0x205,
    });
}

mod resize_preview {
    use super::super::preview_publication::{publish_resize_preview, Plane};
    use super::super::shared::{Address32, ServiceCompletion};
    use core::mem::MaybeUninit;

    const OBJECT: [u32; 7] = [0x91, 0xa00000, 4096, 128, 120, 32, 0x81001234];
    const OLD_PRIMARY: [u32; 7] = [0x17, 0x9c9000, 64, 16, 16, 4, 0x00400000];
    const HISTORIES: [[u32; 7]; 2] = [
        [0x10203040, 0x9c7000, 0x13579bdf, 0x2468ace0, 0x0badcafe, 0x81234567, 0x55667788],
        [0xfedcba98, 0x9d7000, 0x89abcdef, 0x76543210, 0xa55a3cc3, 0x80000001, 0xffffffff],
    ];
    const SNAPSHOTS: [[u32; 7]; 2] = [
        [0x31415926, 0x9c9000, 0x27182818, 0x44332211, 0x88776655, 0xcafebabe, 0x5aa53cc3],
        [0xabcdef01, 0x9da000, 0x90807060, 0x10293847, 0x56473829, 0x13572468, 0x8000ffff],
    ];
    const GEOMETRIES: [(u32, u32, [u32; 7]); 4] = [
        (272, 204, [0x91, 0xa00000, 110976, 544, 544, 204, 0x81001234]),
        (272, 180, [0x91, 0xa00000, 97920, 544, 544, 180, 0x81001234]),
        (272, 153, [0x91, 0xa00000, 83232, 544, 544, 153, 0x81001234]),
        (204, 204, [0x91, 0xa00000, 83232, 408, 408, 204, 0x81001234]),
    ];

    fn plane([format, address, length, stride, width, height, flags]: [u32; 7]) -> Plane {
        Plane { format, address: Address32(address), length, stride, width, height, flags }
    }

    fn bytes(words: [u32; 7]) -> [u8; 28] {
        core::array::from_fn(|i| words[i / 4].to_ne_bytes()[i % 4])
    }

    unsafe fn initialized_bytes(slot: &MaybeUninit<Plane>) -> &[u8] {
        unsafe { core::slice::from_raw_parts(slot.as_ptr().cast(), 28) }
    }

    #[repr(C)]
    struct Destinations {
        before: u32,
        primary: MaybeUninit<Plane>,
        middle: u32,
        secondary: MaybeUninit<Plane>,
        after: u32,
    }

    impl Destinations {
        fn new(history: [u32; 7]) -> Self {
            Self {
                before: 0x19375573, primary: MaybeUninit::new(plane(OLD_PRIMARY)),
                middle: 0x28466482, secondary: MaybeUninit::new(plane(history)),
                after: 0xe3ad4f69,
            }
        }

        fn assert_guards(&self) {
            assert_eq!([self.before, self.middle, self.after], [0x19375573, 0x28466482, 0xe3ad4f69]);
        }
    }

    #[test]
    fn root_publication_reentry_updates_all_primary_words_and_retains_secondary() {
        for history in HISTORIES {
            let mut slots = Destinations::new(history);
            for (width, height, expected) in GEOMETRIES {
                let destination = plane(OBJECT).resized_preview(width, height);
                unsafe {
                    publish_resize_preview(ServiceCompletion(1), destination, None,
                        || slots.primary.as_mut_ptr(),
                        || panic!("root has no secondary target"));
                    assert_eq!(initialized_bytes(&slots.primary), &bytes(expected));
                    assert_eq!(initialized_bytes(&slots.secondary), &bytes(history));
                }
                slots.assert_guards();
            }
        }
    }

    #[test]
    fn direct_publication_copies_only_supplied_snapshot_after_primary() {
        for (history, supplied) in HISTORIES.into_iter().zip(SNAPSHOTS) {
            let mut slots = Destinations::new(history);
            let snapshot = MaybeUninit::new(plane(supplied));
            let (width, height, expected) = GEOMETRIES[0];
            let primary = slots.primary.as_mut_ptr();
            unsafe {
                publish_resize_preview(ServiceCompletion(1), plane(OBJECT).resized_preview(width, height), Some(&snapshot),
                    || primary,
                    || {
                        assert_eq!(initialized_bytes(&*primary.cast::<MaybeUninit<Plane>>()), &bytes(expected));
                        &mut slots.secondary
                    });
                assert_eq!(initialized_bytes(&slots.primary), &bytes(expected));
                assert_eq!(initialized_bytes(&slots.secondary), &bytes(supplied));
                assert_eq!(initialized_bytes(&snapshot), &bytes(supplied));
                let (width, height, expected) = GEOMETRIES[1];
                publish_resize_preview(ServiceCompletion(1), plane(OBJECT).resized_preview(width, height), None,
                    || slots.primary.as_mut_ptr(),
                    || panic!("root re-entry has no secondary target"));
                assert_eq!(initialized_bytes(&slots.primary), &bytes(expected));
                assert_eq!(initialized_bytes(&slots.secondary), &bytes(supplied));
            }
            slots.assert_guards();
        }
    }

    #[test]
    fn failed_publication_leaves_both_slots_and_skips_target_resolution() {
        let slots = Destinations::new(HISTORIES[0]);
        let snapshot = MaybeUninit::new(plane(SNAPSHOTS[0]));
        for status in [0, 2, u32::MAX] {
            for supplied in [None, Some(&snapshot)] {
                unsafe {
                    publish_resize_preview(ServiceCompletion(status), plane(OBJECT).resized_preview(272, 204), supplied,
                        || panic!("failed primary target"),
                        || panic!("failed secondary target"));
                    assert_eq!(initialized_bytes(&slots.primary), &bytes(OLD_PRIMARY));
                    assert_eq!(initialized_bytes(&slots.secondary), &bytes(HISTORIES[0]));
                }
                slots.assert_guards();
            }
        }
    }

    #[test]
    fn direct_publication_accepts_partially_initialized_opaque_snapshot() {
        let mut slots = Destinations::new(HISTORIES[1]);
        let mut snapshot = MaybeUninit::<Plane>::uninit();
        let known_flags = 0xa17463ef;
        unsafe {
            core::ptr::addr_of_mut!((*snapshot.as_mut_ptr()).flags).write(known_flags);
            publish_resize_preview(ServiceCompletion(1), plane(OBJECT).resized_preview(272, 204), Some(&snapshot),
                || slots.primary.as_mut_ptr(),
                || &mut slots.secondary);
            assert_eq!(initialized_bytes(&slots.primary), &bytes(GEOMETRIES[0].2));
            assert_eq!(core::ptr::addr_of!((*slots.secondary.as_ptr()).flags).read(), known_flags);
        }
        slots.assert_guards();
    }
}
