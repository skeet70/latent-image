//! Cards in memory, built from the FAT specification without the owned file code.

use xm1_picture_erase::filesystem_format::{FatKind, FormatError, Sector};
use xm1_picture_erase::filesystem_sector::SectorIo;
use xm1_picture_erase::filesystem_permit::{Card, CardStop, Cause, Insertions};

const SECTOR: usize = 512;
pub const PARTITION: u32 = 128;
pub const FOLDER_CLUSTERS: [u32; 2] = [4, 5];
pub const BOOT_FILE_CLUSTERS: [u32; 2] = [8, 9];

#[derive(Clone)]
pub struct File {
    pub name: [u8; 11],
    pub long: Option<&'static str>,
    pub attributes: u8,
    pub clusters: Vec<u32>,
    pub size: u32,
    pub time: u32,
}
impl File {
    pub fn data(&self) -> Vec<u8> {
        let seed = self.name.iter().fold(self.time, |sum, byte| sum.rotate_left(5) ^ u32::from(*byte));
        (0..self.size).map(|at| (seed.wrapping_add(at).wrapping_mul(0x9e37_79b1) >> 24) as u8).collect()
    }
}

/// How the sector under a write fares when the supply goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cut {
    Clean,
    HalfWritten,
    Garbage,
    /// The write before it, though reported ready, is gone too.
    LastLost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// The supply goes at write `at`, counted from 0. Every later access fails.
    Cut { at: usize, cut: Cut },
    /// Reported failed. `arrives` says whether the card took it.
    WriteError { at: usize, arrives: bool },
    /// The write is good, and the flush after it reports an error.
    FlushError { at: usize },
    /// Reported good, and lost.
    WriteLost { at: usize },
    /// Reported good, and 32 bytes of the sector are wrong, not among them the intended change.
    Neighbour { at: usize },
    /// Unreadable from this write on.
    Unreadable { at: usize },
    ReadError { sector: u32 },
    /// After write `at` these bytes of the card hold something else.
    Turned { at: usize, places: [usize; 2], value: [u8; 2] },
    /// After write `at` another card is in the camera. `other_card` then holds this one.
    Swapped { at: usize },
}

#[derive(Default)]
pub struct Stop(pub CardStop);
impl Clone for Stop {
    fn clone(&self) -> Self {
        let mut stop = Self::default();
        if self.0.stopped() {
            stop.0.set(Cause::Folder);
        }
        stop
    }
}

#[derive(Clone)]
pub struct Disk {
    pub kind: FatKind,
    pub bytes: Vec<u8>,
    pub fat_start: u32,
    pub fat_sectors: u32,
    pub root_start: u32,
    pub data_start: u32,
    pub cluster_sectors: u32,
    pub clusters: u32,
    pub files: Vec<File>,
    pub writes: Vec<u32>,
    pub fault: Option<Fault>,
    pub stop: Stop,
    pub insertions: u32,
    pub other_card: Option<Vec<u8>>,
    unreadable: Option<u32>,
    before_last: Option<(u32, Vec<u8>)>,
    dead: bool,
}

