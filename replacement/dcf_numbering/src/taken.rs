//! Passing over a file number that is on the card although no counter knows it.

const COUNTERS: u32 = 0x21d0;
const DIRECTORY_GROUPS: u32 = 0x2218;

// Counter record.
pub const COUNTER_DIRECTORY: u32 = 4;
pub const COUNTER_FILE: u32 = 6;

// Path layout `L:\DCIM\NNN_SSSSS\PPPPFFFF`.
pub const PATH_FOLDER: u32 = 8;
pub const PATH_SUFFIX: u32 = 0xb;
pub const PATH_FILE: u32 = 0x15;
pub const PATH_END: u32 = 0x19;

pub fn counter(context: u32, group: u32) -> u32 {
    context.wrapping_add(COUNTERS).wrapping_add(group.wrapping_mul(16))
}

pub fn directory_group(context: u32, number: u32) -> u32 {
    context.wrapping_add(DIRECTORY_GROUPS).wrapping_add(number)
}

/// Counts the number in `path` as used by its folder's group. `read` reads a byte, `write` a halfword.
pub fn number_taken(context: u32, path: u32, read: impl Fn(u32) -> u8, mut write: impl FnMut(u32, u16)) {
    let number = |first: u32, end: u32| (first..end).fold(0, |value, index| 10 * value + u32::from(read(path + index)) - u32::from(b'0'));
    let directory = number(PATH_FOLDER, PATH_SUFFIX);
    let record = counter(context, u32::from(read(directory_group(context, directory))));
    write(record + COUNTER_DIRECTORY, directory as u16);
    write(record + COUNTER_FILE, number(PATH_FILE, PATH_END) as u16);
}
