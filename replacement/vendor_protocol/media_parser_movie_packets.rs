//! Ordinary unfragmented, self-contained MOV sample tables. No decoder or movie-clock scheduling.
use super::{atom, field, Atom};
use super::super::{add, range, FileSource, MediaError, ReadSeek, Source};
use crate::{filesystem_file_cpu::{CloseCompletion, FileError}, filesystem_runtime::SectorIo, playback_browse::MediaReader};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovieCodec { H264, PcmS16Le }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovieTrack { pub id: u32, pub codec: MovieCodec, pub timescale: u32 }

/// Exact selected AVC sample-entry dimensions and decoder configuration size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AvcDescription { pub width: u16, pub height: u16, pub configuration_bytes: u32 }

/// Times are in the track's media timescale. PCM packets group contiguous frames
/// within a chunk, at most 1024 frames, without crossing a timing run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MoviePacket {
    pub track: MovieTrack, pub offset: u32, pub size: u32,
    pub dts: u64, pub pts: u64, pub duration: u64, pub keyframe: bool,
}

fn unsupported<T>() -> Result<T, MediaError> { Err(MediaError::UnsupportedFormat) }
fn malformed<T>() -> Result<T, MediaError> { Err(MediaError::Malformed) }
fn mul(a: u32, b: u32) -> Result<u32, MediaError> { a.checked_mul(b).ok_or(MediaError::SizeOverflow) }

