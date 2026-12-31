//! `card-fixtures DIR` writes the synthetic cards and `cards.tsv`, which `Cases.hs` reads.

#[path = "../../vendor_protocol/filesystem_card_fixture.rs"]
#[allow(dead_code)]
mod filesystem_card_fixture;

use filesystem_card_fixture::{Card, CardKind};
use std::fmt::Write;
use std::path::PathBuf;

const PARTITION: u32 = 64;

fn main() -> std::io::Result<()> {
    let directory = PathBuf::from(std::env::args_os().nth(1).expect("usage: card-fixtures DIR"));
    let mut table = String::new();
    for kind in CardKind::ALL {
        let card = Card::new(kind, PARTITION);
        let name = kind.name();
        let geometry = card.geometry;
        let (bitmap_first, bitmap_bytes) = geometry.bitmap.unwrap_or((0, 0));
        writeln!(
            table,
            "card\t{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{bitmap_first}\t{bitmap_bytes}",
            card.capacity, geometry.partition, geometry.cluster_sectors, geometry.fat_start, geometry.fat_sectors, geometry.data_start, geometry.root,
            geometry.root_entries, geometry.clusters,
        )
        .expect("a string takes every row");
        for (index, file) in card.files.iter().enumerate() {
            writeln!(table, "file\t{name}\t{}\t{}\t{}\t{}\t{index}", file.path, file.first_cluster, file.size, file.valid).expect("a string takes every row");
            std::fs::write(directory.join(format!("{name}-{index}.data")), &file.data)?;
        }
        std::fs::write(directory.join(format!("{name}.img")), &card.bytes)?;
    }
    std::fs::write(directory.join("cards.tsv"), table)
}
