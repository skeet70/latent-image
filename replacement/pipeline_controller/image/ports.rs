use xm1_saclac_profile_geometry::{
    geometry::{AreaQuery, GeometryStart},
    memory::{Location, Memory},
    ports::{AreaAnswer, CaptureControls, ConfigOffset, Configuration, FaceServiceControl, GeometryService, LineRequest, PipelineChannel, StockCode},
    stock::{areas::{query_bytes, TransitionAreas, AREAS, TRANSITION_AREA_BYTES}, layout},
};

const ANSWER_BYTES: usize = 4 + AREAS * TRANSITION_AREA_BYTES;

#[repr(align(4))]
struct Aligned<const BYTES: usize>([u8; BYTES]);

extern "C" {
    fn p8_cfg_byte(offset: u32) -> u8;
    fn p8_cfg_halfword(offset: u32) -> u16;
    fn p8_cfg_signed_halfword(offset: u32) -> i16;
    fn p8_collapse_index(value: u32) -> u32;
    fn p8_transform_index(value: u32, scale: u32) -> u16;
    fn p8_split_index() -> u8;
    fn p8_filter_level(channel: u32, level: u32) -> i32;
    fn p8_pin_mode(pin: u32, mode: u32);
    fn p8_panel_line(request: *const [u32; 2]);
    fn p8_faces_start(request: *const [u32; 3], completion: u32) -> i32;
    fn p8_faces_load(kind: u32, completion: u32) -> i32;
    fn p8_faces_close() -> i32;
    fn p8_faces_reset() -> i32;
    fn p8_faces_list(code: u32, request: *const u8, answer: *mut u8) -> i32;
}

pub struct State;

impl Memory for State {
    fn read_u8(&self, at: Location) -> u8 { unsafe { (layout::address(at) as *const u8).read_volatile() } }
    fn read_u16(&self, at: Location) -> u16 { unsafe { (layout::address(at) as *const u16).read_volatile() } }
    fn read_u32(&self, at: Location) -> u32 { unsafe { (layout::address(at) as *const u32).read_volatile() } }
    fn write_u8(&mut self, at: Location, value: u8) { unsafe { (layout::address(at) as *mut u8).write_volatile(value) }; }
    fn write_u16(&mut self, at: Location, value: u16) { unsafe { (layout::address(at) as *mut u16).write_volatile(value) }; }
    fn write_u32(&mut self, at: Location, value: u32) { unsafe { (layout::address(at) as *mut u32).write_volatile(value) }; }
}

pub struct Retained;

impl Configuration for Retained {
    fn byte(&mut self, offset: ConfigOffset) -> u8 { unsafe { p8_cfg_byte(offset.0) } }
    fn halfword(&mut self, offset: ConfigOffset) -> u16 { unsafe { p8_cfg_halfword(offset.0) } }
    fn signed_halfword(&mut self, offset: ConfigOffset) -> i16 { unsafe { p8_cfg_signed_halfword(offset.0) } }
    fn collapse_index(&mut self, value: u32) -> u32 { unsafe { p8_collapse_index(value) } }
    fn transform(&mut self, value: u32, scale: u32) -> u16 { unsafe { p8_transform_index(value, scale) } }
    fn split_index(&mut self) -> u8 { unsafe { p8_split_index() } }
}

impl CaptureControls for Retained {
    fn set_filter_level(&mut self, channel: PipelineChannel, level: u8) -> bool {
        unsafe { p8_filter_level(channel.0, level.into()) == 0 }
    }

    fn set_pin_mode(&mut self, pin: u32, mode: u32) { unsafe { p8_pin_mode(pin, mode) }; }

    fn set_line_request(&mut self, request: LineRequest) {
        let record = [u32::from(request.line) | u32::from(request.enabled) << 24, u32::from(request.fields)];
        unsafe { p8_panel_line(&record) };
    }
}

impl FaceServiceControl for Retained {
    fn start_faces(&mut self, kind: u32, callback: StockCode) -> bool { unsafe { p8_faces_load(kind, callback.0) == 0 } }
    fn shut_down_faces(&mut self) -> bool { unsafe { p8_faces_close() == 0 } }
}

impl GeometryService for Retained {
    fn start_geometry(&mut self, start: &GeometryStart, callback: StockCode) -> bool {
        unsafe { p8_faces_start(&[start.mode, start.selection, start.kind], callback.0) == 0 }
    }

    fn stop_geometry(&mut self) -> bool { unsafe { p8_faces_reset() == 0 } }

    fn query_areas(&mut self, code: u32, query: &AreaQuery) -> AreaAnswer {
        let request = Aligned(query_bytes(query));
        let mut answer = Aligned([0; ANSWER_BYTES]);
        match unsafe { p8_faces_list(code, request.0.as_ptr(), answer.0.as_mut_ptr()) } {
            0 => {
                let mut areas = TransitionAreas { count: answer.0[0], ..TransitionAreas::EMPTY };
                for (area, bytes) in areas.areas.iter_mut().zip(answer.0[4..].chunks_exact(TRANSITION_AREA_BYTES)) {
                    area.copy_from_slice(bytes);
                }
                AreaAnswer::Areas(areas)
            }
            -11 => AreaAnswer::Empty,
            _ => AreaAnswer::Refused,
        }
    }

    fn notify_geometry(&mut self, callback: StockCode, status: i32) {
        let complete: unsafe extern "C" fn(i32) = unsafe { core::mem::transmute(callback.0 as usize) };
        unsafe { complete(status) };
    }
}
