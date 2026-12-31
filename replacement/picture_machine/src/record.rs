//! What machine 20 keeps in the recording task's memory, and what it tells the interface. A word whose purpose is not
//! identified carries its offset as its name.

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RequestId(pub u32);

/// A word by its offset in the recording task's memory.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Word {
    /// The first payload word of the message under way. For an event of the frame module, the picture's number.
    Picture = 0xc,
    /// The sixth payload word.
    RawFrameNumber = 0x20,
    StoredFlags = 0x1a0,
    /// Address of the picture settings.
    Settings = 0x353c,
    Word35ec = 0x35ec,
    View = 0x3d4c,
    Word3d60 = 0x3d60,
    Word3e98 = 0x3e98,
    /// 1 when the second payload word of the full press was 1. The interface sends `0x9f`.
    PressWithOne = 0x3e9c,
    /// Passed to machine 30 with the settings.
    ReviewSettings = 0x3eac,
    /// The raw frame's end mark has come.
    RawEnded = 0x3eb0,
    Word3eb4 = 0x3eb4,
    Word3eb8 = 0x3eb8,
    /// The interface knows that the picture can be shown.
    Shown = 0x3ec0,
    /// The picture can be shown, and the interface is told when live view runs.
    ShowLater = 0x3ec4,
    /// Set by handlers that no recorded picture enters.
    Word3ed4 = 0x3ed4,
    /// The next development was permitted.
    Permitted = 0x452c,
    /// The event for the single full press's own number has come.
    OwnEventCame = 0x4530,
    EventNumber = 0x4534,
    /// The frame module's outcome. 2 to 7 end the picture with `0x906`.
    Outcome = 0x453c,
    /// How the next development waits. 0: for machine 3.
    PermitMode = 0x4540,
    PermitNumber = 0x45b0,
    PermitOpen = 0x45b8,
    /// The interface has asked to end the shown picture.
    EndShow = 0x4c90,
    FreeSpaceKnown = 0x4c98,
    /// The picture that waits for the free space.
    EndingNumber = 0x4c9c,
    Word4ca0 = 0x4ca0,
    Word4ca4 = 0x4ca4,
    Word4cb4 = 0x4cb4,
    /// Set by a handler that no recorded picture enters. The picture is then followed by states 16 or 17.
    NextPress = 0x4cb8,
    Word4cbc = 0x4cbc,
    Accepted = 0x4cc4,
    Word4cc8 = 0x4cc8,
    Word4cd4 = 0x4cd4,
    /// The view after the shot, from the full press.
    ViewAfter = 0x4cdc,
    Word4ce0 = 0x4ce0,
    Word4ce4 = 0x4ce4,
    Word4d24 = 0x4d24,
    Mode = 0x4d38,
    Word4d3c = 0x4d3c,
    Word4e54 = 0x4e54,
    DisplayAsked = 0x4e58,
    DisplayFollows = 0x4e5c,
    Word4e60 = 0x4e60,
    Word4e84 = 0x4e84,
    CountedAtRequest = 0x4e8c,
    Word4e94 = 0x4e94,
    Word4e9c = 0x4e9c,
    /// The event of the picture before for its development came before this press.
    EventCarried = 0x4ea0,
    CarriedNumber = 0x4ea4,
    /// What machine 3 answered to the last step.
    Machine3Answer = 0x95cc,
    Machine3Step = 0x95d0,
    /// Only the lowest byte.
    Byte96a0 = 0x96a0,
}

/// A word by its offset in the picture settings.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Setting {
    Mode = 0,
    Word7c = 0x7c,
    WordFc = 0xfc,
}

/// Machine 20's states that our handlers write.
#[repr(u16)]
#[derive(Clone, Copy)]
pub enum State {
    AtRest = 0,
    HalfPress = 1,
    Exposing = 2,
    ShownWithoutLiveView = 4,
    LiveViewAndFiles = 10,
    End = 11,
    Machine3 = 12,
    State13 = 13,
    FreeSpace = 15,
    State16 = 16,
    State17 = 17,
    State18 = 18,
}

/// The view after the shot that leads back to live view.
pub const LIVE_VIEW: u32 = 0x81;
/// SR+.
pub const SCENE_RECOGNITION: u32 = 1;

#[repr(u16)]
#[derive(Clone, Copy)]
pub enum Notice {
    Done = 0x816,
    Taken = 0x837,
    ExposureBegan = 0x839,
    RawFrame = 0x83b,
    LiveViewRuns = 0x83c,
    CanBeShown = 0x83d,
    Shown = 0x842,
    Notice843 = 0x843,
    ShowEnded = 0x844,
    Developed = 0x847,
    Saved = 0x848,
    Notice85f = 0x85f,
}

/// A mark of a picture in the list of open pictures.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Mark { Developed = 1 }

/// What machine 20 asks of machine 3, whose purpose is not identified.
#[derive(Clone, Copy)]
pub enum Ask {
    IsAtRest,
    Step5(RequestId),
    Step6(RequestId),
    Step13(RequestId),
    Step14(RequestId),
    Step15(RequestId),
    Step20(RequestId),
    Step21(RequestId),
}

/// What machine 20 asks of machine 30, which has a part in the way back to live view.
#[derive(Clone, Copy)]
pub enum Return {
    IsPossible,
    IsComplete,
    BeginPicture,
    Step43,
    Step44,
}
