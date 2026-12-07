//! A part's source colours and the drawing's other elements on it, kept by an
//! import with `keep_artwork` so that SVG exports can write them back: cut
//! contours in their own colours (a laser runs one step per colour) and score
//! lines and engraves moved with the part.
use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::curves::{Affine, Contour, Point};

/// Which areas a fill covers where its sub-paths overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// How an element is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Paint {
    /// A line along the path (cut or score).
    Stroke,
    /// The area inside the path (engrave).
    Fill(FillRule),
}

/// One sub-path of a mark.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subpath {
    pub path: Contour,
    /// Whether the path ends where it starts.
    pub closed: bool,
}

/// One source element, in one paint, that is not a cut contour of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// Source colour: `#rrggbb`, or `aci:<n>` from a DXF.
    pub color: String,
    pub paint: Paint,
    /// Sub-paths in the part's coordinates.
    pub paths: Vec<Subpath>,
}

/// Source colours of a part's cut contours, and the marks on its material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Artwork {
    /// Colour of the outer contour: `#rrggbb`, or `aci:<n>` from a DXF.
    pub outer_color: String,
    /// Colour of each hole, in the order of the part's holes.
    pub hole_colors: Vec<String>,
    pub marks: Vec<Mark>,
}

impl Subpath {
    /// The path's start and its points within `tolerance` of each segment, open
    /// or closed.
    pub fn points(&self, tolerance: f64) -> Result<Vec<Point>> {
        let mut points = vec![self.path.start];
        let mut from = self.path.start;
        for segment in &self.path.segments {
            segment.flatten(from, tolerance, &mut points)?;
            from = segment.end();
        }
        Ok(points)
    }

    pub fn transformed(&self, a: &Affine) -> Self {
        Self {
            path: self.path.transformed(a),
            closed: self.closed,
        }
    }
}

/// The SVG paint of a source colour: a validated `#rrggbb`, or the RGB value
/// of a DXF colour number in AutoCAD's default palette. Others have none.
pub fn svg_color(color: &str) -> Option<String> {
    if let Some(hex) = color.strip_prefix('#') {
        return (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| format!("#{}", hex.to_ascii_lowercase()));
    }
    let index = color.strip_prefix("aci:")?.parse::<u8>().ok()?;
    // 0 is BYBLOCK, resolved on import; 7 is white on screen and black on
    // paper, as cut lines are drawn.
    match index {
        0 => None,
        7 => Some("#000000".into()),
        _ => Some(format!("#{:06x}", ACI_RGB[usize::from(index)])),
    }
}

