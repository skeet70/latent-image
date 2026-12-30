//! The colours, faces and measures of `reports/modern-ui-proposal.md` section 4.

use crate::fonts;
use ui_drawing::{Colour, Face, Radius, Stroke};

pub(crate) const BACKGROUND: Colour = Colour::rgb(0x0b0b0b);
pub(crate) const SURFACE: Colour = Colour::rgb(0x1a1a1a);
pub(crate) const RAISED: Colour = Colour::rgb(0x262626);
pub(crate) const TEXT: Colour = Colour::rgb(0xf2f2f2);
pub(crate) const SECONDARY: Colour = Colour::rgb(0x9a9a9a);
pub(crate) const UNAVAILABLE: Colour = Colour::rgb(0x585858);
pub(crate) const ACCENT: Colour = Colour::rgb(0xf0901e);
pub(crate) const FAULT: Colour = Colour::rgb(0xe5484d);
pub(crate) const CONFIRMED: Colour = Colour::rgb(0x3fb950);
/// Behind text over live view.
pub(crate) const BAND: Colour = Colour::rgb(0).with_alpha(140);
pub(crate) const GRID_LINE: Colour = Colour::rgb(0xffffff).with_alpha(64);

pub(crate) const HERO: Face = Face(&fonts::HERO);
pub(crate) const VALUE: Face = Face(&fonts::VALUE);
pub(crate) const ITEM: Face = Face(&fonts::ITEM);
pub(crate) const ROW: Face = Face(&fonts::ROW);
pub(crate) const CAPTION: Face = Face(&fonts::CAPTION);

pub(crate) const TILE_RADIUS: Radius = Radius::new(8);
pub(crate) const FOCUS_STROKE: Stroke = Stroke(3);
