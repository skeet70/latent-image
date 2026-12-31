use crate::{Engine,commit::*};
use crate::layout::{put_byte,put_word,runtime_base,saved_base,input_base};

#[inline(never)]
pub(crate) unsafe fn prepared_inputs(engine: Engine, state: &crate::layout::PendingCommit) {
    let i = input_base(engine);
    for (index, (coordinates, source)) in state.saved.ten_rectangles.iter().zip(&state.ten_sources).enumerate() {
        let input = source.input_rectangle(coordinates);
        put_word(i + 0x58 + index * 8, input.horizontal.0);
        put_word(i + 0x5c + index * 8, input.vertical.0);
        put_byte(i + 0xa8 + index, source.reverse);
    }
    for (index, (coordinates, source)) in state.saved.two_rectangles.iter().zip(&state.two_sources).enumerate() {
        let input = source.input_rectangle(coordinates);
        put_word(i + 0x44 + index * 8, input.horizontal.0);
        put_word(i + 0x48 + index * 8, input.vertical.0);
        put_byte(i + 0x54 + index, source.reverse);
    }
}

#[inline(never)]
pub(crate) unsafe fn prepared_saved(engine: Engine, image: &SavedRegisters) {
    let s = saved_base(engine);
    for index in 0..2{put_word(s+0x14c+index*4,image.default_levels[index].0);put_word(s+0x174+index*4,image.two_extents[index].0);}
    for index in 0..4{put_word(s+0x158+index*4,image.default_colors[index].0);}
    for(offset,value)in [(0x16c,image.default_opacities),(0x154,image.level_selectors),(0x168,image.color_selectors),(0x170,image.opacity_selectors),(4,image.geometry_control)]{put_word(s+offset,value.0);}
    for index in 0..10{put_word(s+0xfc+index*8,image.ten_rectangles[index].horizontal.0);put_word(s+0x100+index*8,image.ten_rectangles[index].vertical.0);}
    for index in 0..2{put_word(s+0xec+index*8,image.two_rectangles[index].horizontal.0);put_word(s+0xf0+index*8,image.two_rectangles[index].vertical.0);}
    put_word(s+0x34,image.origin.0);
    for index in 0..4{put_word(s+0x5c+index*16,image.primary_planes[index].origin.0);put_word(s+0xa8+index*16,image.secondary_planes[index].origin.0);}
}
