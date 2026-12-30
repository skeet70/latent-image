//! Whether the settings file on the prepared FAT32 card still owns the sectors the image was given.

use crate::record::{u16_at, u32_at, PlaceToken, Side};

pub const SECTOR_BYTES: usize = 512;
pub const SLOT_SECTORS: u32 = 8;
pub type SectorPage = [u8; SECTOR_BYTES];

const DIRECTORY_ENTRY_BYTES: usize = 32;
const FAT_ENTRY_BYTES: usize = 4;
const CLUSTER_MASK: u32 = 0x0fff_ffff;
const END_OF_CHAIN: u32 = 0x0fff_fff8;
const VOLUME_OR_DIRECTORY: u8 = 0x18;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sector(pub u32);

pub trait ReadSector {
    type Error;
    fn sector(&mut self, at: Sector) -> Result<&SectorPage, Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cluster(pub u32);

/// Where the card tool put the file: two neighbouring clusters, with a slot at the start of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedFile {
    pub name: [u8; 11],
    pub directory: Sector,
    /// The entry's position in its directory sector, 0 to 15.
    pub entry: u8,
    pub first: Cluster,
    pub bytes: u32,
    pub fat: Sector,
    pub slots: [Sector; 2],
}

impl PreparedFile {
    pub fn slot(&self, side: Side) -> Sector {
        match side {
            Side::A => self.slots[0],
            Side::B => self.slots[1],
        }
    }

    pub fn place(&self) -> PlaceToken {
        let mut token = [0; 8];
        token[..4].copy_from_slice(&self.slots[0].0.to_le_bytes());
        token[4..].copy_from_slice(&self.slots[1].0.to_le_bytes());
        PlaceToken(token)
    }

    fn named_by(&self, directory: &SectorPage) -> bool {
        let at = usize::from(self.entry) * DIRECTORY_ENTRY_BYTES;
        directory.get(at..at + DIRECTORY_ENTRY_BYTES).is_some_and(|entry| {
            let cluster = u32::from(u16_at(entry, 20)) << 16 | u32::from(u16_at(entry, 26));
            entry[..11] == self.name && entry[11] & VOLUME_OR_DIRECTORY == 0 && cluster == self.first.0 && u32_at(entry, 28) == self.bytes
        })
    }

    fn link<R: ReadSector>(&self, card: &mut R, cluster: Cluster) -> Result<u32, R::Error> {
        let page = card.sector(Sector(self.fat.0 + cluster.0 / FAT_ENTRIES))?;
        Ok(u32_at(page, (cluster.0 % FAT_ENTRIES) as usize * FAT_ENTRY_BYTES) & CLUSTER_MASK)
    }

    fn owns_its_slots<R: ReadSector>(&self, card: &mut R) -> Result<bool, R::Error> {
        let second = Cluster(self.first.0 + 1);
        Ok(self.named_by(card.sector(self.directory)?)
            && self.link(card, self.first)? == second.0
            && self.link(card, second)? >= END_OF_CHAIN)
    }
}

const FAT_ENTRIES: u32 = (SECTOR_BYTES / FAT_ENTRY_BYTES) as u32;

/// What is known of the card since it was last mounted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Unread,
    Owned,
    Lost,
    /// A format was asked for. Holds until the next start.
    Barred,
}

/// Whether raw writes to the file's slots are allowed.
#[derive(Debug)]
pub struct Ownership {
    file: PreparedFile,
    standing: Standing,
}

/// The right to replace one slot, as long as nothing touches the `Ownership` it came from.
pub struct Permit<'a> {
    ownership: &'a Ownership,
}

impl Permit<'_> {
    pub fn sector(&self, side: Side) -> Sector {
        self.ownership.file.slot(side)
    }
}

impl Ownership {
    pub const fn new(file: PreparedFile) -> Self {
        Self { file, standing: Standing::Unread }
    }

    pub fn file(&self) -> &PreparedFile {
        &self.file
    }

    /// After a mount, and after a USB session in which a computer could write the card.
    pub fn card_may_have_changed(&mut self) {
        if self.standing != Standing::Barred {
            self.standing = Standing::Unread;
        }
    }

    pub fn format_requested(&mut self) {
        self.standing = Standing::Barred;
    }

    /// The slots hold what another card's would.
    pub fn disown(&mut self) {
        if self.standing != Standing::Barred {
            self.standing = Standing::Lost;
        }
    }

    /// Reads the directory entry and the chain unless this card's answer is known.
    pub fn examine<R: ReadSector>(&mut self, card: &mut R) -> Result<(), R::Error> {
        if self.standing == Standing::Unread {
            self.standing = if self.file.owns_its_slots(card)? { Standing::Owned } else { Standing::Lost };
        }
        Ok(())
    }

    pub fn permit(&self) -> Option<Permit<'_>> {
        (self.standing == Standing::Owned).then_some(Permit { ownership: self })
    }
}
