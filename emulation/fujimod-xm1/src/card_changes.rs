//! The sectors a run changed on its card, against the image it started from: `card-changes.json` with the image's digest and
//! the sector ranges, and `card-changes.bin` with their bytes in that order.

use crate::bridge::{read, sha256, write};
use crate::sd_host::{MediaImage, RetainedCard};
use fujimod_emulator_devices::parts::sd_card::{Card, SECTOR};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;

const LIST: &str = "card-changes.json";
const DATA: &str = "card-changes.bin";
pub const APPLY_USAGE: &str = "apply-card-changes CARD_IMAGE CHANGES_DIRECTORY";

/// First sector and count.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Range(u32, u32);

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    schema: u32,
    input_sha256: String,
    card_sectors: u32,
    ranges: Vec<Range>,
    data_sha256: String,
}

impl Changes {
    fn sectors(&self) -> impl Iterator<Item = u32> + '_ {
        self.ranges.iter().flat_map(|range| range.0..range.0 + range.1)
    }

    fn load(directory: &Path, input_sha256: &str) -> Result<(Self, Vec<u8>), String> {
        let changes: Self = serde_json::from_slice(&read(&directory.join(LIST))?).map_err(|error| format!("{LIST}: {error}"))?;
        let data = read(&directory.join(DATA))?;
        let ordered = changes.ranges.windows(2).all(|pair| pair[0].0.checked_add(pair[0].1).is_some_and(|end| end <= pair[1].0));
        let bounded = changes.ranges.iter().all(|range| range.1 != 0
            && range.0.checked_add(range.1).is_some_and(|end| end <= changes.card_sectors));
        if changes.schema != 1 || !ordered || !bounded || changes.sectors().count() * SECTOR != data.len() || sha256(&data) != changes.data_sha256 {
            return Err(format!("{}: the card changes are damaged", directory.display()));
        }
        if changes.input_sha256 != input_sha256 {
            return Err(format!("{}: the card changes belong to the image {}, not {input_sha256}", directory.display(), changes.input_sha256));
        }
        Ok((changes, data))
    }
}

/// Writes how `card` differs from `base`, the content of `image`.
pub fn record(base: &Card, image: &MediaImage, card: &Card, directory: &Path) -> Result<Changes, String> {
    let held: BTreeSet<u32> = base.nonzero_sectors().chain(card.nonzero_sectors()).map(|(lba, _)| lba).collect();
    let mut ranges: Vec<Range> = Vec::new();
    let mut data = Vec::new();
    for lba in held {
        let sector = card.sector(lba)?;
        if sector == base.sector(lba)? { continue; }
        match ranges.last_mut() {
            Some(last) if last.0 + last.1 == lba => last.1 += 1,
            _ => ranges.push(Range(lba, 1)),
        }
        data.extend_from_slice(sector);
    }
    let changes = Changes { schema: 1, input_sha256: image.sha256.clone(), card_sectors: card.sectors(), ranges, data_sha256: sha256(&data) };
    write(&directory.join(DATA), &data)?;
    write(&directory.join(LIST), &serde_json::to_vec(&changes).map_err(|error| error.to_string())?)?;
    Ok(changes)
}

/// Puts an earlier run's changes on the card loaded from the same image; returns their data's digest.
pub fn resume(retained: &mut RetainedCard, directory: &Path) -> Result<String, String> {
    let (changes, data) = Changes::load(directory, &retained.image.sha256)?;
    if changes.card_sectors != retained.card.sectors() {
        return Err(format!("{}: the card changes are for a card of {} sectors", directory.display(), changes.card_sectors));
    }
    for (lba, sector) in changes.sectors().zip(data.chunks_exact(SECTOR)) {
        retained.card.write_bytes(u64::from(lba) * SECTOR as u64, sector)?;
    }
    Ok(changes.data_sha256)
}

