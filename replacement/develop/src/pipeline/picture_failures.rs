use super::picture_order_stock::{FailedOperations, FAILED_WORDS, PICTURES};
use core::sync::atomic::AtomicU32;

#[unsafe(no_mangle)]
static xm1_pipeline_order_failed: FailedOperations = [const { [const { AtomicU32::new(0) }; FAILED_WORDS] }; PICTURES];
