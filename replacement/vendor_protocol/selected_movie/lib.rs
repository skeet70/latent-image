//! Progressive 8-bit 4:2:0 AVC software decoding from selected MOV packets.
#![no_std]
extern crate alloc;
use alloc::{vec, vec::Vec};
use rust_h264::{decoder::{ChromaFormat, Decoder, Frame}, nal::{parse_avcc, parse_avcc_config, NalUnitType}, sps::parse_sps, pps::parse_pps, slice::{parse_slice_header, SliceType}};
use core::ops::ControlFlow;
use xm1_vendor_protocol::{media_parser::{MediaError, movie::{DecodedMovieRaster, MovieCodec, MovieColourPolicy,
    MovieFrameIdentity, MoviePackets, MoviePacket}}, filesystem_runtime::SectorIo};

pub struct DecodedFrame { pub ordinal: u32, pub packet: MoviePacket, pub frame: Frame }

pub struct OwnedMovieRaster { identity: MovieFrameIdentity, rgb: Vec<u8> }
impl DecodedMovieRaster for OwnedMovieRaster {
    fn identity(&self) -> MovieFrameIdentity { self.identity }
    fn rgb8(&self) -> &[u8] { &self.rgb }
}

/// Return only the requested *emitted* frame. The decoder still consumes its
/// required preceding reference frames and the caller closes the selected lease.
pub fn decode_frame<I: SectorIo>(packets: &mut MoviePackets<'_, I>, ordinal: u32,
    colour: MovieColourPolicy) -> Result<Option<OwnedMovieRaster>, MediaError> {
    let mut selected = None;
    decode_until(packets, |decoded| {
        if decoded.ordinal != ordinal { return Ok(ControlFlow::Continue(())); }
        selected = Some(rgb_raster(decoded, colour)?);
        Ok(ControlFlow::Break(()))
    })?;
    Ok(selected)
}

fn rgb_raster(decoded: DecodedFrame, colour: MovieColourPolicy) -> Result<OwnedMovieRaster, MediaError> {
    let DecodedFrame { ordinal, packet, frame } = decoded;
    let (width, height) = (frame.width as usize, frame.height as usize);
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 { return Err(MediaError::UnsupportedFormat); }
    let area = width.checked_mul(height).ok_or(MediaError::SizeOverflow)?;
    let mut rgb = Vec::new();
    rgb.try_reserve_exact(area.checked_mul(3).ok_or(MediaError::SizeOverflow)?).map_err(|_| MediaError::ScratchTooSmall)?;
    match colour {
        MovieColourPolicy::Bt601Limited420Nearest => {
            for y in 0..height {
                let uv = y / 2 * (width / 2);
                for x in 0..width {
                    rgb.extend_from_slice(&bt601_limited(frame.y[y*width+x], frame.u[uv+x/2], frame.v[uv+x/2]));
                }
            }
        }
    }
    Ok(OwnedMovieRaster { identity: MovieFrameIdentity { ordinal, packet, dimensions: (frame.width as u16, frame.height as u16), colour }, rgb })
}

fn bt601_limited(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let y = i32::from(y) - 16;
    let cb = i32::from(cb) - 128;
    let cr = i32::from(cr) - 128;
    let luma = 298 * y;
    let channel = |value: i32| ((value + 128) >> 8).clamp(0,255) as u8;
    [channel(luma + 409 * cr), channel(luma - 100 * cb - 208 * cr), channel(luma + 516 * cb)]
}

// The backend config parser intentionally ignores extension bytes. Admit only
// the ordinary one-SPS/one-PPS record and optional High-profile 8-bit 4:2:0 extension.
fn validate_config(config: &[u8]) -> Result<(), MediaError> {
    if config.len() < 7 || config[0] != 1 || config[4] & 0xfc != 0xfc || config[4] & 3 == 2 || config[5] != 0xe1 { return Err(MediaError::UnsupportedFormat); }
    let mut rest = &config[6..];
    for kind in [7, 8] {
        if kind == 8 {
            if rest.first() != Some(&1) { return Err(MediaError::UnsupportedFormat); }
            rest = &rest[1..];
        }
        let prefix: [u8; 2] = rest.get(..2).ok_or(MediaError::Malformed)?.try_into().unwrap();
        let length = u16::from_be_bytes(prefix) as usize;
        let unit = rest.get(2..2 + length).ok_or(MediaError::Malformed)?;
        if length < 2 || unit[0] & 0x9f != kind { return Err(MediaError::Malformed); }
        rest = &rest[2 + length..];
    }
    if !rest.is_empty() && !(config[1] == 100 && rest == [0xfd, 0xf8, 0xf8, 0]) { return Err(MediaError::UnsupportedFormat); }
    Ok(())
}

/// Consume the video track from its start; the caller retains and explicitly closes the selected lease.
/// The sink receives one frame per admitted sample, including the final drained frame.
pub fn decode<I: SectorIo>(packets: &mut MoviePackets<'_, I>, mut sink: impl FnMut(DecodedFrame) -> Result<(), MediaError>) -> Result<(), MediaError> {
    decode_until(packets, |frame| { sink(frame)?; Ok(ControlFlow::Continue(())) })
}

