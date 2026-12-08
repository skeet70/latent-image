//! Host-only stage probe: no device state, addresses or scheduling.
use std::io::{self, Read};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

// Built from the pure pixel helpers and packing loop in the pinned decoder.
include!("decoder_pixels.rs");

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or("missing mode")?;
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;
    let bytes: Vec<u8> = input.split_whitespace().map(|s| s.parse::<u8>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let result = if mode == "pack" {
        let sw: usize = args.next().ok_or("missing width")?.parse::<usize>().map_err(|e| e.to_string())?;
        let shift: usize = args.next().ok_or("missing shift")?.parse::<usize>().map_err(|e| e.to_string())?;
        if sw == 0 || shift > 3 || bytes.len() % (sw * 3) != 0 { return Err("invalid RGB geometry".into()); }
        pack(&bytes, sw, bytes.len() / (sw * 3), shift)?
    } else {
        let color = match mode.as_str() {
            "rgb" => ColorSpace::RGB,
            "ycc" => ColorSpace::YCbCr,
            "luma" => ColorSpace::Luma,
            _ => return Err("unknown stage".into()),
        };
        let options = DecoderOptions::new_safe()
            .set_use_unsafe(false)
            .set_strict_mode(true)
            .set_max_width(8192)
            .set_max_height(8192)
            .jpeg_set_out_colorspace(color);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&bytes[..]), options);
        decoder.decode().map_err(|e| format!("{e:?}"))?
    };
    println!("{result:?}");
    Ok(())
}
