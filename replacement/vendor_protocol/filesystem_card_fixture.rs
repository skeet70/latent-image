//! Synthetic cards, built from the FAT and exFAT specifications without the owned file code.
//! No byte comes from a camera or from a real card.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CardKind {
    Fat12,
    Fat16,
    Fat32,
    ExFat,
}
impl CardKind {
    pub const ALL: [Self; 4] = [Self::Fat12, Self::Fat16, Self::Fat32, Self::ExFat];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fat12 => "fat12",
            Self::Fat16 => "fat16",
            Self::Fat32 => "fat32",
            Self::ExFat => "exfat",
        }
    }
}

pub struct FixtureFile {
    pub path: &'static str,
    pub first_cluster: u32,
    pub size: u32,
    pub valid: u32,
    pub contiguous: bool,
    pub data: Vec<u8>,
}

/// What the builder put in the boot sector, in absolute sectors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Geometry {
    pub partition: u32,
    pub volume_sectors: u32,
    pub cluster_sectors: u32,
    pub fat_start: u32,
    pub fat_sectors: u32,
    pub data_start: u32,
    /// The root's first cluster, or its first sector on FAT12 and FAT16.
    pub root: u32,
    pub root_entries: u32,
    pub clusters: u32,
    pub bitmap: Option<(u32, u64)>,
}

pub struct Card {
    pub kind: CardKind,
    pub geometry: Geometry,
    pub capacity: u32,
    /// The card from sector 0 to the last sector in use.
    pub bytes: Vec<u8>,
    pub files: Vec<FixtureFile>,
}

pub const SECTOR: usize = 512;
pub const SERIAL: u32 = 0x1234_5678;
/// Fills clusters behind a file's valid length.
pub const STALE: u8 = 0xee;
const CLUSTER_SECTORS: u32 = 2;
const CLUSTER: usize = SECTOR * CLUSTER_SECTORS as usize;
const USED_CLUSTERS: u32 = 40;
const ROOT_ENTRIES: u32 = 64;
/// 2020-01-02 03:04:06.
const STAMP: u32 = (40 << 25 | 1 << 21 | 2 << 16) | (3 << 11 | 4 << 5 | 3);
const END: u32 = 0xffff_ffff;

pub const DELETED: &str = "A:/DELETED.BIN";
pub const DAMAGED: &str = "A:/DAMAGED.BIN";
/// On exFAT the table entries of this contiguous file still hold an older chain, 35 to 38.
pub const STALE_TABLE: &str = "A:/STALE.BIN";
pub const LONG_NAME: &str = "A:/A long name with 41 letters in total.txt";
/// The 8.3 name beside it on FAT.
pub const LONG_NAME_SHORT: &str = "ALONGN~1.TXT";
/// An empty file beside `DSCF0001.RAF`. Stock's directory search does not find it as `DSCF0002.JPG`: its 8.3 name on FAT is
/// another, and its second letter folds to `S` only through the up-case table.
pub const OTHER_SPELLING: &str = "d\u{17f}cf0002.jpg";
/// Where the exFAT root holds the set of [`DAMAGED`].
const DAMAGED_SET: core::ops::Range<usize> = 384..480;

struct Plan {
    path: &'static str,
    clusters: &'static [u32],
    size: u32,
    valid: u32,
    contiguous: bool,
}

const FILES: [Plan; 6] = [
    Plan { path: "A:/CONTIG.BIN", clusters: &[10, 11, 12], size: 2700, valid: 2700, contiguous: true },
    Plan { path: "A:/FRAG.BIN", clusters: &[20, 14, 30, 16], size: 4000, valid: 4000, contiguous: false },
    Plan { path: LONG_NAME, clusters: &[21], size: 300, valid: 300, contiguous: true },
    Plan { path: "A:/VALID.BIN", clusters: &[22, 23, 24], size: 3000, valid: 700, contiguous: true },
    Plan { path: "A:/DCIM/100_FUJI/DSCF0001.RAF", clusters: &[32, 34], size: 2048, valid: 2048, contiguous: false },
    Plan { path: STALE_TABLE, clusters: &[35, 36], size: 1500, valid: 1500, contiguous: true },
];

