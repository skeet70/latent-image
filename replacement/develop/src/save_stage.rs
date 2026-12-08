//! Lifecycle of a develop save stage, after a frame and its save plan exist.
//! Shutter acceptance, autofocus and frame production precede this boundary.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveRequest { Primary, Secondary, Raw, Combined, Other(u32) }

impl SaveRequest {
    pub(super) fn parse(word: u32) -> Self {
        match word { 0 => Self::Primary, 1 => Self::Secondary, 2 => Self::Raw, 4 => Self::Combined, other => Self::Other(other) }
    }
    pub(super) fn word(self) -> u32 {
        match self { Self::Primary => 0, Self::Secondary => 1, Self::Raw => 2, Self::Combined => 4, Self::Other(word) => word }
    }
    pub(super) fn step(self) -> u32 {
        match self { Self::Raw => 0x32, Self::Combined => 0x33, Self::Secondary => 0x34, _ => 0x35 }
    }
}

/// The two independent results from storage: completion of the wait and save status.
pub(super) struct StorageResult {
    pub completed: bool,
    pub status: i32,
}

pub(super) trait Services {
    fn admitted(&mut self, kind: SaveRequest) -> bool;
    fn advance(&mut self);
    fn initialize_status(&mut self);
    fn begin(&mut self) -> i32;
    fn bypass_storage(&mut self) -> bool;
    fn storage_ready(&mut self) -> bool;
    fn save(&mut self, kind: SaveRequest) -> StorageResult;
    fn trace_end(&mut self, kind: SaveRequest);
    fn complete(&mut self, completed: bool) -> i32;
}

pub(super) fn run(services: &mut impl Services, kind: SaveRequest) -> i32 {
    if !services.admitted(kind) {
        services.advance();
        return 0;
    }
    services.initialize_status();
    let status = services.begin();
    if status != 0 { return status; }
    if services.bypass_storage() { return services.complete(true); }

    let saved = if services.storage_ready() {
        services.save(kind)
    } else {
        StorageResult { completed: false, status: 2 }
    };
    services.trace_end(kind);
    if saved.status != 0 {
        services.advance();
        return if saved.status == 1 { 1 } else { 2 };
    }
    services.complete(saved.completed)
}