fn put16(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

pub fn entry(name: &[u8; 11], attributes: u8, first: u32, size: u32, time: u32) -> [u8; 32] {
    let mut entry = [0; 32];
    entry[..11].copy_from_slice(name);
    entry[11] = attributes;
    put16(&mut entry, 20, first >> 16);
    put32(&mut entry, 22, time);
    put16(&mut entry, 26, first);
    put32(&mut entry, 28, size);
    entry
}

pub fn long_entries(long: &str, name: &[u8; 11]) -> Vec<[u8; 32]> {
    let sum = name.iter().fold(0u8, |sum, byte| sum.rotate_right(1).wrapping_add(*byte));
    let mut units: Vec<u16> = long.encode_utf16().collect();
    if units.len() % 13 != 0 {
        units.push(0);
        units.resize(units.len().next_multiple_of(13), 0xffff);
    }
    let count = units.len() / 13;
    (0..count).rev().map(|index| {
        let mut entry = [0; 32];
        entry[0] = index as u8 + 1 | if index + 1 == count { 0x40 } else { 0 };
        entry[11] = 0x0f;
        entry[13] = sum;
        for (unit, at) in units[index * 13..].iter().zip([1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]) {
            put16(&mut entry, at, u32::from(*unit));
        }
        entry
    }).collect()
}

impl Disk {
    /// `pictures` go into `DCIM/100_FUJI`, whose clusters are 4 and 5. Cluster 3 is `DCIM`, 2 the root on FAT32, 8 and 9
    /// `FFBOOT.BIN`. Empty slots before the first picture: `gap`.
    pub fn new(kind: FatKind, gap: usize, pictures: &[File]) -> Self {
        Self::starting_at(PARTITION, kind, gap, pictures)
    }

    /// A volume that starts at sector 0 leaves no place for a partition table.
    pub fn starting_at(partition: u32, kind: FatKind, gap: usize, pictures: &[File]) -> Self {
        let (clusters, cluster_sectors, reserved, fat_sectors, root_sectors) = match kind {
            FatKind::Fat12 => (3000, 1, 1, 9, 4),
            FatKind::Fat16 => (5000, 1, 1, 20, 4),
            FatKind::Fat32 => (66_000, 1, 32, 516, 0),
            FatKind::ExFat => unreachable!(),
        };
        let fat_start = partition + reserved;
        let root_start = fat_start + 2 * fat_sectors;
        let data_start = root_start + root_sectors;
        let total = data_start + clusters * cluster_sectors;
        let mut disk = Self {
            kind, bytes: vec![0; total as usize * SECTOR], fat_start, fat_sectors, root_start, data_start, cluster_sectors, clusters,
            files: Vec::new(), writes: Vec::new(), fault: None, stop: Stop::default(), insertions: 1, other_card: None, unreadable: None,
            before_last: None, dead: false,
        };
        let table = &mut disk.bytes[..SECTOR];
        put32(table, 454, partition);
        put32(table, 458, total - partition);
        table[450] = match kind { FatKind::Fat12 => 1, FatKind::Fat16 => 6, _ => 12 };
        table[510..512].copy_from_slice(&[0x55, 0xaa]);
        if partition == 0 {
            table.fill(0);
        }
        for (at, byte) in disk.bytes[64.min(partition as usize) * SECTOR..partition as usize * SECTOR].iter_mut().enumerate() {
            *byte = at as u8 ^ 0x5a;
        }
        let at = partition as usize * SECTOR;
        let boot = &mut disk.bytes[at..at + SECTOR];
        boot[..11].copy_from_slice(b"\xeb\x58\x90ERASE   ");
        put16(boot, 11, SECTOR as u32);
        boot[13] = cluster_sectors as u8;
        put16(boot, 14, reserved);
        boot[16] = 2;
        put16(boot, 17, root_sectors * 16);
        let volume = total - partition;
        if volume < 0x1_0000 && kind != FatKind::Fat32 { put16(boot, 19, volume) } else { put32(boot, 32, volume) }
        boot[21] = 0xf8;
        put16(boot, 24, 32);
        put16(boot, 26, 4);
        put32(boot, 28, partition);
        let extended = if kind == FatKind::Fat32 {
            put32(boot, 36, fat_sectors);
            put32(boot, 44, 2);
            put16(boot, 48, 1);
            put16(boot, 50, 6);
            64
        } else {
            put16(boot, 22, fat_sectors);
            36
        };
        boot[extended] = 0x80;
        boot[extended + 2] = 0x29;
        boot[extended + 7..extended + 18].copy_from_slice(b"NO NAME    ");
        boot[extended + 18..extended + 26].copy_from_slice(match kind { FatKind::Fat12 => b"FAT12   ", FatKind::Fat16 => b"FAT16   ", _ => b"FAT32   " });
        boot[510..512].copy_from_slice(&[0x55, 0xaa]);
        if kind == FatKind::Fat32 {
            let boot = boot.to_vec();
            disk.sector_mut(partition + 6).copy_from_slice(&boot);
            for information in [1, 7] {
                let sector = disk.sector_mut(partition + information);
                put32(sector, 0, 0x4161_5252);
                put32(sector, 484, 0x6141_7272);
                put32(sector, 488, 12_345);
                put32(sector, 492, 77);
                put32(sector, 508, 0xaa55_0000);
            }
            disk.chain(&[2]);
        }
        disk.set_both(0, 0x0fff_fff8);
        disk.set_both(1, 0x0fff_ffff);
        disk.chain(&[3]);
        disk.chain(&FOLDER_CLUSTERS);
        disk.folder(&[3], 0);
        disk.folder(&FOLDER_CLUSTERS, 3);
        let boot_file = File { name: *b"FFBOOT  BIN", long: None, attributes: 0x20, clusters: BOOT_FILE_CLUSTERS.to_vec(), size: 900, time: 0x5821_0000 };
        disk.root_slots(&[entry(b"DCIM       ", 0x10, 3, 0, 0x5821_0000), entry(&boot_file.name, 0x20, 8, 900, 0x5821_0000)]);
        disk.slots(3, 2, &[entry(b"100_FUJI   ", 0x10, 4, 0, 0x5821_0000)]);
        disk.fill(&boot_file);
        disk.files.push(boot_file);
        let mut slot = 2 + gap;
        for erased in 2..slot {
            disk.folder_slot(erased, &{ let mut gone = entry(b"GONE    JPG", 0x20, 0, 0, 0); gone[0] = 0xe5; gone });
        }
        for picture in pictures {
            for long in picture.long.map(|long| long_entries(long, &picture.name)).unwrap_or_default() {
                disk.folder_slot(slot, &long);
                slot += 1;
            }
            let first = picture.clusters.first().copied().unwrap_or(0);
            disk.folder_slot(slot, &entry(&picture.name, picture.attributes, first, picture.size, picture.time));
            slot += 1;
            disk.fill(picture);
            disk.files.push(picture.clone());
        }
        disk
    }

    /// An exFAT volume of clusters of one sector: 2 and 3 are the bitmap, 4 is free, 5 the up-case table, 6 the root, which is empty.
    pub fn exfat() -> Self {
        let (clusters, fat_sectors) = (5000u32, 40);
        let fat_start = PARTITION + 24;
        let data_start = fat_start + fat_sectors;
        let mut disk = Self {
            kind: FatKind::ExFat, bytes: vec![0; (data_start + clusters) as usize * SECTOR], fat_start, fat_sectors, root_start: data_start + 4, data_start, cluster_sectors: 1,
            clusters, files: Vec::new(), writes: Vec::new(), fault: None, stop: Stop::default(), insertions: 1, other_card: None, unreadable: None, before_last: None, dead: false,
        };
        let table = disk.sector_mut(0);
        table[450] = 7;
        put32(table, 454, PARTITION);
        put32(table, 458, data_start + clusters - PARTITION);
        table[510..].copy_from_slice(&[0x55, 0xaa]);
        let boot = disk.sector_mut(PARTITION);
        boot[..11].copy_from_slice(b"\xeb\x76\x90EXFAT   ");
        for (at, value) in [(64, PARTITION), (72, data_start + clusters - PARTITION), (80, 24), (84, fat_sectors), (88, 24 + fat_sectors), (92, clusters), (96, 6), (100, 0x1234)] {
            put32(boot, at, value);
        }
        (boot[108], boot[109], boot[110]) = (9, 0, 1);
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        disk
    }

    pub fn sector(&self, sector: u32) -> &[u8] {
        &self.bytes[sector as usize * SECTOR..][..SECTOR]
    }
    pub fn sector_mut(&mut self, sector: u32) -> &mut [u8] {
        &mut self.bytes[sector as usize * SECTOR..][..SECTOR]
    }
    pub fn cluster_at(&self, cluster: u32) -> usize {
        (self.data_start + (cluster - 2) * self.cluster_sectors) as usize * SECTOR
    }
    pub fn cluster_bytes(&self) -> usize {
        self.cluster_sectors as usize * SECTOR
    }
    pub fn cluster_mut(&mut self, cluster: u32) -> &mut [u8] {
        let (at, bytes) = (self.cluster_at(cluster), self.cluster_bytes());
        &mut self.bytes[at..at + bytes]
    }

    pub fn get(&self, table: u32, cluster: u32) -> u32 {
        let start = (self.fat_start + table * self.fat_sectors) as usize * SECTOR;
        let at = |at: usize| u32::from(self.bytes[start + at]);
        let cluster = cluster as usize;
        match self.kind {
            FatKind::Fat12 => {
                let pair = at(cluster * 3 / 2) | at(cluster * 3 / 2 + 1) << 8;
                if cluster & 1 == 0 { pair & 0xfff } else { pair >> 4 }
            }
            FatKind::Fat16 => at(cluster * 2) | at(cluster * 2 + 1) << 8,
            _ => (at(cluster * 4) | at(cluster * 4 + 1) << 8 | at(cluster * 4 + 2) << 16 | at(cluster * 4 + 3) << 24) & 0x0fff_ffff,
        }
    }
    pub fn set(&mut self, table: u32, cluster: u32, value: u32) {
        let start = (self.fat_start + table * self.fat_sectors) as usize * SECTOR;
        let at = cluster as usize;
        match self.kind {
            FatKind::Fat12 => {
                let at = start + at * 3 / 2;
                let old = u32::from(self.bytes[at]) | u32::from(self.bytes[at + 1]) << 8;
                put16(&mut self.bytes, at, if cluster & 1 == 0 { old & 0xf000 | value & 0xfff } else { old & 0xf | (value & 0xfff) << 4 });
            }
            FatKind::Fat16 => put16(&mut self.bytes, start + at * 2, value),
            // The four bits above an entry belong to nobody and stay.
            _ => put32(&mut self.bytes, start + at * 4, value & 0x0fff_ffff | 0x5000_0000),
        }
    }
    pub fn set_both(&mut self, cluster: u32, value: u32) {
        self.set(0, cluster, value);
        self.set(1, cluster, value);
    }
    pub fn chain(&mut self, clusters: &[u32]) {
        for (index, &cluster) in clusters.iter().enumerate() {
            self.set_both(cluster, clusters.get(index + 1).copied().unwrap_or(0x0fff_ffff));
        }
    }
    fn fill(&mut self, file: &File) {
        self.chain(&file.clusters);
        let data = file.data();
        for (cluster, bytes) in file.clusters.iter().zip(data.chunks(self.cluster_bytes())) {
            self.cluster_mut(*cluster)[..bytes.len()].copy_from_slice(bytes);
        }
    }
    fn folder(&mut self, clusters: &[u32], parent: u32) {
        self.slots(clusters[0], 0, &[entry(b".          ", 0x10, clusters[0], 0, 0), entry(b"..         ", 0x10, parent, 0, 0)]);
    }
    pub fn slots(&mut self, cluster: u32, from: usize, slots: &[[u8; 32]]) {
        for (index, slot) in slots.iter().enumerate() {
            self.cluster_mut(cluster)[(from + index) * 32..][..32].copy_from_slice(slot);
        }
    }
    fn root_slots(&mut self, slots: &[[u8; 32]]) {
        let at = if self.kind == FatKind::Fat32 { self.cluster_at(2) } else { self.root_start as usize * SECTOR };
        for (index, slot) in slots.iter().enumerate() {
            self.bytes[at + index * 32..][..32].copy_from_slice(slot);
        }
    }
    /// Counts through both clusters of the picture folder.
    pub fn folder_slot(&mut self, slot: usize, entry: &[u8; 32]) {
        let per_cluster = self.cluster_bytes() / 32;
        self.slots(FOLDER_CLUSTERS[slot / per_cluster], slot % per_cluster, &[*entry]);
    }
    /// The first slot of the picture folder that holds no entry.
    pub fn free_folder_slot(&self) -> usize {
        let slots = FOLDER_CLUSTERS.iter().flat_map(|cluster| {
            let at = self.cluster_at(*cluster);
            self.bytes[at..at + self.cluster_bytes()].chunks_exact(32)
        });
        slots.enumerate().find(|(_, slot)| matches!(slot[0], 0 | 0xe5)).unwrap().0
    }
    /// The live slots of the picture folder, by a reader of its own.
    pub fn folder_entries(&self) -> Vec<[u8; 32]> {
        let mut entries = Vec::new();
        for cluster in FOLDER_CLUSTERS {
            let at = self.cluster_at(cluster);
            for slot in self.bytes[at..at + self.cluster_bytes()].chunks_exact(32) {
                if slot[0] == 0 {
                    return entries;
                }
                if slot[0] != 0xe5 && slot[0] != b'.' && slot[11] & 0x3f != 0x0f {
                    entries.push(slot.try_into().unwrap());
                }
            }
        }
        entries
    }
    /// What a computer reads through the given table, or `None` for a broken chain.
    pub fn read_file(&self, table: u32, first: u32, size: u32) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        let mut cluster = first;
        while data.len() < size as usize {
            if !(2..self.clusters + 2).contains(&cluster) {
                return None;
            }
            let at = self.cluster_at(cluster);
            data.extend_from_slice(&self.bytes[at..at + self.cluster_bytes()]);
            cluster = self.get(table, cluster);
        }
        data.truncate(size as usize);
        Some(data)
    }
    /// Starts the camera again with this card.
    pub fn restart(&mut self) {
        (self.fault, self.dead, self.stop, self.unreadable, self.before_last) = (None, false, Stop::default(), None, None);
        self.writes.clear();
    }
}

