//! The record builder at a free address, for the native comparison with stock. No image links it.
#![no_std]

use core::{panic::PanicInfo, ptr::{read_volatile, write}};
use xm1_develop_settings::{conditions::{DarkFrame, Drive, Event, Files, Pool, Pools}, faces::*, readout::{Exposure, Lighting, ReadPicture, ReadoutParts}, record::{LightRow, Record, StockData}, settings::*, shot::*};
use xm1_develop_settings_stock::set_conditions;

const CONFIGURATION: u32 = 0x96_ca50;
const LIGHT_SOURCES: u32 = 0xd7_97a4;

struct Camera;
impl StockData for Camera {
    fn configured(&self, key: u32) -> u8 { unsafe { read_volatile(read_volatile(CONFIGURATION as *const u32).wrapping_add(key) as *const u8) } }
    fn light_source(&self, row: LightRow) -> [u16; 2] { unsafe { read_volatile((LIGHT_SOURCES + 4 * row.index()) as *const [u16; 2]) } }
}

#[repr(C)]
pub struct Words {
    film: u32, range: u32, highlight: u32, shadow: u32, color: u32, sharpness: u32, noise_reduction: u32,
    sensitivity: u32, sensor_sensitivity: u32, exposure_values: [i32; 2], focal_length: u32, aperture: u32, apertures: [i32; 2], distance: u32, corrected: u32,
    light: u32, lift: u32, gain_blend: u32, threshold: i32, sensor_level: u32, noise_gain: u32, noise_tag: u32, noise_scale: u32, second_preset: u32,
    second_capture: u32, flash: u32, largest_face: u32, grid: [u32; 2], reduction_percent: u32, filtered: u32, reduction: u32, iso: u32,
    position: u32, recognised: u32,
}

fn record(words: &Words) -> Option<Record> {
    let step = |index: u32| Step::ALL.get(index as usize).copied();
    let picture = PictureSettings {
        film: *FilmSimulation::ALL.get(words.film as usize)?,
        dynamic_range: *DynamicRange::ALL.get(words.range as usize)?,
        highlight: HighlightTone(step(words.highlight)?),
        shadow: ShadowTone(step(words.shadow)?),
        color: Color(step(words.color)?),
        sharpness: Sharpness(step(words.sharpness)?),
        noise_reduction: NoiseReduction(step(words.noise_reduction)?),
    };
    let shot = Shot {
        scene: Scene::new(words.position, words.recognised, false)?,
        iso: *IsoSetting::ALL.get(words.iso as usize)?,
        sensitivity: Sensitivity(words.sensitivity as u16),
        sensor_sensitivity: Sensitivity(words.sensor_sensitivity as u16),
        exposure_values: words.exposure_values,
        lens: Lens {
            focal_length: words.focal_length as u8,
            aperture: words.aperture as u8,
            apertures: words.apertures.map(|stops| Stops(stops as i16)),
            distance: words.distance,
            corrected: words.corrected != 0,
        },
        light: LightSource(words.light as u8),
        tone: SceneTone { lift: words.lift as u16, gain_blend: words.gain_blend as u8, threshold: words.threshold as i16, sensor_level: words.sensor_level as u16 },
        noise: Noise { gain: words.noise_gain as u16, tag: words.noise_tag as u8, scale: words.noise_scale as u16, second_preset: words.second_preset != 0 },
        second_capture: words.second_capture != 0,
        flash: words.flash != 0,
        largest_face: words.largest_face as u16,
        grid: words.grid.map(|side| side as u16),
        reduction_percent: words.reduction_percent as u8,
    };
    let pass = Pass { noise_reduction: words.filtered != 0, reduction: Reduction(words.reduction) };
    Some(Record::new(&picture, &shot, &pass, &Camera))
}

/// Answers 0 and leaves the record alone for a setting the menus do not offer and for a scene without a kind.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare_develop_record(words: *const Words, output: *mut Record) -> u32 {
    let Some(record) = record(unsafe { &*words }) else { return 0 };
    unsafe { write(output, record) };
    1
}

