//! A picture's conditions, from `//replacement/develop_settings`.

use xm1_develop_settings::{conditions::{Pool, Pools}, record::{LightRow, StockData}};

/// Codes of light sources and their groups.
const LIGHT_SOURCES: u32 = 0x00d7_97a4;

unsafe extern "C" {
    fn xm1_buffers_configuration_byte(key: u32) -> u32;
    fn xm1_pipeline_objects_free(pool: u32) -> u32;
    fn xm1_pipeline_order_stock_conditions(picture: u32);
}

struct Camera;
impl StockData for Camera {
    fn configured(&self, key: u32) -> u8 {
        unsafe { xm1_buffers_configuration_byte(key) as u8 }
    }
    fn light_source(&self, row: LightRow) -> [u16; 2] {
        unsafe { ((LIGHT_SOURCES + 4 * row.index()) as *const [u16; 2]).read() }
    }
}
impl Pools for Camera {
    fn free(&self, pool: Pool) -> u32 {
        unsafe { xm1_pipeline_objects_free(pool.0) }
    }
}

/// `0xe804c0`. A failed step counts as ended here: the order passes over what needs its result. Stock's own still answers for the
/// shots that the unit refuses, which 0.1 does not take.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pipeline_order_set_conditions(picture: u32) {
    if unsafe { xm1_develop_settings_stock::set_conditions(picture, |_, _| false, &Camera, &Camera) }.is_err() {
        unsafe { xm1_pipeline_order_stock_conditions(picture) };
    }
}
