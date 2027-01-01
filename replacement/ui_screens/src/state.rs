use crate::adapter::AdapterLens;
use crate::menu::Menu;
use crate::playback::PlaybackScreen;
use crate::scene::RecognizedScene;
use crate::values::*;
use settings_table::StoredCode;
use ui_drawing::Short;

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    LiveView(LiveView),
    Control(ControlScreen),
    Menu(Menu),
    /// Over the player's pictures.
    Playback(PlaybackScreen),
    /// Over live view.
    FocusArea(FocusArea),
    /// Over live view, while the self-timer runs.
    Countdown(SecondsLeft),
    /// Over live view, around the measurement of a custom white balance.
    WhiteBalance(WhiteBalanceStep),
    /// Over black, or over a picture that is on its way.
    Waiting,
    /// Over the pictures just taken, while they go to the card.
    Storing,
    /// Nothing but the power switch acts any more.
    Restart(RestartReason),
    /// The mode dial is on a position this version does not shoot with.
    NotInThisVersion(ExcludedPosition),
    /// The mode dial is on C, and nothing is kept there or nothing keeps it.
    NoSettingsAtC,
    /// The mode dial's position is still not known one second after start.
    DialUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecondsLeft(pub u8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WhiteBalanceStep {
    /// The next picture is the measurement.
    Aiming,
    Measured,
    TooDark,
    TooBright,
}

/// What sets the exposure. `None` is not metered yet, or an aperture the lens does not report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exposure {
    Program { shutter: Option<ShutterSpeed>, aperture: Option<Aperture>, compensation: Stops },
    ShutterPriority { shutter: ShutterSpeed, aperture: Option<Aperture>, compensation: Stops },
    AperturePriority { shutter: Option<ShutterSpeed>, aperture: Option<Aperture>, compensation: Stops },
    Manual { shutter: ShutterSpeed, aperture: Option<Aperture>, deviation: Option<Stops> },
}

/// How the camera shoots at the dial's position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shooting {
    /// P, S, A and M.
    Dial(Exposure),
    /// C, with the bank of named settings.
    Custom { bank: Bank, exposure: Exposure },
    /// The camera sets the exposure and most values.
    Automatic {
        program: AutomaticProgram,
        shutter: Option<ShutterSpeed>,
        aperture: Option<Aperture>,
        /// The highest ISO that AUTO picks. SR+ has none to show.
        iso_limit: Option<Iso>,
        /// What SR+ recognizes.
        scene: Option<RecognizedScene>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutomaticProgram {
    Auto,
    SceneRecognition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExcludedPosition {
    Portrait,
    Landscape,
    Sport,
    Scene,
    Advanced,
}

/// The entries of the bank at C. An entry without settings has no name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bank {
    names: [Option<Short>; Self::CAPACITY],
    /// The entry in use, or where the choice begins.
    current: BankSlot,
    in_use: bool,
    /// What the dial loads when it comes to C.
    default: Option<BankSlot>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BankSlot(u8);

impl BankSlot {
    /// From 0.
    pub const fn new(index: u8) -> Option<Self> {
        if (index as usize) < Bank::CAPACITY { Some(Self(index)) } else { None }
    }
    pub const fn index(self) -> u8 {
        self.0
    }
    /// It ends at the first and the last place.
    pub fn along(self, steps: i8) -> Self {
        Self(self.0.saturating_add_signed(steps).min(Bank::CAPACITY as u8 - 1))
    }
    fn number(self) -> Short {
        Short::default().text("C").number(u32::from(self.0) + 1)
    }
}

/// What the menu does with an entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BankAction {
    /// The values in use.
    Save,
    MakeDefault,
    Clear,
}

impl Bank {
    pub const CAPACITY: usize = 7;

    /// An empty name becomes the entry's number. `current` is `None` while the values at C are those of no entry.
    pub fn new(names: [Option<Short>; Self::CAPACITY], current: Option<BankSlot>, default: Option<BankSlot>) -> Self {
        let mut bank = Self { names, current: BankSlot(0), in_use: false, default };
        for (index, name) in (0..).zip(&mut bank.names) {
            if let Some(name) = name.as_mut().filter(|name| name.as_str().is_empty()) {
                *name = BankSlot(index).number();
            }
        }
        let current = current.filter(|slot| bank.is_filled(*slot));
        bank.in_use = current.is_some();
        bank.current = current.or_else(|| bank.slots().next()).unwrap_or(BankSlot(0));
        bank
    }
    pub fn is_empty(&self) -> bool {
        self.slots().next().is_none()
    }
    pub const fn current(&self) -> BankSlot {
        self.current
    }
    /// `None` while no entry is in use.
    pub(crate) fn current_name(&self) -> Option<Short> {
        self.in_use.then(|| self.name(self.current))
    }
    pub(crate) fn default(&self) -> Option<BankSlot> {
        self.default
    }
    pub fn is_filled(&self, slot: BankSlot) -> bool {
        self.names[usize::from(slot.0)].is_some()
    }
    /// The entries with settings.
    pub(crate) fn slots(&self) -> impl Iterator<Item = BankSlot> + Clone + '_ {
        (0..Self::CAPACITY as u8).map(BankSlot).filter(|slot| self.is_filled(*slot))
    }
    pub(crate) fn entries(&self) -> impl Iterator<Item = (BankSlot, Short)> + Clone + '_ {
        self.slots().map(|slot| (slot, self.name(slot)))
    }
    pub fn name(&self, slot: BankSlot) -> Short {
        self.names[usize::from(slot.0)].unwrap_or_else(|| slot.number())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Battery {
    Full,
    TwoThirds,
    /// Red. An exhausted battery is a `Fault`.
    Low,
}

/// Why changed settings are lost at switch-off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotKept {
    Unreadable,
    NoPlace,
    OtherCamera,
    NewerFirmware,
    Damaged,
    CardChanged,
    PartlyDamaged,
    CardLocked,
    NoCard,
    CardWornOut,
    TooMany,
    CardRefused,
    LastChangePending,
    CardTooSlow,
    /// This card can keep them, and the owner has not agreed yet.
    NotAgreed,
    /// A reason this version has no words for.
    Other,
}

