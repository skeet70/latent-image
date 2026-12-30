//! Moving the focus over the Control Screen and the frame over the focus grid.

use input::Key;
use ui_screens::{AreaSize, FocusArea, Settings, Shooting, Tile};

/// In reading order.
const TILES: [Tile; 13] = [
    Tile::Bank, Tile::WhiteBalance, Tile::Focus, Tile::Aperture, Tile::Shutter, Tile::Sensitivity, Tile::Exposure, Tile::Metering, Tile::Drive,
    Tile::Flash, Tile::DynamicRange, Tile::Film, Tile::Format,
];

fn tiles(settings: &Settings) -> &'static [Tile] {
    match settings.shooting {
        Shooting::Custom { .. } => &TILES,
        Shooting::Dial(_) | Shooting::Automatic { .. } => &TILES[1..],
    }
}

/// Ends at the first and the last tile.
pub(crate) fn along(tile: Tile, steps: i8, settings: &Settings) -> Tile {
    let tiles = tiles(settings);
    let from = tiles.iter().position(|other| *other == tile).unwrap_or(0);
    tiles[from.saturating_add_signed(steps.into()).min(tiles.len() - 1)]
}

pub(crate) fn below(tile: Tile) -> Tile {
    match tile {
        Tile::Bank => Tile::WhiteBalance,
        Tile::WhiteBalance => Tile::Focus,
        Tile::Focus => Tile::Metering,
        Tile::Aperture => Tile::Sensitivity,
        Tile::Shutter => Tile::Exposure,
        Tile::Sensitivity => Tile::Flash,
        Tile::Exposure => Tile::Film,
        Tile::Metering | Tile::Drive | Tile::Flash | Tile::DynamicRange | Tile::Film | Tile::Format => tile,
    }
}

pub(crate) fn above(tile: Tile, settings: &Settings) -> Tile {
    match tile {
        Tile::Bank => tile,
        Tile::WhiteBalance | Tile::Aperture | Tile::Shutter => match settings.shooting { Shooting::Custom { .. } => Tile::Bank, _ => tile },
        Tile::Focus => Tile::WhiteBalance,
        Tile::Sensitivity => Tile::Aperture,
        Tile::Exposure => Tile::Shutter,
        Tile::Metering | Tile::Drive => Tile::Focus,
        Tile::Flash | Tile::DynamicRange => Tile::Sensitivity,
        Tile::Film | Tile::Format => Tile::Exposure,
    }
}

/// One cell on, within the grid.
pub(crate) fn shifted(area: FocusArea, key: Key) -> FocusArea {
    let (column, row) = (area.column(), area.row());
    let (column, row) = match key {
        Key::Left => (column.saturating_sub(1), row),
        Key::Right => (column + 1, row),
        Key::Up => (column, row.saturating_sub(1)),
        Key::Down => (column, row + 1),
        _ => return area,
    };
    FocusArea::new(column, row, area.size).unwrap_or(area)
}

pub(crate) fn resized(area: FocusArea, steps: i8) -> FocusArea {
    const SIZES: [AreaSize; 5] = [AreaSize::Percent50, AreaSize::Percent75, AreaSize::Percent100, AreaSize::Percent125, AreaSize::Percent150];
    let from = SIZES.iter().position(|size| *size == area.size).unwrap_or(2);
    area.sized(SIZES[from.saturating_add_signed(steps.into()).min(SIZES.len() - 1)])
}
