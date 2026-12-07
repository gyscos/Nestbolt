//! A part's source colours and the drawing's other elements inside it, kept
//! by an import with `keep_artwork` so that SVG exports can write them back:
//! cut contours in their own colours (a laser runs one step per colour) and
//! score lines and engraves moved with the part.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::curves::{Affine, Contour};

/// How an element is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Paint {
    /// A line along the path (cut or score).
    Stroke,
    /// The area inside the path (engrave), even-odd.
    Fill,
}

/// One source element that is not a cut contour of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// Source colour: `#rrggbb`, or `aci:<n>` from a DXF.
    pub color: String,
    pub paint: Paint,
    /// Sub-paths in the part's coordinates. A sub-path that ends away from its
    /// start is open.
    pub paths: Vec<Contour>,
}

/// Source colours of a part's cut contours, and the marks inside its outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Artwork {
    /// Colour of the outer contour: `#rrggbb`, or `aci:<n>` from a DXF.
    pub outer_color: String,
    /// Colour of each hole, in the order of the part's holes.
    pub hole_colors: Vec<String>,
    pub marks: Vec<Mark>,
}

impl Mark {
    pub fn transformed(&self, a: &Affine) -> Self {
        Self {
            color: self.color.clone(),
            paint: self.paint,
            paths: self.paths.iter().map(|p| p.transformed(a)).collect(),
        }
    }
}