/// AutoCAD's default colour palette by colour number; entry 0 is unused.
/// Entries 10 to 249 are hues in 15 degree steps at five brightnesses, each at
/// full and half saturation (as in ezdxf's `DXF_DEFAULT_COLORS`); 250 to 255
/// are a grey ramp. Some numbers share a colour in AutoCAD too (1 and 10, 2 and
/// 50, ...).
const ACI_RGB: [u32; 256] = [
    0x000000, 0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xffffff, 0x808080,
    0xc0c0c0, 0xff0000, 0xff7f7f, 0xa50000, 0xa55252, 0x7f0000, 0x7f3f3f, 0x4c0000, 0x4c2626,
    0x260000, 0x261313, 0xff3f00, 0xff9f7f, 0xa52900, 0xa56752, 0x7f1f00, 0x7f4f3f, 0x4c1300,
    0x4c2f26, 0x260900, 0x261713, 0xff7f00, 0xffbf7f, 0xa55200, 0xa57c52, 0x7f3f00, 0x7f5f3f,
    0x4c2600, 0x4c3926, 0x261300, 0x261c13, 0xffbf00, 0xffdf7f, 0xa57c00, 0xa59152, 0x7f5f00,
    0x7f6f3f, 0x4c3900, 0x4c4226, 0x261c00, 0x262113, 0xffff00, 0xffff7f, 0xa5a500, 0xa5a552,
    0x7f7f00, 0x7f7f3f, 0x4c4c00, 0x4c4c26, 0x262600, 0x262613, 0xbfff00, 0xdfff7f, 0x7ca500,
    0x91a552, 0x5f7f00, 0x6f7f3f, 0x394c00, 0x424c26, 0x1c2600, 0x212613, 0x7fff00, 0xbfff7f,
    0x52a500, 0x7ca552, 0x3f7f00, 0x5f7f3f, 0x264c00, 0x394c26, 0x132600, 0x1c2613, 0x3fff00,
    0x9fff7f, 0x29a500, 0x67a552, 0x1f7f00, 0x4f7f3f, 0x134c00, 0x2f4c26, 0x092600, 0x172613,
    0x00ff00, 0x7fff7f, 0x00a500, 0x52a552, 0x007f00, 0x3f7f3f, 0x004c00, 0x264c26, 0x002600,
    0x132613, 0x00ff3f, 0x7fff9f, 0x00a529, 0x52a567, 0x007f1f, 0x3f7f4f, 0x004c13, 0x264c2f,
    0x002609, 0x132617, 0x00ff7f, 0x7fffbf, 0x00a552, 0x52a57c, 0x007f3f, 0x3f7f5f, 0x004c26,
    0x264c39, 0x002613, 0x13261c, 0x00ffbf, 0x7fffdf, 0x00a57c, 0x52a591, 0x007f5f, 0x3f7f6f,
    0x004c39, 0x264c42, 0x00261c, 0x132621, 0x00ffff, 0x7fffff, 0x00a5a5, 0x52a5a5, 0x007f7f,
    0x3f7f7f, 0x004c4c, 0x264c4c, 0x002626, 0x132626, 0x00bfff, 0x7fdfff, 0x007ca5, 0x5291a5,
    0x005f7f, 0x3f6f7f, 0x00394c, 0x26424c, 0x001c26, 0x132126, 0x007fff, 0x7fbfff, 0x0052a5,
    0x527ca5, 0x003f7f, 0x3f5f7f, 0x00264c, 0x26394c, 0x001326, 0x131c26, 0x003fff, 0x7f9fff,
    0x0029a5, 0x5267a5, 0x001f7f, 0x3f4f7f, 0x00134c, 0x262f4c, 0x000926, 0x131726, 0x0000ff,
    0x7f7fff, 0x0000a5, 0x5252a5, 0x00007f, 0x3f3f7f, 0x00004c, 0x26264c, 0x000026, 0x131326,
    0x3f00ff, 0x9f7fff, 0x2900a5, 0x6752a5, 0x1f007f, 0x4f3f7f, 0x13004c, 0x2f264c, 0x090026,
    0x171326, 0x7f00ff, 0xbf7fff, 0x5200a5, 0x7c52a5, 0x3f007f, 0x5f3f7f, 0x26004c, 0x39264c,
    0x130026, 0x1c1326, 0xbf00ff, 0xdf7fff, 0x7c00a5, 0x9152a5, 0x5f007f, 0x6f3f7f, 0x39004c,
    0x42264c, 0x1c0026, 0x211326, 0xff00ff, 0xff7fff, 0xa500a5, 0xa552a5, 0x7f007f, 0x7f3f7f,
    0x4c004c, 0x4c264c, 0x260026, 0x261326, 0xff00bf, 0xff7fdf, 0xa5007c, 0xa55291, 0x7f005f,
    0x7f3f6f, 0x4c0039, 0x4c2642, 0x26001c, 0x261321, 0xff007f, 0xff7fbf, 0xa50052, 0xa5527c,
    0x7f003f, 0x7f3f5f, 0x4c0026, 0x4c2639, 0x260013, 0x26131c, 0xff003f, 0xff7f9f, 0xa50029,
    0xa55267, 0x7f001f, 0x7f3f4f, 0x4c0013, 0x4c262f, 0x260009, 0x261317, 0x333333, 0x505050,
    0x696969, 0x828282, 0xbebebe, 0xffffff,
];
