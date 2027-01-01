use xm1_saclac_profile_geometry::ports::ConfigOffset;
use xm1_saclac_profile_geometry::profile::*;

use crate::timing::*;

const LIVE: ProfileHandle = ProfileHandle(3);

struct Sensor { flags: u16 }
impl SensorTables for Sensor {
    fn mode(&self, _: ProfileHandle) -> ModeTiming { ModeTiming { row: 0, flags: self.flags } }
    fn frame(&self, _: u32) -> FrameTiming { FrameTiming { lines: 1500, line_clocks: 1200, rate: 30_000 } }
    fn power_of_two(&self, index: usize) -> u32 { (2f64.powf(index as f64 / 100.0 - 1.0) * 1e6).round() as u32 }
    fn binary_logarithm(&self, index: usize) -> u16 { ((1.0 + index as f64 / 1e4).log2() * 1e4) as u16 }
    fn power_of_ten(&self, index: usize) -> u32 { (10f64.powf(index as f64 / 1e4 - 1.0) * 1e4).round() as u32 }
    fn scan_words(&self, scan: ScanClock) -> [ConfigOffset; 2] { [ConfigOffset(scan.row), ConfigOffset(scan.column)] }
}

struct Profile(u8);
impl ProfileTables for Profile {
    fn entry(&self, _: ProfileHandle) -> ProfileEntry {
        ProfileEntry { class: ClassIndex(0), kind: ProfileKind(self.0), flags: 0, threshold_index: 3, feature: 0, aspect_index: 0 }
    }
    fn threshold(&self, _: u8) -> u16 { 20 }
    fn class(&self, _: ClassIndex) -> GeometryClass { unimplemented!() }
    fn default_pair(&self) -> ScalePair { unimplemented!() }
    fn expansion(&self) -> ExpansionRatio { unimplemented!() }
    fn curve_knot(&self, _: usize) -> i16 { unimplemented!() }
    fn feature_scale_offsets(&self, _: u32) -> [u32; 2] { unimplemented!() }
    fn row(&self, _: u32) -> ProfileRow { unimplemented!() }
    fn aspect_value(&self, _: u8) -> i16 { unimplemented!() }
    fn rectangle_configuration(&self, _: RectangleKind, _: u32) -> [u32; 4] { unimplemented!() }
    fn scan_slot(&self, _: u32) -> ScanSlot { unimplemented!() }
    fn record_code(&self, _: u32) -> [u16; 2] { unimplemented!() }
}

struct Words<'a>(&'a [(u32, u16)]);
impl ConfigurationBytes for Words<'_> {
    fn byte(&self, offset: ConfigOffset) -> u8 {
        self.0.iter().find_map(|&(at, word)| (offset.0.wrapping_sub(at) < 2).then(|| word.to_le_bytes()[(offset.0 - at) as usize])).unwrap_or(0)
    }
}

fn timing<'a>(kind: u8, flags: u16, words: &'a [(u32, u16)]) -> Timing<Sensor, Profile, Words<'a>> {
    Timing::new(Sensor { flags }, Profile(kind), Words(words))
}

#[test]
fn an_exposure_takes_as_many_lines_as_its_time_holds() {
    let sensor = timing(1, 0, &[]);
    let lines = |clock, speed| sensor.exposure_length(ClockSelection(clock), LIVE, 1, Stops(speed));
    assert_eq!([lines(1, 0), lines(0, 0)], [22_500, 45_000]);
    assert_eq!([lines(1, 100), lines(1, -100), lines(1, 600)], [11_250, 45_000, 352]);
    assert_eq!(lines(1, 3000), 1);
}

#[test]
fn a_slower_selected_rate_makes_the_frame_longer() {
    let frame = |kind| timing(kind, 0, &[]).frame_length(LIVE, || 900);
    assert_eq!([frame(1), frame(2), frame(4)], [1500, 900, 2250].map(|lines| Some(LineEighths(8 * lines))));
    assert_eq!(frame(0), None);
}

#[test]
fn the_reset_mode_says_what_fits_in_one_frame() {
    let words = [(0x1acc, 40), (0x1bb9, 3)];
    let span = |flags| timing(1, flags, &words).frame_span(LIVE, || 0);
    let frame = LineEighths(12_000);
    assert_eq!(span(0), Some(FrameSpan { frame, within: LineEighths(40 * 8 + 3 * 4) }));
    assert_eq!(span(3), Some(FrameSpan { frame, within: frame }));
    assert_eq!(span(1), None);
}

#[test]
fn the_shutters_place_counts_from_half_of_its_word() {
    let place = |start, offset| { let place = timing(1, 0, &[(0x1acc, start), (0x1af2, offset)]).shutter_place(); (place.line, place.eighth) };
    assert_eq!(place(40, 0x8000 + 13), (41, 5));
    assert_eq!(place(40, 0x8000 - 13), (38, 3));
    assert_eq!(place(0, 0x8000 - 3), (1, -3));
}

#[test]
fn a_stop_of_speed_doubles_the_gain() {
    let words = [(0x1900, 600)];
    let gain = |speed| timing(1, 0, &words).reached_gain(LIVE, Stops(speed));
    for (speed, wanted) in [(600, 100), (700, 200), (800, 400)] { assert!(gain(speed).abs_diff(wanted) <= 2, "{speed}: {}", gain(speed)); }
}

#[test]
fn a_frame_lasts_its_lines_and_clocks() {
    assert_eq!(timing(5, 0, &[]).frame_time(LIVE, || 0), Some(33_333));
    assert_eq!(timing(1, 0, &[]).frame_time(LIVE, || 0), None);
}
