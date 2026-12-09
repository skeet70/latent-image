use std::{cell::Cell, env, fs};
use xm1_selected_jpeg::{decode_selected_jpeg, decode_selected_raf_embedded, EmbeddedError, Error, Limits};
use xm1_vendor_protocol::{filesystem_catalog::{Drive, MediaPath}, filesystem_format::{FormatError, Sector, SectorCount},
    filesystem_mount::mount_fat16, filesystem_runtime::{HostVolume, SectorIo}, filesystem_worker::{PlaybackDispatchOwner, SectorFileWorker},
    media_parser::{MediaError, PlaybackReadError, ThumbRange}, playback_browse::{BrowseError, DcfError, DcfObjectKey, Direction, MountedPhotoPlayback, PhotoReadOperation}};

#[derive(Default)]
struct Probe { refuse_read: Cell<bool>, refuse_close: Cell<bool>, flushes: Cell<usize>, refused: Cell<usize> }
struct Volume<'a,'p>(HostVolume<'a>, &'p Probe);
impl SectorIo for Volume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.0.sector_bytes() }
    fn read(&mut self, s: Sector, dst: &mut [u8]) -> Result<(), FormatError> {
        if self.1.refuse_read.replace(false) { self.1.refused.set(self.1.refused.get()+1); return Err(FormatError::Device(3)); }
        self.0.read(s,dst)
    }
    fn write(&mut self, _: Sector, _: &[u8]) -> Result<(), FormatError> { panic!("selected photo read wrote medium") }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.1.flushes.set(self.1.flushes.get()+1);
        if self.1.refuse_close.replace(false) { return Err(FormatError::Flush); }
        self.0.flush()
    }
}
fn path(name: &str) -> MediaPath { MediaPath::parse(&format!("A:/DCIM/100_FUJI/{name}")).unwrap() }
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let mut medium = fs::read(&args[0]).unwrap();
    let length = SectorCount((medium.len()/512) as u32);
    let a = fs::read(&args[1]).unwrap(); let b = fs::read(&args[2]).unwrap();
    assert!(b.chunks_exact(3).any(|p| p[0] != p[2]));
    let count: usize = args[3].parse().unwrap();
    let probe = Probe::default();
    let mut volume = Volume(HostVolume::adopt(&mut medium, 512).unwrap(), &probe);
    let mut worker = SectorFileWorker::new(mount_fat16(&mut volume, length, Drive::parse(b'A').unwrap()).unwrap()).unwrap();
    let issuer = PlaybackDispatchOwner::new();
    let key = |n| DcfObjectKey::new(100,n).unwrap();
    let mut selected = Some(key(1));
    let mut play = MountedPhotoPlayback::open(&mut worker,&mut selected).unwrap();
    let jpg = |n| path(&format!("DSCF{n:04}.JPG"));
    let frame = decode_selected_jpeg(&mut play,&jpg(1),&issuer,Limits::default(), |_| true).unwrap();
    assert_eq!((frame.path(),frame.object(),frame.dimensions(),frame.rgb8()), (&jpg(1),key(1),(16,16),&a[..]));
    assert!(matches!(decode_selected_jpeg(&mut play,&jpg(2),&issuer,Limits::default(), |_| panic!("foreign member opened")),Err(Error::Selection(DcfError::NotPhotoMember))));
    assert_eq!(play.step(Direction::Next).unwrap().unwrap().key, key(2));
    assert_eq!(decode_selected_jpeg(&mut play,&path("DSCF0002.RAF"),&issuer,Limits::default(), |_| panic!("RAF member opened")).unwrap_err(), Error::NotJpeg);
    let exact = Limits { compressed_bytes: count, rgb_bytes: b.len() };
    let decode = |play: &mut MountedPhotoPlayback<'_, '_, Volume<'_, '_>>, limits| decode_selected_jpeg(play,&path("dscf0002.jpg"),&issuer,limits, |_| true);
    let frame = decode(&mut play,exact).unwrap();
    assert_eq!((frame.path(),frame.object(),frame.dimensions(),frame.rgb8()), (&jpg(2),key(2),(32,32),&b[..]));
    assert_eq!(decode(&mut play,Limits { rgb_bytes:b.len()-1,..exact }).unwrap_err(),Error::Limit);
    assert_eq!(decode_selected_jpeg(&mut play,&jpg(2),&issuer,Limits {compressed_bytes:count-1,..exact}, |_| panic!("over-limit member opened")).unwrap_err(),Error::Limit);
    let mut reads = 0;
    let before = probe.flushes.get();
    let cancel = decode_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |op| {
        if op == PhotoReadOperation::Read { reads+=1; } reads<2
    });
    assert_eq!((reads,probe.flushes.get()-before,cancel.unwrap_err()),(2,1,Error::Read(MediaError::Playback(PlaybackReadError::Cancelled))));
    let failed = decode_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |op| { if op == PhotoReadOperation::Read { probe.refuse_read.set(true); } true });
    assert!(matches!(failed,Err(Error::Read(MediaError::Playback(PlaybackReadError::Status{..})))));
    assert_eq!(probe.refused.get(),1);
    probe.refuse_close.set(true); let mut reads = 0;
    let closed = decode_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |op| { if op == PhotoReadOperation::Read {reads+=1;} true });
    assert_eq!(reads,2);
    assert!(matches!(closed,Err(Error::Read(MediaError::Playback(PlaybackReadError::Status{read_count:None,..})))));
    assert_eq!(decode(&mut play,exact).unwrap().rgb8(),&b[..]);
    for (n,error) in [(3, Error::Malformed),(4, Error::Malformed),(5, Error::Unsupported),(6, Error::Limit)] {
        assert_eq!(play.step(Direction::Next).unwrap().unwrap().key,key(n));
        assert_eq!(decode_selected_jpeg(&mut play,&jpg(n),&issuer,Limits::default(), |_| true).unwrap_err(),error);
    }
    let raf = |n| path(&format!("DSCF{n:04}.RAF"));
    let range = ThumbRange { offset: args[5].parse().unwrap(), bytes: args[6].parse().unwrap() };
    let embedded_limits = Limits { compressed_bytes: range.bytes as usize, rgb_bytes: a.len() };
    let source = EmbeddedError::Source;
    assert_eq!(decode_selected_raf_embedded(&mut play,&raf(7),&issuer,embedded_limits, |_| panic!("foreign RAF opened")).unwrap_err(),
        source(BrowseError::Dcf(DcfError::NotPhotoMember)));
    assert_eq!(play.step(Direction::Next).unwrap().unwrap().key,key(7));
    let requested = path("dscf0007.raf");
    let mut opens = 0;
    let mut reads = 0;
    let before = probe.flushes.get();
    let embedded = decode_selected_raf_embedded(&mut play,&requested,&issuer,embedded_limits, |op| {
        opens += usize::from(op == PhotoReadOperation::Open);
        reads += usize::from(op == PhotoReadOperation::Read);
        true
    }).unwrap();
    assert_eq!((opens,probe.flushes.get()-before),(1,1));
    assert_eq!((embedded.frame().dimensions(),embedded.frame().rgb8()),((16,16),&a[..]));
    assert_ne!(embedded.frame().rgb8(), fs::read(&args[4]).unwrap()); // nested 8×8 thumbnail
    assert_ne!(embedded.frame().rgb8(), decode_selected_jpeg(&mut play,&jpg(7),&issuer,Limits::default(), |_| true).unwrap().rgb8());
    assert_eq!(embedded.range(),range);
    assert_eq!(embedded.into_identity(),(raf(7),key(7),range,(16,16)));
    assert_eq!(decode_selected_raf_embedded(&mut play,&jpg(7),&issuer,embedded_limits, |_| panic!("paired JPG opened")).unwrap_err(),
        source(BrowseError::EmbeddedUnavailable));
    assert_eq!(decode_selected_raf_embedded(&mut play,&requested,&issuer,Limits { compressed_bytes:range.bytes as usize-1,..embedded_limits }, |_| true).unwrap_err(), EmbeddedError::Jpeg(Error::Limit));
    let mut attempts = 0;
    let before = probe.flushes.get();
    let failed = decode_selected_raf_embedded(&mut play,&requested,&issuer,embedded_limits, |op| {
        if op == PhotoReadOperation::Read { attempts+=1; if attempts == reads { probe.refuse_read.set(true); } }
        true
    });
    assert!(matches!(failed,Err(EmbeddedError::Source(BrowseError::Media(MediaError::Playback(PlaybackReadError::Status{..}))))),
        "last data read: calls={attempts}/{reads}, refusals={}, err={:?}",probe.refused.get(),failed.err());
    assert_eq!((attempts,probe.refused.get(),probe.flushes.get()-before),(reads,2,1));
    probe.refuse_close.set(true);
    let failed = decode_selected_raf_embedded(&mut play,&requested,&issuer,embedded_limits, |_| true);
    assert!(matches!(failed,Err(EmbeddedError::Source(BrowseError::Media(MediaError::Playback(PlaybackReadError::Status{read_count:None,..}))))));
    assert_eq!(decode_selected_raf_embedded(&mut play,&requested,&issuer,embedded_limits, |_| true).unwrap().frame().rgb8(), &a[..]);
    for n in [8,9,10] {
        assert_eq!(play.step(Direction::Next).unwrap().unwrap().key,key(n));
        let err = decode_selected_raf_embedded(&mut play,&raf(n),&issuer,Limits::default(), |_| true).unwrap_err();
        match n {
            8 => assert_eq!(err,source(BrowseError::Media(MediaError::Truncated))),
            9 => assert!(matches!(err, EmbeddedError::Source(BrowseError::Media(_)))),
            _ => assert_eq!(err,EmbeddedError::Jpeg(Error::Malformed)),
        }
    }
    println!("explicit RAF Embedded: exact stored range at {}+{}, independent complete RGB, distinct JPG and nested thumbnail; one open/close, compressed cap applies to embedded only; missing/overrun, early EOI, last data read and close refused",range.offset,range.bytes);
    println!("selected full JPG: two exact independent RGB rasters; grouped member identity; byte/geometry caps; early EOI, missing EOI, progressive, cancelled read, provider read and final close refusals");
}
