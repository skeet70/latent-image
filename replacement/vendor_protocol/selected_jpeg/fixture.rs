use std::{cell::Cell, env, fs};
use xm1_selected_jpeg::{decode_selected_jpeg, decode_selected_raf_embedded, queue_selected_jpeg, queue_selected_raf_embedded, EmbeddedError, Error, Limits, QueueError, QueuedPhoto};
use xm1_vendor_protocol::{filesystem_catalog::{Drive, MediaPath}, filesystem_format::{FormatError, Sector, SectorCount},
    filesystem_mount::mount_fat16, filesystem_runtime::{HostVolume, SectorIo}, filesystem_worker::{PlaybackDispatchOwner, SectorFileWorker},
    media_parser::{MediaError, PlaybackReadError, ThumbRange}, playback_browse::{BrowseError, DcfError, DcfObjectKey, Direction, MountedPhotoPlayback, PhotoReadOperation}};
use render_commands::{PANEL_BYTES, SurfaceId, context::{ContextError, GraphicsContext, OutputMode, RenderOutputError},
    publisher::{CloseState, ContextId, Publisher, SubmissionError}};
use render_commands::raster::{OrientationPolicy, RasterError};
#[path = "../../render_commands/src/test_buffers.rs"]
mod test_buffers;
use test_buffers::StaticBuffers;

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
fn install_surface(graphics: &mut GraphicsContext, surface: SurfaceId, identity: u64, buffers: [&'static mut [u8]; 2]) {
    let [first, second] = buffers;
    graphics.install(Publisher::new(ContextId::new(identity).unwrap(), surface, first, second).unwrap()).ok().unwrap();
}
fn present(graphics: &mut GraphicsContext, photo: &QueuedPhoto, expected: &[u8], size: usize) {
    let batch = photo.batch();
    let [Some(panel), Some(wide)] = batch.frames() else { panic!("missing output") };
    assert_eq!(graphics.take_output_presented(), None);
    for (member, width, height, pillar) in [(panel, 720, 480, 120), (wide, 960, 544, 208)] {
        graphics.submit_member(batch, member, |actual, pixels| {
            assert_eq!(actual, member);
            assert_eq!(pixels.len(), width * height * 4);
            for (i, color) in pixels.chunks_exact(4).enumerate() {
                let (x, y) = (i % width, i / width);
                if x < pillar || x >= width - pillar {
                    assert_eq!(color, [0,0,0,255]);
                } else {
                    let source = (y * size / height * size + (x - pillar) * size / height) * 3;
                    assert_eq!(&color[..3], &expected[source..source+3]);
                    assert_eq!(color[3], 255);
                }
            }
            Ok::<_, SubmissionError<()>>(())
        }).unwrap().unwrap();
    }
    graphics.acknowledge(wide.surface, wide.frame).unwrap();
    assert_eq!(graphics.take_output_presented(), None);
    assert!(graphics.acknowledge(panel.surface, wide.frame).is_err());
    graphics.acknowledge(panel.surface, panel.frame).unwrap();
    assert_eq!(graphics.take_output_presented().unwrap().batch, batch);
    assert_eq!(graphics.take_output_presented(), None);
}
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
    let mut graphics = GraphicsContext::new();
    static PANEL: StaticBuffers = StaticBuffers::new(0x8d);
    static WIDE: StaticBuffers<{960 * 544 * 4}> = StaticBuffers::new(0x8d);
    install_surface(&mut graphics, SurfaceId::Osd, 11, PANEL.take());
    assert_eq!(queue_selected_jpeg(&mut play,&jpg(1),&issuer,Limits::default(), |_| panic!("missing surface read"),
        &mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap_err(),QueueError::Render(RenderOutputError::Context(ContextError::MissingSurface)));
    install_surface(&mut graphics, SurfaceId::Stage3, 12, WIDE.take());
    let first = queue_selected_jpeg(&mut play,&jpg(1),&issuer,Limits::default(), |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap();
    assert_eq!((first.path(),first.object(),first.dimensions()),(&jpg(1),key(1),(16,16)));
    present(&mut graphics,&first,&a,16);
    assert_eq!(first.identity().metadata_orientation, None);
    assert_eq!(queue_selected_jpeg(&mut play,&jpg(1),&issuer,Limits::default(), |_| true,&mut graphics,
        OutputMode::PanelAndWide,OrientationPolicy::Metadata).unwrap_err(), QueueError::Raster(RasterError::OrientationUnavailable));
    assert!(matches!(decode_selected_jpeg(&mut play,&jpg(2),&issuer,Limits::default(), |_| panic!("foreign member opened")),Err(Error::Selection(DcfError::NotPhotoMember))));
    assert_eq!(play.step(Direction::Next).unwrap().unwrap().key, key(2));
    assert_eq!(decode_selected_jpeg(&mut play,&path("DSCF0002.RAF"),&issuer,Limits::default(), |_| panic!("RAF member opened")).unwrap_err(), Error::NotJpeg);
    let exact = Limits { compressed_bytes: count, rgb_bytes: b.len() };
    let decode = |play: &mut MountedPhotoPlayback<'_, '_, Volume<'_, '_>>, limits| decode_selected_jpeg(play,&path("dscf0002.jpg"),&issuer,limits, |_| true);
    let frame = decode(&mut play,exact).unwrap();
    assert_eq!((frame.path(),frame.object(),frame.dimensions(),frame.rgb8()), (&jpg(2),key(2),(32,32),&b[..]));
    let second = queue_selected_jpeg(&mut play,&path("dscf0002.jpg"),&issuer,exact, |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap();
    assert_eq!((second.path(),second.object(),second.dimensions()),(&jpg(2),key(2),(32,32)));
    present(&mut graphics,&second,&b,32);
    assert_eq!(second.identity().metadata_orientation, Some(9));
    assert_eq!(queue_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |_| true,&mut graphics,
        OutputMode::PanelAndWide,OrientationPolicy::Metadata).unwrap_err(), QueueError::Raster(RasterError::OrientationUnavailable));
    let saved_states = [SurfaceId::Osd,SurfaceId::Stage3].map(|s| graphics.surface(s).unwrap().states());
    let mut queue_reads = 0;
    let refused = queue_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |op| {
        if op == PhotoReadOperation::Read { queue_reads += 1; } queue_reads < 2
    },&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded);
    assert_eq!(refused.unwrap_err(),QueueError::Decode(Error::Read(MediaError::Playback(PlaybackReadError::Cancelled))));
    probe.refuse_close.set(true);
    let refused = queue_selected_jpeg(&mut play,&jpg(2),&issuer,exact, |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded);
    assert!(matches!(refused,Err(QueueError::Decode(Error::Read(MediaError::Playback(PlaybackReadError::Status{read_count:None,..}))))));
    assert_eq!([SurfaceId::Osd,SurfaceId::Stage3].map(|s| graphics.surface(s).unwrap().states()),saved_states);
    assert_eq!(graphics.take_output_presented(),None);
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
        assert_eq!(queue_selected_jpeg(&mut play,&jpg(n),&issuer,Limits::default(), |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap_err(),QueueError::Decode(error));
        assert_eq!([SurfaceId::Osd,SurfaceId::Stage3].map(|s| graphics.surface(s).unwrap().states()),saved_states);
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
    let embedded_photo = queue_selected_raf_embedded(&mut play,&requested,&issuer,embedded_limits,
        |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap();
    let identity = embedded_photo.identity();
    assert_eq!((identity.path,identity.object,identity.embedded,identity.dimensions),(raf(7),key(7),Some(range),(16,16)));
    present(&mut graphics,&embedded_photo,&a,16);
    let embedded_states = [SurfaceId::Osd,SurfaceId::Stage3].map(|s| graphics.surface(s).unwrap().states());
    assert_eq!(decode_selected_raf_embedded(&mut play,&jpg(7),&issuer,embedded_limits, |_| panic!("paired JPG opened")).unwrap_err(),
        source(BrowseError::EmbeddedUnavailable));
    assert_eq!(decode_selected_raf_embedded(&mut play,&requested,&issuer,Limits { compressed_bytes:range.bytes as usize-1,..embedded_limits }, |_| true).unwrap_err(), EmbeddedError::Jpeg(Error::Limit));
    assert_eq!(queue_selected_raf_embedded(&mut play,&requested,&issuer,
        Limits { compressed_bytes:range.bytes as usize-1,..embedded_limits }, |_| true,&mut graphics,OutputMode::PanelAndWide,OrientationPolicy::Encoded).unwrap_err(),
        QueueError::Embedded(EmbeddedError::Jpeg(Error::Limit)));
    assert_eq!([SurfaceId::Osd,SurfaceId::Stage3].map(|s| graphics.surface(s).unwrap().states()),embedded_states);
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
    let [Some(panel),Some(wide)] = embedded_photo.batch().frames() else { panic!("dual output lost") };
    assert_eq!(graphics.close(),CloseState::Pending);
    graphics.acknowledge_detached(panel.surface,panel.frame.context()).unwrap();
    assert_eq!(graphics.close_state(),CloseState::Pending);
    graphics.acknowledge_detached(wide.surface,wide.frame.context()).unwrap();
    assert_eq!(graphics.close_state(),CloseState::Released);
    assert!(graphics.release(panel.surface).is_ok());
    assert!(graphics.release(wide.surface).is_ok());
    println!("mounted selected JPG logical dual-output: both independent RGB rasters queued intact, exact two-latch receipts and refusals preserve prior surfaces; explicit RAF embedded raster also queued with range identity");
}
