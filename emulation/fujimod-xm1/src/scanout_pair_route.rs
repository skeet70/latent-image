//! The guest event a scanout route input waits for: the frame the previous input produced.

/// Wait steps a checkpoint may take before a missing frame refuses the run.
pub const FRAME_WAIT_LIMIT: u32 = 64;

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
