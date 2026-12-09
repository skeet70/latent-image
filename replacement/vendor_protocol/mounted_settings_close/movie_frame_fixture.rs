use super::*;
use std::{cell::Cell, fs, path::Path};
use render_commands::context::{ContextError, RenderOutputError};
use xm1_sector_save::mounted_application::{MovieRenderError, SurfaceAttachment};
use xm1_selected_movie::decode_frame;
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, HEADER_BYTES}};
use xm1_vendor_protocol::{filesystem_catalog::{Drive, EntryName, MediaPath}, filesystem_file_cpu::FileError,
    filesystem_format::{FormatError, Sector, SectorCount}, filesystem_mount::mount_fat16, filesystem_runtime::HostVolume,
    media_parser::{MediaError, movie::{MovieCodec, MovieColourPolicy, MoviePacket, MovieTrack}}, playback_browse::MovieBrowse};

struct ObservedVolume<'a> { volume: HostVolume<'a>, reads: &'a Cell<u64>, refuse_flush: &'a Cell<bool> }
impl SectorIo for ObservedVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.volume.sector_bytes() }
    fn read(&mut self, sector: Sector, out: &mut [u8]) -> Result<(), FormatError> {
        self.reads.set(self.reads.get()+1);
        self.volume.read(sector, out)
    }
    fn write(&mut self, _: Sector, _: &[u8]) -> Result<(), FormatError> { panic!("movie presentation wrote to the card") }
    fn flush(&mut self) -> Result<(), FormatError> {
        if self.refuse_flush.replace(false) { Err(FormatError::Flush) } else { self.volume.flush() }
    }
}

fn ffprobe_packets(file: &str) -> Vec<MoviePacket> {
    let text = fs::read_to_string(format!("{file}.video")).unwrap();
    let mut rows = text.lines();
    let timescale = rows.next().unwrap().strip_prefix("1/").unwrap().parse().unwrap();
    let id = u32::from_str_radix(rows.next().unwrap().strip_prefix("0x").unwrap(),16).unwrap();
    let track = MovieTrack { id, timescale, codec: MovieCodec::H264 };
    rows.map(|row| {
        let fields: Vec<_> = row.split(',').collect();
        MoviePacket { track, pts: fields[0].parse().unwrap(), dts: fields[1].parse().unwrap(), duration: fields[2].parse().unwrap(),
            size: fields[3].parse().unwrap(), offset: fields[4].parse().unwrap(), keyframe: fields[5].starts_with('K') }
    }).collect()
}

// Input planes are the independent FFmpeg decode. Both fixture movies are 4:3.
fn check_surface(surface: SurfaceId, pixels: &[u8], yuv: &[u8], w: usize, h: usize) {
    let area = w*h;
    let (dw,dh) = surface.dimensions();
    let fit = dh*w/h;
    let left = (dw-fit)/2;
    assert_eq!(pixels.len(),dw*dh*4);
    for (i,pixel) in pixels.chunks_exact(4).enumerate() {
        let x = i % dw;
        if x < left || x >= left+fit {
            assert_eq!(pixel,[0,0,0,255]);
            continue;
        }
        let (sx, sy) = ((x-left)*w/fit, (i/dw)*h/dh);
        let k = (sy/2)*(w/2)+sx/2;
        let y = (f64::from(yuv[sy*w+sx])-16.)*255./219.;
        let cb = (f64::from(yuv[area+k])-128.)*255./224.;
        let cr = (f64::from(yuv[area+area/4+k])-128.)*255./224.;
        let (kr,kb) = (0.299,0.114);
        let r = y+2.*(1.-kr)*cr;
        let b = y+2.*(1.-kb)*cb;
        let g = (y-kr*r-kb*b)/(1.-kr-kb);
        for (&actual, expected) in pixel[..3].iter().zip([r,g,b]) {
            assert!(actual.abs_diff(expected.round().clamp(0.,255.) as u8) <= 1, "{surface:?} pixel {i}");
        }
        assert_eq!(pixel[3],255);
    }
}