/// Writes a run's changes into a copy of the image it started from.
pub fn apply(image: &Path, directory: &Path) -> Result<(), String> {
    let fail = |error: std::io::Error| format!("{}: {error}", image.display());
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(image).map_err(fail)?;
    let mut digest = Sha256::new();
    let mut chunk = vec![0; 1 << 20];
    loop {
        match file.read(&mut chunk).map_err(fail)? {
            0 => break,
            length => digest.update(&chunk[..length]),
        }
    }
    let (changes, data) = Changes::load(directory, &format!("{:x}", digest.finalize()))?;
    for (lba, sector) in changes.sectors().zip(data.chunks_exact(SECTOR)) {
        file.write_all_at(sector, u64::from(lba) * SECTOR as u64).map_err(fail)?;
    }
    file.sync_all().map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::tests::machine_with_code;
    use crate::sd_host::{Backing, SdHost, load_image};
    use fujimod_emulator_devices::Device;
    use std::path::PathBuf;

    const SD: u32 = 0xfff5_0000;
    const BUFFER: u32 = 0x0020_0000;
    const DONE: u32 = 0;
    const POLL: u32 = 1;
    const HALFWORD: u32 = 2;
    const WORD: u32 = 4;

    /// A guest that walks a table of (operation, address, value): stores, or waits for any bit of value at the address.
    fn guest(table: &[[u32; 3]]) -> Vec<u32> {
        let mut code = vec![
            0xe28f_0030, 0xe8b0_000e, 0xe351_0000, 0x0aff_fffe, 0xe351_0002, 0x01c2_30b0, 0xe351_0004, 0x0582_3000,
            0xe351_0001, 0x1aff_fff6, 0xe1d2_40b0, 0xe114_0003, 0x0aff_fffc, 0xeaff_fff2,
        ];
        code.extend(table.iter().flatten());
        code
    }

    fn selected_card() -> Vec<[u32; 3]> {
        let mut table = vec![[HALFWORD, SD + 0x2c, 5], [POLL, SD + 0x2c, 2], [HALFWORD, SD + 0x28, 0x100], [HALFWORD, SD + 0x34, 0x1fff]];
        for (word, argument) in [
            (0, 0), (0x081a_0000, 0x1aa), (0x371a_0000, 0), (0x2902_0000, 0x4110_0000), (0x0209_0000, 0), (0x031a_0000, 0),
            (0x0909_0000, 0x1234_0000), (0x071b_0000, 0x1234_0000),
        ] {
            table.extend([[WORD, SD + 8, argument], [WORD, SD + 12, word], [POLL, SD + 0x30, 1], [HALFWORD, SD + 0x30, 0xffff]]);
        }
        table
    }

    /// Writes one sector per word of `sectors` from `first`, each sector holding its word and zeros.
    fn write_sectors(table: &mut Vec<[u32; 3]>, first: u32, sectors: &[u32]) {
        let step = SECTOR as u32;
        table.extend(sectors.iter().zip(0..).map(|(word, index)| [WORD, BUFFER + index * step, *word]));
        table.extend([
            [WORD, SD, 0x4000_0000 + BUFFER], [HALFWORD, SD + 4, step], [HALFWORD, SD + 6, sectors.len() as u32], [WORD, SD + 8, first],
            [WORD, SD + 12, 0x193a_0027], [POLL, SD + 0x30, 2], [HALFWORD, SD + 0x30, 0xffff],
        ]);
    }

    fn image(words: &[u32]) -> Vec<u8> {
        let mut bytes = vec![0; words.len() * SECTOR];
        for (sector, word) in bytes.chunks_exact_mut(SECTOR).zip(words) { sector[..4].copy_from_slice(&word.to_le_bytes()); }
        bytes
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("card-changes-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    /// Directory, file table, a file to overwrite, one to delete, one to rewrite unchanged, and free space.
    const BEFORE: [u32; 8] = [0x0101_0101, 0x0002_0304, 0x0a, 0x0b, 0x0c, 0, 0, 0];
    const AFTER: [u32; 8] = [0x0101_e501, 0, 0x1a, 0x0b, 0x0c, 0, 0x1d, 0x1e];

    #[test]
    fn a_guests_files_leave_the_run_and_start_the_next_one() {
        let folder = Folder::new("files");
        let path = folder.0.join("card.img");
        std::fs::write(&path, image(&BEFORE)).unwrap();
        let mut table = selected_card();
        for (first, sectors) in [(6, &AFTER[6..]), (2, &AFTER[2..3]), (4, &AFTER[4..5]), (0, &AFTER[..2])] {
            write_sectors(&mut table, first, sectors);
        }
        table.push([DONE; 3]);
        let mut machine = machine_with_code(&guest(&table));
        let sd = machine.session.node(&machine.document.sd.0).unwrap();
        let load = || load_image(&path, 0x80_0000, 64, Backing::Sparse).unwrap();
        let base = load();
        machine.insert_card(base.clone()).unwrap();
        machine.run(200_000);
        assert_eq!(machine.failure, None);
        let content = |card: &Card| {
            let mut bytes = vec![0; BEFORE.len() * SECTOR];
            card.read_bytes(0, &mut bytes).unwrap();
            bytes
        };
        machine.session.board.inspect_device::<SdHost, _>(sd, |host| {
            assert!(content(host.card()) == image(&AFTER), "{}", host.save());
            record(&base.card, &base.image, host.card(), &folder.0).map(|_| ())
        }).unwrap();

        let listed: serde_json::Value = serde_json::from_slice(&std::fs::read(folder.0.join(LIST)).unwrap()).unwrap();
        assert_eq!(listed["ranges"], serde_json::json!([[0, 3], [6, 2]]));
        let mut next = load();
        resume(&mut next, &folder.0).unwrap();
        assert!(content(&next.card) == image(&AFTER));
        let copy = folder.0.join("copy.img");
        std::fs::copy(&path, &copy).unwrap();
        apply(&copy, &folder.0).unwrap();
        assert!(std::fs::read(&copy).unwrap() == image(&AFTER));

        assert!(apply(&copy, &folder.0).is_err());
        let data = std::fs::read(folder.0.join(DATA)).unwrap();
        std::fs::write(folder.0.join(DATA), &data[1..]).unwrap();
        assert!(resume(&mut load(), &folder.0).is_err());
    }
}