fn content(index: usize, at: usize) -> u8 {
    (index * 37 + at * 7 + at / 251 + 1) as u8
}

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

impl Card {
    /// `partition` 0 leaves out the partition table.
    pub fn new(kind: CardKind, partition: u32) -> Self {
        let (clusters, reserved, fat_sectors, tables, root_entries) = match kind {
            CardKind::Fat12 => (2000, 1, 6, 2, ROOT_ENTRIES),
            CardKind::Fat16 => (5000, 1, 20, 2, ROOT_ENTRIES),
            CardKind::Fat32 => (70_000, 32, 547, 2, 0),
            CardKind::ExFat => (5000, 24, 40, 1, 0),
        };
        let fat_start = partition + reserved;
        let root_start = fat_start + tables * fat_sectors;
        let data_start = root_start + root_entries * 32 / SECTOR as u32;
        let volume_sectors = data_start - partition + clusters * CLUSTER_SECTORS;
        let geometry = Geometry {
            partition,
            volume_sectors,
            cluster_sectors: CLUSTER_SECTORS,
            fat_start,
            fat_sectors,
            data_start,
            root: if root_entries == 0 { 2 } else { root_start },
            root_entries,
            clusters,
            bitmap: (kind == CardKind::ExFat).then_some((5, u64::from(clusters.div_ceil(8)))),
        };
        let mut card = Self {
            kind,
            geometry,
            // X-M1 1.50 refuses FAT32 on a card of 2 GiB or less.
            capacity: if kind == CardKind::Fat32 { 4_300_000 } else { partition + volume_sectors },
            bytes: vec![0; (data_start + USED_CLUSTERS * CLUSTER_SECTORS) as usize * SECTOR],
            files: Vec::new(),
        };
        if partition != 0 {
            put32(&mut card.bytes, 454, partition);
            put32(&mut card.bytes, 458, volume_sectors);
            card.bytes[450] = match kind {
                CardKind::Fat12 => 1,
                CardKind::Fat16 => 6,
                CardKind::Fat32 => 12,
                CardKind::ExFat => 7,
            };
            card.bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
        }
        if kind == CardKind::ExFat { card.exfat() } else { card.fat() }
        card
    }

    /// A quick format by a computer: writes an empty volume's own sectors and no others.
    pub fn reformat(&mut self, kind: CardKind, partition: u32) {
        let mut new = Self::new(kind, partition);
        let (serial, root) = match kind {
            CardKind::Fat12 | CardKind::Fat16 => (39, new.geometry.root),
            CardKind::Fat32 => (67, new.geometry.data_start),
            CardKind::ExFat => (100, new.geometry.data_start),
        };
        put32(new.boot(), serial, SERIAL + 1);
        if kind == CardKind::ExFat {
            new.seal_boot();
        }
        let system = if kind == CardKind::ExFat { 96 } else { 0 };
        new.sector(root)[system..].fill(0);
        for cluster in 10..USED_CLUSTERS {
            new.link(cluster, 0);
        }
        let end = (new.geometry.data_start + USED_CLUSTERS * CLUSTER_SECTORS) as usize * SECTOR;
        self.bytes.resize(self.bytes.len().max(end), 0);
        // Cluster 5 holds the exFAT bitmap and cluster 9 its case table.
        let mut written = vec![0..1, partition..new.geometry.data_start, root..root + 1];
        if kind == CardKind::ExFat {
            written.extend([6, 14].map(|at| new.geometry.data_start + at..new.geometry.data_start + at + CLUSTER_SECTORS));
        }
        for sector in written.into_iter().flatten() {
            let from = new.sector(sector).to_vec();
            self.sector(sector).copy_from_slice(&from);
        }
        self.kind = kind;
        self.geometry = new.geometry;
        self.capacity = self.capacity.max(new.capacity);
        self.files.clear();
    }

