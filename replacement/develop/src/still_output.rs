//! Bounded, immutable ordinary JPEG output supplied by a completed producer.
//! The producer still owns physical buffers and completion delivery; these
//! extents are neither an encoder nor a proof of hardware completion.
use super::ordinary_scatter::{ordinary_scatter, Entry, Part};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JpegPart { Header, Scan, Final }

#[derive(Clone, Copy)]
pub struct OutputExtent<'a> {
    /// Presence and reported length are separate, just as in the scatter table.
    pub storage: Option<&'a [u8]>,
    pub bytes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtentError { Missing, Empty, OutsideBacking }

impl<'a> OutputExtent<'a> {
    pub fn bounded(self) -> Result<&'a [u8], ExtentError> {
        let backing = self.storage.ok_or(ExtentError::Missing)?;
        if self.bytes == 0 { return Err(ExtentError::Empty); }
        let length = usize::try_from(self.bytes).map_err(|_| ExtentError::OutsideBacking)?;
        backing.get(..length).ok_or(ExtentError::OutsideBacking)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    Missing(JpegPart),
    Empty(JpegPart),
    OutsideBacking(JpegPart),
    TotalOverflow,
}

/// Finalized descriptor for ordinary two-stage mode-zero bank-zero output,
/// excluding skip-primary, compact, secondary, RAW, MPO and extra-buffer lanes.
/// A present empty extent cannot be submitted to the portable file worker;
/// refuse it rather than reinterpret it as a terminator.
pub struct FinalizedJpeg<'a> {
    parts: [&'a [u8]; 3],
    len: u32,
}

impl<'a> FinalizedJpeg<'a> {
    pub fn checked(header: OutputExtent<'a>, scan: OutputExtent<'a>, final_part: OutputExtent<'a>) -> Result<Self, OutputError> {
        fn bound(extent: OutputExtent<'_>, part: JpegPart) -> Result<&[u8], OutputError> {
            extent.bounded().map_err(|error| match error {
                ExtentError::Missing => OutputError::Missing(part),
                ExtentError::Empty => OutputError::Empty(part),
                ExtentError::OutsideBacking => OutputError::OutsideBacking(part),
            })
        }
        let (header, scan, final_part) = (bound(header, JpegPart::Header)?, bound(scan, JpegPart::Scan)?, bound(final_part, JpegPart::Final)?);
        let len = (header.len() as u32).checked_add(scan.len() as u32)
            .and_then(|n| n.checked_add(final_part.len() as u32)).ok_or(OutputError::TotalOverflow)?;
        let mut parts = [&[][..]; 3];
        ordinary_scatter(false, |part| {
            let data = match part { Part::Header => header, Part::Scan => scan, Part::Final => final_part, Part::Secondary => unreachable!() };
            Entry { data, present: true, bytes: data.len() as u32 }
        }, |slot, entry| parts[slot as usize - 1] = entry.data);
        Ok(Self { parts, len })
    }

    pub fn buffers(&self) -> &[&'a [u8]; 3] { &self.parts }
    pub fn byte_len(&self) -> u32 { self.len }
}
