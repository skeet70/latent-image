//! The guest event a scanout route input waits for: the frame the previous input produced.

/// Wait steps a checkpoint may take before refusing the missing frame event.
pub const FRAME_WAIT_LIMIT: u32 = 64;

/// Schema 4 could record a screenshot after a timeout; schema 5 completes
/// only on a positively observed guest event, including the last poll.
pub const LEGACY_RECEIPT_SCHEMA: u32 = 4;
pub const RECEIPT_SCHEMA: u32 = 5;

pub fn checkpoint_wait_admitted(schema: u32, waits: u32) -> bool {
    match schema {
        LEGACY_RECEIPT_SCHEMA => (1..FRAME_WAIT_LIMIT).contains(&waits),
        RECEIPT_SCHEMA => (1..=FRAME_WAIT_LIMIT).contains(&waits),
        _ => false,
    }
}

/// Observes presented frames, one per wait step, after a route input. The input's frame has been produced once a
/// frame other than `before` is presented, the same frame is still presented one wait step later, and no observed
/// call is open.
pub struct FrameAnchor { before: Option<String>, previous: Option<String> }

impl FrameAnchor {
    /// `before`: the frame presented when the input was sent.
    pub fn after(before: Option<String>) -> Self { Self { before, previous: None } }

    pub fn observe(&mut self, frame: Option<String>, open_calls: usize) -> Option<String> {
        let produced = frame.is_some() && frame != self.before && frame == self.previous && open_calls == 0;
        self.previous = frame;
        if produced { self.previous.clone() } else { None }
    }
}

#[cfg(test)]
#[path = "scanout_pair_route_tests.rs"]
mod tests;
