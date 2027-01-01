use crate::ptp::Kind;
use crate::thumbnail::find;

const SMALL: &[u8] = b"\xff\xd8small\xff\xd9";

fn photo(big: bool) -> Vec<u8> {
    let half = |value: u16| if big { value.to_be_bytes() } else { value.to_le_bytes() };
    let word = |value: u32| if big { value.to_be_bytes() } else { value.to_le_bytes() };
    let mut tiff = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend(word(8));
    let entry = |tag: u16, value: u32| [&half(tag)[..], &half(4), &word(1), &word(value)].concat();
    tiff.extend(half(1));
    tiff.extend(entry(0x112, 1));
    tiff.extend(word(26));
    tiff.extend(half(2));
    tiff.extend(entry(0x201, 56));
    tiff.extend(entry(0x202, SMALL.len() as u32));
    tiff.extend(word(0));
    assert_eq!(tiff.len(), 56);
    tiff.extend(SMALL);
    let bytes = (tiff.len() + 8) as u16;
    [&[0xff, 0xd8, 0xff, 0xe1][..], &bytes.to_be_bytes(), b"Exif\0\0", &tiff, b"the rest"].concat()
}

fn raw(jpeg: &[u8]) -> Vec<u8> {
    let mut file = vec![0; 0x94];
    file[0x54..0x58].copy_from_slice(&0x94u32.to_be_bytes());
    file.extend(jpeg);
    file
}

#[test]
fn the_small_picture_is_found_in_both_kinds_of_photo_and_byte_order() {
    for big in [false, true] {
        let photo = photo(big);
        assert_eq!(&photo[find(&photo, Kind::Photo).unwrap()], SMALL);
        let raw = raw(&photo);
        assert_eq!(&raw[find(&raw, Kind::Raw).unwrap()], SMALL);
        assert_eq!(find(&photo, Kind::Clip), None);
    }
}

#[test]
fn a_cut_or_damaged_photo_gives_none_or_a_part_of_itself() {
    for file in [photo(false), photo(true)] {
        for bytes in 0..file.len() - b"the rest".len() {
            assert_eq!(find(&file[..bytes], Kind::Photo), None);
        }
        for at in 0..file.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut file = raw(&file);
                file[at] = value;
                assert!(find(&file, Kind::Raw).is_none_or(|place| place.end <= file.len()));
            }
        }
    }
}
