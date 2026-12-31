//! What a role left changed on the NAND medium and the SD card, read from the device models.

use fujimod_xm1::machine::Machine;
use fujimod_xm1::sd_host::SdHost;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Rows = BTreeMap<u32, Vec<u8>>;

#[derive(Deserialize)]
struct NandRows { pages: Rows, written_spare: Rows }

/// Written NAND pages with their spare bytes, by row, and the card's nonzero sectors.
pub struct Media { pages: Rows, spare: Rows, sectors: Rows }

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Changed { nand_rows: Vec<u32>, card_sectors: Vec<(u32, u32)> }

impl Media {
    pub fn read(machine: &Machine) -> Result<Self, String> {
        let session = &machine.session;
        let nand = serde_json::to_value(session.nand_medium(&machine.document.nand.0)?.changes()).map_err(|error| error.to_string())?;
        let NandRows { pages, written_spare: spare } = serde_json::from_value(nand).map_err(|error| error.to_string())?;
        let sectors = session.board.inspect_device::<SdHost, _>(session.node(&machine.document.sd.0)?,
            |host| Ok(host.card().nonzero_sectors().map(|(at, bytes)| (at, bytes.to_vec())).collect()))?;
        Ok(Self { pages, spare, sectors })
    }

    /// The rows and runs of (first sector, count) whose bytes differ in `later`.
    pub fn changed(&self, later: &Self) -> Changed {
        let mut nand_rows = differing(&self.pages, &later.pages);
        nand_rows.extend(differing(&self.spare, &later.spare));
        nand_rows.sort_unstable();
        nand_rows.dedup();
        let mut card_sectors: Vec<(u32, u32)> = Vec::new();
        for at in differing(&self.sectors, &later.sectors) {
            match card_sectors.last_mut() {
                Some((first, count)) if *first + *count == at => *count += 1,
                _ => card_sectors.push((at, 1)),
            }
        }
        Changed { nand_rows, card_sectors }
    }
}

fn differing(before: &Rows, after: &Rows) -> Vec<u32> {
    let gone = before.keys().filter(|at| !after.contains_key(at));
    let mut rows: Vec<u32> = after.iter().filter(|(at, bytes)| before.get(at) != Some(bytes)).map(|(at, _)| at).chain(gone).copied().collect();
    rows.sort_unstable();
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[(u32, u8)]) -> Rows { rows.iter().map(|(at, byte)| (*at, vec![*byte])).collect() }

    #[test]
    fn a_program_an_erase_and_a_spare_write_name_their_rows() {
        let before = Media { pages: rows(&[(1, 1), (2, 2)]), spare: rows(&[(1, 1)]), sectors: rows(&[]) };
        let after = Media { pages: rows(&[(1, 1), (3, 3)]), spare: rows(&[(1, 9)]), sectors: rows(&[]) };
        assert_eq!(before.changed(&after), Changed { nand_rows: vec![1, 2, 3], card_sectors: vec![] });
        assert_eq!(before.changed(&before), Changed { nand_rows: vec![], card_sectors: vec![] });
    }

    #[test]
    fn neighbouring_changed_sectors_form_one_run() {
        let before = Media { pages: rows(&[]), spare: rows(&[]), sectors: rows(&[(10, 1), (20, 1)]) };
        let after = Media { pages: rows(&[]), spare: rows(&[]), sectors: rows(&[(10, 2), (11, 5), (12, 5)]) };
        assert_eq!(before.changed(&after).card_sectors, [(10, 3), (20, 1)]);
    }
}
