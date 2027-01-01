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

/// What of the numbers a folder gives is gone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Taken {
    Number,
    /// All of its thousand: the next number lies in the next folder.
    Folder,
}

/// Counts the number in `path` as used by its folder's group. `read` reads a byte, `write` a halfword.
/// `false`, and nothing counted, for a folder whose first number is asked for: passing over it could go on for ever.
pub fn number_taken(context: u32, path: u32, taken: Taken, read: impl Fn(u32) -> u8, mut write: impl FnMut(u32, u16)) -> bool {
    let number = |first: u32, end: u32| (first..end).fold(0, |value, index| 10 * value + u32::from(read(path + index)) - u32::from(b'0'));
    let mut file = number(PATH_FILE, PATH_END);
    if taken == Taken::Folder {
        let of_folder = number(PATH_END - 3, PATH_END);
        if of_folder == 1 {
            return false;
        }
        file += 999 - of_folder;
    }
    let directory = number(PATH_FOLDER, PATH_SUFFIX);
    let record = counter(context, u32::from(read(directory_group(context, directory))));
    write(record + COUNTER_DIRECTORY, directory as u16);
    write(record + COUNTER_FILE, file as u16);
    true
}
