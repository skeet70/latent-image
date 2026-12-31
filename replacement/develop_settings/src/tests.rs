use crate::{conditions::*, faces::*, record::{LightRow, Record, StockData}, settings::*, shot::*};

struct Camera;
impl StockData for Camera {
    fn configured(&self, key: u32) -> u8 {
        match key {
            0xa910..=0xa921 => (500 + 100 * ((key as u16 - 0xa910) / 2)).to_le_bytes()[(key & 1) as usize],
            0xa922 => 5,
            0x3e_3d40..=0x3e_3d4d => 10 * (key - 0x3e_3d40 + 1) as u8,
            0xa63e => 1,
            _ => 0,
        }
    }
    fn light_source(&self, row: LightRow) -> [u16; 2] { if row.index() == 3 { [7, 5] } else { [0, 0] } }
}

const MANUAL: Scene = Scene::Set(SceneCode::MANUAL);
const PICTURE: PictureSettings = PictureSettings {
    film: FilmSimulation::Provia,
    dynamic_range: DynamicRange::Percent100,
    highlight: HighlightTone(Step::Zero),
    shadow: ShadowTone(Step::Zero),
    color: Color(Step::Zero),
    sharpness: Sharpness(Step::Zero),
    noise_reduction: NoiseReduction(Step::Zero),
};
const SHOT: Shot = Shot {
    scene: MANUAL,
    iso: IsoSetting::Auto,
    sensitivity: Sensitivity(600),
    sensor_sensitivity: Sensitivity(600),
    exposure_values: [600; 2],
    lens: Lens { focal_length: 28, aperture: 15, apertures: [Stops(434), Stops(497)], distance: 0, corrected: true },
    light: LightSource(0),
    tone: SceneTone { lift: 0, gain_blend: 0, threshold: 0, sensor_level: 0 },
    noise: Noise { gain: 0, tag: 0, scale: 0, second_preset: false },
    second_capture: false,
    flash: false,
    largest_face: 0,
    grid: [4896, 3264],
    reduction_percent: 100,
};
const PASS: Pass = Pass { noise_reduction: true, reduction: Reduction(6144) };

fn record(picture: PictureSettings, shot: Shot) -> Record { Record::new(&picture, &shot, &PASS, &Camera) }
fn distinct(records: impl IntoIterator<Item = Record>) -> usize {
    records.into_iter().fold(Vec::new(), |mut seen, record| { if !seen.contains(&record) { seen.push(record); } seen }).len()
}

#[test]
fn every_choice_of_a_setting_gives_another_record() {
    assert_eq!(distinct(FilmSimulation::ALL.map(|film| record(PictureSettings { film, ..PICTURE }, SHOT))), 7);
    assert_eq!(distinct(DynamicRange::ALL.map(|dynamic_range| record(PictureSettings { dynamic_range, ..PICTURE }, SHOT))), 3);
    let steps = Step::ALL.into_iter().flat_map(|step| [
        PictureSettings { highlight: HighlightTone(step), ..PICTURE },
        PictureSettings { shadow: ShadowTone(step), ..PICTURE },
        PictureSettings { color: Color(step), ..PICTURE },
        PictureSettings { sharpness: Sharpness(step), ..PICTURE },
        PictureSettings { noise_reduction: NoiseReduction(step), ..PICTURE },
    ]).map(|picture| record(picture, SHOT));
    assert_eq!(distinct(steps), 5 * 4 + 1);
}

#[test]
fn a_scene_reaches_the_record_and_says_whether_it_was_recognised() {
    const SR_PLUS: u32 = 1;
    let scene = |position, recognised| record(PICTURE, Shot { scene: Scene::new(position, recognised, false).unwrap(), ..SHOT });
    for ordinary in [0x1f, 0x21, 0x22, 0x23, 0x24, 0x25] { assert_eq!(scene(ordinary, 8), record(PICTURE, SHOT)); }
    let (chosen, recognised) = (scene(8, 5), scene(SR_PLUS, 8));
    assert_eq!((chosen.kind, chosen.scene_recognised), (8, 0));
    assert_eq!((recognised.kind, recognised.scene_recognised), (8, 1));
}

#[test]
fn a_scene_that_the_record_cannot_hold_is_refused() {
    for (position, recognised, several) in [(1, 0, false), (1, 0x68, false), (1, u32::MAX, false), (0, 8, false), (0x20, 8, false), (0x19, 8, false), (0x3f, 8, false), (1, 0x19, false), (1, 8, true)] {
        assert_eq!(Scene::new(position, recognised, several), None);
    }
}

#[test]
fn a_sensitivity_enters_a_band_at_its_threshold() {
    let bands = [499, 500, 599, 600, 1299, 1300, 2000].map(|value| record(PICTURE, Shot { sensitivity: Sensitivity(value), ..SHOT }).sensitivity_band);
    assert_eq!(bands, [0, 1, 1, 2, 8, 9, 9]);
}