    /// Marks the damaged set as deleted.
    pub fn forget_damaged(&mut self) {
        if self.kind == CardKind::ExFat {
            for entry in self.cluster(2)[DAMAGED_SET].chunks_exact_mut(32) {
                entry[0] &= 0x7f;
            }
        }
    }

    pub fn sector(&mut self, sector: u32) -> &mut [u8] {
        let at = sector as usize * SECTOR;
        &mut self.bytes[at..at + SECTOR]
    }
    pub fn boot(&mut self) -> &mut [u8] {
        self.sector(self.geometry.partition)
    }
    fn cluster(&mut self, cluster: u32) -> &mut [u8] {
        let at = (self.geometry.data_start + (cluster - 2) * CLUSTER_SECTORS) as usize * SECTOR;
        &mut self.bytes[at..at + CLUSTER]
    }
    pub fn link(&mut self, cluster: u32, next: u32) {
        let tables = if self.kind == CardKind::ExFat { 1 } else { 2 };
        for table in 0..tables {
            let start = (self.geometry.fat_start + table * self.geometry.fat_sectors) as usize * SECTOR;
            let cluster = cluster as usize;
            match self.kind {
                CardKind::Fat12 => {
                    let at = start + cluster * 3 / 2;
                    let old = u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]);
                    let next = next as u16 & 0xfff;
                    put16(&mut self.bytes, at, if cluster & 1 == 0 { old & 0xf000 | next } else { old & 15 | next << 4 });
                }
                CardKind::Fat16 => put16(&mut self.bytes, start + cluster * 2, next as u16),
                CardKind::Fat32 => put32(&mut self.bytes, start + cluster * 4, next & 0x0fff_ffff),
                CardKind::ExFat => put32(&mut self.bytes, start + cluster * 4, next),
            }
        }
    }
    fn chain(&mut self, clusters: &[u32]) {
        for (index, &cluster) in clusters.iter().enumerate() {
            self.link(cluster, clusters.get(index + 1).copied().unwrap_or(END));
        }
    }

    fn contents(&mut self) {
        for (index, plan) in FILES.iter().enumerate() {
            let exfat = self.kind == CardKind::ExFat;
            let valid = if exfat { plan.valid } else { plan.size };
            let data: Vec<u8> = (0..plan.size as usize).map(|at| if at < valid as usize { content(index, at) } else { 0 }).collect();
            for (page, &cluster) in plan.clusters.iter().enumerate() {
                let area = self.cluster(cluster);
                area.fill(STALE);
                let from = page * CLUSTER;
                let to = (from + CLUSTER).min(valid as usize);
                if from < to {
                    area[..to - from].copy_from_slice(&data[from..to]);
                }
            }
            if !(exfat && plan.contiguous) {
                self.chain(plan.clusters);
            }
            self.files.push(FixtureFile {
                path: plan.path,
                first_cluster: plan.clusters[0],
                size: plan.size,
                valid,
                contiguous: exfat && plan.contiguous,
                data,
            });
        }
    }

    fn fat(&mut self) {
        let Geometry { partition, volume_sectors, fat_start, fat_sectors, root_entries, .. } = self.geometry;
        let kind = self.kind;
        let boot = self.boot();
        boot[..11].copy_from_slice(b"\xeb\x58\x90FIXTURE ");
        put16(boot, 11, SECTOR as u16);
        boot[13] = CLUSTER_SECTORS as u8;
        put16(boot, 14, (fat_start - partition) as u16);
        boot[16] = 2;
        put16(boot, 17, root_entries as u16);
        boot[21] = 0xf8;
        put16(boot, 24, 32);
        put16(boot, 26, 4);
        put32(boot, 28, partition);
        if volume_sectors < 0x10000 { put16(boot, 19, volume_sectors as u16) } else { put32(boot, 32, volume_sectors) }
        let extended = if kind == CardKind::Fat32 {
            put32(boot, 36, fat_sectors);
            put32(boot, 44, 2);
            put16(boot, 48, 1);
            put16(boot, 50, 6);
            64
        } else {
            put16(boot, 22, fat_sectors as u16);
            36
        };
        boot[extended] = 0x80;
        boot[extended + 2] = 0x29;
        put32(boot, extended + 3, SERIAL);
        boot[extended + 7..extended + 18].copy_from_slice(b"NO NAME    ");
        boot[extended + 18..extended + 26].copy_from_slice(match kind {
            CardKind::Fat12 => b"FAT12   ",
            CardKind::Fat16 => b"FAT16   ",
            _ => b"FAT32   ",
        });
        boot[510..512].copy_from_slice(&[0x55, 0xaa]);
        if kind == CardKind::Fat32 {
            let copy = boot.to_vec();
            self.sector(partition + 6).copy_from_slice(&copy);
            for at in [1, 7] {
                let info = self.sector(partition + at);
                put32(info, 0, 0x4161_5252);
                put32(info, 484, 0x6141_7272);
                put32(info, 488, END);
                put32(info, 492, END);
                put32(info, 508, 0xaa55_0000);
            }
        }
        self.link(0, 0xffff_fff8);
        self.link(1, END);
        self.contents();
        let mut root = Vec::new();
        root.extend(short(b"CONTIG  BIN", 0x20, 10, 2700));
        let mut deleted = short(b"DELETED BIN", 0x20, 26, 600);
        deleted[0] = 0xe5;
        root.extend(deleted);
        root.extend(short(b"FRAG    BIN", 0x20, 20, 4000));
        root.extend(long(&LONG_NAME[3..], b"ALONGN~1TXT"));
        root.extend(short(b"ALONGN~1TXT", 0x20, 21, 300));
        root.extend(short(b"VALID   BIN", 0x20, 22, 3000));
        root.extend(short(b"STALE   BIN", 0x20, 35, 1500));
        root.extend(short(b"DCIM       ", 0x10, 6, 0));
        if root_entries == 0 {
            self.chain(&[2]);
            self.cluster(2)[..root.len()].copy_from_slice(&root);
        } else {
            let at = self.geometry.root as usize * SECTOR;
            self.bytes[at..at + root.len()].copy_from_slice(&root);
        }
        self.fat_directory(6, 0, &short(b"100_FUJI   ", 0x10, 7, 0));
        let mut pictures = short(b"DSCF0001RAF", 0x20, 32, 2048).to_vec();
        pictures.extend(long(OTHER_SPELLING, b"DSCF00~1JPG"));
        pictures.extend(short(b"DSCF00~1JPG", 0x20, 0, 0));
        self.fat_directory(7, 6, &pictures);
    }
    fn fat_directory(&mut self, cluster: u32, parent: u32, entries: &[u8]) {
        self.chain(&[cluster]);
        let area = self.cluster(cluster);
        area[..32].copy_from_slice(&short(b".          ", 0x10, cluster, 0));
        area[32..64].copy_from_slice(&short(b"..         ", 0x10, parent, 0));
        area[64..64 + entries.len()].copy_from_slice(entries);
    }

    fn exfat(&mut self) {
        let Geometry { partition, volume_sectors, fat_start, fat_sectors, data_start, clusters, .. } = self.geometry;
        let bitmap_bytes = clusters.div_ceil(8);
        let boot = self.boot();
        boot[..11].copy_from_slice(b"\xeb\x76\x90EXFAT   ");
        put64(boot, 64, u64::from(partition));
        put64(boot, 72, u64::from(volume_sectors));
        put32(boot, 80, fat_start - partition);
        put32(boot, 84, fat_sectors);
        put32(boot, 88, data_start - partition);
        put32(boot, 92, clusters);
        put32(boot, 96, 2);
        put32(boot, 100, SERIAL);
        boot[105] = 1;
        boot[108] = 9;
        boot[109] = CLUSTER_SECTORS.trailing_zeros() as u8;
        boot[110] = 1;
        boot[111] = 0x80;
        boot[112] = 0xff;
        boot[120..510].fill(0xf4);
        boot[510..512].copy_from_slice(&[0x55, 0xaa]);
        for at in 1..=8 {
            put32(self.sector(partition + at), 508, 0xaa55_0000);
        }
        self.seal_boot();
        self.link(0, 0xffff_fff8);
        self.link(1, END);
        // The root holds two clusters that do not follow each other.
        self.chain(&[2, 8]);
        self.chain(&[5]);
        self.chain(&[9]);
        self.contents();
        self.chain(&[35, 38]);

        let mut table: Vec<u8> = Vec::new();
        let units = [0xffff, 0x61].into_iter().chain(0x41..=0x5a).chain([0xffff, 0xff85]);
        for unit in units {
            table.extend(u16::to_le_bytes(unit));
        }
        self.cluster(9)[..table.len()].copy_from_slice(&table);

        let mut root = vec![0u8; 96];
        root[0] = 0x83;
        root[32] = 0x81;
        put32(&mut root, 52, 5);
        put64(&mut root, 56, u64::from(bitmap_bytes));
        root[64] = 0x82;
        put32(&mut root, 68, table.iter().fold(0u32, |sum, byte| sum.rotate_right(1).wrapping_add(u32::from(*byte))));
        put32(&mut root, 84, 9);
        put64(&mut root, 88, table.len() as u64);
        let file = |index: usize| {
            let plan = &FILES[index];
            set(&plan.path[plan.path.rfind('/').unwrap() + 1..], 0x20, plan.clusters[0], plan.size, plan.valid, plan.contiguous)
        };
        root.extend(file(0));
        let mut deleted = set("DELETED.BIN", 0x20, 26, 600, 600, true);
        for entry in deleted.chunks_exact_mut(32) {
            entry[0] &= 0x7f;
        }
        root.extend(deleted);
        root.extend(file(1));
        // The set's checksum is wrong, and its count reaches into the next set.
        let mut damaged = set("DAMAGED.BIN", 0x20, 27, 600, 600, true);
        damaged[1] = 4;
        damaged[2] ^= 0xff;
        root.extend(damaged);
        assert_eq!(root.len(), DAMAGED_SET.end);
        root.extend(file(2));
        root.extend(file(3));
        root.extend(file(5));
        while root.len() < CLUSTER + 64 {
            let mut filler = set("GONE.BIN", 0x20, 26, 1, 1, true);
            for entry in filler.chunks_exact_mut(32) {
                entry[0] &= 0x7f;
            }
            root.extend(filler);
        }
        root.extend(set("DCIM", 0x10, 6, CLUSTER as u32, CLUSTER as u32, true));
        self.cluster(2).copy_from_slice(&root[..CLUSTER]);
        self.cluster(8)[..root.len() - CLUSTER].copy_from_slice(&root[CLUSTER..]);
        let folder = set("100_FUJI", 0x10, 7, CLUSTER as u32, CLUSTER as u32, true);
        self.cluster(6)[..folder.len()].copy_from_slice(&folder);
        let mut pictures = file(4);
        pictures.extend(set(OTHER_SPELLING, 0x20, 0, 0, 0, false));
        self.cluster(7)[..pictures.len()].copy_from_slice(&pictures);

        let system = [2, 5, 6, 7, 8, 9, 27];
        let used: Vec<u32> = system.iter().copied().chain(FILES.iter().flat_map(|plan| plan.clusters.iter().copied())).collect();
        let map = self.cluster(5);
        for cluster in used {
            map[(cluster - 2) as usize / 8] |= 1 << ((cluster - 2) % 8);
        }
    }
    /// Writes the exFAT boot checksum and the backup boot region.
    pub fn seal_boot(&mut self) {
        let partition = self.geometry.partition;
        let start = partition as usize * SECTOR;
        let mut sum = 0u32;
        for (at, byte) in self.bytes[start..start + 11 * SECTOR].iter().enumerate() {
            if !matches!(at, 106 | 107 | 112) {
                sum = sum.rotate_right(1).wrapping_add(u32::from(*byte));
            }
        }
        for word in self.sector(partition + 11).chunks_exact_mut(4) {
            word.copy_from_slice(&sum.to_le_bytes());
        }
        self.bytes.copy_within(start..start + 12 * SECTOR, start + 12 * SECTOR);
    }
}

