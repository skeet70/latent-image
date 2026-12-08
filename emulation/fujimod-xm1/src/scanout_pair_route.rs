//! Anchors a route step to a presented frame: a role sends its next route input only after it has presented the
//! frame the previous input produced.

/// Wait steps a checkpoint may take before it is recorded as it stands.
pub const FRAME_WAIT_LIMIT: u32 = 64;

pub trait Presenting {
    /// The digest of the frame the display presents now.
    fn presented(&mut self) -> Result<Option<String>, String>;
    fn open_calls(&self) -> usize;
    fn wait(&mut self) -> Result<(), String>;
}

/// Waits until a frame other than `before` is presented, the same frame is still presented one wait step later,
/// and no observed call is open. Returns the wait steps taken and the frame then presented; at the bound, the frame
/// presented there.
pub fn anchor<P: Presenting>(route: &mut P, before: Option<&str>) -> Result<(u32, Option<String>), String> {
    let mut waits = 0;
    let mut previous: Option<String> = None;
    loop {
        let frame = route.presented()?;
        let produced = frame.is_some() && frame.as_deref() != before;
        if (produced && frame == previous && route.open_calls() == 0) || waits == FRAME_WAIT_LIMIT { return Ok((waits, frame)); }
        previous = frame;
        route.wait()?;
        waits += 1;
    }
}

#[cfg(test)]
#[path = "scanout_pair_route_tests.rs"]
mod tests;