impl SectorIo for Disk {
    fn sector_bytes(&self) -> u16 {
        SECTOR as u16
    }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let bad = self.unreadable == Some(sector.0) || matches!(self.fault, Some(Fault::ReadError { sector: bad }) if bad == sector.0);
        if self.dead || bad {
            return Err(FormatError::Device(1));
        }
        let at = sector.0 as usize * SECTOR;
        output.copy_from_slice(self.bytes.get(at..at + output.len()).ok_or(FormatError::Device(3))?);
        Ok(())
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        assert!(!self.stop.0.stopped(), "a write to a closed card");
        if self.dead {
            return Err(FormatError::Device(1));
        }
        if bytes.len() > SECTOR {
            return bytes.chunks(SECTOR).zip(sector.0..).try_for_each(|(bytes, sector)| self.write(Sector(sector), bytes));
        }
        let now = self.writes.len();
        self.writes.push(sector.0);
        let old = self.sector(sector.0).to_vec();
        match self.fault {
            Some(Fault::Cut { at, cut }) if at == now => {
                self.dead = true;
                match cut {
                    Cut::Clean => {}
                    Cut::HalfWritten => {
                        let half = old.iter().zip(bytes).position(|(old, new)| old != new).unwrap() + 1;
                        self.sector_mut(sector.0)[..half].copy_from_slice(&bytes[..half]);
                    }
                    Cut::Garbage => self.sector_mut(sector.0).fill(0),
                    Cut::LastLost => {
                        if let Some((sector, old)) = self.before_last.take() {
                            self.sector_mut(sector).copy_from_slice(&old);
                        }
                    }
                }
                return Err(FormatError::Device(1));
            }
            Some(Fault::WriteError { at, arrives }) if at == now => {
                if arrives {
                    self.sector_mut(sector.0).copy_from_slice(bytes);
                }
                return Err(FormatError::Device(2));
            }
            Some(Fault::WriteLost { at }) if at == now => return Ok(()),
            Some(Fault::Neighbour { at }) if at == now => {
                self.sector_mut(sector.0).copy_from_slice(bytes);
                let changed = old.iter().zip(bytes).position(|(old, new)| old != new).unwrap() / 32;
                let neighbour = (changed + 1) % 16;
                self.sector_mut(sector.0)[neighbour * 32..][..32].fill(0x77);
                return Ok(());
            }
            Some(Fault::Unreadable { at }) if at == now => {
                self.sector_mut(sector.0).copy_from_slice(bytes);
                self.unreadable = Some(sector.0);
                return Ok(());
            }
            _ => {}
        }
        self.before_last = Some((sector.0, old));
        self.sector_mut(sector.0).copy_from_slice(bytes);
        if let Some(Fault::Turned { at, places, value }) = self.fault {
            if at == now {
                for place in places {
                    self.bytes[place..place + 2].copy_from_slice(&value);
                }
            }
        }
        if let Some(Fault::Swapped { at }) = self.fault {
            if at == now {
                self.insertions += 1;
                core::mem::swap(&mut self.bytes, self.other_card.as_mut().unwrap());
            }
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        let failed = matches!(self.fault, Some(Fault::FlushError { at }) if self.writes.len() == at + 1);
        if self.dead || failed { Err(FormatError::Device(1)) } else { Ok(()) }
    }
}
impl Card for Disk {
    fn insertions(&self) -> Insertions {
        Insertions(self.insertions)
    }
    fn stop(&mut self) -> &mut CardStop {
        &mut self.stop.0
    }
}