fn decode_until<I: SectorIo>(packets: &mut MoviePackets<'_, I>,
    mut sink: impl FnMut(DecodedFrame) -> Result<ControlFlow<()>, MediaError>) -> Result<(), MediaError> {
    let unsupported = MediaError::UnsupportedFormat;
    let description = packets.avc_description();
    if description.width > 640 || description.height > 480 { return Err(unsupported); }
    let mut config = [0; 4096];
    let config = packets.avc_configuration(&mut config)?;
    validate_config(config)?;
    let cfg = parse_avcc_config(config).map_err(|_| MediaError::Malformed)?;
    if cfg.sps_nals.len() != 1 || cfg.pps_nals.len() != 1 || !matches!(cfg.length_size, 1 | 2 | 4) { return Err(unsupported); }
    let sps = parse_sps(&cfg.sps_nals[0].rbsp).map_err(|_| MediaError::Malformed)?;
    let pps = parse_pps(&cfg.pps_nals[0].rbsp, Some(&sps)).map_err(|_| MediaError::Malformed)?;
    if !sps.frame_mbs_only_flag || sps.chroma_format_idc != 1 || sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 || sps.max_num_ref_frames > 4 || sps.pic_width_in_mbs_minus1 >= 40 || sps.pic_height_in_map_units_minus1 >= 30 || sps.width() != u32::from(description.width) || sps.height() != u32::from(description.height) || pps.seq_parameter_set_id != sps.seq_parameter_set_id { return Err(unsupported); }
    let mut decoder = Decoder::new();
    for nal in cfg.sps_nals.iter().chain(&cfg.pps_nals) {
        if decoder.decode_nal(nal).map_err(|_| MediaError::Malformed)?.is_some() { return Err(unsupported); }
    }
    if !packets.seek_packet(MovieCodec::H264, 0)? { return Err(unsupported); }
    let mut storage = vec![0; 256 * 1024];
    let mut pending = None;
    let mut ordinal = 0;
    let mut previous_poc = None;
    let mut emit = |(ordinal, packet): (u32, MoviePacket), frame: Frame| {
        if frame.width != u32::from(description.width) || frame.height != u32::from(description.height) || frame.bit_depth != 8 || frame.chroma_format != ChromaFormat::Yuv420 { return Err(unsupported); }
        let area = frame.width as usize * frame.height as usize;
        if frame.y.len() != area || frame.u.len() != area / 4 || frame.v.len() != area / 4 { return Err(unsupported); }
        if !packet.keyframe && previous_poc.is_some_and(|poc| frame.pic_order_cnt <= poc) { return Err(unsupported); }
        previous_poc = Some(frame.pic_order_cnt);
        sink(DecodedFrame { ordinal, packet, frame })
    };
    while let Some(packet) = packets.next(MovieCodec::H264, &mut storage)? {
        if ordinal >= 10_000 || packet.dts != packet.pts || (ordinal == 0 && !packet.keyframe) { return Err(unsupported); }
        let mut sample = &storage[..packet.size as usize];
        let mut saw_slice = false;
        // Validate each length before passing exactly one complete NAL to the backend.
        while !sample.is_empty() {
            let prefix = sample.get(..cfg.length_size).ok_or(MediaError::Malformed)?;
            let length = prefix.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b));
            let end = cfg.length_size.checked_add(length).ok_or(MediaError::SizeOverflow)?;
            let unit = sample.get(..end).ok_or(MediaError::Malformed)?;
            if length < 2 { return Err(MediaError::Malformed); }
            let nals = parse_avcc(unit, cfg.length_size);
            let [nal] = nals.as_slice() else { return Err(MediaError::Malformed); };
            match nal.nal_unit_type {
                NalUnitType::Slice | NalUnitType::SliceIdr => {
                    if saw_slice || (nal.nal_unit_type == NalUnitType::SliceIdr) != packet.keyframe { return Err(unsupported); }
                    let (header, _) = parse_slice_header(&nal.rbsp, &sps, &pps, nal.nal_unit_type, nal.nal_ref_idc).map_err(|_| MediaError::Malformed)?;
                    if header.first_mb_in_slice != 0 || header.pic_parameter_set_id != pps.pic_parameter_set_id || !matches!(header.slice_type, SliceType::I | SliceType::P) { return Err(unsupported); }
                    saw_slice = true;
                    match (pending.take(), decoder.decode_nal(nal).map_err(|_| MediaError::Malformed)?) {
                        (Some(identity), Some(frame)) => {
                            if emit(identity, frame)?.is_break() { return Ok(()); }
                        }
                        (None, None) => {},
                        _ => return Err(unsupported),
                    }
                }
                NalUnitType::Sei | NalUnitType::AccessUnitDelimiter | NalUnitType::FillerData => {},
                _ => return Err(unsupported),
            }
            sample = &sample[end..];
        }
        if !saw_slice { return Err(unsupported); }
        pending = Some((ordinal, packet));
        ordinal += 1;
    }
    match (pending, decoder.flush()) {
        (Some(identity), Some(frame)) => emit(identity, frame).map(|_| ()),
        _ => Err(unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::bt601_limited;
    #[test]
    fn limited_range_neutral_and_asymmetric_chroma() {
        for (input, expected) in [
            ([16,128,128], [0,0,0]), ([235,128,128], [255,255,255]),
            ([0,128,128], [0,0,0]), ([255,128,128], [255,255,255]),
            ([81,90,240], [255,0,0]), ([145,54,34], [0,255,1]),
            ([41,240,110], [0,0,255]),
        ] {
            assert_eq!(bt601_limited(input[0],input[1],input[2]),expected);
        }
    }
}