/// Whether the card in the camera keeps the settings, for the menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Store {
    Kept,
    Saving,
    /// The owner can have them kept.
    NotAgreed,
    NotPossible,
    NotKept,
}

impl Store {
    /// `saves` while the store works on the owner's wish.
    pub const fn read(reason: Option<NotKept>, saves: bool) -> Self {
        match reason {
            None => Self::Kept,
            Some(NotKept::LastChangePending) => Self::Saving,
            Some(NotKept::NotAgreed) if saves => Self::Saving,
            Some(NotKept::NotAgreed) => Self::NotAgreed,
            Some(NotKept::NoPlace) => Self::NotPossible,
            Some(_) => Self::NotKept,
        }
    }
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Self::Kept => "ON THE CARD",
            Self::Saving => "SAVING",
            Self::NotAgreed => "NOT ON THIS CARD",
            Self::NotPossible => "NOT POSSIBLE",
            Self::NotKept => "NOT SAVED",
        }
    }
}

impl NotKept {
    /// The word that the settings store leaves. `None` while settings are kept.
    pub const fn from_word(word: u32) -> Option<Self> {
        Some(match word {
            0 => return None,
            1 => Self::Unreadable,
            2 => Self::NoPlace,
            3 => Self::OtherCamera,
            4 => Self::NewerFirmware,
            5 => Self::Damaged,
            6 => Self::CardChanged,
            7 => Self::PartlyDamaged,
            8 => Self::CardLocked,
            9 => Self::NoCard,
            10 => Self::CardWornOut,
            11 => Self::TooMany,
            12 => Self::CardRefused,
            13 => Self::LastChangePending,
            14 => Self::CardTooSlow,
            15 => Self::NotAgreed,
            _ => Self::Other,
        })
    }
}

/// What DISP/BACK leaves on live view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LiveMarks {
    #[default]
    Values,
    ValuesAndLines,
    /// The focus frame, and what the owner has to know.
    FrameOnly,
}