pub(crate) fn run(args: &[String]) {
    let [card, first, second] = args else { panic!("movie-frame needs card and two extracted MOV paths") };
    let mut image = fs::read(card).unwrap();
    let sectors = SectorCount((image.len()/512).try_into().unwrap());
    let (reads, refuse_flush) = (Cell::new(0), Cell::new(false));
    let mut volume = ObservedVolume { volume: HostVolume::adopt(&mut image,512).unwrap(), reads: &reads, refuse_flush: &refuse_flush };
    let mut worker = SectorFileWorker::new(mount_fat16(&mut volume,sectors,Drive::parse(b'A').unwrap()).unwrap()).unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let selections = [(first,160,120),(second,192,144)].map(|(file,w,h)| {
        let name = EntryName::parse(Path::new(file).file_name().unwrap().to_str().unwrap()).unwrap();
        let browse = MovieBrowse::open(worker.catalog(),directory,Some(&name)).unwrap();
        let path = directory.join(&name).unwrap();
        let location = worker.catalog().resolve(&path).unwrap().location;
        (file,w,h,browse,path,location)
    });
    assert_ne!(selections[0].5,selections[1].5);
    let mut live = settings::backing_bytes(None);
    live[0x7d] = 1 << 5;
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|i| BackupKey(i as u16));
    let (mut banks, mut previous) = ([0xa5; BANK_WINDOW], [0x5a; PREVIOUS_WINDOW]);
    let mut storage = settings::prepare(&mut live,&mut shadow,&keys,&mut banks,&mut previous);
    let original = &mut storage as *mut _;
    let (mut history, mut count, mut ports) = ([[0;76];64], BufferedCount(0), Ports::default());
    let (_,renderer) = RenderFixture::new();
    let mut app = MountedOrdinaryApplication::open_picker(&mut storage,&mut worker,&Configuration,entry(&TABLES,PICKER),Menu::default(),
        EarlyApplicationBuffer { slots: &mut history, count: &mut count },dispatcher(),Transport::default(),renderer,&mut ports).unwrap();
    app.install_default();
    let mode = OutputMode::PanelAndWide;
    let policy = MovieColourPolicy::Bt601Limited420Nearest;
    let mut prior = None;
    for (file,w,h,browse,path,location) in selections {
        let packets = ffprobe_packets(file);
        let planes = fs::read(format!("{file}.yuv")).unwrap();
        let stride = w*h*3/2;
        assert_eq!(planes.len(),packets.len()*stride);
        assert!(!packets[1].keyframe);
        assert_eq!(app.render_selected_movie_frame(&browse,packets.len() as u32,mode,policy,decode_frame).unwrap_err(), MovieRenderError::MissingFrame);
        assert_eq!(app.render_selected_movie_frame(&browse,1,mode,policy,|packets,_,p| decode_frame(packets,2,p)).unwrap_err(),MovieRenderError::Identity);
        let failed = app.render_selected_movie_frame(&browse,1,mode,policy,|packets,n,p| {
            let output = decode_frame(packets,n,p)?;
            refuse_flush.set(true);
            Ok(output)
        });
        assert_eq!(failed.unwrap_err(),MovieRenderError::Media(MediaError::File(FileError::Flush)));
        let cancelled = app.render_selected_movie_frame(&browse,0,mode,policy,decode_frame).unwrap();
        app.cancel_movie_frame(&cancelled).unwrap();
        for n in [1, packets.len()-1] {
            let movie = app.render_selected_movie_frame(&browse,n as u32,mode,policy,decode_frame).unwrap();
            let id = movie.identity();
            assert_eq!((&id.path,id.entry),(&path,location));
            assert_eq!((id.frame.ordinal,id.frame.packet,id.frame.dimensions,id.frame.colour), (n as u32,packets[n],(w as u16,h as u16),policy));
            assert_eq!(app.ready(),None);
            let request = app.render_request();
            let before = reads.get();
            let busy = app.render_selected_movie_frame::<xm1_selected_movie::OwnedMovieRaster>(
                &browse,0,mode,policy,|_,_,_| panic!("busy renderer called decoder"));
            assert_eq!(busy.unwrap_err(),MovieRenderError::Render(RenderOutputError::Context(ContextError::Busy)));
            assert_eq!(reads.get(),before);
            if let Some((old,attachments)) = prior.take() {
                let attachments: [SurfaceAttachment;2] = attachments;
                assert_eq!(app.acknowledge_movie_member(&old,attachments[0]),Err(JoinError::BatchMismatch));
            }
            let [Some(panel),Some(wide)] = movie.batch().frames() else { panic!("missing movie surface") };
            assert_eq!(app.submit_render_member::<()>(panel,|_,_| panic!("movie accepted as menu")),Err(JoinError::WrongKind));
            let planes = &planes[n*stride..(n+1)*stride];
            let attachments = [panel,wide].map(|member| {
                let mut actual = None;
                app.submit_movie_member(&movie,member,|attachment,pixels| {
                    assert_eq!(attachment.member(),member);
                    check_surface(member.surface,pixels,planes,w,h);
                    actual = Some(attachment);
                    Ok::<_, SubmissionError<()>>(())
                }).unwrap().unwrap();
                actual.unwrap()
            });
            assert_eq!(app.acknowledge_render_member(attachments[0]),Err(JoinError::WrongKind));
            assert_eq!(app.acknowledge_movie_member(&movie,attachments[1]),Ok(None));
            let receipt = app.acknowledge_movie_member(&movie,attachments[0]).unwrap().unwrap();
            assert_eq!((&receipt.identity,receipt.batch),(movie.identity(),movie.batch()));
            assert_eq!((app.ready(),app.render_request()),(None,request));
            prior = Some((movie,attachments));
        }
    }
    assert_eq!(quality_prepared_fixture::retire_photo(app,prior.unwrap().1) as *mut _,original);
    println!("mounted MOV: two selections, non-key and drained last frames, exact packet identities and dual surfaces; close failure, busy, missing ordinal, stale and wrong-kind controls; retired without menu readiness");
}