fn short(name: &[u8; 11], attributes: u8, cluster: u32, size: u32) -> [u8; 32] {
    let mut entry = [0; 32];
    entry[..11].copy_from_slice(name);
    entry[11] = attributes;
    put16(&mut entry, 20, (cluster >> 16) as u16);
    put32(&mut entry, 22, STAMP.rotate_left(16));
    put16(&mut entry, 26, cluster as u16);
    put32(&mut entry, 28, size);
    entry[14..18].copy_from_slice(&STAMP.rotate_left(16).to_le_bytes());
    put16(&mut entry, 18, (STAMP >> 16) as u16);
    entry
}

fn long(name: &str, alias: &[u8; 11]) -> Vec<u8> {
    let sum = alias.iter().fold(0u8, |sum, byte| sum.rotate_right(1).wrapping_add(*byte));
    let mut units: Vec<u16> = name.encode_utf16().collect();
    if units.len() % 13 != 0 {
        units.push(0);
        units.resize(units.len().next_multiple_of(13), 0xffff);
    }
    let count = units.len() / 13;
    let mut entries = Vec::new();
    for index in (0..count).rev() {
        let mut entry = [0u8; 32];
        entry[0] = index as u8 + 1 | if index + 1 == count { 0x40 } else { 0 };
        entry[11] = 0x0f;
        entry[13] = sum;
        let places = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        for (unit, at) in units[index * 13..].iter().zip(places) {
            put16(&mut entry, at, *unit);
        }
        entries.extend(entry);
    }
    entries
}

