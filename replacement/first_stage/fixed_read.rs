use xm1_fixed_image_layout::{BLOCK_BYTES, HEADER_BYTES, IMAGE_BASE, IMAGE_LIMIT, RECORD_BLOCKS};

pub(crate) struct RecordRead(u32);

impl RecordRead {
    pub(crate) fn remainder(length: u32) -> Result<Option<Self>, ()> {
        const CAPACITY: u32 = IMAGE_LIMIT - IMAGE_BASE;
        if length <= HEADER_BYTES || length > CAPACITY || length > RECORD_BLOCKS * BLOCK_BYTES {
            return Err(());
        }
        Ok((length > BLOCK_BYTES).then(|| {
            let whole = (length - 1) / BLOCK_BYTES * BLOCK_BYTES;
            Self(whole.min(CAPACITY - BLOCK_BYTES))
        }))
    }

    pub(crate) fn units(self) -> (u32, u32) {
        let prior = (self.0 - 1) / BLOCK_BYTES;
        (prior + 1, self.0 - prior * BLOCK_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_records_end_at_the_image_limit() {
        let capacity = IMAGE_LIMIT - IMAGE_BASE;
        let read = RecordRead::remainder(capacity).ok().flatten().unwrap();
        let (units, last_bytes) = read.units();
        assert_eq!(units * BLOCK_BYTES + last_bytes, capacity);
        assert!(RecordRead::remainder(capacity + 1).is_err());
    }

    #[test]
    fn complete_units_cover_short_records() {
        assert!(RecordRead::remainder(BLOCK_BYTES).ok().flatten().is_none());
        assert_eq!(RecordRead::remainder(BLOCK_BYTES + 1).ok().flatten().unwrap().units(), (1, BLOCK_BYTES));
    }
}