fn child(source: &mut impl Source, parent: Atom, tag: &[u8; 4]) -> Result<Option<Atom>, MediaError> {
    let mut found = None;
    let mut at = parent.payload;
    while at < parent.end {
        let item = atom(source, at, parent.end)?;
        if &item.tag == tag {
            if found.is_some() { return malformed(); }
            found = Some(item);
        }
        at = item.end;
    }
    Ok(found)
}
fn required(source: &mut impl Source, parent: Atom, tag: &[u8; 4]) -> Result<Atom, MediaError> {
    child(source, parent, tag)?.ok_or(MediaError::UnsupportedFormat)
}
fn full(source: &mut impl Source, item: Atom) -> Result<(), MediaError> {
    if field(source, item, 0)? != 0 { return unsupported(); }
    Ok(())
}
#[derive(Clone, Copy)]
struct Table { atom: Atom, count: u32, header: u32, stride: u32 }
impl Table {
    fn new(source: &mut impl Source, atom: Atom, header: u32, stride: u32) -> Result<Self, MediaError> {
        full(source, atom)?;
        let count = field(source, atom, header - 4)?;
        if count == 0 || count > 1_000_000 { return unsupported(); }
        if add(add(atom.payload, header)?, mul(count, stride)?)? != atom.end { return malformed(); }
        Ok(Self { atom, count, header, stride })
    }
    fn get(self, source: &mut impl Source, index: u32, column: u32) -> Result<u32, MediaError> {
        if index >= self.count || column >= self.stride { return malformed(); }
        field(source, self.atom, add(add(self.header, mul(index, self.stride)?)?, column)?)
    }
}
#[derive(Clone, Copy)]
struct Track {
    info: MovieTrack, duration: u32, uniform: u32, sizes: Table, chunks: Table,
    mapping: Table, timing: Table, sync: Option<Table>,
    avc: Option<(Atom, AvcDescription)>, channels: u16,
}
impl Track {
    fn parse(source: &mut impl Source, trak: Atom) -> Result<Self, MediaError> {
        if child(source, trak, b"edts")?.is_some() { return unsupported(); }
        let tkhd = required(source, trak, b"tkhd")?;
        if field(source, tkhd, 0)? >> 24 != 0 { return unsupported(); }
        let id = field(source, tkhd, 12)?;
        let mdia = required(source, trak, b"mdia")?;
        let mdhd = required(source, mdia, b"mdhd")?;
        full(source, mdhd)?;
        let timescale = field(source, mdhd, 12)?;
        let duration = field(source, mdhd, 16)?;
        if id == 0 || timescale == 0 || duration == 0 { return malformed(); }
        let hdlr = required(source, mdia, b"hdlr")?;
        let handler = field(source, hdlr, 8)?.to_be_bytes();
        let minf = required(source, mdia, b"minf")?;
        let dinf = required(source, minf, b"dinf")?;
        let dref = required(source, dinf, b"dref")?;
        full(source, dref)?;
        if field(source, dref, 4)? != 1 { return unsupported(); }
        let reference = atom(source, add(dref.payload, 8)?, dref.end)?;
        if !matches!(&reference.tag, b"url " | b"alis") || reference.end != dref.end ||
            reference.end - reference.payload != 4 || field(source, reference, 0)? != 1 { return unsupported(); }
        let stbl = required(source, minf, b"stbl")?;
        for tag in [b"ctts", b"cslg", b"stz2", b"co64", b"sbgp", b"sgpd", b"stps"] {
            if child(source, stbl, tag)?.is_some() { return unsupported(); }
        }
        let stsd = required(source, stbl, b"stsd")?;
        full(source, stsd)?;
        if field(source, stsd, 4)? != 1 { return unsupported(); }
        let desc = atom(source, add(stsd.payload, 8)?, stsd.end)?;
        if desc.end != stsd.end || desc.end - desc.payload < 8 ||
            field(source, desc, 4)? != 1 { return unsupported(); }
        let mut avc = None;
        let mut channel_count = 0;
        let (codec, frame_size) = match (&handler, &desc.tag) {
            (b"vide", b"avc1") => {
                if desc.end - desc.payload < 78 { return malformed(); }
                let dimensions = field(source, desc, 24)?;
                let width = (dimensions >> 16) as u16;
                let height = dimensions as u16;
                let config = required(source, Atom { payload: add(desc.payload, 78)?, ..desc }, b"avcC")?;
                let configuration_bytes = config.end - config.payload;
                if width == 0 || height == 0 || !(7..=4096).contains(&configuration_bytes) { return unsupported(); }
                avc = Some((config, AvcDescription { width, height, configuration_bytes }));
                (MovieCodec::H264, 0)
            }
            (b"soun", b"sowt") => {
                if desc.end - desc.payload < 28 || field(source, desc, 8)? != 0 { return unsupported(); }
                let format = field(source, desc, 16)?;
                let channels = format >> 16;
                if channels == 0 || format & 0xffff != 16 || u64::from(field(source, desc, 24)?) != u64::from(timescale) << 16 { return unsupported(); }
                channel_count = channels as u16;
                (MovieCodec::PcmS16Le, mul(channels, 2)?)
            }
            _ => return unsupported(),
        };
        let stsz = required(source, stbl, b"stsz")?;
        let uniform = field(source, stsz, 4)?;
        if codec == MovieCodec::PcmS16Le && uniform != frame_size { return unsupported(); }
        let sizes = Table::new(source, stsz, 12, if uniform == 0 { 4 } else { 0 })?;
        let stco = required(source, stbl, b"stco")?;
        let stsc = required(source, stbl, b"stsc")?;
        let stts = required(source, stbl, b"stts")?;
        let chunks = Table::new(source, stco, 8, 4)?;
        let mapping = Table::new(source, stsc, 8, 12)?;
        let timing = Table::new(source, stts, 8, 8)?;
        let sync = child(source, stbl, b"stss")?.map(|a| Table::new(source, a, 8, 4)).transpose()?;
        if codec == MovieCodec::PcmS16Le && sync.is_some() { return unsupported(); }
        Ok(Self { info: MovieTrack { id, codec, timescale }, duration, uniform, sizes, chunks, mapping, timing, sync, avc, channels: channel_count })
    }
}
#[derive(Clone, Copy, Default)]
struct Cursor {
    sample: u32, chunk: u32, mapping: u32, timing: u32, sync: u32,
    chunk_left: u32, time_left: u32, delta: u32, offset: u32, dts: u64,
}
impl Cursor {
    fn next(&mut self, source: &mut impl Source, track: Track, mdat: Atom) -> Result<Option<MoviePacket>, MediaError> {
        if self.sample == track.sizes.count {
            if self.chunk != track.chunks.count || self.chunk_left != 0 || self.mapping + 1 != track.mapping.count ||
                self.timing != track.timing.count || self.time_left != 0 || self.dts != u64::from(track.duration) ||
                track.sync.is_some_and(|sync| self.sync != sync.count) { return malformed(); }
            return Ok(None);
        }
        if self.chunk_left == 0 {
            let number = self.chunk + 1;
            if self.mapping + 1 < track.mapping.count {
                let next = track.mapping.get(source, self.mapping + 1, 0)?;
                if next < number { return malformed(); }
                if next == number { self.mapping += 1; }
            }
            let first = track.mapping.get(source, self.mapping, 0)?;
            if first == 0 || first > number || (number == 1 && (first != 1 || self.mapping != 0)) ||
                track.mapping.get(source, self.mapping, 8)? != 1 { return malformed(); }
            self.chunk_left = track.mapping.get(source, self.mapping, 4)?;
            if self.chunk_left == 0 { return malformed(); }
            let offset = track.chunks.get(source, self.chunk, 0)?;
            if offset < self.offset { return malformed(); }
            self.offset = offset;
            self.chunk += 1;
        }
        if self.time_left == 0 {
            self.time_left = track.timing.get(source, self.timing, 0)?;
            self.delta = track.timing.get(source, self.timing, 4)?;
            if self.time_left == 0 || self.delta == 0 ||
                (track.info.codec == MovieCodec::PcmS16Le && self.delta != 1) { return malformed(); }
            self.timing += 1;
        }
        let count = match track.info.codec {
            MovieCodec::H264 => 1,
            MovieCodec::PcmS16Le => self.chunk_left.min(self.time_left).min(1024),
        };
        if count > track.sizes.count - self.sample { return malformed(); }
        let size = if track.uniform == 0 { track.sizes.get(source, self.sample, 0)? } else { mul(count, track.uniform)? };
        let end = range(source, self.offset, size)?;
        if size == 0 || self.offset < mdat.payload || end > mdat.end { return malformed(); }
        let keyframe = match track.sync {
            Some(sync) if self.sync < sync.count => {
                let sample = sync.get(source, self.sync, 0)?;
                if sample <= self.sample { return malformed(); }
                if sample == self.sample + 1 { self.sync += 1; true } else { false }
            }
            Some(_) => false,
            None => true,
        };
        let duration = u64::from(self.delta) * u64::from(count);
        let packet = MoviePacket { track: track.info, offset: self.offset, size, dts: self.dts,
            pts: self.dts, duration, keyframe };
        self.offset = end;
        self.sample += count;
        self.chunk_left -= count;
        self.time_left -= count;
        self.dts = self.dts.checked_add(duration).ok_or(MediaError::SizeOverflow)?;
        Ok(Some(packet))
    }
}