fn set(name: &str, attributes: u8, cluster: u32, size: u32, valid: u32, contiguous: bool) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let names = units.len().div_ceil(15);
    let mut entries = vec![0u8; 32 * (2 + names)];
    entries[0] = 0x85;
    entries[1] = names as u8 + 1;
    entries[4] = attributes;
    for at in [8, 12, 16] {
        put32(&mut entries, at, STAMP);
    }
    entries[32] = 0xc0;
    entries[33] = if contiguous { 3 } else { 1 };
    entries[35] = units.len() as u8;
    let hash = name.to_ascii_uppercase().encode_utf16().flat_map(u16::to_le_bytes).fold(0u16, |hash, byte| hash.rotate_right(1).wrapping_add(u16::from(byte)));
    put16(&mut entries, 36, hash);
    put64(&mut entries, 40, u64::from(valid));
    put32(&mut entries, 52, cluster);
    put64(&mut entries, 56, u64::from(size));
    for (index, part) in units.chunks(15).enumerate() {
        let at = 64 + 32 * index;
        entries[at] = 0xc1;
        for (place, unit) in part.iter().enumerate() {
            put16(&mut entries, at + 2 + 2 * place, *unit);
        }
    }
    let sum = entries.iter().enumerate().filter(|(at, _)| !matches!(at, 2 | 3)).fold(0u16, |sum, (_, byte)| sum.rotate_right(1).wrapping_add(u16::from(*byte)));
    put16(&mut entries, 2, sum);
    entries
}