#[test]
fn fine_bands_count_stops_and_thirds_and_end_after_five_stops() {
    let bands = [499, 500, 533, 567, 600, 999, 1000].map(|value| record(PICTURE, Shot { sensitivity: Sensitivity(value), ..SHOT }).fine_band);
    assert_eq!(bands, [100, 0, 1, 2, 10, 42, 0]);
}

#[test]
fn a_fixed_iso_has_no_fine_band() {
    for iso in &IsoSetting::ALL[1..] { assert_eq!(record(PICTURE, Shot { iso: *iso, ..SHOT }).fine_band, 100); }
}

#[test]
fn a_focal_length_is_in_the_zone_that_ends_with_it() {
    let zones = [1, 11, 12, 140, 141, 142].map(|focal_length| record(PICTURE, Shot { lens: Lens { focal_length, ..SHOT.lens }, ..SHOT }).focal_zone);
    assert_eq!(zones, [0, 0, 1, 13, 13, 14]);
}

#[test]
fn a_light_source_without_a_row_is_in_the_first_group() {
    let groups = [0, 7, 9].map(|code| record(PICTURE, Shot { light: LightSource(code), ..SHOT }).light);
    assert_eq!(groups, [0, 5, 0]);
}

#[test]
fn a_smaller_picture_has_more_quarters_of_reduction_up_to_forty() {
    let quarters = [0, 1023, 1024, 6144, 40 * 1024, u32::MAX].map(|ratio| Record::new(&PICTURE, &SHOT, &Pass { reduction: Reduction(ratio), ..PASS }, &Camera).reduction_quarters);
    assert_eq!(quarters, [0, 0, 1, 6, 40, 40]);
}

const FACE: FaceShot = FaceShot { scene: MANUAL, detection: true, found: 1, first_exposure: true, film: FilmSimulation::Provia, light: LightSource(0), flash: FlashLight::NONE, window: SensorWindow(2), combined_readout: false };

#[test]
fn a_raw_file_measures_faces_in_light_that_hides_skin() {
    assert_eq!(FACE.measured(&Camera), Measured { picture: true, raw: true });
    assert_eq!(FaceShot { light: LightSource(5), ..FACE }.measured(&Camera), Measured { picture: false, raw: true });
}

#[test]
fn light_hides_no_skin_in_a_recognised_portrait() {
    let portrait = Scene::new(1, 5, false).unwrap();
    assert_eq!(FaceShot { scene: portrait, light: LightSource(5), ..FACE }.measured(&Camera), Measured { picture: true, raw: true });
}

#[test]
fn no_face_is_measured_that_was_not_found_or_asked_for() {
    for shot in [FaceShot { detection: false, ..FACE }, FaceShot { found: 0, ..FACE }, FaceShot { first_exposure: false, ..FACE }] {
        assert_eq!(shot.measured(&Camera), Measured { picture: false, raw: false });
    }
}

#[test]
fn a_flash_and_a_film_have_their_own_permission() {
    assert!(!FaceShot { flash: FlashLight(2), ..FACE }.measured(&Camera).raw);
    assert!(!FaceShot { film: FilmSimulation::Velvia, ..FACE }.measured(&Camera).raw);
}

struct Steps { reached: &'static [u32], failed: &'static [u32] }
impl Progress for Steps {
    fn reached(&self, event: Event) -> bool { self.reached.contains(&event.0) }
    fn failed(&self, end: Event) -> bool { self.failed.contains(&end.0) }
}
const EXPOSED: Latest = Latest { exposed: true, dark_frame: false, dark_frame_read: false };
const TAKEN: Picture = Picture {
    drive: Drive::Single, frame: 0, exposures_begun: 1, latest: true, files: Files::RawAndJpeg, dark_frame: DarkFrame::None, date_stamp: false,
    red_eye: RedEye { searched: true, found: true, keep_original: false, wanted: true, pending: true },
    review: Review { shown: false, held: false, developed: false, faces: false },
    series: Series::Current { all_begun: true, latest: EXPOSED },
};
const PLAIN: u32 = 0x0d;
const CORRECTED: u32 = 0x0e;

#[test]
fn a_failed_red_eye_correction_gives_the_plain_picture() {
    let [plain, corrected] = [PLAIN, CORRECTED].map(|condition| move |steps: Steps| TAKEN.conditions(&steps).holds(condition));
    let searched: &[u32] = &[0x80];
    assert_eq!([plain(Steps { reached: searched, failed: &[] }), corrected(Steps { reached: searched, failed: &[] })], [false, true]);
    for failed in [&[0x35u32] as &[u32], &[0x3b], &[0x47]] {
        assert_eq!([plain(Steps { reached: searched, failed }), corrected(Steps { reached: searched, failed })], [true, false]);
    }
}

#[test]
fn a_picture_without_red_eye_removal_has_a_plain_jpeg_unless_only_raw_is_kept() {
    let picture = Picture { red_eye: RedEye { searched: false, ..TAKEN.red_eye }, ..TAKEN };
    let plain = [Files::Jpeg, Files::Raw, Files::RawAndJpeg].map(|files| Picture { files, ..picture }.conditions(&Steps { reached: &[], failed: &[] }).holds(PLAIN));
    assert_eq!(plain, [true, false, true]);
}
