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

/// The SVG paint of a source colour: a validated `#rrggbb`, or the standard
/// RGB value of DXF colour numbers 1 to 9. Other colours have none.
pub fn svg_color(color: &str) -> Option<String> {
    if let Some(hex) = color.strip_prefix('#') {
        return (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| format!("#{}", hex.to_ascii_lowercase()));
    }
    // AutoCAD's standard colours; 7 is white on screen and black on paper.
    let rgb = match color.strip_prefix("aci:")?.parse::<u8>().ok()? {
        1 => "#ff0000",
        2 => "#ffff00",
        3 => "#00ff00",
        4 => "#00ffff",
        5 => "#0000ff",
        6 => "#ff00ff",
        7 => "#000000",
        8 => "#808080",
        9 => "#c0c0c0",
        _ => return None,
    };
    Some(rgb.into())
}