impl LiveMarks {
    pub const fn next(self) -> Self {
        match self {
            Self::Values => Self::ValuesAndLines,
            Self::ValuesAndLines => Self::FrameOnly,
            Self::FrameOnly => Self::Values,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Guidelines {
    #[default]
    ThreeByThree,
    SixByFour,
    HdFrame,
}

impl Guidelines {
    pub fn from_code(code: StoredCode) -> Self {
        match code {
            settings_table::framing_guideline::GRID_24 => Self::SixByFour,
            settings_table::framing_guideline::HD_FRAMING => Self::HdFrame,
            _ => Self::ThreeByThree,
        }
    }
}

/// Live view with the Standard overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveView {
    pub shooting: Shooting,
    pub gain: Gain,
    pub battery: Battery,
    pub readiness: Readiness,
    pub not_kept: Option<NotKept>,
    pub shutter: ShutterRelease,
    pub marks: LiveMarks,
    pub guidelines: Guidelines,
}

/// A fault takes the place of the status line and the focus frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    Ready { frames: FramesLeft, film: FilmSimulation, focus: Focus },
    Blocked(Fault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramesLeft(pub u16);

impl FramesLeft {
    pub const MOST: u16 = 9999;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    Auto { area: FocusArea, state: FocusState },
    /// The camera's own frame, which the display hardware lays over the screen.
    Overlaid,
    /// SR+ chooses the place itself. A cross marks the centre, as stock does.
    Chosen,
    /// With the lens's distance bar, and a frame around the part that the magnifier shows.
    Manual { area: FocusArea, magnified: bool, units: DistanceUnits, marks: Option<DistanceMarks> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DistanceUnits {
    Meters,
    Feet,
}

/// The focused distance and the nearest and the farthest that are sharp, in hundredths of the bar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DistanceMarks {
    pub(crate) focused: u8,
    pub(crate) nearest: u8,
    pub(crate) farthest: u8,
}

impl DistanceMarks {
    pub const BAR: u32 = 100;

    /// `None` for a lens that reports no distance: stock then has three zeros, or a value past the bar.
    pub fn new(focused: u32, nearest: u32, farthest: u32) -> Option<Self> {
        let marks = [focused, nearest, farthest];
        (marks.iter().all(|mark| *mark <= Self::BAR) && marks != [0; 3])
            .then_some(Self { focused: focused as u8, nearest: nearest.min(farthest) as u8, farthest: farthest as u8 })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusState {
    Idle,
    Locked,
    Failed,
}

/// A cell of the 7 x 7 focus grid and the frame's size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FocusArea {
    column: u8,
    row: u8,
    pub size: AreaSize,
}

impl FocusArea {
    pub const CELLS: u8 = 7;
    pub const CENTRE: Self = Self { column: Self::CELLS / 2, row: Self::CELLS / 2, size: AreaSize::Percent100 };

    /// Columns and rows from 0, left and top first.
    pub const fn new(column: u8, row: u8, size: AreaSize) -> Option<Self> {
        if column < Self::CELLS && row < Self::CELLS { Some(Self { column, row, size }) } else { None }
    }
    pub const fn sized(self, size: AreaSize) -> Self {
        Self { size, ..self }
    }
    pub const fn column(self) -> u8 {
        self.column
    }
    pub const fn row(self) -> u8 {
        self.row
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AreaSize {
    Percent50,
    Percent75,
    Percent100,
    Percent125,
    Percent150,
}

/// Why the picture sequence cannot go on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartReason {
    ShutterFailed,
    PictureLost,
    LiveViewLost,
    LiveViewSilent,
}

/// What stops the shutter, in the words of the owner's manual where it has them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    NoCard,
    CardNotInitialized,
    CardProtected,
    CardFull,
    CardError,
    WriteError,
    FrameNumbersFull,
    NoLens,
    LensControlError,
    LensError,
    /// Stock's "TURN OFF THE CAMERA", for faults it does not name.
    TurnOff,
    BatteryExhausted,
    /// A part of the image processing that every picture needs did not come back from its reset. Playback stays open.
    DeviceLost,
    /// Nothing is written to this card until the next start.
    CardDamaged,
}

/// The Control Screen's values. Brackets shoot without flash, so only single shots have a flash mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub shooting: Shooting,
    pub gain: Gain,
    /// `None` where the program sets the ISO.
    pub auto_iso: Option<AutoIso>,
    pub white_balance: WhiteBalance,
    pub focus: FocusMode,
    pub metering: Metering,
    pub release: Release,
    pub film: FilmSimulation,
    pub format: ImageFormat,
    /// The lens without contacts whose corrections apply.
    pub adapter: AdapterLens,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Release {
    Single { flash: Flash },
    Bracket(Bracket),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Flash {
    pub mode: FlashMode,
    pub compensation: Stops,
    pub lever: Lever,
}

/// The built-in flash fires only when it is up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lever {
    Raised,
    Lowered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bracket {
    Exposure,
    Iso,
    Film,
    DynamicRange,
}

impl Release {
    pub(crate) const fn drive(self) -> Drive {
        match self {
            Self::Single { .. } => Drive::Single,
            Self::Bracket(Bracket::Exposure) => Drive::ExposureBracket,
            Self::Bracket(Bracket::Iso) => Drive::IsoBracket,
            Self::Bracket(Bracket::Film) => Drive::FilmBracket,
            Self::Bracket(Bracket::DynamicRange) => Drive::RangeBracket,
        }
    }
}

/// What a full press does, apart from faults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutterRelease {
    Free,
    /// The last picture is on its way to the card, and a full press is refused.
    Saving,
    /// This image takes no pictures.
    Off,
    /// The exposure that the half press chose is longer than a frame of live view.
    TooSlow,
    FlashRaised,
    /// The image's table has no such exposure.
    NotAllowed,
}

impl ShutterRelease {
    pub(crate) const fn words(self) -> Option<&'static str> {
        match self {
            Self::Free => None,
            Self::Saving => Some("SAVING"),
            Self::Off => Some("SHUTTER OFF"),
            Self::TooSlow => Some("SHUTTER TOO SLOW"),
            Self::FlashRaised => Some("LOWER THE FLASH"),
            Self::NotAllowed => Some("OTHER EXPOSURE"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CardStatus {
    /// Something besides the card holds a full press back.
    Held(ShutterRelease),
    Frames(FramesLeft),
    Fault(Fault),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlScreen {
    settings: Settings,
    pub card: CardStatus,
    pub battery: Battery,
    pub not_kept: Option<NotKept>,
    focus: ControlFocus,
}

impl ControlScreen {
    /// `None` for a focus on the bank outside C.
    pub fn new(settings: Settings, card: CardStatus, battery: Battery, not_kept: Option<NotKept>, focus: ControlFocus) -> Option<Self> {
        let at_custom = matches!(settings.shooting, Shooting::Custom { .. });
        (at_custom || focus.tile() != Tile::Bank).then_some(Self { settings, card, battery, not_kept, focus })
    }
    /// As Q opens it: on the bank at C, else on the tile it was left on.
    pub fn opened(settings: Settings, card: CardStatus, battery: Battery, not_kept: Option<NotKept>, left_on: OpenTile) -> Self {
        let tile = match settings.shooting { Shooting::Custom { .. } => Tile::Bank, _ => left_on.0 };
        Self { settings, card, battery, not_kept, focus: ControlFocus::Tile(tile) }
    }
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }
    pub const fn focus(&self) -> ControlFocus {
        self.focus
    }
}

/// A tile that every dial position has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenTile(Tile);

impl OpenTile {
    pub const FIRST: Self = Self(Tile::WhiteBalance);

    pub const fn tile(self) -> Tile {
        self.0
    }
    pub fn new(tile: Tile) -> Option<Self> {
        (tile != Tile::Bank).then_some(Self(tile))
    }
}

/// The one focused element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlFocus {
    Tile(Tile),
    Editor(Editor),
}

impl ControlFocus {
    pub const fn tile(self) -> Tile {
        match self {
            Self::Tile(tile) => tile,
            Self::Editor(editor) => editor.tile(),
        }
    }
}

/// In focus order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tile {
    /// At C only.
    Bank,
    WhiteBalance,
    Focus,
    Aperture,
    Shutter,
    Sensitivity,
    Exposure,
    Metering,
    Drive,
    Flash,
    DynamicRange,
    Film,
    Format,
}

/// An open editor with the value it would apply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Editor {
    Bank(BankSlot),
    WhiteBalance(WhiteBalance),
    Focus(FocusMode),
    Aperture(Aperture),
    Shutter(ShutterSpeed),
    Sensitivity(IsoChoice),
    Exposure(Stops),
    Metering(Metering),
    Drive(Drive),
    Flash(FlashMode),
    DynamicRange(DynamicRange),
    Film(FilmSimulation),
    Format(ImageFormat),
}

/// The ISO scale's stops, AUTO last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IsoChoice {
    Fixed(Iso),
    Auto,
}

impl Editor {
    pub const fn tile(self) -> Tile {
        match self {
            Self::Bank(_) => Tile::Bank,
            Self::WhiteBalance(_) => Tile::WhiteBalance,
            Self::Focus(_) => Tile::Focus,
            Self::Aperture(_) => Tile::Aperture,
            Self::Shutter(_) => Tile::Shutter,
            Self::Sensitivity(_) => Tile::Sensitivity,
            Self::Exposure(_) => Tile::Exposure,
            Self::Metering(_) => Tile::Metering,
            Self::Drive(_) => Tile::Drive,
            Self::Flash(_) => Tile::Flash,
            Self::DynamicRange(_) => Tile::DynamicRange,
            Self::Film(_) => Tile::Film,
            Self::Format(_) => Tile::Format,
        }
    }
}

/// Why a tile's value cannot be changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Locked {
    /// The camera sets it in this program.
    Automatic(AutomaticProgram),
    /// The program sets it: the aperture in P and S, the shutter speed in P and A.
    Metered,
    /// Manual exposure has no compensation.
    Manual,
    /// Brackets shoot without flash.
    Bracket,
    FlashLowered,
}

impl Settings {
    /// Of what the screens offer, stock's table `0x79944c` makes only the flash modes depend on P, S, A and M.
    pub const fn locked(&self, tile: Tile) -> Option<Locked> {
        let exposure = match self.shooting {
            Shooting::Automatic { program, .. } => return match tile {
                Tile::Bank | Tile::Drive | Tile::Format => None,
                Tile::Focus if matches!(program, AutomaticProgram::Auto) => None,
                Tile::Flash => self.flash_locked(),
                _ => Some(Locked::Automatic(program)),
            },
            Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => exposure,
        };
        match (tile, exposure) {
            (Tile::Aperture, Exposure::Program { .. } | Exposure::ShutterPriority { .. })
            | (Tile::Shutter, Exposure::Program { .. } | Exposure::AperturePriority { .. }) => Some(Locked::Metered),
            (Tile::Exposure, Exposure::Manual { .. }) => Some(Locked::Manual),
            (Tile::Flash, _) => self.flash_locked(),
            _ => None,
        }
    }
    const fn flash_locked(&self) -> Option<Locked> {
        match self.release {
            Release::Single { flash: Flash { lever: Lever::Raised, .. } } => None,
            Release::Single { flash: Flash { lever: Lever::Lowered, .. } } => Some(Locked::FlashLowered),
            Release::Bracket(_) => Some(Locked::Bracket),
        }
    }
    /// The flash modes at the dial's position, by stock's table `0x79944c`.
    pub(crate) fn flash_modes(&self) -> impl Iterator<Item = FlashMode> + Clone {
        let exposure = match self.shooting {
            Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => Some(exposure),
            Shooting::Automatic { .. } => None,
        };
        crate::stored::offered().filter(move |mode| match (mode, exposure) {
            (FlashMode::Forced, _) | (FlashMode::Rear, Some(_)) | (_, Some(Exposure::Program { .. })) => true,
            (FlashMode::Auto | FlashMode::Suppressed, None) => true,
            (FlashMode::Slow | FlashMode::Rear, None) => false,
            (FlashMode::Slow, Some(exposure)) => matches!(exposure, Exposure::AperturePriority { .. }),
            (FlashMode::Auto | FlashMode::Suppressed, Some(_)) => false,
        })
    }
}
