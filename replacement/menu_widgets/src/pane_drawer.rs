use crate::render_commands::{producer::ProducerError, DrawReport, FontId, NodeId, ResourceId};

#[derive(Clone, Copy)]
pub struct DrawMode(pub u32);
#[derive(Clone, Copy)]
pub struct PaneState {
    pub side: [u32; 7],
    pub summary: [u32; 3],
    pub report: DrawReport,
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct RootChild {
    pub record: u32,
    pub child: u32,
    pub selection: u32,
    pub variant: u32,
    pub state: u32,
    pub suppress_value: u32,
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct NestedChild { pub selection: u32, pub state: u32, pub resource_data: u32 }
#[repr(C)]
pub struct HookRecord(pub [u32; 13]);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hook { Label, Value, Nested }
#[derive(Clone, Copy)]
pub enum Palette { Primary(u32), Grid(u32), Components(u32, u32, u32, u32) }
#[derive(Clone, Copy)]
pub enum Format { Ia(bool), Brackets(bool), Text(bool) }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabTable { Short, Long, Group, Extra }

pub trait DrawServices {
    fn prepare(&mut self, node: NodeId, mode: DrawMode) -> PaneState;
    fn panel_font(&self) -> FontId;
    fn font(&mut self, font: FontId);
    fn describe_root(&mut self, node: NodeId, index: u32, out: &mut RootChild);
    fn describe_nested(&mut self, node: NodeId, parent: u32, index: u32, out: &mut NestedChild);
    fn label(&mut self, node: NodeId, index: u32, alternate: bool) -> ResourceId;
    fn special_format(&mut self, node: NodeId, child: u32) -> bool;
    fn label_style(&mut self, selected: bool, state: u32);
    fn nested_style(&mut self, selected: bool, state: u32);
    fn value(&mut self, node: NodeId, child: u32, variant: u32, nested: bool) -> ResourceId;
    fn hook(&mut self, kind: Hook, record: &mut HookRecord) -> u32;
    fn format(&mut self, format: Format);
    fn palette(&mut self, palette: Palette);
    fn cell_box(&mut self, x: i32, y: i32, right: i32, bottom: i32, stroke: u32, colour: u32, alpha: u32);
    fn aligned(&mut self, x: i32, y: i32, bottom: i32, alignment: u32, resource: ResourceId);
    fn label_grid(&mut self, x: i32, y: i32, resource: ResourceId);
    fn grid(&mut self, x: i32, y: i32, resource: ResourceId);
    fn detail(&mut self, node: NodeId, parent: u32, selection: u32);
    fn footer(&mut self, node: NodeId, parent: u32, selection: u32);
    fn pixel_display(&self) -> bool;
    fn wide_display(&self) -> bool;
    fn bounds(&mut self, x: i32, y: i32, right: i32, bottom: i32);
    fn pixel_box(&mut self, x: i32, y: i32, right: i32, bottom: i32);
    fn title_suppressed(&mut self) -> bool;
    fn title_resource(&mut self) -> ResourceId;
    /// The word at `0x0110ba7c` of the title box style `0x01130e68(0)` names.
    fn title_box_colour(&mut self) -> u32;
    fn tab_getters(&mut self) -> [u32; 4];
    fn tab_resource(&self, table: TabTable, bank: u32, index: u32, word: u32) -> ResourceId;
    fn style_marker(&mut self, nested: bool) -> ResourceId;
    fn remembered_colour(&mut self) -> u32;
    fn final_text(&mut self);
}

fn word(report: &DrawReport, offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = report.0.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}
fn signed(value: u8) -> i32 { value as i8 as i32 }
#[inline]
fn hook_record(hook: &mut HookRecord, node: NodeId, child: u32, side: &[u32; 7], x: i32, y: u8, selected: bool, resource: ResourceId) {
    hook.0[0] = node.0;
    hook.0[1] = child;
    hook.0[3] = side[0];
    hook.0[4] = side[1];
    hook.0[5] = side[2];
    hook.0[6] = side[3];
    hook.0[7] = side[4];
    hook.0[8] = x as u32;
    hook.0[9] = signed(y) as u32;
    hook.0[11] = selected as u32;
    hook.0[12] = resource.0;
}

#[inline]
pub fn pane_drawer<S: DrawServices>(services: &mut S, node: NodeId, mode: DrawMode) -> Result<(), ProducerError> {
    let state = services.prepare(node, mode);
    let d = &state.side;
    let r = &state.report;
    let root = NodeId(word(r, 4).ok_or(ProducerError::ReportRange)?);
    let mut hook = HookRecord([0; 13]);
    if d[1] != 3 {
        match word(r, 0).ok_or(ProducerError::ReportRange)? {
            1 => services.font(FontId(13)),
            0 | 2 => services.font(FontId(15)),
            _ => (),
        }
        let page = (r.0[0x1f] as u32).wrapping_add(cfg!(pane_page_off_by_one) as u32);
        let mut skip = state.summary[2].wrapping_mul(page) as u8;
        let mut drawn = 0u8;
        let mut y = 4u8;
        let mut child = RootChild::default();
        for index in 0..state.summary[0] {
            if state.summary[2] == 0 || drawn as u32 >= state.summary[2] { break; }
            services.describe_root(root, index, &mut child);
            if child.state == 3 && !cfg!(pane_hidden_drawn) { continue; }
            if skip != 0 { skip = skip.wrapping_sub(1); continue; }
            let selected = child.child == word(r, 0xc).ok_or(ProducerError::ReportRange)? && !cfg!(pane_selected_unstyled);
            let alternate = d[1] == 2 && !selected;
            let label = services.label(root, index, alternate);
            services.label_style(selected, child.state);
            let special = services.special_format(root, child.child);
            if matches!(mode.0, 11 | 12) && selected {
                services.format(Format::Ia(false));
                services.cell_box(5, signed(y), 32, signed(y.wrapping_add(1)), 17, 56, 153);
            }
            hook_record(&mut hook, root, child.child, d, 6, y, selected, label);
            hook.0[10] = 0;
            if services.hook(Hook::Label, &mut hook) == 0 {
                if alternate {
                    if special { services.palette(Palette::Primary(8)); }
                    services.aligned(6, signed(y), signed(y.wrapping_add(1)), 0, label);
                } else { services.label_grid(6, signed(y), label); }
            }
            if matches!(mode.0, 11 | 12) && selected { services.format(Format::Ia(true)); }
            if d[1] != 1 && !(selected && d[0] == 2) {
                let value = services.value(root, child.child, child.variant, false);
                let (x, alignment) = if alternate { (9, 1) } else { (-20, 0) };
                let palette = if d[2] == 0 {
                    if selected { Palette::Components(120,255,0,0) }
                    else if child.state == 2 { Palette::Components(107,255,0,0) }
                    else { Palette::Grid(104) }
                } else if matches!(d[0], 2 | 3) {
                    if selected { Palette::Components(121,255,0,0) }
                    else if child.state == 2 { Palette::Components(107,76,0,0) }
                    else { Palette::Components(118,255,0,0) }
                } else if child.state == 2 { Palette::Components(122,255,0,0) }
                else { Palette::Components(118,255,0,0) };
                services.palette(palette);
                let brackets = special && (d[0] == 0 || (d[0] == 3 && d[1] == 0));
                if special {
                    if brackets {
                        services.format(Format::Brackets(true));
                        services.palette(Palette::Grid(113));
                    } else { services.palette(Palette::Primary(8)); }
                }
                hook_record(&mut hook, root, child.child, d, x, y, selected, value);
                hook.0[2] = child.variant;
                hook.0[10] = alignment;
                let handled = services.hook(Hook::Value, &mut hook);
                if child.suppress_value == 0 && value.0 != 0 && handled == 0 {
                    services.aligned(x, signed(y), signed(y.wrapping_add(1)), alignment, value);
                }
                if brackets { services.format(Format::Brackets(false)); }
            }
            drawn = drawn.wrapping_add(1);
            y = y.wrapping_add(2);
        }
    }
    if d[3] != 2 && !matches!(mode.0, 2 | 3) {
        services.font(FontId(11));
        let mut skip = if cfg!(pane_scroll_ignored) { 0 } else { word(r, 0x30).ok_or(ProducerError::ReportRange)? as u8 };
        let mut drawn = 0u8;
        let mut y = r.0[0x3e].wrapping_mul(2).wrapping_add(3);
        let parent = word(r, 0x20).ok_or(ProducerError::ReportRange)?;
        let mut child = NestedChild::default();
        for index in 0..word(r, 0x24).ok_or(ProducerError::ReportRange)? {
            if drawn as u32 >= word(r, 0x2c).ok_or(ProducerError::ReportRange)? { break; }
            services.describe_nested(root, parent, index, &mut child);
            if child.state == 3 && !cfg!(pane_hidden_drawn) { continue; }
            if skip != 0 { skip = skip.wrapping_sub(1); continue; }
            let selected = child.selection == word(r, 0x34).ok_or(ProducerError::ReportRange)? && !cfg!(pane_selected_unstyled);
            let resource = services.value(root, parent, child.selection, true);
            services.nested_style(selected, child.state);
            hook_record(&mut hook, root, parent, d, 13, y, selected, resource);
            hook.0[2] = child.selection;
            let handled = services.hook(Hook::Nested, &mut hook);
            if handled == 0 { services.grid(14, signed(y), resource); }
            if selected {
                if matches!(mode.0, 7 | 13) {
                    services.format(Format::Text(true));
                    services.nested_style(false, child.state);
                    if handled == 0 { services.grid(14, signed(y), resource); }
                    else {
                        hook.0[11] = 0;
                        services.hook(Hook::Nested, &mut hook);
                    }
                    services.format(Format::Text(false));
                }
                let current = word(r, 0x34).ok_or(ProducerError::ReportRange)?;
                services.detail(root, parent, current);
                services.footer(root, parent, current);
            }
            drawn = drawn.wrapping_add(1);
            y = y.wrapping_add(2);
        }
    }
    chrome(services, &state, mode)?;
    Ok(())
}

#[inline]
fn chrome<S: DrawServices>(services: &mut S, state: &PaneState, mode: DrawMode) -> Result<(), ProducerError> {
    let d = &state.side;
    let r = &state.report;
    let root = word(r, 4).ok_or(ProducerError::ReportRange)?;
    let page = r.0[0x1f] as u32;
    if d[0] == 1 {
        if services.pixel_display() {
            let (x,y,right,bottom) = if services.wide_display() { (-160,-30,800,510) } else { (0,0,960,540) };
            services.bounds(x,y,960,540);
            services.pixel_box(x,y,right,bottom);
            services.bounds(0,0,0,0);
        } else { services.cell_box(1,1,32,20,18,0,255); }
    }
    let saved = services.panel_font();
    if !services.title_suppressed() {
        if d[4] == 0 {
            services.font(FontId(18));
            services.cell_box(1,1,32,20,18,0,255);
        }
        match root {
            1 => {
                services.font(FontId(15));
                services.palette(Palette::Components(109,255,0,0));
                services.grid(9,1,ResourceId(0x27a));
                services.font(FontId(15));
                services.palette(Palette::Grid(6));
                let title = services.title_resource();
                services.grid(5,1,title);
            }
            42 | 63 => {
                services.font(FontId(17));
                services.grid(5,1,ResourceId(if root == 42 { 0xff0000ca } else { 0xff0000cc }));
                services.palette(Palette::Components(109,255,0,0));
                services.grid(9,1,ResourceId(if root == 42 { 0x5c3 } else { 0x12 }));
            }
            43 | 96 => {
                services.font(FontId(15));
                let colour = services.title_box_colour();
                services.cell_box(1,1,32,2,16,colour,204);
                services.palette(Palette::Components(7,255,0,0));
                services.grid(3,1,ResourceId(0x27b));
            }
            _ => (),
        }
        services.font(saved);
    }
    let getters = services.tab_getters();
    if d[0] != 3 {
        services.font(FontId(15));
        let rail = if getters[1] == 0x2c { (TabTable::Short,1) } else { (TabTable::Long,5) };
        let count = match root {
            42 => Some(3),
            63 if matches!(getters[0], 4 | 6) => Some(3),
            1 | 63 => Some(rail.1),
            _ => None,
        };
        if let Some(count) = count {
            let bank = if d[0] == 0 { 1 } else if d[0] == 2 { 2 } else { 0 };
            let mut y = 3;
            for index in 0..count {
                let resource = match root {
                    1 => services.tab_resource(rail.0,bank,index,(index != page) as u32),
                    42 => services.tab_resource(TabTable::Group,bank,index,(index != page) as u32),
                    _ if matches!(getters[0], 3 | 5) => services.tab_resource(rail.0,bank,index,1),
                    _ => services.tab_resource(TabTable::Group,bank,index,1),
                };
                services.grid(1,y,resource);
                y += 2;
            }
            for index in 0..3 {
                let forced = getters[3] == 1 || (getters[2] != 0 && getters[1] == 0x1f);
                let word = if forced { 2 } else if root == 63 { (index != page) as u32 } else { 1 };
                let resource = services.tab_resource(TabTable::Extra,bank,index,word);
                services.grid(1,y,resource);
                y += 2;
            }
        }
    }
    if d[1] != 3 {
        services.font(FontId(17));
        services.grid(4,3,ResourceId(if d[2] == 0 { 0xff0000e3 } else if matches!(d[0],2|3) { 0xff0000e7 } else { 0xff0000e2 }));
        if state.summary[1] > 1 && d[2] == 0 {
            services.font(FontId(16));
            services.palette(Palette::Components(116,255,0,0));
            services.grid(18,18,ResourceId(0xff000617));
            services.grid(18,3,ResourceId(0xff000660));
        }
    }
    if d[3] != 2 {
        if matches!(mode.0,2|3) { services.format(Format::Ia(true)); }
        services.font(FontId(14));
        services.grid(12,2,ResourceId(0xff0000e8));
        if matches!(mode.0,2|3) { services.format(Format::Ia(false)); }
        if !matches!(mode.0,1|2|3) && d[1] != 3 {
            services.font(FontId(13));
            services.palette(Palette::Grid(116));
            services.grid(12,9,ResourceId(0xff00035f));
        }
    }
    let saved = services.panel_font();
    if d[0] != 1 {
        let root_y = signed(r.0[0x1c].wrapping_add(2).wrapping_mul(2));
        if d[3] == 2 && d[1] == 0 {
            services.font(FontId(16));
            let marker = services.style_marker(false);
            services.grid(5,root_y,marker);
            services.font(FontId(13));
            services.palette(Palette::Components(117,255,0,0));
            if d[0] != 3 { services.grid(5,root_y,ResourceId(0xff00062f)); }
            services.grid(32,root_y,ResourceId(0xff00062e));
        } else if matches!(d[1],1|2) || (d[3] != 2 && d[1] != 3) {
            services.font(FontId(16));
            services.grid(5,root_y,ResourceId(0xff0000f3));
        }
        if d[3] != 2 && !matches!(mode.0,2|3) {
            let current_y = r.0[0x3c].wrapping_add(r.0[0x3e]).wrapping_mul(2).wrapping_add(3);
            let remembered_y = r.0[0x3d].wrapping_add(r.0[0x3e]).wrapping_mul(2).wrapping_add(3);
            services.font(FontId(13));
            if r.0[0x3c] != 255 {
                let marker = services.style_marker(true);
                services.grid(13,signed(current_y),marker);
            }
            let colour = services.remembered_colour();
            if r.0[0x3d] != 255 {
                let colour = if current_y == remembered_y && !matches!(mode.0,7|13) { 7 } else { colour };
                services.cell_box(13,signed(remembered_y),13,signed(remembered_y.wrapping_add(1)),11,colour,255);
            }
            if matches!(mode.0,7|13) {
                services.format(Format::Text(true));
                services.cell_box(13,signed(current_y),32,signed(current_y.wrapping_add(1)),15,124,255);
                services.format(Format::Text(false));
            }
        }
        services.font(saved);
    }
    if d[3] != 2 && word(r,0x28).ok_or(ProducerError::ReportRange)? > word(r,0x2c).ok_or(ProducerError::ReportRange)? {
        services.font(FontId(13));
        services.palette(Palette::Components(116,255,0,0));
        services.grid(23,2,ResourceId(0xff000660));
        services.grid(23,17,ResourceId(0xff000617));
    }
    if matches!(d[0],0|1) || (d[0] == 3 && d[1] == 0) { services.final_text(); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{chrome, hook_record, word, DrawMode, DrawServices, Format, Hook, HookRecord, NestedChild, Palette, PaneState, RootChild, TabTable};
    use crate::render_commands::{DrawReport, FontId, NodeId, ResourceId};
    extern crate std;
    use std::vec::Vec;

    /// Records the grid draws; a tab resource encodes its table, bank, index and word.
    struct Screen { getters: [u32; 4], grids: Vec<(i32, i32, u32)> }
    fn tab(table: TabTable, bank: u32, index: u32, word: u32) -> u32 { (table as u32) << 24 | bank << 16 | index << 8 | word }
    impl DrawServices for Screen {
        fn prepare(&mut self, _: NodeId, _: DrawMode) -> PaneState { unreachable!() }
        fn panel_font(&self) -> FontId { FontId(9) }
        fn font(&mut self, _: FontId) {}
        fn describe_root(&mut self, _: NodeId, _: u32, _: &mut RootChild) {}
        fn describe_nested(&mut self, _: NodeId, _: u32, _: u32, _: &mut NestedChild) {}
        fn label(&mut self, _: NodeId, _: u32, _: bool) -> ResourceId { ResourceId(0) }
        fn special_format(&mut self, _: NodeId, _: u32) -> bool { false }
        fn label_style(&mut self, _: bool, _: u32) {}
        fn nested_style(&mut self, _: bool, _: u32) {}
        fn value(&mut self, _: NodeId, _: u32, _: u32, _: bool) -> ResourceId { ResourceId(0) }
        fn hook(&mut self, _: Hook, _: &mut HookRecord) -> u32 { 0 }
        fn format(&mut self, _: Format) {}
        fn palette(&mut self, _: Palette) {}
        fn cell_box(&mut self, _: i32, _: i32, _: i32, _: i32, _: u32, _: u32, _: u32) {}
        fn aligned(&mut self, _: i32, _: i32, _: i32, _: u32, _: ResourceId) {}
        fn label_grid(&mut self, _: i32, _: i32, _: ResourceId) {}
        fn grid(&mut self, x: i32, y: i32, resource: ResourceId) { self.grids.push((x, y, resource.0)); }
        fn detail(&mut self, _: NodeId, _: u32, _: u32) {}
        fn footer(&mut self, _: NodeId, _: u32, _: u32) {}
        fn pixel_display(&self) -> bool { false }
        fn wide_display(&self) -> bool { false }
        fn bounds(&mut self, _: i32, _: i32, _: i32, _: i32) {}
        fn pixel_box(&mut self, _: i32, _: i32, _: i32, _: i32) {}
        fn title_suppressed(&mut self) -> bool { false }
        fn title_resource(&mut self) -> ResourceId { ResourceId(0x888) }
        fn title_box_colour(&mut self) -> u32 { 0x77 }
        fn tab_getters(&mut self) -> [u32; 4] { self.getters }
        fn tab_resource(&self, table: TabTable, bank: u32, index: u32, word: u32) -> ResourceId { ResourceId(tab(table, bank, index, word)) }
        fn style_marker(&mut self, _: bool) -> ResourceId { ResourceId(0) }
        fn remembered_colour(&mut self) -> u32 { 0 }
        fn final_text(&mut self) {}
    }

    /// The chrome's grid draws for a pane of ROOT on PAGE, bank 1, without a title box.
    fn chrome_grids(root: u32, page: u8, getters: [u32; 4]) -> Vec<(i32, i32, u32)> {
        let mut report = DrawReport::zeroed();
        report.0[4..8].copy_from_slice(&root.to_le_bytes());
        report.0[0x1f] = page;
        let state = PaneState { side: [0, 3, 1, 2, 1, 0, 0], summary: [0; 3], report };
        let mut screen = Screen { getters, grids: Vec::new() };
        chrome(&mut screen, &state, DrawMode(0)).unwrap();
        screen.grids
    }

    #[test]
    fn the_set_up_root_draws_its_title_and_marks_its_page_on_the_set_up_tabs() {
        let grids = chrome_grids(63, 0, [0; 4]);
        assert!(grids.contains(&(5, 1, 0xff0000cc)) && grids.contains(&(9, 1, 0x12)));
        assert!(!grids.contains(&(5, 1, 0x888)));
        assert!(grids.contains(&(1, 3, tab(TabTable::Group, 1, 0, 1))));
        assert!(grids.contains(&(1, 13, tab(TabTable::Extra, 1, 0, 0))));
        assert!(grids.contains(&(1, 15, tab(TabTable::Extra, 1, 1, 1))));
    }

    #[test]
    fn the_shooting_root_draws_the_title_resource_and_marks_its_page_on_the_rail() {
        let grids = chrome_grids(1, 2, [0; 4]);
        assert!(grids.contains(&(5, 1, 0x888)));
        assert!(grids.contains(&(1, 7, tab(TabTable::Long, 1, 2, 0))));
        assert!(grids.contains(&(1, 13, tab(TabTable::Extra, 1, 0, 1))));
    }

    #[test]
    fn a_set_up_rail_of_three_follows_the_first_getter() {
        let grids = chrome_grids(63, 1, [4, 0, 0, 0]);
        assert!(grids.contains(&(1, 7, tab(TabTable::Group, 1, 2, 1))));
        assert!(grids.contains(&(1, 9, tab(TabTable::Extra, 1, 0, 1))) && grids.contains(&(1, 11, tab(TabTable::Extra, 1, 1, 0))));
    }

    #[test]
    fn another_root_draws_no_title_and_no_tabs() {
        let grids = chrome_grids(7, 0, [0; 4]);
        assert!(!grids.iter().any(|&(x, y, _)| (x, y) == (5, 1) || (x, y) == (9, 1) || x == 1));
    }

    #[test]
    fn word_refuses_an_out_of_range_offset() {
        let report = DrawReport::zeroed();
        assert_eq!(word(&report, 0x41), None);
        assert_eq!(word(&report, usize::MAX), None);
        assert_eq!(word(&report, 0x40), Some(0));
    }

    #[test]
    fn hook_record_writes_the_five_side_words_in_order() {
        let mut hook = HookRecord([0xffff_ffff; 13]);
        hook_record(&mut hook, NodeId(7), 9, &[1, 2, 3, 4, 5, 6, 7], -2, 0xfe, true, ResourceId(0x11));
        assert_eq!(hook.0, [7, 9, 0xffff_ffff, 1, 2, 3, 4, 5, 0xffff_fffe, 0xffff_fffe, 0xffff_ffff, 1, 0x11]);
    }
}