#[repr(C)]
pub struct FaceWords { film: u32, light: u32, flash: u32, window: u32, detection: u32, found: u32, first_exposure: u32, combined_readout: u32, position: u32, recognised: u32 }

/// Bit 0 for the picture, bit 1 for the RAW file's.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare_faces_measured(words: *const FaceWords) -> u32 {
    let words = unsafe { &*words };
    let Some(&film) = FilmSimulation::ALL.get(words.film as usize) else { return u32::MAX };
    let Some(scene) = Scene::new(words.position, words.recognised, false) else { return u32::MAX };
    let measured = FaceShot {
        scene,
        detection: words.detection != 0,
        found: words.found as u16,
        first_exposure: words.first_exposure != 0,
        film,
        light: LightSource(words.light as u8),
        flash: FlashLight(words.flash as u8),
        window: SensorWindow(words.window as u8),
        combined_readout: words.combined_readout != 0,
    }.measured(&Camera);
    u32::from(measured.picture) | u32::from(measured.raw) << 1
}

struct StockPools;
impl Pools for StockPools { fn free(&self, pool: Pool) -> u32 { unsafe { xm1_stock_pool_free(pool.0) } } }

/// Answers 0, or the refusal. `failed` is a set of ends for `picture` alone.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare_conditions(picture: u32, failed: *const [u32; 7]) -> u32 {
    let failed = |of: u32, end: Event| of == picture && unsafe { &*failed }.get(end.0 as usize / 32).is_some_and(|word| word >> (end.0 % 32) & 1 == 1);
    match unsafe { set_conditions(picture, failed, &Camera, &StockPools) } { Ok(_) => 0, Err(refusal) => refusal as u32 }
}

const DRIVES: [Drive; 5] = [Drive::Single, Drive::ExposureBracket, Drive::RangeBracket, Drive::FilmBracket, Drive::IsoBracket];
const FILES: [Files; 3] = [Files::Jpeg, Files::Raw, Files::RawAndJpeg];

#[repr(C)]
pub struct ReadoutWords { drive: u32, dark_frame: u32, of_dark_frame: u32, exposures_begun: u32 }

#[no_mangle]
pub unsafe extern "C" fn xm1_compare_readout(words: *const ReadoutWords) -> u32 {
    let words = unsafe { &*words };
    let (Some(&drive), Some(&dark_frame)) = (DRIVES.get(words.drive as usize), [DarkFrame::None, DarkFrame::InPlace, DarkFrame::Buffered].get(words.dark_frame as usize)) else { return u32::MAX };
    ReadoutParts::new(if words.of_dark_frame != 0 { Exposure::DarkFrame } else { Exposure::Picture }, drive, dark_frame, words.exposures_begun).bits()
}

#[repr(C)]
pub struct ReadWords { drive: u32, files: u32, faces: u32, face_detection: u32, red_eye_removal: u32, lighting: u32, review_waits: u32, position: u32, recognised: u32 }

/// Bit 0 for the search, bit 1 for the development.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare_read_picture(words: *const ReadWords) -> u32 {
    let words = unsafe { &*words };
    let (Some(&drive), Some(&files)) = (DRIVES.get(words.drive as usize), FILES.get(words.files as usize)) else { return u32::MAX };
    let Some(scene) = Scene::new(words.position, words.recognised, false) else { return u32::MAX };
    let picture = ReadPicture {
        scene, drive, files, faces: words.faces, face_detection: words.face_detection != 0, red_eye_removal: words.red_eye_removal != 0,
        lighting: Lighting(words.lighting), review_waits: words.review_waits != 0,
    };
    u32::from(picture.red_eyes_searched(&Camera)) | u32::from(picture.developed()) << 1
}

extern "C" { fn xm1_stock_pool_free(pool: u32) -> u32; }
extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &PanicInfo) -> ! { unsafe { xm1_no_panic_is_reachable() } }