/// A reader-bound two-track stream. Independent track cursors emit decode order;
/// no cross-track clock conversion, edits, or composition offsets are assumed.
pub struct MoviePackets<'a, I: SectorIo> {
    reader: MediaReader<'a, I>, length: u32, mdat: Atom, tracks: [Track; 2], cursors: [Cursor; 2],
}
impl<'a, I: SectorIo> MoviePackets<'a, I> {
    pub(crate) fn open(mut reader: MediaReader<'a, I>) -> Result<Self, MediaError> {
        let entry = reader.metadata()?;
        if entry.valid_size.0 != entry.size.0 { return Err(MediaError::Truncated); }
        let length = u32::try_from(entry.size.0).map_err(|_| MediaError::SizeOverflow)?;
        let mut scratch = [0; 512];
        let mut source = FileSource { reader: &mut reader, length, scratch: &mut scratch, window_start: 0, window_bytes: 0 };
        let root = Atom { start: 0, payload: 0, end: length, tag: *b"root" };
        if child(&mut source, root, b"moof")?.is_some() { return unsupported(); }
        let moov = required(&mut source, root, b"moov")?;
        let mdat = required(&mut source, root, b"mdat")?;
        if child(&mut source, moov, b"mvex")?.is_some() { return unsupported(); }
        let mut tracks = [None; 2];
        let mut at = moov.payload;
        while at < moov.end {
            let item = atom(&mut source, at, moov.end)?;
            if item.tag == *b"trak" {
                let track = Track::parse(&mut source, item)?;
                let index = usize::from(track.info.codec == MovieCodec::PcmS16Le);
                if tracks[index].replace(track).is_some() { return unsupported(); }
            }
            at = item.end;
        }
        let [Some(video), Some(audio)] = tracks else { return unsupported(); };
        if video.info.id == audio.info.id { return malformed(); }
        let tracks = [video, audio];
        // Both track cursors must reach EOF, and their extents must not overlap.
        let mut cursors = [Cursor::default(); 2];
        let mut pending = [
            cursors[0].next(&mut source, video, mdat)?,
            cursors[1].next(&mut source, audio, mdat)?,
        ];
        let mut end = mdat.payload;
        while pending.iter().any(Option::is_some) {
            let index = match pending {
                [Some(left), Some(right)] => usize::from(right.offset < left.offset),
                [None, Some(_)] => 1,
                _ => 0,
            };
            let packet = pending[index].unwrap();
            if packet.offset < end { return malformed(); }
            end = add(packet.offset, packet.size)?;
            pending[index] = cursors[index].next(&mut source, tracks[index], mdat)?;
        }
        Ok(Self { reader, length, mdat, tracks, cursors: [Cursor::default(); 2] })
    }
    /// Video then PCM, independent of their order in the file.
    pub fn tracks(&self) -> [MovieTrack; 2] { self.tracks.map(|track| track.info) }
    pub fn avc_description(&self) -> AvcDescription { self.tracks[0].avc.unwrap().1 }
    pub fn pcm_channels(&self) -> u16 { self.tracks[1].channels }
    /// Read the exact AVCDecoderConfigurationRecord payload from the selected lease.
    pub fn avc_configuration<'b>(&mut self, output: &'b mut [u8]) -> Result<&'b [u8], MediaError> {
        let (config, description) = self.tracks[0].avc.unwrap();
        let storage = output.get_mut(..description.configuration_bytes as usize).ok_or(MediaError::ScratchTooSmall)?;
        ReadSeek::seek(&mut self.reader, config.payload)?;
        if self.reader.read(storage)? != storage.len() { return Err(MediaError::Truncated); }
        Ok(storage)
    }
    /// Seek to a zero-based packet ordinal in one track. A missing ordinal
    /// leaves both cursors unchanged. Uses a bounded table scan, not a sample index.
    pub fn seek_packet(&mut self, track: MovieCodec, ordinal: u32) -> Result<bool, MediaError> {
        let Some((cursor, _)) = self.locate(track, ordinal)? else { return Ok(false); };
        self.cursors[Self::index(track)] = cursor;
        Ok(true)
    }
    /// Sample-table identity without reading the payload or advancing either cursor.
    pub fn packet_at(&mut self, track: MovieCodec, ordinal: u32) -> Result<Option<MoviePacket>, MediaError> {
        Ok(self.locate(track, ordinal)?.map(|(_, packet)| packet))
    }
    fn locate(&mut self, track: MovieCodec, ordinal: u32) -> Result<Option<(Cursor, MoviePacket)>, MediaError> {
        let index = Self::index(track);
        let mut cursor = Cursor::default();
        let mut scratch = [0; 512];
        let mut source = FileSource { reader: &mut self.reader, length: self.length, scratch: &mut scratch, window_start: 0, window_bytes: 0 };
        for _ in 0..ordinal {
            if cursor.next(&mut source, self.tracks[index], self.mdat)?.is_none() { return Ok(None); }
        }
        let mut probe = cursor;
        Ok(probe.next(&mut source, self.tracks[index], self.mdat)?.map(|packet| (cursor, packet)))
    }
    fn index(track: MovieCodec) -> usize { usize::from(track == MovieCodec::PcmS16Le) }
    /// Read exactly one packet into caller storage. Too-small storage is retryable;
    /// successful EOF is None. Only the returned packet size is valid output.
    pub fn next(&mut self, track: MovieCodec, output: &mut [u8]) -> Result<Option<MoviePacket>, MediaError> {
        let index = Self::index(track);
        let mut cursor = self.cursors[index];
        let mut scratch = [0; 512];
        let mut source = FileSource { reader: &mut self.reader, length: self.length, scratch: &mut scratch, window_start: 0, window_bytes: 0 };
        let Some(packet) = cursor.next(&mut source, self.tracks[index], self.mdat)? else { return Ok(None); };
        let storage = output.get_mut(..packet.size as usize).ok_or(MediaError::ScratchTooSmall)?;
        ReadSeek::seek(&mut self.reader, packet.offset)?;
        if self.reader.read(storage)? != storage.len() { return Err(MediaError::Truncated); }
        self.cursors[index] = cursor;
        Ok(Some(packet))
    }
    pub fn close(self) -> Result<CloseCompletion, FileError> { self.reader.close() }
}
